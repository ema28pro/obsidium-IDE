//! Creacion de cada ventana y lo que se guarda al moverla o cerrarla.

use super::*;

fn icon_data_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        let b64 = encode_base64(include_bytes!("../../icons/icon.png"));
        format!("data:image/png;base64,{b64}")
    })
}

/// Valida que la URL solicitada para una nueva ventana sea estrictamente del servidor local
/// en `/` y garantiza que lleve el token de sesion si falta.
pub(super) fn prepare_same_origin_url(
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

/// Herramientas de desarrollador: solo si existe el archivo `devtools` en la carpeta de datos.
pub(super) fn devtools_allowed(app: &AppHandle) -> bool {
    app.path().app_data_dir().is_ok_and(|dir| dir.join("workbench/devtools").is_file())
}

/// Crea otra ventana del workbench desde un hilo aparte para evitar el interbloqueo de WebView2.
pub(super) fn spawn_workbench_window(app: AppHandle, url: tauri::Url) {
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
pub(super) fn create_workbench_window(app: &AppHandle, url: tauri::Url) -> tauri::Result<WebviewWindow> {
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
        .initialization_script(include_str!("../titlebar.js"))
        .initialization_script(include_str!("../snap.js"))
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
