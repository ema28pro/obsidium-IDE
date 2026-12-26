//! Ordenes que la pagina pide a la ventana.

use super::*;

#[tauri::command]
pub fn set_zoom(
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
pub fn get_zoom(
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
pub fn open_window(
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
pub fn save_theme(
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

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PerformanceSettingsInput {
    pub(super) reduce_memory_when_minimized: bool,
    pub(super) reduce_memory_when_inactive: bool,
    pub(super) inactive_minutes: u32,
    pub(super) software_rasterization: bool,
    #[serde(rename = "compactJavaScriptMemory")]
    pub(super) compact_js_memory: bool,
}

#[tauri::command]
pub fn set_performance(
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
pub fn toggle_devtools(window: WebviewWindow, app: AppHandle) -> Result<(), String> {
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

#[tauri::command]
pub fn take_files(window: WebviewWindow, runtime: tauri::State<'_, WorkbenchRuntime>) -> Result<Vec<String>, String> {
    ensure_workbench_window(&window)?;
    Ok(runtime.pending_files.lock().unwrap_or_else(|e| e.into_inner()).remove(window.label()).unwrap_or_default())
}
