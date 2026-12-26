//! `obsidium [carpeta o archivo]`: ventana con el workbench de VS Code servido por
//! `workbench-server`.

pub(crate) mod app_id;
pub(crate) mod cursor;
pub(crate) mod dialogs;
pub(crate) mod snap;
pub(crate) mod state;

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

#[derive(Debug, Default)]
struct WindowMemoryTarget {
    desired_low: AtomicBool,
    applied_low: AtomicBool,
}

#[derive(Debug, Clone, Default)]
struct WindowMemoryState {
    minimized: bool,
    unfocused_since: Option<Instant>,
    low_memory: bool,
    target: Arc<WindowMemoryTarget>,
}

struct MemoryState {
    settings: PerformanceSettings,
    windows: HashMap<String, WindowMemoryState>,
}

impl MemoryState {
    fn next_inactive_deadline(&self) -> Option<Instant> {
        if !self.settings.reduce_memory_when_inactive {
            return None;
        }
        let timeout = inactive_timeout(self.settings);
        self.windows
            .values()
            .filter(|entry| !entry.low_memory)
            .filter_map(|entry| entry.unfocused_since?.checked_add(timeout))
            .min()
    }

    fn collect_due_changes(&mut self, now: Instant) -> Vec<(String, Arc<WindowMemoryTarget>)> {
        let settings = self.settings;
        let mut changes = Vec::new();
        for (label, entry) in &mut self.windows {
            let unfocused_for = entry
                .unfocused_since
                .map(|since| now.saturating_duration_since(since));
            let next_low = should_use_low_memory(entry.minimized, unfocused_for, settings);
            if entry.low_memory != next_low {
                entry.low_memory = next_low;
                entry.target.desired_low.store(next_low, Ordering::Release);
                changes.push((label.clone(), Arc::clone(&entry.target)));
            }
        }
        changes
    }
}

struct MemoryCoordinator {
    state: Mutex<MemoryState>,
    wakeup: Condvar,
}

impl MemoryCoordinator {
    fn new(settings: PerformanceSettings) -> Self {
        Self {
            state: Mutex::new(MemoryState {
                settings,
                windows: HashMap::new(),
            }),
            wakeup: Condvar::new(),
        }
    }
}

fn inactive_timeout(settings: PerformanceSettings) -> Duration {
    Duration::from_secs(u64::from(clamp_inactive_minutes(settings.inactive_minutes)) * 60)
}

