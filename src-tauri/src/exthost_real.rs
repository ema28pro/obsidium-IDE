//! Extension host REAL de VSCode (crate `exthost`, vendido de RSCode Apache-2.0).
//!
//! Conecta `out-exthost/bootstrap-exthost.js` (bundle generado por
//! `port/tools/build/build-exthost`) a la app:
//!
//! 1. Escanea las extensiones instaladas en `<app_data>/extensions`.
//! 2. Construye `init_data` (`IExtensionHostInitData`) y completa el handshake
//!    Ready → init data → Initialized sobre el named pipe de Windows.
//! 3. Un hilo "exthost-real-session" sirve la `Session` (`pump`), que responde
//!    lo suyo y delega el resto a nuestro `MainThread`.
//! 4. `ObsidiumMainThread` responde con `std::fs` los shapes de archivos
//!    (`MainThreadFileSystem.$stat/$readdir/$readFile/$writeFile/...`) y los
//!    shapes de documentos que necesitan tocar el editor (deltas de
//!    `ExtHostDocumentsAndEditors` + eventos Tauri).
//! 5. Un hilo "exthost-real-forward" recibe los `ForwardedRequest` y los
//!    convierte en los eventos que el frontend YA escucha sin cambios:
//!    `ext-ui`, `ext-open-document`, `ext-workspace-edit`, `ext-diagnostics`,
//!    `ext-views`, `ext-webview`, `ext-command` y `ext-log`.
//!
//! Comandos expuestos:
//! - `exthost_real_start(vaultRoot)`: escanea + arranca host + `$startExtensionHost`.
//! - `exthost_real_status()`: { running, extensions, entry }.
//! - `exthost_real_stop()`: apaga el host (Terminate + grace time).
//! - `exthost_real_resolve(kind, id, picked, value)`: resuelve UI pendiente
//!   (showMessage / showQuickPick / showInputBox).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use config::workspace::Workspace;
use files::disk::Disk;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use exthost::console::format_console_entry;
use exthost::main_thread::{MainThread, Path as MtPath, serialized_error};
use exthost::main_thread_files::resource;
use exthost::rpc::{Arg, Reply};
use exthost::scan::{ScannedExtension, file_uri, scan_extension};
use exthost::session::{ForwardedRequest, Session, SessionPaths, init_data, log_level_name, workspace_data};
use exthost::{ExtensionHost, HostOptions, HostShutdown, Inbox, Runtime, WakingSender};

/// Versión de VSCode del bundle en `out-exthost` (ver docs/EXTHOST-REAL.md).
const VSCODE_VERSION: &str = "1.151.0";

// ---------------------------------------------------------------------------
// Estado global (sin tocar state.rs): slot estático con OnceLock.
// ---------------------------------------------------------------------------

/// Una sesión real viva (o recién arrancada). `stop` la mata desde cualquier hilo.
pub struct RealHostState {
    id: u64,
    shutdown: HostShutdown,
    /// out-exthost/bootstrap-exthost.js que arrancó.
    pub entry: PathBuf,
    /// Ids de las extensiones escaneadas y cargadas.
    pub extensions: Vec<String>,
    pub vault_root: PathBuf,
    shared: Arc<Shared>,
}

static SLOT: OnceLock<Mutex<Option<RealHostState>>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn slot() -> &'static Mutex<Option<RealHostState>> {
    SLOT.get_or_init(|| Mutex::new(None))
}

fn running() -> bool {
    slot()
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|state| !state.shutdown.is_closed())
}

fn clear_slot_if(id: u64) {
    let mut guard = slot().lock().unwrap();
    if guard.as_ref().map(|state| state.id) == Some(id) {
        *guard = None;
    }
}

/// Estado compartido entre el hilo de sesión, el de reenvío y los comandos.
struct Shared {
    app: AppHandle,
    user_data: PathBuf,
    next_ui: AtomicU64,
    /// UI pendiente de resolución: id del evento → { req, kind, items }.
    pending: Mutex<HashMap<String, PendingUi>>,
    /// Canal de respuestas hacia `Session::reply`, con `Waker` para despertar
    /// el `pump` aunque el host esté callado.
    replies: Mutex<Option<WakingSender<(u32, Result<Value, Value>)>>>,
}

struct PendingUi {
    req: u32,
    /// "pick" (showMessage/quickpick → handle) o "input" (valor de texto).
    kind: &'static str,
    /// Ítems con su `handle` (mensajes/comandos o pickItems del quickpick).
    items: Vec<Value>,
}

impl Shared {
    fn emit(&self, event: &str, payload: &Value) {
        let _ = self.app.emit(event, payload.clone());
    }

    fn next_ui_id(&self) -> String {
        format!("ui{}", self.next_ui.fetch_add(1, Ordering::Relaxed))
    }

    fn reply(&self, req: u32, result: Result<Value, Value>) {
        if let Some(replies) = self.replies.lock().unwrap().as_ref() {
            let _ = replies.send((req, result));
        }
    }
}

// ---------------------------------------------------------------------------
// Comandos
// ---------------------------------------------------------------------------

