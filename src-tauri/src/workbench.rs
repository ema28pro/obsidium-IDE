//! `obsidium [carpeta o archivo]`: ventana con el workbench de VS Code servido por
//! `workbench-server`.

pub(crate) mod app_id;
mod commands;
pub(crate) mod cursor;
pub(crate) mod dialogs;
mod memory;
pub(crate) mod snap;
pub(crate) mod state;
mod window;

use state::{
    MIN_HEIGHT, MIN_WIDTH, MonitorRect, PerformanceSettings, StartupFlags, StateStore, WindowBounds,
    clamp_bounds_to_monitors, clamp_inactive_minutes, clamp_zoom, encode_base64,
    folder_key_from_str, folder_key_from_url, parse_hex_color, restorable, url_for_key, zoom_factor,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use memory::*;
use window::*;

/// Fijo porque los ajustes y la confianza se guardan por origen, y el puerto forma parte de el.
const PORT: u16 = 28549;

/// Conserva los argumentos por defecto de wry (`wry-0.58.2/src/webview2/mod.rs:342`)
/// y amplia la cache de disco a 1 GiB para que Chromium retenga `workbench.js` entre cierres.
const WEBVIEW2_BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disk-cache-size=1073741824";

/// Arma los argumentos de WebView2 a partir de los flags activos en este arranque.
pub(crate) fn build_webview2_browser_args(flags: StartupFlags) -> String {
    let mut args = String::from(WEBVIEW2_BROWSER_ARGS);
    if flags.software_rasterization {
        args.push_str(" --disable-gpu-rasterization");
    }
    if flags.compact_js_memory {
        args.push_str(" --js-flags=--max-semi-space-size=1");
    }
    args
}

pub(crate) struct WorkbenchRuntime {
    state: Arc<StateStore>,
    origin: String,
    token: String,
    next_window: AtomicUsize,
    /// Solo la primera instancia recuerda lo abierto: las dos escribirian el mismo archivo.
    remembers: bool,
    /// Argumentos de WebView2 fijados al arrancar: todas las ventanas deben usar los mismos.
    browser_args: String,
    /// Flags activos en este arranque para detectar si un cambio requiere reiniciar.
    active_flags: StartupFlags,
    /// Estado de foco/minimizado y temporizador compartido de ahorro por inactividad.
    memory: Arc<MemoryCoordinator>,
    /// Carpeta abierta actualmente en cada etiqueta de ventana.
    folders: Mutex<HashMap<String, String>>,
    /// Ultima geometria normal (no maximizada ni minimizada) de cada ventana, sin escribir en disco al redimensionar.
    normal_bounds: Mutex<HashMap<String, WindowBounds>>,
    /// La ventana usada por ultima vez: ahi se abren los archivos.
    last_focused: Mutex<String>,
    /// Archivos que cada ventana aun no ha recogido (`openFiles.ts`): puede estar cargando todavia.
    pending_files: Mutex<HashMap<String, Vec<String>>>,
    /// Libera en el servidor lo de una ventana cerrada.
    window_closed: Box<dyn Fn() + Send + Sync>,
}

impl WorkbenchRuntime {
    fn folder_for(&self, window: &WebviewWindow) -> String {
        if let Ok(url) = window.url() {
            let key = folder_key_from_url(&url);
            self.folders
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(window.label().to_owned(), key.clone());
            return key;
        }
        self.folders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(window.label())
            .cloned()
            .unwrap_or_default()
    }

    /// Guarda lo abierto ahora. Al cerrar la ultima ventana se guarda antes de quitarla.
    fn save_open(&self) {
        if !self.remembers {
            return;
        }
        let folders = self.folders.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut open: Vec<_> = folders.into_iter().collect();
        open.sort();
        self.state.set_open(open.into_iter().map(|(_, key)| key).collect());
    }

    fn next_label(&self) -> String {
        let n = self.next_window.fetch_add(1, Ordering::Relaxed);
        if n == 0 {
            "workbench".into()
        } else {
            format!("workbench-{}", n + 1)
        }
    }
}

pub(crate) fn ensure_workbench_window(window: &WebviewWindow) -> Result<(), String> {
    if !window.label().starts_with("workbench") {
        return Err("ventana no autorizada".into());
    }
    Ok(())
}

/// La carpeta o el archivo de la linea de comandos.
pub fn requested() -> Option<PathBuf> {
    parse_args(std::env::args_os().skip(1), Path::new(""))
}

/// `--workbench` ya no hace falta: se acepta por los accesos directos que lo llevan.
/// Una ruta relativa parte de `cwd`.
fn parse_args(mut args: impl Iterator<Item = std::ffi::OsString>, cwd: &Path) -> Option<PathBuf> {
    args.find(|arg| arg != "--workbench").and_then(|path| std::path::absolute(cwd.join(path)).ok())
}

/// Que hacer con una ruta pedida.
#[derive(Debug, PartialEq)]
enum Target {
    /// Una carpeta o un area de trabajo, con la clave de `folder_key_from_url`: tiene su ventana.
    Window(String),
    /// Un archivo suelto, como ruta de URI: va a la ventana que haya.
    File(String),
}

impl Target {
    fn of(path: &Path) -> Self {
        let uri = workbench_server::environment::uri_path(path);
        if !path.is_file() {
            Self::Window(folder_key_from_str(&uri))
        } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("code-workspace")) {
            Self::Window(format!("ws:{}", folder_key_from_str(&uri)))
        } else {
            Self::File(uri)
        }
    }
}