/// Unica funcion pura que decide el nivel de memoria: con foco (`unfocused_for == None`) nunca es inactiva.
fn should_use_low_memory(
    minimized: bool,
    unfocused_for: Option<Duration>,
    settings: PerformanceSettings,
) -> bool {
    let inactive = unfocused_for.is_some_and(|elapsed| elapsed >= inactive_timeout(settings));
    (minimized && settings.reduce_memory_when_minimized)
        || (inactive && settings.reduce_memory_when_inactive)
}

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

    fn register_window_memory(&self, label: &str) {
        self.memory
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .windows
            .insert(label.to_owned(), WindowMemoryState::default());
    }

    fn forget_window_memory(&self, label: &str) {
        let removed = self
            .memory
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .windows
            .remove(label)
            .is_some();
        if removed {
            self.memory.wakeup.notify_one();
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

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PerformanceSettingsInput {
    reduce_memory_when_minimized: bool,
    reduce_memory_when_inactive: bool,
    inactive_minutes: u32,
    software_rasterization: bool,
    #[serde(rename = "compactJavaScriptMemory")]
    compact_js_memory: bool,
}

#[tauri::command]
fn set_performance(
    window: WebviewWindow,
    app: AppHandle,
    runtime: tauri::State<'_, WorkbenchRuntime>,
    settings: PerformanceSettingsInput,
) -> Result<bool, String> {
    ensure_workbench_window(&window)?;
    let next = PerformanceSettings {
        reduce_memory_when_minimized: settings.reduce_memory_when_minimized,
        reduce_memory_when_inactive: settings.reduce_memory_when_inactive,
        inactive_minutes: clamp_inactive_minutes(settings.inactive_minutes),
        software_rasterization: settings.software_rasterization,
        compact_js_memory: settings.compact_js_memory,
    };
    runtime.state.set_performance(next);
    let snapshots: Vec<(String, WebviewWindow, bool)> = app
        .webview_windows()
        .into_iter()
        .filter(|(label, _)| label.starts_with("workbench"))
        .map(|(label, win)| {
            let iconic = is_window_minimized(&win);
            (label, win, iconic)
        })
        .collect();
    let to_apply = {
        let now = Instant::now();
        let mut guard = runtime.memory.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.settings = next;
        let mut changes = Vec::new();
        for (label, win, iconic) in snapshots {
            if let Some(entry) = guard.windows.get_mut(&label) {
                entry.minimized = iconic;
                let unfocused_for = entry
                    .unfocused_since
                    .map(|since| now.saturating_duration_since(since));
                let next_low = should_use_low_memory(entry.minimized, unfocused_for, next);
                if entry.low_memory != next_low {
                    entry.low_memory = next_low;
                    entry.target.desired_low.store(next_low, Ordering::Release);
                    changes.push((win, Arc::clone(&entry.target)));
                }
            }
        }
        changes
    };
    runtime.memory.wakeup.notify_one();
    for (win, target) in to_apply {
        set_webview_memory_target(&win, target);
    }
    Ok(next.software_rasterization != runtime.active_flags.software_rasterization
        || next.compact_js_memory != runtime.active_flags.compact_js_memory)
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

fn is_window_minimized(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsIconic;
        return unsafe { IsIconic(HWND(hwnd.0)).as_bool() };
    }
    window.is_minimized().unwrap_or(false)
}

fn set_webview_memory_target(window: &WebviewWindow, target: Arc<WindowMemoryTarget>) {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_19,
        };
        use windows::core::Interface;

        let _ = window.with_webview(move |webview| {
            let low = target.desired_low.load(Ordering::Acquire);
            if target.applied_low.swap(low, Ordering::AcqRel) == low {
                return;
            }
            let level = if low {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            // SAFETY: se ejecuta en el hilo UI de WebView2; si falta ICoreWebView2_19 se ignora.
            unsafe {
                if let Ok(core) = webview.controller().CoreWebView2() {
                    if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                        let _ = core19.SetMemoryUsageTargetLevel(level);
                    }
                }
            }
        });
    }
    #[cfg(not(windows))]
    {
        let low = target.desired_low.load(Ordering::Acquire);
        let _ = (window, target.applied_low.swap(low, Ordering::AcqRel));
    }
}

fn sync_window_memory_usage(
    window: &WebviewWindow,
    runtime: &WorkbenchRuntime,
    focus_change: Option<bool>,
) {
    let label = window.label();
    if !label.starts_with("workbench") {
        return;
    }
    let iconic = if focus_change == Some(true) {
        false
    } else {
        is_window_minimized(window)
    };
    let now = Instant::now();
    let (apply, wake) = {
        let mut guard = runtime.memory.state.lock().unwrap_or_else(|e| e.into_inner());
        let settings = guard.settings;
        let Some(entry) = guard.windows.get_mut(label) else {
            return;
        };
        let prev_unfocused = entry.unfocused_since;
        let prev_low = entry.low_memory;
        entry.minimized = iconic;
        match focus_change {
            Some(true) => entry.unfocused_since = None,
            Some(false) => {
                entry.unfocused_since.get_or_insert(now);
            }
            None => {}
        }
        let unfocused_for = entry
            .unfocused_since
            .map(|since| now.saturating_duration_since(since));
        let next_low = should_use_low_memory(entry.minimized, unfocused_for, settings);
        let apply = if prev_low != next_low {
            entry.low_memory = next_low;
            entry.target.desired_low.store(next_low, Ordering::Release);
            Some(Arc::clone(&entry.target))
        } else {
            None
        };
        let wake = prev_unfocused != entry.unfocused_since || prev_low != entry.low_memory;
        (apply, wake)
    };
    if wake {
        runtime.memory.wakeup.notify_one();
    }
    if let Some(target) = apply {
        set_webview_memory_target(window, target);
    }
}