/// Arranca el extension host real sobre el vault dado.
#[tauri::command]
pub async fn exthost_real_start(vault_root: String, app: AppHandle) -> Result<Value, String> {
    if running() {
        return Err("exthost real ya está corriendo (usa exthost_real_stop primero)".into());
    }
    let user_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let vault = PathBuf::from(&vault_root);
    if !vault.is_dir() {
        return Err(format!("no es una carpeta válida: {vault_root}"));
    }
    let (app_root, entry) = exthost_paths();
    let ext_dir = user_data.join("extensions");
    let _ = std::fs::create_dir_all(&ext_dir);

    let shared = Arc::new(Shared {
        app: app.clone(),
        user_data: user_data.clone(),
        next_ui: AtomicU64::new(1),
        pending: Mutex::new(HashMap::new()),
        replies: Mutex::new(None),
    });

    let (status_tx, status_rx) = channel::<Result<(), String>>();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let shared_thread = shared.clone();
    std::thread::Builder::new()
        .name("exthost-real-session".into())
        .spawn(move || {
            let _ = session_thread(
                id, shared_thread, vault, user_data, ext_dir, app_root, entry, status_tx,
            );
        })
        .map_err(|e| format!("no se pudo arrancar el hilo de sesión: {e}"))?;

    // La verificación del handshake ($startExtensionHost) puede tardar; el
    // límite da margen al arranque en frío de Bun/Node con node_modules.
    let result = tauri::async_runtime::spawn_blocking(move || {
        status_rx.recv_timeout(Duration::from_secs(120)).unwrap_or_else(|_| {
            Err("timeout esperando el arranque del extension host".into())
        })
    })
    .await
    .map_err(|e| e.to_string())?;

    match result {
        Ok(()) => Ok(exthost_real_status(app.clone())),
        Err(error) => {
            // Aborta la sesión a medio arrancar (el shutdown interrumpe la espera).
            if let Some(state) = slot().lock().unwrap().as_ref() {
                if state.id == id {
                    // stop ya lo hará; aquí solo garantizamos el cierre.
                    state.shutdown.close();
                }
            }
            clear_slot_if(id);
            Err(error)
        }
    }
}

/// Estado para el frontend (`api.extRealStatus` ya lo invoca). Además del
/// estado del host, devuelve las extensiones instaladas en disco
/// (`installed`: { folder, path }) para la vista de Extensiones.
#[tauri::command]
pub fn exthost_real_status(app: AppHandle) -> Value {
    let (_app_root, entry) = exthost_paths();
    let installed = installed_extensions(&app);
    match slot().lock().unwrap().as_ref() {
        Some(state) => json!({
            "running": !state.shutdown.is_closed(),
            "extensions": state.extensions,
            "entry": state.entry.to_string_lossy(),
            "vaultRoot": state.vault_root.to_string_lossy(),
            "installed": installed,
        }),
        None => json!({
            "running": false, "extensions": [], "entry": entry.to_string_lossy(),
            "installed": installed,
        }),
    }
}

/// Carpetas de extensión instaladas en `app_data/extensions` (con package.json):
/// [{ folder: "nombre-versión", path: "C:\\…\\nombre-versión" }].
fn installed_extensions(app: &AppHandle) -> Vec<Value> {
    let dir = app
        .path()
        .app_data_dir()
        .map(|root| root.join("extensions"))
        .unwrap_or_else(|_| std::env::temp_dir().join("obsidium-extensions"));
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for item in entries.flatten() {
            let folder = item.path();
            if folder.is_dir() && folder.join("package.json").is_file() {
                if let Some(name) = folder.file_name().and_then(|n| n.to_str()) {
                    out.push(json!({
                        "folder": name,
                        "path": folder.to_string_lossy(),
                    }));
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a["folder"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["folder"].as_str().unwrap_or_default())
    });
    out
}

/// Escaneo + activación manual de una extensión instalada (la vista de
/// Extensiones llama a esto tras `ext_install`). El host real activa las
/// extensiones escaneadas al arrancar (`$startExtensionHost`); no hay canal
/// para inyectarlas en caliente, así que si ya está corriendo pedimos
/// reiniciarlo (reabrir la carpeta vuelve a pasar por `exthost_real_start`).
#[tauri::command]
pub fn exthost_real_load(_app: AppHandle, extension_path: String) -> Result<Value, String> {
    let folder = PathBuf::from(&extension_path);
    if !folder.join("package.json").is_file() {
        return Err(format!("no es una carpeta de extensión: {extension_path}"));
    }
    let ext = scan_extension(&folder, false)
        .map_err(|error| format!("escaneo de {extension_path}: {error:#}"))?;

    // Comandos contribuidos (contributes.commands[].command) del manifiesto.
    let commands: Vec<String> = ext.description["contributes"]["commands"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|c| c["command"].as_str().map(String::from))
        .collect();

    let host_extensions: Vec<String> = {
        let guard = slot().lock().unwrap();
        guard.as_ref().map(|state| state.extensions.clone()).unwrap_or_default()
    };
    let running = running();
    let activated = running && host_extensions.iter().any(|id| *id == ext.id);
    if running && !activated {
        // El host escanea la carpeta de extensiones al arrancar: si ya está
        // vivo, la extensión nueva entrará al reiniciarlo.
        let shared = {
            let guard = slot().lock().unwrap();
            guard.as_ref().map(|state| state.shared.clone())
        };
        if let Some(shared) = shared {
            shared.emit(
                "ext-log",
                &json!({
                    "kind": "warning",
                    "message": format!("{} instalada: reinicia el extension host (reabre la carpeta) para activarla", ext.id),
                }),
            );
        }
    }

    Ok(json!({
        "id": ext.id,
        "name": ext.description["displayName"].as_str().or(ext.description["name"].as_str()).unwrap_or(ext.id.as_str()),
        "version": ext.description["version"].as_str().unwrap_or("0.0.0"),
        "activated": activated,
        "commands": commands,
        "restartNeeded": running && !activated,
    }))
}

/// Apaga el host: Terminate → deactivate (5 s) → kill tras el grace time.
#[tauri::command]
pub fn exthost_real_stop() -> Value {
    let state = slot().lock().unwrap().take();
    match state {
        Some(state) => {
            state.shutdown.close();
            json!({ "stopped": true, "entry": state.entry.to_string_lossy() })
        }
        None => json!({ "stopped": false }),
    }
}

/// Resuelve una UI pendiente (`ext-ui` con id): el equivalente del shim
/// resolveMessage/resolveQuickPick/resolveInputBox, pero contra la sesión real.
/// `picked` = índice del item elegido (mensaje/quickpick → handle),
/// `value` = texto (inputbox).
#[tauri::command]
pub fn exthost_real_resolve(
    kind: Option<String>,
    id: String,
    picked: Option<f64>,
    value: Option<String>,
) -> Result<bool, String> {
    let _ = kind; // el kind real vive en PendingUi; el id ya desambigua
    let shared = {
        let guard = slot().lock().unwrap();
        guard.as_ref().map(|state| state.shared.clone())
    };
    let Some(shared) = shared else { return Ok(false) };
    let entry = shared.pending.lock().unwrap().remove(&id);
    let Some(entry) = entry else { return Ok(false) };
    let reply = match entry.kind {
        "input" => match value {
            Some(text) => json!(text),
            None => Value::Null, // cancelado → undefined
        },
        // showMessage/showQuickPick: el host espera el handle del item.
        _ => match picked.map(|index| index as usize) {
            Some(index) => entry
                .items
                .get(index)
                .and_then(|item| item.get("handle").cloned())
                .unwrap_or_else(|| json!(index)),
            None => Value::Null,
        },
    };
    shared.reply(entry.req, Ok(reply));
    Ok(true)
}

// ---------------------------------------------------------------------------
// Rutas
// ---------------------------------------------------------------------------

/// (app_root, entry): en desarrollo `<repo>/out-exthost/bootstrap-exthost.js`,
/// en producción junto al ejecutable.
fn exthost_paths() -> (PathBuf, PathBuf) {
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("out-exthost")
        .join("bootstrap-exthost.js");
    if dev.is_file() {
        let root = dev.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        return (root, dev);
    }
    let entry = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("out-exthost").join("bootstrap-exthost.js")))
        .filter(|path| path.is_file())
        .unwrap_or(dev);
    let root = entry
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    (root, entry)
}

