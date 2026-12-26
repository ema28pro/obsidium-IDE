//! Menos memoria en las ventanas minimizadas o sin uso.

use super::*;

#[derive(Debug, Default)]
pub(super) struct WindowMemoryTarget {
    pub(super) desired_low: AtomicBool,
    applied_low: AtomicBool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct WindowMemoryState {
    pub(super) minimized: bool,
    pub(super) unfocused_since: Option<Instant>,
    pub(super) low_memory: bool,
    pub(super) target: Arc<WindowMemoryTarget>,
}

pub(super) struct MemoryState {
    pub(super) settings: PerformanceSettings,
    pub(super) windows: HashMap<String, WindowMemoryState>,
}

impl MemoryState {
    pub(super) fn next_inactive_deadline(&self) -> Option<Instant> {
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

    pub(super) fn collect_due_changes(&mut self, now: Instant) -> Vec<(String, Arc<WindowMemoryTarget>)> {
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

pub(super) struct MemoryCoordinator {
    pub(super) state: Mutex<MemoryState>,
    pub(super) wakeup: Condvar,
}

impl MemoryCoordinator {
    pub(super) fn new(settings: PerformanceSettings) -> Self {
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
pub(super) fn should_use_low_memory(
    minimized: bool,
    unfocused_for: Option<Duration>,
    settings: PerformanceSettings,
) -> bool {
    let inactive = unfocused_for.is_some_and(|elapsed| elapsed >= inactive_timeout(settings));
    (minimized && settings.reduce_memory_when_minimized)
        || (inactive && settings.reduce_memory_when_inactive)
}

pub(super) fn is_window_minimized(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsIconic;
        return unsafe { IsIconic(HWND(hwnd.0)).as_bool() };
    }
    window.is_minimized().unwrap_or(false)
}

pub(super) fn set_webview_memory_target(window: &WebviewWindow, target: Arc<WindowMemoryTarget>) {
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

pub(super) fn sync_window_memory_usage(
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
pub(super) fn run_inactive_memory_timer(app: AppHandle, memory: Arc<MemoryCoordinator>) {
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

impl WorkbenchRuntime {
    pub(super) fn register_window_memory(&self, label: &str) {
        self.memory
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .windows
            .insert(label.to_owned(), WindowMemoryState::default());
    }

    pub(super) fn forget_window_memory(&self, label: &str) {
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
