//! Fase 2b: host de extensiones VSIX.
//!
//! Spawnea un proceso Node.js lateral (`ext-host/host.mjs`) que ejecuta
//! extensiones reales de VSCode con un shim de la API `vscode.*`. El puente
//! es JSON por lÃ­neas sobre stdin/stdout, espejo del patrÃ³n de `lsp-core`.
//!
//! Comandos expuestos al frontend:
//! - `ext_status`: { node_disponible, corriendo, extension }
//! - `ext_install(vsix_path)`: extrae el .vsix a la carpeta de extensiones
//! - `ext_load(extension_path)`: activa una extensiÃ³n
//! - `ext_command(name, args)`: ejecuta un comando registrado por la extensiÃ³n

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

/// Runtime para el sidecar: preferimos Bun (arranque mÃ¡s rÃ¡pido y menos RAM)
/// y caemos a Node.js si no estÃ¡. Ambos ejecutan `host.mjs` igual.
fn runtime_command() -> &'static str {
    static RUNTIME: OnceLock<&'static str> = OnceLock::new();
    *RUNTIME.get_or_init(|| {
        let ok = |cmd: &str| {
            Command::new(cmd)
                .arg("--version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        if ok("bun") {
            "bun"
        } else {
            "node"
        }
    })
}

/// Proceso del extension host con IPC JSON-lÃ­neas (mismo modelo que LspClient).
pub struct ExtHostProcess {
    _child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    next_id: AtomicI64,
    pending: Mutex<HashMap<i64, Sender<Result<Value, String>>>>,
}

impl ExtHostProcess {
    fn spawn(
        host_script: &Path,
        on_notification: impl Fn(&str, &Value) + Send + 'static,
    ) -> Result<Self, String> {
        let runtime = runtime_command();
        let mut child = Command::new(runtime)
            .arg(host_script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("no se pudo iniciar {runtime} para el extension host: {e}"))?;

        let mut stdout = child.stdout.take().ok_or("sin stdout del ext-host")?;
        let stderr = child.stderr.take();
        let stdin = child.stdin.take();

        let mut pending_map: Arc<Mutex<HashMap<i64, Sender<Result<Value, String>>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        // Hilo lector: respuestas â†’ pending; notificaciones â†’ callback.
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(id) = msg.get("id").and_then(Value::as_i64) {
                    let result = if let Some(err) = msg.get("error") {
                        Err(err.as_str().unwrap_or("error desconocido").to_string())
                    } else {
                        Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                    };
                    if let Some(tx) = pending_map.lock().unwrap().remove(&id) {
                        let _ = tx.send(result);
                    }
                } else if let Some(method) = msg.get("method").and_then(Value::as_str) {
                    let params = msg.get("params").cloned().unwrap_or(Value::Null);
                    on_notification(method, &params);
                }
            }
        });

        // stderr â†’ log (no bloqueante)
        if let Some(stderr) = stderr {
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    eprintln!("[ext-host] {line}");
                }
            });
        }

        Ok(Self {
            _child: Mutex::new(Some(child)),
            stdin: Mutex::new(stdin),
            next_id: AtomicI64::new(1),
            pending: Mutex::new(HashMap::new()),
        })
    }

    fn send_raw(&self, msg: &Value) -> Result<(), String> {
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard.as_mut().ok_or("ext-host cerrado")?;
        let line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .map_err(|e| e.to_string())
    }

    /// Request bloqueante con timeout.
    fn request(&self, method: &str, params: &Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let msg = serde_json::json!({ "id": id, "method": method, "params": params });
        if let Err(e) = self.send_raw(&msg) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(format!("timeout esperando respuesta del ext-host ({method})"))
            }
        }
    }

    fn shutdown(&mut self) {
        let _ = self.send_raw(&serde_json::json!({ "id": -1, "method": "shutdown", "params": {} }));
        if let Ok(mut guard) = self._child.lock() {
            if let Some(child) = guard.as_mut() {
                std::thread::sleep(Duration::from_millis(150));
                let _ = child.kill();
            }
        }
        *self.stdin.lock().unwrap() = None;
    }
}

impl Drop for ExtHostProcess {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn host_script() -> PathBuf {
    // En desarrollo: src-tauri/ext-host/host.mjs junto al manifest.
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("ext-host")
        .join("host.mjs");
    if dev.exists() {
        return dev;
    }
    // En producciÃ³n: junto al ejecutable o en recursos.
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("ext-host").join("host.mjs")))
        .filter(|p| p.exists())
        .unwrap_or(dev)
}