/// Unico hilo de inactividad: duerme en `Condvar` hasta el proximo vencimiento sin sondeo.
fn run_inactive_memory_timer(app: AppHandle, memory: Arc<MemoryCoordinator>) {
    let mut guard = memory.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let now = Instant::now();
        match guard.next_inactive_deadline() {
            None => {
                guard = memory.wakeup.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            Some(deadline) if deadline > now => {
                let wait = deadline.saturating_duration_since(now);
                let (next_guard, _) = memory
                    .wakeup
                    .wait_timeout(guard, wait)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
            }
            Some(_) => {
                let changes = guard.collect_due_changes(now);
                drop(guard);
                if !changes.is_empty() {
                    let windows = app.webview_windows();
                    for (label, target) in changes {
                        if let Some(win) = windows.get(&label) {
                            set_webview_memory_target(win, target);
                        }
                    }
                }
                guard = memory.state.lock().unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

fn record_normal_bounds(app: &AppHandle, window: &WebviewWindow, label: &str) {
    if is_window_normal(window) {
        if let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) {
            if size.width >= MIN_WIDTH && size.height >= MIN_HEIGHT {
                app.state::<WorkbenchRuntime>()
                    .normal_bounds
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(
                        label.to_owned(),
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
        .additional_browser_args(&runtime.browser_args)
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

    runtime.register_window_memory(&label);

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
        WindowEvent::Moved(_) => {
            record_normal_bounds(&tracked_app, &tracked_window, &tracked_label);
        }
        WindowEvent::Resized(_) => {
            let rt = tracked_app.state::<WorkbenchRuntime>();
            sync_window_memory_usage(&tracked_window, &rt, None);
            record_normal_bounds(&tracked_app, &tracked_window, &tracked_label);
        }
        WindowEvent::Focused(focused) => {
            let rt = tracked_app.state::<WorkbenchRuntime>();
            sync_window_memory_usage(&tracked_window, &rt, Some(*focused));
            if *focused {
                rt.last_focused.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&tracked_label);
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
            rt.forget_window_memory(&tracked_label);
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
        WindowEvent::Destroyed => {
            let rt = tracked_app.state::<WorkbenchRuntime>();
            rt.forget_window_memory(&tracked_label);
            (rt.window_closed)();
        }
        _ => {}
    });

    Ok(window)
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

#[tauri::command]
fn take_files(window: WebviewWindow, runtime: tauri::State<'_, WorkbenchRuntime>) -> Result<Vec<String>, String> {
    ensure_workbench_window(&window)?;
    Ok(runtime.pending_files.lock().unwrap_or_else(|e| e.into_inner()).remove(window.label()).unwrap_or_default())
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
            set_zoom,
            get_zoom,
            dialogs::pick_open,
            dialogs::pick_save,
            open_window,
            take_files,
            save_theme,
            toggle_devtools,
            snap::update_maximize_rect,
            set_performance,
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
    fn argumentos_webview2_cubren_los_cuatro_casos() {
        let base = build_webview2_browser_args(StartupFlags {
            software_rasterization: false,
            compact_js_memory: false,
        });
        assert_eq!(base, WEBVIEW2_BROWSER_ARGS);
        assert!(base.contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(base.contains("--disk-cache-size=1073741824"));
        assert!(!base.contains("--disable-gpu-rasterization"));
        assert!(!base.contains("--js-flags"));
        assert!(!base.contains("--expose-gc"));

        let sw = build_webview2_browser_args(StartupFlags {
            software_rasterization: true,
            compact_js_memory: false,
        });
        assert!(sw.starts_with(WEBVIEW2_BROWSER_ARGS));
        assert!(sw.contains("--disable-gpu-rasterization"));
        assert!(!sw.contains("--js-flags"));
        assert!(!sw.contains("--expose-gc"));

        let compact = build_webview2_browser_args(StartupFlags {
            software_rasterization: false,
            compact_js_memory: true,
        });
        assert!(compact.starts_with(WEBVIEW2_BROWSER_ARGS));
        assert!(!compact.contains("--disable-gpu-rasterization"));
        assert!(compact.contains("--js-flags=--max-semi-space-size=1"));
        assert!(!compact.contains("--expose-gc"));

        let both = build_webview2_browser_args(StartupFlags {
            software_rasterization: true,
            compact_js_memory: true,
        });
        assert!(both.starts_with(WEBVIEW2_BROWSER_ARGS));
        assert!(both.contains("--disable-gpu-rasterization"));
        assert!(both.contains("--js-flags=--max-semi-space-size=1"));
        assert!(!both.contains("--expose-gc"));
    }

    #[test]
    fn ajustes_de_rendimiento_usan_los_nombres_de_la_pagina() {
        let raw = r#"{"reduceMemoryWhenMinimized":false,"reduceMemoryWhenInactive":false,"inactiveMinutes":15,"softwareRasterization":true,"compactJavaScriptMemory":true}"#;
        let input: PerformanceSettingsInput = serde_json::from_str(raw).unwrap();
        assert!(
            !input.reduce_memory_when_minimized
                && !input.reduce_memory_when_inactive
                && input.inactive_minutes == 15
                && input.software_rasterization
                && input.compact_js_memory
        );
        let ts = include_str!("../../port/workbench/performanceSettings.ts");
        let obj: serde_json::Value = serde_json::from_str(raw).unwrap();
        for key in obj.as_object().unwrap().keys() {
            assert!(ts.contains(&format!("{key}:")), "falta {key} en performanceSettings.ts");
        }
    }

    #[test]
    fn decide_memoria_baja_por_minimizado_o_inactividad() {
        let all_on = PerformanceSettings {
            reduce_memory_when_minimized: true,
            reduce_memory_when_inactive: true,
            inactive_minutes: 5,
            software_rasterization: false,
            compact_js_memory: false,
        };
        // Con foco (`None`): nunca se considera inactiva.
        assert!(!should_use_low_memory(false, None, all_on));
        assert!(should_use_low_memory(true, None, all_on));

        // Sin foco pero antes del umbral: sigue en NORMAL salvo que este minimizada.
        assert!(!should_use_low_memory(false, Some(Duration::from_secs(299)), all_on));
        assert!(should_use_low_memory(false, Some(Duration::from_secs(300)), all_on));
        assert!(should_use_low_memory(true, Some(Duration::from_secs(10)), all_on));

        // Con foco no es inactiva aunque el ajuste de minimizado este apagado.
        let only_inactive = PerformanceSettings {
            reduce_memory_when_minimized: false,
            ..all_on
        };
        assert!(!should_use_low_memory(true, None, only_inactive));
        assert!(!should_use_low_memory(true, Some(Duration::from_secs(60)), only_inactive));
        assert!(should_use_low_memory(true, Some(Duration::from_secs(300)), only_inactive));

        let only_minimized = PerformanceSettings {
            reduce_memory_when_inactive: false,
            ..all_on
        };
        assert!(!should_use_low_memory(false, Some(Duration::from_secs(600)), only_minimized));
        assert!(should_use_low_memory(true, Some(Duration::from_secs(600)), only_minimized));

        let both_off = PerformanceSettings {
            reduce_memory_when_minimized: false,
            reduce_memory_when_inactive: false,
            ..all_on
        };
        assert!(!should_use_low_memory(true, Some(Duration::from_secs(3600)), both_off));
    }

    #[test]
    fn recalcula_espera_de_inactividad_y_olvida_ventanas_cerradas() {
        let t0 = Instant::now();
        let mut state = MemoryState {
            settings: PerformanceSettings::default(),
            windows: HashMap::new(),
        };
        assert_eq!(state.next_inactive_deadline(), None);

        state.windows.insert(
            "workbench".into(),
            WindowMemoryState {
                unfocused_since: Some(t0 + Duration::from_secs(60)),
                ..WindowMemoryState::default()
            },
        );
        state.windows.insert(
            "workbench-2".into(),
            WindowMemoryState {
                unfocused_since: Some(t0),
                ..WindowMemoryState::default()
            },
        );
        assert_eq!(state.next_inactive_deadline(), Some(t0 + Duration::from_secs(300)));

        // Cambiar los minutos o desactivar el ajuste recalcula la espera al momento.
        state.settings.inactive_minutes = 2;
        assert_eq!(state.next_inactive_deadline(), Some(t0 + Duration::from_secs(120)));
        state.settings.reduce_memory_when_inactive = false;
        assert_eq!(state.next_inactive_deadline(), None);
        state.settings.reduce_memory_when_inactive = true;

        // Vence la primera ventana: cambia una sola vez y la espera pasa a la siguiente.
        let changes = state.collect_due_changes(t0 + Duration::from_secs(120));
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0, "workbench-2");
        assert!(state.collect_due_changes(t0 + Duration::from_secs(120)).is_empty());
        assert_eq!(state.next_inactive_deadline(), Some(t0 + Duration::from_secs(180)));

        // Al cerrar la ventana pendiente se olvida su estado y no queda espera activa.
        state.windows.remove("workbench");
        assert_eq!(state.next_inactive_deadline(), None);
    }

    #[test]
    fn segunda_instancia_conserva_argumentos_webview2_activos() {
        let dir = std::env::temp_dir().join(format!("obsidium-args-second-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("window-state.json");

        let first = StateStore::load(path.clone());
        let first_args = build_webview2_browser_args(first.resolve_startup_flags(true));

        first.set_performance(PerformanceSettings {
            reduce_memory_when_minimized: false,
            reduce_memory_when_inactive: false,
            inactive_minutes: 10,
            software_rasterization: true,
            compact_js_memory: true,
        });

        let second = StateStore::load(path);
        let second_args = build_webview2_browser_args(second.resolve_startup_flags(false));
        assert_eq!(second_args, first_args);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod args_tests {
    use super::{Target, parse_args};
    use std::path::Path;

    #[test]
    fn la_carpeta_se_pasa_con_o_sin_workbench() {
        let folder = std::env::temp_dir();
        let parse = |args: &[&str]| parse_args(args.iter().map(Into::into), Path::new(""));
        let path = folder.to_str().unwrap();
        let expected = std::path::absolute(&folder).ok();
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&["--workbench"]), None);
        assert_eq!(parse(&[path]), expected);
        assert_eq!(parse(&["--workbench", path]), expected);
        assert_eq!(parse_args(["src".into()].into_iter(), &folder), std::path::absolute(folder.join("src")).ok());
    }

    #[test]
    fn distingue_carpeta_area_de_trabajo_y_archivo() {
        let dir = std::env::temp_dir().join(format!("obsidium-target-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [file, workspace] = ["a b.txt", "x.code-workspace"].map(|name| dir.join(name));
        std::fs::write(&file, "").unwrap();
        std::fs::write(&workspace, "").unwrap();
        assert!(matches!(Target::of(&dir), Target::Window(key) if !key.starts_with("ws:")));
        assert!(matches!(Target::of(&workspace), Target::Window(key) if key.starts_with("ws:")));
        assert!(matches!(Target::of(&file), Target::File(path) if path.ends_with("/a b.txt")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