/// Deja el archivo para que lo recoja la ventana, y la avisa por si ya habia terminado de cargar.
fn open_file(window: &WebviewWindow, path: String) {
    let runtime = window.state::<WorkbenchRuntime>();
    let mut pending = runtime.pending_files.lock().unwrap_or_else(|e| e.into_inner());
    pending.entry(window.label().to_owned()).or_default().push(path);
    drop(pending);
    let _ = window.eval("window.dispatchEvent(new Event('obsidium-open-files'))");
}

/// Se ha vuelto a lanzar Obsidium estando abierto. Sin ruta, una ventana nueva.
fn open_from_other_instance(app: &AppHandle, path: Option<PathBuf>) {
    let Some(runtime) = app.try_state::<WorkbenchRuntime>() else { return };
    let windows = app.webview_windows();
    let (window, key) = match path.as_deref().map(Target::of) {
        Some(Target::File(path)) => {
            let last = runtime.last_focused.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let window = windows.get(&last).or_else(|| windows.values().next());
            if let Some(window) = window {
                open_file(window, path);
            }
            (window, String::new())
        }
        Some(Target::Window(key)) => (windows.values().find(|window| runtime.folder_for(window) == key), key),
        None => (None, String::new()),
    };
    if let Some(window) = window {
        let _ = window.unminimize();
        let _ = window.set_focus();
    } else if let Ok(base) = format!("{}/?tkn={}", runtime.origin, runtime.token).parse() {
        spawn_workbench_window(app.clone(), url_for_key(&base, &key));
    }
}

