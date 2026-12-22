//! Soporte nativo de Windows 11 Snap Layouts al pasar el raton sobre el boton maximizar.
//!
//! En Tauri v2 con WebView2, el control hijo `WRY_WEBVIEW` (y dentro el HWND fuera de proceso
//! de Chromium) cubre todo el area cliente y consume `WM_NCHITTEST`.
//! Aqui se combina:
//! 1. Un HWND hijo transparente (`WS_CHILD | WS_EX_LAYERED`) colocado solo sobre el boton
//!    `.window-max-restore`, por encima de WebView2, que responde `HTMAXBUTTON` a `WM_NCHITTEST`.
//! 2. Subclase en la ventana principal para que `HTMAXBUTTON` gane a la banda superior de
//!    redimensionado (`HTTOP`, patron de `gpui_platform_windows/src/fast/caption_buttons.rs`
//!    y `events.rs`), mantenga el orden Z y libere recursos al destruir la ventana.
//!
//! No se envian teclas falsas (como Win+Z).

use serde::Deserialize;
use tauri::WebviewWindow;

/// Codigo Win32 `HTMAXBUTTON` (9), independiente de plataforma para pruebas unitarias.
pub const HTMAXBUTTON_CODE: u32 = 9;

/// Coordenadas del boton maximizar enviadas desde `snap.js` en pixeles CSS del viewport.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaximizeRectInput {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub viewport_width: f64,
    pub viewport_height: f64,
    pub visible: bool,
}

/// Rectangulo en pixeles fisicos del area cliente del HWND principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ClientRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        !self.is_empty() && x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Convierte el rectangulo CSS del boton maximizar a pixeles fisicos cliente.
/// Usar la razon `client / viewport` compensa automaticamente DPI, zoom de WebView2
/// y contra-zoom CSS de la barra de titulo.
pub fn compute_overlay_rect(
    input: &MaximizeRectInput,
    client_width: i32,
    client_height: i32,
) -> Option<ClientRect> {
    if !input.visible || client_width <= 0 || client_height <= 0 {
        return None;
    }
    let values = [
        input.left,
        input.top,
        input.right,
        input.bottom,
        input.viewport_width,
        input.viewport_height,
    ];
    if !values.iter().all(|v| v.is_finite()) {
        return None;
    }
    if input.viewport_width <= 0.0 || input.viewport_height <= 0.0 {
        return None;
    }
    if input.right <= input.left || input.bottom <= input.top {
        return None;
    }

    let scale_x = client_width as f64 / input.viewport_width;
    let scale_y = client_height as f64 / input.viewport_height;

    let left = (input.left * scale_x).round().clamp(0.0, client_width as f64) as i32;
    let top = (input.top * scale_y).round().clamp(0.0, client_height as f64) as i32;
    let right = (input.right * scale_x).round().clamp(0.0, client_width as f64) as i32;
    let bottom = (input.bottom * scale_y).round().clamp(0.0, client_height as f64) as i32;

    let rect = ClientRect {
        left,
        top,
        right,
        bottom,
    };
    (!rect.is_empty()).then_some(rect)
}

/// Evalua si un punto en coordenadas cliente pertenece al boton maximizar.
/// Adaptado de `gpui_platform_windows/src/fast/caption_buttons.rs`: el boton de barra
/// de titulo siempre gana a la banda superior de redimensionado (`HTTOP`).
pub fn hit_test_maximize_button(
    client_x: i32,
    client_y: i32,
    max_button: Option<ClientRect>,
    _top_resize_band: i32,
) -> Option<u32> {
    let rect = max_button?;
    if rect.contains(client_x, client_y) {
        return Some(HTMAXBUTTON_CODE);
    }
    None
}