// ---------------------------------------------------------------------------
// Hilo de sesión (como extension_host_start.rs de RSCode, simplificado)
// ---------------------------------------------------------------------------

fn session_thread(
    id: u64,
    shared: Arc<Shared>,
    vault_root: PathBuf,
    user_data: PathBuf,
    extensions_dir: PathBuf,
    app_root: PathBuf,
    entry: PathBuf,
    status_tx: Sender<Result<(), String>>,
) -> Result<(), String> {
    let result = run_session(
        id, &shared, &vault_root, &user_data, &extensions_dir, &app_root, &entry, &status_tx,
    );
    if let Err(error) = &result {
        let _ = status_tx.send(Err(error.clone()));
    }
    // Estado del slot: si esta sesión sigue registrada, fuera.
    clear_slot_if(id);
    result
}

fn run_session(
    id: u64,
    shared: &Arc<Shared>,
    vault_root: &Path,
    user_data: &Path,
    extensions_dir: &Path,
    app_root: &Path,
    entry: &Path,
    status_tx: &Sender<Result<(), String>>,
) -> Result<(), String> {
    // 1. Escaneo de extensiones instaladas (carpetas con package.json).
    let mut extensions: Vec<ScannedExtension> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(extensions_dir) {
        for item in entries.flatten() {
            let folder = item.path();
            if !folder.join("package.json").is_file() {
                continue;
            }
            match scan_extension(&folder, false) {
                Ok(ext) => {
                    ids.push(ext.id.clone());
                    extensions.push(ext);
                }
                Err(error) => {
                    eprintln!("[exthost] escaneo {}: {error:#}", folder.display());
                }
            }
        }
    }
    eprintln!("[exthost] {} extensión(es) escaneadas", extensions.len());

    // 2. Init data + workspace.
    let workspace = Workspace::folder(vault_root.to_path_buf());
    let paths = SessionPaths { app_root, user_data, workspace: Some(&workspace) };
    let init = init_data(&paths, &extensions, VSCODE_VERSION);
    // Carpetas que el host espera que existan.
    let _ = std::fs::create_dir_all(user_data.join("User/globalStorage"));
    let _ = std::fs::create_dir_all(user_data.join("User/workspaceStorage"));
    let _ = std::fs::create_dir_all(user_data.join("logs"));

    // 3. Arranque del host: handshake Ready → init data → Initialized.
    let inbox = Inbox::default();
    let waker = inbox.waker();
    let shutdown = inbox.shutdown_handle();
    let host = ExtensionHost::start(
        HostOptions { runtime: Runtime::Bun, entry, extra_env: vec![], extra_args: vec![], inbox },
        &init,
    )
    .map_err(|error| format!("no se pudo arrancar el extension host: {error:#}"))?;
    eprintln!("[exthost] handshake hecho, pid {}", host.pid());

    let mut session = Session::new(host);

    // 4. Reenvío: los shapes que tocan la UI van a un hilo que emite eventos
    //    Tauri; las respuestas vuelven por un canal que despierta el pump.
    let (request_tx, request_rx) = channel::<ForwardedRequest>();
    let (reply_tx, reply_rx) = channel::<(u32, Result<Value, Value>)>();
    let path_of: exthost::main_thread::PathOf = path_of;
    session.forward(path_of, move |request| {
        let _ = request_tx.send(request);
    }, reply_rx);
    let replies = WakingSender::new(reply_tx, waker.clone());
    *shared.replies.lock().unwrap() = Some(replies.clone());

    std::thread::Builder::new()
        .name("exthost-real-forward".into())
        .spawn({
            let shared = shared.clone();
            move || forward_loop(shared, replies, request_rx)
        })
        .map_err(|e| format!("no se pudo arrancar el hilo de reenvío: {e}"))?;

    // 5. MainThread propio: archivos del vault + documentos.
    session.main_thread = Some(Box::new(ObsidiumMainThread { shared: shared.clone() }));

    // 6. Registro en el slot antes de activar (stop ya funciona).
    *slot().lock().unwrap() = Some(RealHostState {
        id,
        shutdown,
        entry: entry.to_path_buf(),
        extensions: ids,
        vault_root: vault_root.to_path_buf(),
        shared: shared.clone(),
    });

    // 7. $startExtensionHost (autoStart: false): activa las extensiones.
    session
        .start(&extensions, Some(workspace_data(&init, &workspace)))
        .map_err(|error| format!("$startExtensionHost falló: {error:#}"))?;
    drop(init);
    let _ = status_tx.send(Ok(()));
    eprintln!("[exthost] extensiones activadas: {}", session.log.activated.join(", "));
    shared.emit(
        "ext-log",
        &json!({ "kind": "info", "message": format!("extension host real activo ({} extension(es))", session.log.activated.len()) }),
    );

    // 8. Bucle de servicio.
    loop {
        if session.host.terminated() {
            return Ok(());
        }
        session.flush_main_thread();
        if !session.pump(session.idle_timeout()).map_err(|e| e.to_string())? {
            eprintln!("[exthost] el host se fue");
            shared.emit("ext-log", &json!({ "kind": "warning", "message": "el extension host se cerró" }));
            return Ok(());
        }
    }
}

