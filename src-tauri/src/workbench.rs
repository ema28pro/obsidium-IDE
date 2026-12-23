//! `obsidium [carpeta]`: ventana con el workbench de VS Code servido por
//! `workbench-server`.

pub(crate) mod app_id;
pub(crate) mod cursor;
pub(crate) mod dialogs;
pub(crate) mod snap;
pub(crate) mod state;

use state::{
    MIN_HEIGHT, MIN_WIDTH, MonitorRect, StateStore, WindowBounds, clamp_bounds_to_monitors,
    clamp_zoom, encode_base64, folder_key_from_url, parse_hex_color, restorable, url_for_key, zoom_factor,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

/// Fijo porque los ajustes y la confianza se guardan por origen, y el puerto forma parte de el.
const PORT: u16 = 28549;

/// Conserva los argumentos por defecto de wry (`wry-0.58.2/src/webview2/mod.rs:342`)
/// y amplia la cache de disco a 1 GiB para que Chromium retenga `workbench.js` entre cierres.
const WEBVIEW2_BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disk-cache-size=1073741824";

fn icon_data_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        let b64 = encode_base64(include_bytes!("../icons/icon.png"));
        format!("data:image/png;base64,{b64}")
    })
}

pub(crate) struct WorkbenchRuntime {
    state: Arc<StateStore>,
    origin: String,
    token: String,
    next_window: AtomicUsize,
    /// Solo la primera instancia recuerda lo abierto: las dos escribirian el mismo archivo.
    remembers: bool,
    /// Carpeta abierta actualmente en cada etiqueta de ventana.
    folders: Mutex<HashMap<String, String>>,
    /// Ultima geometria normal (no maximizada ni minimizada) de cada ventana, sin escribir en disco al redimensionar.
    normal_bounds: Mutex<HashMap<String, WindowBounds>>,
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

/// Valida que la URL solicitada para una nueva ventana sea estrictamente del servidor local
/// en `/` y garantiza que lleve el token de sesion si falta.
fn prepare_same_origin_url(
    raw: &str,
    expected_origin: &str,
    token: &str,
) -> Result<tauri::Url, String> {
    let mut parsed: tauri::Url = raw.parse().map_err(|_| "URL invalida".to_string())?;
    if parsed.origin().ascii_serialization() != expected_origin || parsed.path() != "/" {
        return Err("origen o ruta no permitidos".into());
    }
    let has_token = parsed.query_pairs().any(|(k, _)| k == "tkn");
    if !has_token && !token.is_empty() {
        parsed.query_pairs_mut().append_pair("tkn", token);
    }
    Ok(parsed)
}

#[tauri::command]
fn set_zoom(
    window: WebviewWindow,
    runtime: tauri::State<'_, WorkbenchRuntime>,
    level: i32,
) -> Result<i32, String> {
    ensure_workbench_window(&window)?;
    let clamped = clamp_zoom(level);
    let key = runtime.folder_for(&window);
    window
        .set_zoom(zoom_factor(clamped))
        .map_err(|e| format!("no se pudo aplicar zoom: {e}"))?;
    runtime.state.update_entry(&key, |entry| {
        entry.zoom = clamped;
    });
    Ok(clamped)
}

#[tauri::command]
fn get_zoom(
    window: WebviewWindow,
    runtime: tauri::State<'_, WorkbenchRuntime>,
) -> Result<i32, String> {
    ensure_workbench_window(&window)?;
    let key = runtime.folder_for(&window);
    let level = clamp_zoom(runtime.state.get(&key).zoom);
    let _ = window.set_zoom(zoom_factor(level));
    Ok(level)
}

#[tauri::command]
fn open_window(
    window: WebviewWindow,
    app: AppHandle,
    runtime: tauri::State<'_, WorkbenchRuntime>,
    url: String,
) -> Result<(), String> {
    ensure_workbench_window(&window)?;
    let validated = prepare_same_origin_url(&url, &runtime.origin, &runtime.token)?;
    spawn_workbench_window(app, validated);
    Ok(())
}

#[tauri::command]
fn save_theme(
    window: WebviewWindow,
    runtime: tauri::State<'_, WorkbenchRuntime>,
    bg: String,
) -> Result<(), String> {
    ensure_workbench_window(&window)?;
    parse_hex_color(&bg).ok_or_else(|| "color de tema invalido".to_string())?;
    let key = runtime.folder_for(&window);
    // Solo se guarda, para la proxima apertura. `set_background_color` desde un comando repinta la ventana
    // en el acto (UpdateWindow) y ese repintado espera un cerrojo que ya tiene este hilo: se congelaba.
    runtime.state.set_theme_bg(&key, &bg);
    Ok(())
}

/// Herramientas de desarrollador: solo si existe el archivo `devtools` en la carpeta de datos.
fn devtools_allowed(app: &AppHandle) -> bool {
    app.path().app_data_dir().is_ok_and(|dir| dir.join("workbench/devtools").is_file())
}

#[tauri::command]
fn toggle_devtools(window: WebviewWindow, app: AppHandle) -> Result<(), String> {
    ensure_workbench_window(&window)?;
    if !devtools_allowed(&app) {
        return Err("herramientas de desarrollador desactivadas".into());
    }
    if window.is_devtools_open() {
        window.close_devtools();
    } else {
        window.open_devtools();
    }
    Ok(())
}

/// Crea otra ventana del workbench desde un hilo aparte para evitar el interbloqueo de WebView2.
fn spawn_workbench_window(app: AppHandle, url: tauri::Url) {
    std::thread::spawn(move || {
        if let Err(error) = create_workbench_window(&app, url) {
            eprintln!("[workbench] no se pudo abrir nueva ventana: {error}");
        }
    });
}

/// Comprueba el estado real del HWND para no grabar coordenadas de maximizado antes de WM_SIZE.
fn is_window_normal(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed};
        let hwnd = HWND(hwnd.0);
        let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
        let iconic = unsafe { IsIconic(hwnd).as_bool() };
        return !zoomed && !iconic;
    }
    !window.is_maximized().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
}