pub fn run(target: Option<PathBuf>) {
    // Antes de crear cualquier ventana o WebView2.
    app_id::init();
    let context = tauri::generate_context!();
    let plugin = tauri::plugin::Builder::<tauri::Wry, ()>::new("workbench")
        .invoke_handler(tauri::generate_handler![
            commands::set_zoom,
            commands::get_zoom,
            dialogs::pick_open,
            dialogs::pick_save,
            commands::open_window,
            commands::take_files,
            commands::save_theme,
            commands::toggle_devtools,
            snap::update_maximize_rect,
            commands::set_performance,
        ])
        .build();
    let mut builder = tauri::Builder::default();
    // Otro proceso usaria otro puerto, y con el otra base de datos: sin sesiones ni ajustes. En depuracion, con puerto propio, si convive.
    if !(cfg!(debug_assertions) && std::env::var_os("OBSIDIUM_PORT").is_some()) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let args = args.into_iter().skip(1).map(Into::into);
            open_from_other_instance(app, parse_args(args, Path::new(&cwd)));
        }));
    }
    builder
        .plugin(plugin)
        .setup(move |app| {
            let root = root();
            let data = app.path().app_data_dir()?.join("workbench");
            let state = Arc::new(StateStore::load(data.join("window-state.json")));

            let bind = |port| workbench_server::bind(root.join("out-workbench"), root.join("out-exthost/bootstrap-exthost.js"), data.clone(), port);
            // Con otra instancia abierta el puerto esta ocupado: vale uno libre.
            // En depuracion se puede cambiar, para probar sin chocar con el Obsidium de diario.
            let port = std::env::var("OBSIDIUM_PORT").ok().filter(|_| cfg!(debug_assertions)).and_then(|p| p.parse().ok()).unwrap_or(PORT);
            let (server, remembers) = bind(port).map(|server| (server, true)).or_else(|_| bind(0).map(|server| (server, false)))?;
            let initial_perf = state.performance();
            let active_flags = state.resolve_startup_flags(remembers);
            let browser_args = build_webview2_browser_args(active_flags);
            let url: tauri::Url = server.url(None).parse()?;
            let (key, file) = match target.as_deref().map(Target::of) {
                Some(Target::Window(key)) => (key, None),
                Some(Target::File(path)) => (String::new(), Some(path)),
                None => (String::new(), None),
            };
            // Sin carpeta pedida se vuelve a donde se estaba.
            let restored = if key.is_empty() && remembers {
                restorable(&state.open(), |path, is_workspace| {
                    dialogs::uri_path_to_native_path(path).is_some_and(|path| if is_workspace { path.is_file() } else { path.is_dir() })
                })
            } else {
                Vec::new()
            };
            let origin = url.origin().ascii_serialization();
            let token = url
                .query_pairs()
                .find_map(|(k, v)| (k == "tkn").then(|| v.into_owned()))
                .unwrap_or_default();
            let window_closed = Box::new(server.window_closed());
            std::thread::Builder::new().name("workbench-server".into()).spawn(move || server.run())?;
            // Sin motor todo funciona menos las extensiones: que se sepa por que.
            std::thread::Builder::new().name("motor".into()).spawn(|| {
                if workbench_server::engine().is_none() {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Warning)
                        .set_title("Obsidium")
                        .set_description("Las extensiones no pueden funcionar: no se encontró Node.js (22.12 o más nuevo) ni Bun (1.5 o más nuevo).\n\nInstala uno desde nodejs.org o bun.sh y vuelve a abrir Obsidium.")
                        .show();
                }
            })?;

            let memory = Arc::new(MemoryCoordinator::new(initial_perf));
            let timer_app = app.handle().clone();
            let timer_memory = Arc::clone(&memory);
            std::thread::Builder::new()
                .name("workbench-memory".into())
                .spawn(move || run_inactive_memory_timer(timer_app, timer_memory))?;

            app.manage(WorkbenchRuntime {
                state,
                origin,
                token,
                next_window: AtomicUsize::new(0),
                remembers,
                browser_args,
                active_flags,
                memory,
                folders: Mutex::new(HashMap::new()),
                normal_bounds: Mutex::new(HashMap::new()),
                last_focused: Mutex::default(),
                pending_files: Mutex::default(),
                window_closed,
            });

            let mut window = None;
            if restored.is_empty() {
                window = Some(create_workbench_window(app.handle(), url_for_key(&url, &key))?);
            } else {
                for key in restored {
                    window = Some(create_workbench_window(app.handle(), url_for_key(&url, &key))?);
                }
            }
            if let (Some(window), Some(file)) = (window, file) {
                open_file(&window, file);
            }
            Ok(())
        })
        .run(context)
        .expect("error al iniciar Obsidium");
}

/// En desarrollo, la raiz del repo; instalado, la carpeta del ejecutable.
fn root() -> PathBuf {
    let installed = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    installed
        .filter(|dir| dir.join("out-workbench").is_dir())
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod args_tests;