// ---------------------------------------------------------------------------
// path_of: qué sirve cada shape
// ---------------------------------------------------------------------------

/// `PathOf` de la sesión. Bloqueante (respuesta en `handle`, con acceso a la
/// `Session` para los deltas de documentos) lo que necesita el editor;
/// reenviado lo que solo emite eventos; `None` lo que la `Session` responde
/// sola (consola del host, storage, telemetría, `undefined` genérico).
fn path_of(proxy: &str, _method: &str) -> Option<MtPath> {
    match proxy {
        // Documentos/editores: el delta hacia el host sale de `handle`.
        "MainThreadDocuments" | "MainThreadTextEditors" => Some(MtPath::Blocking),
        // Solo emiten eventos (y el hilo de reenvío responde).
        "MainThreadMessageService"
        | "MainThreadQuickOpen"
        | "MainThreadDiagnostics"
        | "MainThreadBulkEdits"
        | "MainThreadCommands"
        | "MainThreadTreeViews"
        | "MainThreadWebviews"
        | "MainThreadWebviewPanels"
        | "MainThreadWebviewViews"
        | "MainThreadCustomEditors"
        // Canal Output: consola, logger y errores del host → ext-log.
        | "MainThreadConsole"
        | "MainThreadLogger"
        | "MainThreadErrors" => Some(MtPath::Forwarded),
        // FileSystem: responde `handle` (bloqueante) con std::fs.
        "MainThreadFileSystem" => Some(MtPath::Blocking),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Hilo de reenvío: ForwardedRequest → eventos Tauri
// ---------------------------------------------------------------------------

enum Forwarded {
    /// Respuesta inmediata al host.
    Now(Value),
    /// Queda pendiente de `exthost_real_resolve`.
    Pending { id: String, kind: &'static str, items: Vec<Value> },
}

struct ForwardState {
    /// instance del quickpick → id de UI (los items llegan con `$setItems`).
    instances: HashMap<u64, String>,
}

fn forward_loop(shared: Arc<Shared>, replies: WakingSender<(u32, Result<Value, Value>)>, requests: Receiver<ForwardedRequest>) {
    let mut state = ForwardState { instances: HashMap::new() };
    while let Ok(request) = requests.recv() {
        let ForwardedRequest { req, proxy, method, args } = request;
        if proxy.is_empty() && method == "$cancel" {
            continue; // cancelación del host: la UI pendiente se resuelve sola o se ignora
        }
        let json = |index: usize| args.get(index).cloned().unwrap_or(Value::Null);
        let _ = shared.app.emit(
            "ext-log",
            json!({ "kind": "call", "message": format!("{proxy}.{method}") }),
        );
        let handled = ui_forward(&shared, &mut state, proxy, &method, &json);
        match handled {
            Forwarded::Pending { id, kind, items } => {
                shared.pending.lock().unwrap().insert(id, PendingUi { req, kind, items });
            }
            Forwarded::Now(value) => {
                if req != 0 {
                    let _ = replies.send((req, Ok(value)));
                }
            }
        }
    }
}

fn ui_forward(
    shared: &Shared,
    state: &mut ForwardState,
    proxy: &'static str,
    method: &str,
    json: &dyn Fn(usize) -> Value,
) -> Forwarded {
    match (proxy, method) {
        // window.showMessage(severity, message, options, commands)
        ("MainThreadMessageService", "$showMessage") => {
            let severity = json(0).as_u64().unwrap_or(1);
            let kind = match severity {
                3 => "error",
                2 => "warning",
                _ => "info",
            };
            let message = json(1).as_str().unwrap_or_default().to_owned();
            let commands: Vec<Value> = json(3).as_array().cloned().unwrap_or_default();
            if commands.is_empty() {
                shared.emit("ext-ui", &json!({ "kind": kind, "message": message }));
                Forwarded::Now(Value::Null)
            } else {
                let id = shared.next_ui_id();
                let titles: Vec<Value> = commands
                    .iter()
                    .map(|item| json!({ "title": item["title"].as_str().unwrap_or_default() }))
                    .collect();
                shared.emit("ext-ui", &json!({ "id": id, "kind": kind, "message": message, "items": titles }));
                Forwarded::Pending { id, kind: "pick", items: commands }
            }
        }
        // window.showQuickPick: $show(instance, options) + $setItems(instance, items)
        ("MainThreadQuickOpen", "$show") => {
            let instance = json(0).as_u64().unwrap_or_default();
            let options = json(1);
            let id = shared.next_ui_id();
            state.instances.insert(instance, id.clone());
            shared.emit(
                "ext-ui",
                &json!({
                    "id": id, "kind": "quickpick", "items": [],
                    "placeHolder": options["placeHolder"].as_str(),
                    "canPickMany": options["canPickMany"] == true,
                }),
            );
            Forwarded::Pending { id, kind: "pick", items: Vec::new() }
        }
        ("MainThreadQuickOpen", "$setItems") => {
            let instance = json(0).as_u64().unwrap_or_default();
            if let Some(id) = state.instances.get(&instance).cloned() {
                let items: Vec<Value> = json(1)
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|item| item["type"].as_str() != Some("separator"))
                    .collect();
                let labels: Vec<Value> = items
                    .iter()
                    .map(|item| {
                        json!({
                            "label": item["label"].as_str().unwrap_or_default(),
                            "description": item["description"].as_str(),
                        })
                    })
                    .collect();
                if let Some(pending) = shared.pending.lock().unwrap().get_mut(&id) {
                    pending.items = items;
                }
                shared.emit("ext-ui", &json!({ "id": id, "kind": "quickpick", "items": labels }));
            }
            Forwarded::Now(Value::Null)
        }
        // window.showInputBox: $input(options, validateInput)
        ("MainThreadQuickOpen", "$input") => {
            let options = json(0);
            let id = shared.next_ui_id();
            shared.emit(
                "ext-ui",
                &json!({
                    "id": id, "kind": "inputbox",
                    "placeholder": options["prompt"].as_str(),
                    "value": options["value"].as_str(),
                    "prompt": options["prompt"].as_str(),
                    "password": options["password"] == true,
                }),
            );
            Forwarded::Pending { id, kind: "input", items: Vec::new() }
        }
        // QuickPick/InputBox widgets (createQuickPick/createInputBox): no modales.
        ("MainThreadQuickOpen", _) => Forwarded::Now(Value::Null),

        // diagnostics: $changeMany(owner, [uri, markers|undefined, isTruncated?]) / $clear(owner)
        ("MainThreadDiagnostics", "$changeMany") => {
            let owner = json(0).as_str().unwrap_or_default().to_owned();
            for entry in json(1).as_array().cloned().unwrap_or_default() {
                let uri = entry.get(0).cloned().unwrap_or(Value::Null);
                let path = uri_fs_path(&uri);
                let markers = entry.get(1).cloned().unwrap_or(Value::Null);
                let diagnostics: Vec<Value> = markers
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(marker_to_frontend)
                    .collect();
                shared.emit(
                    "ext-diagnostics",
                    &json!({ "owner": owner, "path": path, "diagnostics": diagnostics }),
                );
            }
            Forwarded::Now(Value::Null)
        }
        ("MainThreadDiagnostics", "$clear") => {
            shared.emit(
                "ext-diagnostics",
                &json!({ "owner": json(0).as_str().unwrap_or_default(), "path": null, "diagnostics": [] }),
            );
            Forwarded::Now(Value::Null)
        }
        ("MainThreadDiagnostics", _) => Forwarded::Now(Value::Null),

        // workspace.applyEdit → MainThreadBulkEdits.$tryApplyWorkspaceEdit(edit, ...)
        ("MainThreadBulkEdits", "$tryApplyWorkspaceEdit") => {
            let edit = json(0);
            let edits = workspace_edit_to_frontend(&edit);
            shared.emit("ext-workspace-edit", &json!({ "edits": edits }));
            Forwarded::Now(json!(true))
        }
        ("MainThreadBulkEdits", _) => Forwarded::Now(json!(false)),

        // commands.* → el frontend puede ejecutarlo (evento ext-command).
        ("MainThreadCommands", "$executeCommand") => {
            let name = json(0).as_str().unwrap_or_default().to_owned();
            let command_args = json(1);
            shared.emit("ext-command", &json!({ "name": name, "args": command_args }));
            Forwarded::Now(Value::Null)
        }
        ("MainThreadCommands", "$getCommands") => Forwarded::Now(json!([])),
        ("MainThreadCommands", _) => Forwarded::Now(Value::Null),

        // Tree views.
        ("MainThreadTreeViews", "$registerTreeViewDataProvider") => {
            let view_id = json(0).as_str().unwrap_or_default().to_owned();
            shared.emit("ext-views", &json!({ "viewId": view_id, "name": view_id }));
            Forwarded::Now(Value::Null)
        }
        ("MainThreadTreeViews", "$refresh" | "$reveal" | "$setTitle" | "$setBadge" | "$setMessage") => {
            if let Some(view_id) = json(0).as_str() {
                shared.emit("ext-views", &json!({ "viewId": view_id }));
            }
            Forwarded::Now(Value::Null)
        }
        ("MainThreadTreeViews", _) => Forwarded::Now(Value::Null),

        // Webviews.
        ("MainThreadWebviewPanels", "$createWebviewPanel") => {
            let handle = json(1).as_u64().unwrap_or_default();
            let title = json(3)["title"].as_str().unwrap_or("webview").to_owned();
            shared.emit(
                "ext-views",
                &json!({ "viewId": format!("webview{handle}"), "name": title, "kind": "webview" }),
            );
            Forwarded::Now(Value::Null)
        }
        ("MainThreadWebviews", "$setHtml") => {
            let handle = json(0).as_u64().unwrap_or_default();
            shared.emit("ext-webview", &json!({ "viewId": format!("webview{handle}"), "html": json(1).as_str().unwrap_or_default() }));
            Forwarded::Now(Value::Null)
        }
        ("MainThreadWebviews", "$postMessage") => {
            let handle = json(0).as_u64().unwrap_or_default();
            shared.emit("ext-webview", &json!({ "viewId": format!("webview{handle}"), "msg": json(1) }));
            Forwarded::Now(json!(true))
        }
        ("MainThreadWebviewViews", "$registerWebviewViewProvider") => {
            let view_type = json(1).as_str().unwrap_or_default().to_owned();
            shared.emit(
                "ext-views",
                &json!({ "containers": [], "views": [{ "id": view_type, "name": view_type, "kind": "webview" }] }),
            );
            Forwarded::Now(Value::Null)
        }
        ("MainThreadWebviewViews", "$resolveWebviewView") => {
            let view_type = json(1).as_str().unwrap_or_default().to_owned();
            if let Some(html) = json(2).as_str() {
                shared.emit("ext-webview", &json!({ "viewId": view_type, "html": html }));
            }
            Forwarded::Now(Value::Null)
        }
        ("MainThreadWebviews", _) | ("MainThreadWebviewPanels", _) | ("MainThreadWebviewViews", _) | ("MainThreadCustomEditors", _) => {
            Forwarded::Now(Value::Null)
        }

        // Canal Output: consola del host, logger y errores → ext-log.
        ("MainThreadConsole", "$logExtensionHostMessage") => {
            let entry = json(0);
            let text = format_console_entry(&entry);
            let severity = entry["severity"].as_str().unwrap_or("log").to_owned();
            shared.emit("ext-log", &json!({ "kind": "console", "severity": severity, "message": text }));
            Forwarded::Now(Value::Null)
        }
        ("MainThreadLogger", "$log") => {
            let file = json(0)["path"].as_str().unwrap_or_default().to_owned();
            for entry in json(1).as_array().cloned().unwrap_or_default() {
                let line = format!("[{file}] [{}] {}", log_level_name(&entry[0]), entry[1].as_str().unwrap_or_default());
                shared.emit("ext-log", &json!({ "kind": "log", "message": line }));
            }
            Forwarded::Now(Value::Null)
        }
        ("MainThreadErrors", "$onUnexpectedError") => {
            let error = json(0);
            let text = error["stack"].as_str().or(error["message"].as_str()).unwrap_or("error desconocido").to_owned();
            shared.emit("ext-log", &json!({ "kind": "error", "message": text }));
            Forwarded::Now(Value::Null)
        }

        // Resto de shapes reenviadas: el host recibe `undefined`.
        _ => Forwarded::Now(Value::Null),
    }
}

// ---------------------------------------------------------------------------
// ObsidiumMainThread: el trait `MainThread` del crate exthost
// ---------------------------------------------------------------------------

struct ObsidiumMainThread {
    shared: Arc<Shared>,
}

impl MainThread for ObsidiumMainThread {
    /// Responde lo que puede con std::fs/documentos, o `None` para dejar la
    /// shape a `Session` (que responde `undefined` y la contabiliza).
    fn handle(&mut self, session: &mut Session, proxy: &'static str, method: &str, args: &[Arg]) -> Option<Result<Reply, Value>> {
        let json = |index: usize| match args.get(index) {
            Some(Arg::Json(value)) => value.clone(),
            _ => Value::Null,
        };
        // Cada shape que llega se apunta en el canal Output para priorizar.
        self.shared.emit(
            "ext-log",
            &json!({ "kind": "call", "message": format!("{proxy}.{method}") }),
        );
        match (proxy, method) {
            // --- Archivos (MainThreadFileSystem) sobre std::fs/files::disk ---
            ("MainThreadFileSystem", "$stat") => match files::stat(&mut Disk, &resource(&json(0))) {
                Ok(stat) => Some(Ok(Reply::Json(json!({
                    "type": stat.file_type,
                    "ctime": stat.ctime,
                    "mtime": stat.mtime,
                    "size": stat.size,
                    "permissions": stat.permissions,
                })))),
                Err(error) => Some(Err(file_error(error))),
            },
            ("MainThreadFileSystem", "$readdir") => match files::read_dir(&mut Disk, &resource(&json(0))) {
                Ok(children) => Some(Ok(Reply::Json(json!(children)))),
                Err(error) => Some(Err(file_error(error))),
            },
            ("MainThreadFileSystem", "$readFile") => match files::read_file(&mut Disk, &resource(&json(0))) {
                Ok(bytes) => Some(Ok(Reply::Buffer(bytes))),
                Err(error) => Some(Err(file_error(error))),
            },
            ("MainThreadFileSystem", "$writeFile") => {
                let content: Vec<u8> = match args.get(1) {
                    Some(Arg::Buffer(bytes)) => bytes.clone(),
                    _ => Vec::new(),
                };
                match files::write_file(&mut Disk, &resource(&json(0)), &content) {
                    Ok(()) => Some(Ok(Reply::Empty)),
                    Err(error) => Some(Err(file_error(error))),
                }
            }
            ("MainThreadFileSystem", "$mkdir") => match files::create_folder(&mut Disk, &resource(&json(0))) {
                Ok(()) => Some(Ok(Reply::Empty)),
                Err(error) => Some(Err(file_error(error))),
            },
            ("MainThreadFileSystem", "$delete") => {
                let options = json(1);
                match files::delete(&mut Disk, &resource(&json(0)), options["recursive"] == true, options["useTrash"] == true) {
                    Ok(()) => Some(Ok(Reply::Empty)),
                    Err(error) => Some(Err(file_error(error))),
                }
            }
            ("MainThreadFileSystem", "$rename" | "$copy") => {
                let mode = if method == "$rename" { files::Mode::Move } else { files::Mode::Copy };
                match files::move_or_copy(&mut Disk, &resource(&json(0)), &resource(&json(1)), mode, json(2)["overwrite"] == true) {
                    Ok(()) => Some(Ok(Reply::Empty)),
                    Err(error) => Some(Err(file_error(error))),
                }
            }
            // Watchers/proveedores aún no soportados: sin eventos de archivo.
            ("MainThreadFileSystem", _) => Some(Ok(Reply::Empty)),

            // --- Documentos: abrir/crear/salvar (deltas hacia el host) ---
            ("MainThreadDocuments", "$tryOpenDocument") => {
                let uri = json(0);
                let path = uri_fs_path(&uri);
                match open_document(session, &self.shared, &uri, &path) {
                    Ok(uri) => Some(Ok(Reply::Json(uri))),
                    Err(error) => Some(Err(error)),
                }
            }
            ("MainThreadDocuments", "$tryCreateDocument") => {
                let options = json(0);
                match create_untitled(session, &self.shared, &options) {
                    Ok(reply) => Some(Ok(reply)),
                    Err(error) => Some(Err(error)),
                }
            }
            ("MainThreadDocuments", "$trySaveDocument") => {
                let uri = json(0);
                // El guardado real lo hace el frontend; el host ve el documento limpio.
                session.notify("ExtHostDocuments", "$acceptModelSaved", vec![uri.clone()]);
                session.notify("ExtHostDocuments", "$acceptDirtyStateChanged", vec![uri, json!(false)]);
                self.shared.emit(
                    "ext-log",
                    &json!({ "kind": "warning", "message": "document.save(): el host real no persiste (el frontend guarda)" }),
                );
                Some(Ok(Reply::Json(json!(true))))
            }

            // --- Editores ---
            ("MainThreadTextEditors", "$tryShowTextDocument") => {
                let uri = json(0);
                let path = uri_fs_path(&uri);
                match open_document(session, &self.shared, &uri, &path) {
                    Ok(_) => Some(Ok(Reply::Empty)), // sin editor en el main: showTextDocument → undefined
                    Err(error) => Some(Err(error)),
                }
            }
            ("MainThreadTextEditors", "$tryApplyEdits") => Some(Ok(Reply::Json(json!(false)))),
            ("MainThreadTextEditors", _) => Some(Ok(Reply::Empty)),

            // --- Todo lo demás: la Session responde (undefined y amigos) ---
            _ => None,
        }
    }

    fn flush(&mut self, _session: &mut Session) {}
}

// ---------------------------------------------------------------------------
// Documentos
// ---------------------------------------------------------------------------

/// Abre un documento: lee el archivo, informa al host con un delta de
/// `ExtHostDocumentsAndEditors` y abre el documento en el editor (evento).
/// Devuelve el `UriComponents` que el host espera de `$tryOpenDocument`.
fn open_document(session: &mut Session, shared: &Shared, uri: &Value, path: &str) -> Result<Value, Value> {
    if path.is_empty() {
        return Err(serialized_error("Uri sin ruta de archivo"));
    }
    let bytes = std::fs::read(path).map_err(|error| serialized_error(&format!("Unable to read file '{path}' ({error})")))?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(serialized_error(&format!("El archivo '{path}' es demasiado grande para el editor")));
    }
    let text = String::from_utf8_lossy(&bytes);
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<String> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned()).collect();
    let delta = json!({
        "addedDocuments": [{
            "uri": uri,
            "versionId": 1,
            "lines": lines,
            "EOL": eol,
            "languageId": language_id(Path::new(path)),
            "isDirty": false,
            "isReadonly": false,
            "encoding": "utf8",
        }],
        "removedDocuments": [],
        "addedEditors": [],
    });
    session.notify("ExtHostDocumentsAndEditors", "$acceptDocumentsAndEditorsDelta", vec![delta]);
    shared.emit("ext-open-document", &json!({ "path": path }));
    Ok(uri.clone())
}