fn is_window_maximized(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsZoomed;
        return unsafe { IsZoomed(HWND(hwnd.0)).as_bool() };
    }
    window.is_maximized().unwrap_or(false)
}

fn available_monitor_rects(app: &AppHandle) -> Vec<MonitorRect> {
    app.available_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let wa = m.work_area();
            MonitorRect {
                x: wa.position.x,
                y: wa.position.y,
                width: wa.size.width,
                height: wa.size.height,
            }
        })
        .collect()
}

/// Construye una ventana completa de Obsidium (patron `decorations(false).shadow(true)` de SideX).
fn create_workbench_window(app: &AppHandle, url: tauri::Url) -> tauri::Result<WebviewWindow> {
    let runtime = app.state::<WorkbenchRuntime>();
    let label = runtime.next_label();
    let folder_key = folder_key_from_url(&url);
    let saved = runtime.state.get(&folder_key);
    let initial_zoom = clamp_zoom(saved.zoom);
    let theme_bg = runtime.state.theme_bg_for(&folder_key);
    let (bg_r, bg_g, bg_b) = parse_hex_color(&theme_bg).unwrap_or((31, 31, 31));
    runtime
        .folders
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(label.clone(), folder_key);

    let origin = runtime.origin.clone();
    let token = runtime.token.clone();
    let app_handle = app.clone();
    let light_ibeam_fix = cursor::needs_light_theme_ibeam_fix();
    let devtools = devtools_allowed(app);
    let init_boot_script = format!(
        "window.__OBSIDIUM_INITIAL_ZOOM__ = {initial_zoom}; window.__OBSIDIUM_THEME_BG__ = {bg}; window.__OBSIDIUM_ICON_URL__ = {icon}; window.__OBSIDIUM_LIGHT_IBEAM_FIX__ = {light_ibeam_fix}; window.__OBSIDIUM_DEVTOOLS__ = {devtools};",
        bg = serde_json::to_string(&theme_bg).unwrap_or_else(|_| "\"#1f1f1f\"".into()),
        icon = serde_json::to_string(icon_data_url()).unwrap_or_else(|_| "\"\"".into()),
    );

    // Adaptado de SideX (MIT) src-tauri/src/commands/window.rs: create_window (`decorations(false).shadow(true)`)
    // y restore_and_show (oculta hasta posicionar y maximizar para evitar saltos).
    let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title("Obsidium")
        .inner_size(1280.0, 820.0)
        .min_inner_size(MIN_WIDTH as f64, MIN_HEIGHT as f64)
        .decorations(false)
        .shadow(true)
        .background_color(tauri::window::Color(bg_r, bg_g, bg_b, 255))
        .additional_browser_args(WEBVIEW2_BROWSER_ARGS)
        .visible(false)
        .devtools(devtools)
        .initialization_script(init_boot_script)
        .initialization_script(include_str!("titlebar.js"))
        .initialization_script(include_str!("snap.js"))
        // Arrastrar archivos lo gestiona el propio workbench.
        .disable_drag_drop_handler()
        // Pegar y los menus leen el portapapeles, como en el escritorio: sin esto WebView2 pregunta cada vez.
        .enable_clipboard_access()
        // Ese permiso vale para la pagina que haya: la ventana no sale del workbench, lo demas va al navegador.
        .on_navigation({
            let origin = runtime.origin.clone();
            move |url| {
                let own = url.origin().ascii_serialization() == origin;
                if !own {
                    open_external(url);
                }
                own
            }
        })
        // Abrir otra carpeta en la misma ventana es navegar: la URL llega en el evento, sin preguntar a WebView2.
        .on_page_load(|window, payload| {
            let runtime = window.state::<WorkbenchRuntime>();
            let url = payload.url();
            if payload.event() == PageLoadEvent::Finished && url.origin().ascii_serialization() == runtime.origin {
                runtime
                    .folders
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(window.label().to_owned(), folder_key_from_url(url));
                runtime.save_open();
            }
        })
        .on_new_window(move |url, _| {
            if url.origin().ascii_serialization() == origin {
                if let Ok(validated) = prepare_same_origin_url(url.as_str(), &origin, &token) {
                    spawn_workbench_window(app_handle.clone(), validated);
                }
                return NewWindowResponse::Deny;
            }
            open_external(&url);
            NewWindowResponse::Deny
        })
        .build()?;

    if let Err(error) = snap::attach(&window) {
        eprintln!("[workbench] no se pudo activar Snap Layouts: {error}");
    }

    let monitors = available_monitor_rects(app);
    if let Some(bounds) = saved.bounds().and_then(|b| clamp_bounds_to_monitors(b, &monitors)) {
        // Guarda y restaura siempre outer_position + inner_size para evitar deriva en cada cierre.
        let _ = window.set_size(tauri::PhysicalSize::new(bounds.width, bounds.height));
        let _ = window.set_position(tauri::PhysicalPosition::new(bounds.x, bounds.y));
        runtime
            .normal_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(label.clone(), bounds);
    }
    if saved.maximized {
        let _ = window.maximize();
    }
    let _ = window.show();

    if initial_zoom != 0 {
        let _ = window.set_zoom(zoom_factor(initial_zoom));
    }

    let tracked_window = window.clone();
    let tracked_app = app.clone();
    let tracked_label = label.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            if is_window_normal(&tracked_window) {
                if let (Ok(pos), Ok(size)) = (tracked_window.outer_position(), tracked_window.inner_size()) {
                    if size.width >= MIN_WIDTH && size.height >= MIN_HEIGHT {
                        tracked_app
                            .state::<WorkbenchRuntime>()
                            .normal_bounds
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(
                                tracked_label.clone(),
                                WindowBounds {
                                    x: pos.x,
                                    y: pos.y,
                                    width: size.width,
                                    height: size.height,
                                },
                            );
                    }
                }
            }
        }
        WindowEvent::CloseRequested { .. } => {
            let rt = tracked_app.state::<WorkbenchRuntime>();
            let key = rt.folder_for(&tracked_window);
            let maximized = is_window_maximized(&tracked_window);
            let bounds = if is_window_normal(&tracked_window) {
                tracked_window
                    .outer_position()
                    .ok()
                    .zip(tracked_window.inner_size().ok())
                    .filter(|(_, s)| s.width >= MIN_WIDTH && s.height >= MIN_HEIGHT)
                    .map(|(p, s)| WindowBounds {
                        x: p.x,
                        y: p.y,
                        width: s.width,
                        height: s.height,
                    })
            } else {
                rt.normal_bounds
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&tracked_label)
                    .copied()
            };
            rt.state.update_entry(&key, |entry| {
                entry.maximized = maximized;
                if let Some(b) = bounds {
                    entry.set_bounds(b);
                }
            });
            rt.normal_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&tracked_label);
            let last = {
                let mut folders = rt.folders.lock().unwrap_or_else(|e| e.into_inner());
                if folders.len() > 1 {
                    folders.remove(&tracked_label);
                }
                folders.len() == 1 && folders.contains_key(&tracked_label)
            };
            rt.save_open();
            if last {
                rt.folders.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
        }
        _ => {}
    });

    Ok(window)
}