fn extensions_dir(app: &AppHandle) -> PathBuf {
    let dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("extensions");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

static HOST: OnceLock<Arc<Mutex<Option<Arc<ExtHostProcess>>>>> = OnceLock::new();

fn host_slot() -> &'static Arc<Mutex<Option<Arc<ExtHostProcess>>>> {
    HOST.get_or_init(|| Arc::new(Mutex::new(None)))
}

async fn ensure_host(app: &AppHandle) -> Result<Arc<ExtHostProcess>, String> {
    let host = host_slot().lock().unwrap().clone();
    if let Some(host) = host {
        return Ok(host);
    }
    let app2 = app.clone();
    let extensions = extensions_dir(app);
    let process = tauri::async_runtime::spawn_blocking(move || {
        ExtHostProcess::spawn(&host_script(), move |method, params| match method {
            "log" => {
                let _ = app2.emit("ext-log", params.clone());
            }
            // UI pendiente del extension host: el frontend escucha un Ãºnico
            // evento "ext-ui" con el objeto completo (id, kind, items, ...) y
            // responde con resolveMessage/resolveQuickPick/resolveInputBox vÃ­a
            // el request() genÃ©rico. Ver src-tauri/EXT-API-NOTES.md.
            "window_message" | "window_quickpick" | "window_inputbox" => {
                let _ = app2.emit("ext-ui", params.clone());
            }
            "diagnostics" => {
                let _ = app2.emit("ext-diagnostics", params.clone());
            }
            "open_document" => {
                let _ = app2.emit("ext-open-document", params.clone());
            }
            "workspace_edit" => {
                let _ = app2.emit("ext-workspace-edit", params.clone());
            }
            // Tema declarado por la extensiÃ³n (contributes.themes): { name, colors }.
            "theme" => {
                let _ = app2.emit("ext-theme", params.clone());
            }
            // GramÃ¡tica TextMate declarada (contributes.grammars):
            // { language, scopeName, content } con el JSON como string.
            "ext-grammar" => {
                let _ = app2.emit("ext-grammar", params.clone());
            }
            // Idioma declarado (contributes.languages): { id, aliases?, extensions? }.
            "ext-grammar-language" => {
                let _ = app2.emit("ext-grammar-language", params.clone());
            }
            // Vistas contribuidas (views/viewsContainers): tree + webview.
            // view_registered / views_registered / tree_changed → "ext-views".
            "view_registered" | "views_registered" | "tree_changed" => {
                let _ = app2.emit("ext-views", params.clone());
            }
            // HTML y mensajes de las vistas webview → "ext-webview".
            "webview_html" | "webview_message" => {
                let _ = app2.emit("ext-webview", params.clone());
            }
            _ => {}
        })
        .and_then(|host| {
            host.request(
                "ping",
                &serde_json::json!({
                    "extensionsDir": extensions,
                    "vaultDir": ext_cwd().lock().unwrap().clone(),
                }),
                Duration::from_secs(5),
            )?;
            Ok(host)
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    let arc = Arc::new(process);
    *host_slot().lock().unwrap() = Some(arc.clone());
    Ok(arc)
}

// ---------------------------------------------------------------------------
// Comandos
// ---------------------------------------------------------------------------

/// Estado del extension host para la UI.
#[tauri::command]
pub async fn ext_status(app: AppHandle) -> Result<Value, String> {
    let runtime = runtime_command();
    let runtime_ok = Command::new(runtime)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let running = host_slot()
        .lock()
        .unwrap()
        .as_ref()
        .map(|_| true)
        .unwrap_or(false);
    let extensions = extensions_dir(&app)
        .read_dir()
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().to_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(serde_json::json!({
        "runtime": runtime,
        "runtimeAvailable": runtime_ok,
        "running": running,
        "extensions": extensions,
    }))
}

/// Extrae un .vsix (zip con carpeta `extension/`) a la carpeta de extensiones
/// y devuelve el manifiesto de la extensiÃ³n instalada.
#[tauri::command]
pub async fn ext_install(app: AppHandle, vsix_path: String) -> Result<Value, String> {
    let dest_root = extensions_dir(&app);
    let vsix = PathBuf::from(&vsix_path);
    let manifest = tauri::async_runtime::spawn_blocking(move || install_vsix(&vsix, &dest_root))
        .await
        .map_err(|e| e.to_string())??;
    Ok(manifest)
}

fn install_vsix(vsix: &Path, dest_root: &Path) -> Result<Value, String> {
    use zip::ZipArchive;
    let file = std::fs::File::open(vsix).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;

    let staging = dest_root.join(format!(".instalando-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        // ProtecciÃ³n contra zip-slip: solo rutas contenidas en `staging`.
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = staging.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out_file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out_file).map_err(|e| e.to_string())?;
        }
    }

    // El contenido del .vsix vive en `extension/`.
    let ext_dir = if staging.join("package.json").exists() {
        staging.clone()
    } else if staging.join("extension").join("package.json").exists() {
        staging.join("extension")
    } else {
        return Err("el .vsix no contiene package.json".into());
    };

    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(ext_dir.join("package.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("extension");
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0.0.0");
    let final_dir = dest_root.join(format!("{name}-{version}"));
    let _ = std::fs::remove_dir_all(&final_dir);
    std::fs::rename(&ext_dir, &final_dir).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&staging);

    Ok(serde_json::json!({
        "installed": true,
        "path": final_dir,
        "name": name,
        "version": version,
        "manifest": manifest,
    }))
}

/// Activa una extensiÃ³n instalada (carpeta con package.json).
#[tauri::command]
pub async fn ext_load(app: AppHandle, extension_path: String) -> Result<Value, String> {
    let host = ensure_host(&app).await?;
    let p = PathBuf::from(&extension_path);
    tauri::async_runtime::spawn_blocking(move || {
        host.request(
            "load",
            &serde_json::json!({ "path": p }),
            Duration::from_secs(30),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Notifica al extension host el contenido de un documento abierto.
#[tauri::command]
pub async fn ext_open(app: AppHandle, path: String, text: String) -> Result<(), String> {
    let Some(host) = host_slot().lock().unwrap().clone() else {
        return Ok(());
    };
    tauri::async_runtime::spawn_blocking(move || {
        host.request("openText", &serde_json::json!({ "path": path, "text": text }), Duration::from_secs(5))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(())
}

/// Notifica un cambio de documento (el extension host guarda el texto para
/// los proveedores de la extensiÃ³n).
#[tauri::command]
pub async fn ext_change(app: AppHandle, path: String, text: String) -> Result<(), String> {
    let Some(host) = host_slot().lock().unwrap().clone() else {
        return Ok(());
    };
    tauri::async_runtime::spawn_blocking(move || {
        host.request("changeText", &serde_json::json!({ "path": path, "text": text }), Duration::from_secs(5))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(())
}

/// Pide completado a los proveedores de las extensiones activas.
#[tauri::command]
pub async fn ext_provide(
    app: AppHandle,
    path: String,
    language: String,
    line: u32,
    character: u32,
) -> Result<Vec<Value>, String> {
    let Some(host) = host_slot().lock().unwrap().clone() else {
        return Ok(Vec::new());
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        host.request(
            "provide",
            &serde_json::json!({ "path": path, "language": language, "line": line, "character": character }),
            Duration::from_secs(10),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    // El host devuelve items o un objeto con items; normalizamos a lista.
    Ok(match result {
        Value::Array(items) => items,
        Value::Object(map) => match map.get("items") {
            Some(Value::Array(items)) => items.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    })
}

// Carpeta del vault compartida con el host (para workspace.fs, applyEditâ€¦).
static EXT_CWD: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn ext_cwd() -> &'static Mutex<Option<String>> {
    EXT_CWD.get_or_init(|| Mutex::new(None))
}

#[tauri::command]
pub async fn ext_set_cwd(app: AppHandle, cwd: String) -> Result<(), String> {
    *ext_cwd().lock().unwrap() = Some(cwd.clone());
    let host = host_slot().lock().unwrap().clone();
    if let Some(host) = host {
        tauri::async_runtime::spawn_blocking(move || {
            host.request("setCwd", &serde_json::json!({ "vaultDir": cwd }), Duration::from_secs(5))
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    Ok(())
}

/// Request genÃ©rico al extension host (mÃ©todos documentados en
/// EXT-API-NOTES.md: provideFormatting, resolveQuickPick, resolveInputBox,
/// resolveMessageâ€¦).
#[tauri::command]
pub async fn ext_request(app: AppHandle, method: String, params: Option<Value>) -> Result<Value, String> {
    let Some(host) = host_slot().lock().unwrap().clone() else {
        return Err("extension host no estÃ¡ corriendo".into());
    };
    tauri::async_runtime::spawn_blocking(move || {
        host.request(&method, &params.unwrap_or(Value::Null), Duration::from_secs(15))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ejecuta un comando registrado por una extensiÃ³n.
#[tauri::command]
pub async fn ext_command(
    app: AppHandle,
    name: String,
    args: Option<Vec<Value>>,
) -> Result<Value, String> {
    let host = ensure_host(&app).await?;
    tauri::async_runtime::spawn_blocking(move || {
        host.request(
            "command",
            &serde_json::json!({ "name": name, "args": args }),
            Duration::from_secs(30),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