/// `workspace.openTextDocument({ content })`: un archivo sin título en el
/// perfil, creado en disco y entregado al host con su delta.
fn create_untitled(session: &mut Session, shared: &Shared, options: &Value) -> Result<Reply, Value> {
    let content = options["content"].as_str().unwrap_or_default();
    let ext = options["language"].as_str().and_then(language_ext).unwrap_or("md");
    let dir = shared.user_data.join("Untitled");
    std::fs::create_dir_all(&dir).map_err(|error| serialized_error(&format!("no se pudo crear {dir:?}: {error}")))?;
    let path = dir.join(format!("Untitled-{}.{ext}", shared.next_ui.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&path, content).map_err(|error| serialized_error(&format!("no se pudo escribir {path:?}: {error}")))?;
    let uri = file_uri(&path);
    open_document(session, shared, &uri, &path.to_string_lossy().as_ref())?;
    Ok(Reply::Json(uri))
}

// ---------------------------------------------------------------------------
// Helpers de shapes
// ---------------------------------------------------------------------------

/// Un `FileError` del crate files como `SerializedError`.
fn file_error(error: files::FileError) -> Value {
    let error = files::handle_error(error);
    json!({
        "$isError": true,
        "name": error.name,
        "message": error.message,
        "stack": format!("{}: {}", error.name, error.message),
    })
}

/// `UriComponents` → ruta del disco (fsPath; en Windows `/C:/…` → `C:/…`).
fn uri_fs_path(uri: &Value) -> String {
    if let Some(fs) = uri["fsPath"].as_str() {
        return fs.to_owned();
    }
    let authority = uri["authority"].as_str().unwrap_or_default();
    let path = uri["path"].as_str().unwrap_or_default();
    if !authority.is_empty() {
        return format!("//{authority}{path}");
    }
    let bytes = path.as_bytes();
    if bytes.len() > 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return path[1..].to_owned();
    }
    path.to_owned()
}

