use notify::RecursiveMode;
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, FileIdMap};
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// Mantiene vivo el debouncer; al soltarse, deja de vigilar.
pub struct WatcherHandle {
    _debouncer: Option<Debouncer<notify::RecommendedWatcher, FileIdMap>>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ChangedPayload {
    paths: Vec<String>,
}

/// Vigila el vault y emite `vault-changed` al frontend cuando cambian archivos.
pub fn start(app: AppHandle, root: PathBuf) -> WatcherHandle {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<String>>();

    let debouncer = new_debouncer(
        Duration::from_millis(400),
        None,
        move |res: DebounceEventResult| {
            if let Ok(events) = res {
                let mut paths = Vec::new();
                for ev in events {
                    for p in &ev.paths {
                        if let Some(s) = p.to_str() {
                            paths.push(s.replace('\\', "/"));
                        }
                    }
                }
                if !paths.is_empty() {
                    let _ = tx.send(paths);
                }
            }
        },
    );

    match debouncer {
        Ok(mut d) => {
            if d.watch(&root, RecursiveMode::Recursive).is_err() {
                return WatcherHandle { _debouncer: None };
            }
            let app2 = app.clone();
            std::thread::spawn(move || {
                while let Ok(paths) = rx.recv() {
                    let _ = app2.emit("vault-changed", ChangedPayload { paths });
                }
            });
            WatcherHandle { _debouncer: Some(d) }
        }
        Err(_) => WatcherHandle { _debouncer: None },
    }
}