/// Instala el controlador de Snap Layouts en una ventana del workbench.
/// Seguro llamarlo desde cualquier hilo (incluidas ventanas secundarias).
pub fn attach(window: &WebviewWindow) -> Result<(), String> {
    #[cfg(windows)]
    {
        win32::attach_window(window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Ok(())
    }
}

/// Comando Tauri llamado por `snap.js` cuando cambia la geometria o visibilidad
/// del boton `.window-max-restore`.
#[tauri::command]
pub fn update_maximize_rect(
    window: WebviewWindow,
    rect: MaximizeRectInput,
) -> Result<(), String> {
    super::ensure_workbench_window(&window)?;
    #[cfg(windows)]
    {
        win32::update_rect(&window, rect)
    }
    #[cfg(not(windows))]
    {
        let _ = rect;
        Ok(())
    }
}

#[cfg(windows)]
mod win32 {
    use super::{ClientRect, MaximizeRectInput, compute_overlay_rect, hit_test_maximize_button};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Arc, Mutex, Once, OnceLock};
    use tauri::WebviewWindow;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, HBRUSH, PAINTSTRUCT, ScreenToClient,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_HINSTANCE, GWLP_USERDATA,
        GetClientRect, GetWindowLongPtrW, HTMAXBUTTON, HWND_TOP, IDC_ARROW, IsWindow, IsZoomed,
        LWA_ALPHA, LoadCursorW, PostMessageW, RegisterClassExW, SC_MAXIMIZE, SC_RESTORE,
        SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetCursor,
        SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, WM_ERASEBKGND, WM_NCDESTROY,
        WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE,
        WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN, WM_NCRBUTTONUP, WM_PAINT, WM_SETCURSOR, WM_SIZE,
        WM_SYSCOMMAND, WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS,
        WS_EX_LAYERED, WS_EX_NOACTIVATE,
    };
    use windows::core::w;

    const SUBCLASS_ID: usize = 0x4F42_534E; // "OBSN"
    const HOVER_DEFAULT_MS: u32 = 0xFFFF_FFFF;

    struct SnapState {
        parent_raw: isize,
        overlay_raw: AtomicIsize,
        rect: Mutex<Option<ClientRect>>,
        hovered: AtomicBool,
        pressed: AtomicBool,
        window: WebviewWindow,
    }

    impl SnapState {
        fn parent_hwnd(&self) -> HWND {
            HWND(self.parent_raw as *mut c_void)
        }

        fn overlay_hwnd(&self) -> Option<HWND> {
            let raw = self.overlay_raw.load(Ordering::Acquire);
            (raw != 0).then_some(HWND(raw as *mut c_void))
        }

        fn current_rect(&self) -> Option<ClientRect> {
            *self.rect.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn set_rect(&self, next: Option<ClientRect>) {
            *self.rect.lock().unwrap_or_else(|e| e.into_inner()) = next;
        }

        fn sync_button_visual(&self) {
            let hovered = self.hovered.load(Ordering::Acquire);
            let pressed = self.pressed.load(Ordering::Acquire);
            let script = format!(
                "window.__OBSIDIUM_SNAP_SET_STATE__ && window.__OBSIDIUM_SNAP_SET_STATE__({hovered}, {pressed});"
            );
            let _ = self.window.eval(&script);
        }

        fn set_hovered(&self, value: bool) {
            if self.hovered.swap(value, Ordering::AcqRel) != value {
                self.sync_button_visual();
            }
        }

        fn set_pressed(&self, value: bool) {
            if self.pressed.swap(value, Ordering::AcqRel) != value {
                self.sync_button_visual();
            }
        }

        fn clear_pointer_state(&self) {
            let was_hovered = self.hovered.swap(false, Ordering::AcqRel);
            let was_pressed = self.pressed.swap(false, Ordering::AcqRel);
            if was_hovered || was_pressed {
                self.sync_button_visual();
            }
        }
    }

    fn registry() -> &'static Mutex<HashMap<isize, Arc<SnapState>>> {
        static STATES: OnceLock<Mutex<HashMap<isize, Arc<SnapState>>>> = OnceLock::new();
        STATES.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn register_overlay_class(hinstance: HINSTANCE) {
        static REGISTER_ONCE: Once = Once::new();
        REGISTER_ONCE.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinstance,
                hbrBackground: HBRUSH::default(),
                lpszClassName: w!("ObsidiumSnapMaximizeOverlay"),
                ..Default::default()
            };
            // SAFETY: `wc` es una estructura WNDCLASSEXW valida con nombre de clase estatico.
            unsafe {
                let _ = RegisterClassExW(&wc);
            }
        });
    }

    pub(super) fn attach_window(window: &WebviewWindow) -> Result<(), String> {
        let raw_hwnd = window
            .hwnd()
            .map_err(|e| format!("no se pudo obtener HWND de ventana: {e}"))?;
        let parent_raw = raw_hwnd.0 as isize;

        let state = {
            let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
            if map.contains_key(&parent_raw) {
                return Ok(());
            }
            let state = Arc::new(SnapState {
                parent_raw,
                overlay_raw: AtomicIsize::new(0),
                rect: Mutex::new(None),
                hovered: AtomicBool::new(false),
                pressed: AtomicBool::new(false),
                window: window.clone(),
            });
            map.insert(parent_raw, Arc::clone(&state));
            state
        };

        let setup_state = Arc::clone(&state);
        window
            .run_on_main_thread(move || {
                if !install_on_ui_thread(&setup_state) {
                    registry()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&setup_state.parent_raw);
                }
            })
            .map_err(|e| format!("no se pudo programar instalacion de snap layouts: {e}"))
    }

    pub(super) fn update_rect(window: &WebviewWindow, input: MaximizeRectInput) -> Result<(), String> {
        let raw_hwnd = window
            .hwnd()
            .map_err(|e| format!("no se pudo obtener HWND de ventana: {e}"))?;
        let parent_raw = raw_hwnd.0 as isize;

        let state = registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&parent_raw)
            .cloned();

        let Some(state) = state else {
            return Ok(());
        };

        window
            .run_on_main_thread(move || {
                let parent = state.parent_hwnd();
                let mut client = RECT::default();
                // SAFETY: `parent` es el HWND valido de la ventana en el hilo de interfaz.
                if unsafe { GetClientRect(parent, &mut client) }.is_err() {
                    return;
                }
                let next_rect = compute_overlay_rect(
                    &input,
                    client.right - client.left,
                    client.bottom - client.top,
                );
                state.set_rect(next_rect);
                apply_overlay_geometry(&state);
            })
            .map_err(|e| format!("no se pudo actualizar rectangulo de snap layouts: {e}"))
    }

    /// Crea el HWND overlay y subclasea la ventana padre en el hilo de interfaz.
    fn install_on_ui_thread(state: &Arc<SnapState>) -> bool {
        let parent = state.parent_hwnd();
        // SAFETY: consulta si `parent` sigue siendo una ventana valida antes de manipularlo.
        if !unsafe { IsWindow(Some(parent)).as_bool() } {
            return false;
        }

        // SAFETY: GWLP_HINSTANCE devuelve el HINSTANCE asociado a `parent`.
        let hinst_raw = unsafe { GetWindowLongPtrW(parent, GWLP_HINSTANCE) };
        let hinstance = HINSTANCE(hinst_raw as *mut c_void);
        register_overlay_class(hinstance);

        // SAFETY: crea una ventana hija transparente sobre `parent` en el mismo hilo de interfaz.
        let overlay = match unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                w!("ObsidiumSnapMaximizeOverlay"),
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(hinstance),
                None,
            )
        } {
            Ok(hwnd) => hwnd,
            Err(_) => return false,
        };

        // Alfa 1 (~0.4%): visualmente invisible pero garantiza que Windows haga hit-test sobre el HWND.
        // SAFETY: `overlay` tiene WS_EX_LAYERED y es un HWND valido recien creado.
        if unsafe { SetLayeredWindowAttributes(overlay, COLORREF(0), 1, LWA_ALPHA) }.is_err() {
            // SAFETY: libera `overlay` si no se pudo configurar su transparencia.
            unsafe {
                let _ = DestroyWindow(overlay);
            }
            return false;
        }

        let overlay_ref = Arc::into_raw(Arc::clone(state)) as isize;
        // SAFETY: `overlay_ref` proviene de Arc::into_raw y se libera en WM_NCDESTROY de `overlay`.
        unsafe {
            let _ = SetWindowLongPtrW(overlay, GWLP_USERDATA, overlay_ref);
        }
        state.overlay_raw.store(overlay.0 as isize, Ordering::Release);

        let parent_ref = Arc::into_raw(Arc::clone(state)) as usize;
        // SAFETY: instala subclase en `parent`; `parent_ref` se libera en WM_NCDESTROY de `parent`.
        let subclass_ok = unsafe {
            SetWindowSubclass(parent, Some(parent_subclass_proc), SUBCLASS_ID, parent_ref).as_bool()
        };
        if !subclass_ok {
            // SAFETY: al fallar SetWindowSubclass nunca se llamara WM_NCDESTROY, recuperamos el Arc.
            unsafe {
                drop(Arc::from_raw(parent_ref as *const SnapState));
                let _ = DestroyWindow(overlay);
            }
            state.overlay_raw.store(0, Ordering::Release);
            return false;
        }

        apply_overlay_geometry(state);
        true
    }

    fn apply_overlay_geometry(state: &SnapState) {
        let Some(overlay) = state.overlay_hwnd() else {
            return;
        };
        // SAFETY: comprueba que el HWND overlay siga existiendo antes de reposicionarlo.
        if !unsafe { IsWindow(Some(overlay)).as_bool() } {
            return;
        }

        match state.current_rect() {
            Some(rect) => {
                // SAFETY: posiciona el overlay justo sobre el boton y encima de WebView2 (HWND_TOP).
                unsafe {
                    let _ = SetWindowPos(
                        overlay,
                        Some(HWND_TOP),
                        rect.left,
                        rect.top,
                        rect.width(),
                        rect.height(),
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
            None => {
                state.clear_pointer_state();
                // SAFETY: oculta el overlay cuando el boton no esta visible o esta tapado.
                unsafe {
                    let _ = SetWindowPos(
                        overlay,
                        Some(HWND_TOP),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW,
                    );
                }
            }
        }
    }

    fn keep_overlay_on_top(state: &SnapState) {
        if state.current_rect().is_none() {
            return;
        }
        let Some(overlay) = state.overlay_hwnd() else {
            return;
        };
        // SAFETY: mantiene `overlay` por encima de WRY_WEBVIEW tras cambios de tamano o Z-order.
        unsafe {
            if IsWindow(Some(overlay)).as_bool() {
                let _ = SetWindowPos(
                    overlay,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }

    fn toggle_parent_maximize(parent: HWND) {
        // SAFETY: consulta estado actual del HWND padre y envia el comando nativo de sistema.
        unsafe {
            let cmd = if IsZoomed(parent).as_bool() {
                SC_RESTORE
            } else {
                SC_MAXIMIZE
            };
            let _ = PostMessageW(Some(parent), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
        }
    }

    fn screen_lparam_to_client(hwnd: HWND, lparam: LPARAM) -> Option<POINT> {
        let mut pt = POINT {
            x: (lparam.0 as u32 & 0xFFFF) as i16 as i32,
            y: ((lparam.0 as u32 >> 16) & 0xFFFF) as i16 as i32,
        };
        // SAFETY: convierte coordenadas de pantalla de WM_NCHITTEST al espacio cliente de `hwnd`.
        unsafe { ScreenToClient(hwnd, &mut pt).as_bool() }.then_some(pt)
    }

    /// Subclase de la ventana principal: asegura prioridad de `HTMAXBUTTON` sobre `HTTOP`,
    /// mantiene el orden Z del overlay y limpia estado al destruirse la ventana.
    unsafe extern "system" fn parent_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid_subclass: usize,
        dw_ref_data: usize,
    ) -> LRESULT {
        let state_ptr = dw_ref_data as *const SnapState;

        match msg {
            WM_NCHITTEST => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` sigue vivo hasta WM_NCDESTROY de esta misma ventana.
                    let state = unsafe { &*state_ptr };
                    if let Some(pt) = screen_lparam_to_client(hwnd, lparam) {
                        if let Some(code) = hit_test_maximize_button(pt.x, pt.y, state.current_rect(), 0) {
                            return LRESULT(code as isize);
                        }
                    }
                }
            }
            // Adaptado de `gpui_platform_windows/src/events.rs`: interceptar clics sobre HTMAXBUTTON
            // evita el pintado clasico de botones no-cliente de DefWindowProc.
            WM_NCLBUTTONDOWN if wparam.0 == HTMAXBUTTON as usize => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` sigue vivo hasta WM_NCDESTROY.
                    let state = unsafe { &*state_ptr };
                    state.set_pressed(true);
                }
                return LRESULT(0);
            }
            WM_NCLBUTTONUP if wparam.0 == HTMAXBUTTON as usize => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` sigue vivo hasta WM_NCDESTROY.
                    let state = unsafe { &*state_ptr };
                    let was_pressed = state.pressed.swap(false, Ordering::AcqRel);
                    state.sync_button_visual();
                    if was_pressed {
                        toggle_parent_maximize(hwnd);
                    }
                }
                return LRESULT(0);
            }
            WM_NCLBUTTONDBLCLK if wparam.0 == HTMAXBUTTON as usize => {
                return LRESULT(0);
            }
            WM_SIZE | WM_WINDOWPOSCHANGED => {
                // SAFETY: reenvia primero el mensaje para que tao/wry actualicen WRY_WEBVIEW.
                let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` sigue vivo hasta WM_NCDESTROY.
                    keep_overlay_on_top(unsafe { &*state_ptr });
                }
                return res;
            }
            WM_NCDESTROY => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` fue creado con Arc::into_raw en install_on_ui_thread
                    // y solo se recupera aqui una unica vez al destruirse la ventana.
                    let state = unsafe { Arc::from_raw(state_ptr) };
                    registry()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&state.parent_raw);
                    if let Some(overlay) = state.overlay_hwnd() {
                        state.overlay_raw.store(0, Ordering::Release);
                        // SAFETY: destruye el overlay si aun existe.
                        unsafe {
                            if IsWindow(Some(overlay)).as_bool() {
                                let _ = DestroyWindow(overlay);
                            }
                        }
                    }
                }
                // SAFETY: retira la subclase antes de delegar WM_NCDESTROY.
                unsafe {
                    let _ = RemoveWindowSubclass(hwnd, Some(parent_subclass_proc), SUBCLASS_ID);
                    return DefSubclassProc(hwnd, msg, wparam, lparam);
                }
            }
            _ => {}
        }

        // SAFETY: delega el resto de mensajes al siguiente procedimiento de la cadena.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// Procedimiento del HWND hijo transparente sobre el boton maximizar.
    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: lee el puntero de estado almacenado en GWLP_USERDATA.
        let raw_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        let state_ptr = raw_ptr as *const SnapState;

        match msg {
            WM_NCHITTEST => return LRESULT(HTMAXBUTTON as isize),
            WM_SETCURSOR => {
                // SAFETY: fija cursor flecha estandar para no heredar cursor de redimensionado.
                if let Ok(arrow) = unsafe { LoadCursorW(None, IDC_ARROW) } {
                    // SAFETY: `arrow` es un HCURSOR compartido valido del sistema.
                    unsafe {
                        let _ = SetCursor(Some(arrow));
                    }
                }
                return LRESULT(1);
            }
            WM_NCMOUSEMOVE => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` vive hasta WM_NCDESTROY de `hwnd`.
                    let state = unsafe { &*state_ptr };
                    if !state.hovered.load(Ordering::Acquire) {
                        state.set_hovered(true);
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE | TME_NONCLIENT,
                            hwndTrack: hwnd,
                            dwHoverTime: HOVER_DEFAULT_MS,
                        };
                        // SAFETY: `tme` inicializado con su tamano exacto y `hwnd` valido.
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_NCMOUSELEAVE => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` vive hasta WM_NCDESTROY de `hwnd`.
                    unsafe { &*state_ptr }.clear_pointer_state();
                }
                return LRESULT(0);
            }
            WM_NCLBUTTONDOWN if wparam.0 == HTMAXBUTTON as usize => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` vive hasta WM_NCDESTROY de `hwnd`.
                    unsafe { &*state_ptr }.set_pressed(true);
                }
                return LRESULT(0);
            }
            WM_NCLBUTTONUP if wparam.0 == HTMAXBUTTON as usize => {
                if !state_ptr.is_null() {
                    // SAFETY: `state_ptr` vive hasta WM_NCDESTROY de `hwnd`.
                    let state = unsafe { &*state_ptr };
                    let was_pressed = state.pressed.swap(false, Ordering::AcqRel);
                    state.sync_button_visual();
                    if was_pressed {
                        toggle_parent_maximize(state.parent_hwnd());
                    }
                }
                return LRESULT(0);
            }
            WM_NCLBUTTONDBLCLK if wparam.0 == HTMAXBUTTON as usize => {
                return LRESULT(0);
            }
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP => {
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: valida la region de pintado sin dibujar fondo opaco.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                // SAFETY: limpia GWLP_USERDATA y libera la referencia Arc propia de este HWND.
                let prev = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                if prev != 0 {
                    // SAFETY: `prev` proviene de Arc::into_raw en install_on_ui_thread.
                    unsafe {
                        drop(Arc::from_raw(prev as *const SnapState));
                    }
                }
            }
            _ => {}
        }

        // SAFETY: delega mensajes no manejados al procedimiento por defecto de Windows.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input(left: f64, top: f64, right: f64, bottom: f64) -> MaximizeRectInput {
        MaximizeRectInput {
            left,
            top,
            right,
            bottom,
            viewport_width: 1280.0,
            viewport_height: 800.0,
            visible: true,
        }
    }

    #[test]
    fn escala_rectangulo_con_dpi_y_zoom() {
        // 150% DPI: viewport CSS 1280x800, cliente fisico 1920x1200.
        let input = sample_input(1188.0, 0.0, 1234.0, 35.0);
        let rect = compute_overlay_rect(&input, 1920, 1200).expect("rectangulo valido");
        assert_eq!(
            rect,
            ClientRect {
                left: 1782,
                top: 0,
                right: 1851,
                bottom: 53,
            }
        );
    }

    #[test]
    fn oculta_overlay_cuando_invisible_o_vacio() {
        let mut hidden = sample_input(1188.0, 0.0, 1234.0, 35.0);
        hidden.visible = false;
        assert_eq!(compute_overlay_rect(&hidden, 1280, 800), None);

        let zero = sample_input(100.0, 0.0, 100.0, 35.0);
        assert_eq!(compute_overlay_rect(&zero, 1280, 800), None);

        let nan = sample_input(f64::NAN, 0.0, 100.0, 35.0);
        assert_eq!(compute_overlay_rect(&nan, 1280, 800), None);
    }

    #[test]
    fn recorta_a_limites_del_area_cliente() {
        let overflow = sample_input(-10.0, -5.0, 1400.0, 40.0);
        let rect = compute_overlay_rect(&overflow, 1280, 800).expect("rectangulo recortado");
        assert_eq!(
            rect,
            ClientRect {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 40,
            }
        );
    }

    #[test]
    fn boton_maximizar_gana_a_banda_superior_de_redimensionado() {
        // Incluso en y = 0..2 (dentro de la banda superior de redimensionado de 5 px),
        // el boton maximizar debe devolver HTMAXBUTTON.
        let max_rect = ClientRect {
            left: 1188,
            top: 0,
            right: 1234,
            bottom: 35,
        };
        assert_eq!(
            hit_test_maximize_button(1200, 0, Some(max_rect), 5),
            Some(HTMAXBUTTON_CODE)
        );
        assert_eq!(
            hit_test_maximize_button(1200, 2, Some(max_rect), 5),
            Some(HTMAXBUTTON_CODE)
        );
        // Fuera del boton maximizar devuelve None para que el borde siga redimensionando.
        assert_eq!(hit_test_maximize_button(600, 1, Some(max_rect), 5), None);
        assert_eq!(hit_test_maximize_button(1234, 10, Some(max_rect), 5), None);
        assert_eq!(hit_test_maximize_button(1200, 10, None, 5), None);
    }
}