/// IMarkerData del host → LspDiagnostic del frontend (0-based, severidad 1..4).
fn marker_to_frontend(marker: Value) -> Value {
    let severity = match marker["severity"].as_u64().unwrap_or(2) {
        8 => 1, // Error
        4 => 2, // Warning
        2 => 3, // Info
        _ => 4, // Hint
    };
    json!({
        "range": {
            "start": { "line": marker["startLineNumber"].as_i64().unwrap_or(1) - 1, "character": marker["startColumn"].as_i64().unwrap_or(1) - 1 },
            "end": { "line": marker["endLineNumber"].as_i64().unwrap_or(1) - 1, "character": marker["endColumn"].as_i64().unwrap_or(1) - 1 },
        },
        "message": marker["message"].as_str().unwrap_or_default(),
        "severity": severity,
        "source": marker["source"].as_str(),
        "code": marker["code"],
    })
}

/// IWorkspaceEditDto → edits del frontend: { path, range, newText }.
fn workspace_edit_to_frontend(edit: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for item in edit["edits"].as_array().cloned().unwrap_or_default() {
        let Some(text_edit) = item.get("textEdit") else { continue };
        let range = &text_edit["range"];
        out.push(json!({
            "path": uri_fs_path(&item["resource"]),
            "range": {
                "start": { "line": range["startLineNumber"].as_i64().unwrap_or(1) - 1, "character": range["startColumn"].as_i64().unwrap_or(1) - 1 },
                "end": { "line": range["endLineNumber"].as_i64().unwrap_or(1) - 1, "character": range["endColumn"].as_i64().unwrap_or(1) - 1 },
            },
            "newText": text_edit["text"].as_str().unwrap_or_default(),
        }));
    }
    out
}