/// La carpeta pedida en la linea de comandos.
pub fn requested() -> Option<PathBuf> {
    parse_args(std::env::args_os().skip(1))
}

/// `--workbench` ya no hace falta: se acepta por los accesos directos que lo llevan.
fn parse_args(args: impl Iterator<Item = std::ffi::OsString>) -> Option<PathBuf> {
    args.skip_while(|arg| arg == "--workbench").next().and_then(|folder| std::path::absolute(folder).ok())
}

pub fn run(folder: Option<PathBuf>) {
    // Antes de crear cualquier ventana o WebView2.
    app_id::init();
    let context = tauri::generate_context!();
    let plugin = tauri::plugin::Builder::<tauri::Wry, ()>::new("workbench")
        .invoke_handler(tauri::generate_handler![
            set_zoom,
            get_zoom,
            dialogs::pick_open,
            dialogs::pick_save,
            open_window,
            save_theme,
            toggle_devtools,
            snap::update_maximize_rect,
        ])
        .build();
    tauri::Builder::default()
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
            let url: tauri::Url = server.url(folder.as_deref().map(workbench_server::environment::uri_path).as_deref()).parse()?;
            // Sin carpeta pedida se vuelve a donde se estaba.
            let restored = if folder.is_none() && remembers {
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
            std::thread::Builder::new().name("workbench-server".into()).spawn(move || server.run())?;

            app.manage(WorkbenchRuntime {
                state,
                origin,
                token,
                next_window: AtomicUsize::new(0),
                remembers,
                folders: Mutex::new(HashMap::new()),
                normal_bounds: Mutex::new(HashMap::new()),
            });

            if restored.is_empty() {
                create_workbench_window(app.handle(), url)?;
            } else {
                for key in restored {
                    create_workbench_window(app.handle(), url_for_key(&url, &key))?;
                }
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

/// Enlaces e inicios de sesion van al navegador del usuario, sin pasar por una consola.
fn open_external(url: &tauri::Url) {
    if !matches!(url.scheme(), "http" | "https" | "mailto") {
        return;
    }
    #[cfg(windows)]
    let (program, args) = ("rundll32.exe", vec!["url.dll,FileProtocolHandler"]);
    #[cfg(target_os = "macos")]
    let (program, args) = ("open", Vec::<&str>::new());
    #[cfg(all(unix, not(target_os = "macos")))]
    let (program, args) = ("xdg-open", Vec::<&str>::new());
    if let Err(error) = std::process::Command::new(program).args(args).arg(url.as_str()).spawn() {
        eprintln!("[workbench] no se pudo abrir el navegador: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valida_url_nueva_ventana() {
        let base: tauri::Url = "http://127.0.0.1:28549/?tkn=secreto".parse().unwrap();
        let origin = base.origin().ascii_serialization();

        let ok = prepare_same_origin_url("http://127.0.0.1:28549/?ew=true", &origin, "secreto").unwrap();
        assert_eq!(ok.as_str(), "http://127.0.0.1:28549/?ew=true&tkn=secreto");

        let with_folder = prepare_same_origin_url(
            "http://127.0.0.1:28549/?folder=%2Fc%3A%2Frepo",
            &origin,
            "secreto",
        )
        .unwrap();
        assert!(with_folder.query_pairs().any(|(k, v)| k == "folder" && v == "/c:/repo"));
        assert!(with_folder.query_pairs().any(|(k, v)| k == "tkn" && v == "secreto"));

        // No duplica token si ya viene presente.
        let already = prepare_same_origin_url("http://127.0.0.1:28549/?tkn=secreto&ew=true", &origin, "secreto").unwrap();
        assert_eq!(already.query_pairs().filter(|(k, _)| k == "tkn").count(), 1);

        // Rechaza otros origenes y otras rutas.
        assert!(prepare_same_origin_url("https://example.com/", &origin, "secreto").is_err());
        assert!(prepare_same_origin_url("http://127.0.0.1:28549/static/x.js", &origin, "secreto").is_err());
        assert!(prepare_same_origin_url("file:///c:/windows/win.ini", &origin, "secreto").is_err());
    }

    #[test]
    fn argumentos_webview2_conservan_defectos_wry_y_cache() {
        assert!(WEBVIEW2_BROWSER_ARGS.contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(WEBVIEW2_BROWSER_ARGS.contains("--disk-cache-size=1073741824"));
    }
}

#[cfg(test)]
mod args_tests {
    use super::parse_args;

    #[test]
    fn la_carpeta_se_pasa_con_o_sin_workbench() {
        let folder = std::env::temp_dir();
        let parse = |args: &[&str]| parse_args(args.iter().map(Into::into));
        let path = folder.to_str().unwrap();
        let expected = std::path::absolute(&folder).ok();
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&["--workbench"]), None);
        assert_eq!(parse(&[path]), expected);
        assert_eq!(parse(&["--workbench", path]), expected);
    }
}