/// languageId (modeId) aproximado por extensión de archivo.
fn language_id(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "mdown" | "mkd" => "markdown",
        "json" | "jsonc" | "json5" => "json",
        "js" | "cjs" | "mjs" => "javascript",
        "ts" => "typescript",
        "tsx" => "typescriptreact",
        "jsx" => "javascriptreact",
        "py" => "python",
        "rs" => "rust",
        "html" | "htm" => "html",
        "css" => "css",
        "scss" => "scss",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" | "zsh" => "shellscript",
        "c" | "h" => "c",
        "cpp" | "hpp" | "cc" | "hh" => "cpp",
        "java" => "java",
        "go" => "go",
        "rb" => "ruby",
        "php" => "php",
        "lua" => "lua",
        "xml" => "xml",
        "svg" => "xml",
        "sql" => "sql",
        "log" => "log",
        "txt" => "plaintext",
        _ => "plaintext",
    }
}

/// Extensión de archivo para un languageId (archivos sin título).
fn language_ext(language: &str) -> Option<&'static str> {
    let language = language.to_ascii_lowercase();
    match language.as_str() {
        "markdown" => Some("md"),
        "json" | "jsonc" | "json5" => Some("json"),
        "javascript" => Some("js"),
        "typescript" => Some("ts"),
        "typescriptreact" => Some("tsx"),
        "javascriptreact" => Some("jsx"),
        "python" => Some("py"),
        "rust" => Some("rs"),
        "html" => Some("html"),
        "css" => Some("css"),
        "yaml" => Some("yml"),
        "toml" => Some("toml"),
        "shellscript" => Some("sh"),
        "xml" => Some("xml"),
        "plaintext" => Some("txt"),
        _ => None,
    }
}
