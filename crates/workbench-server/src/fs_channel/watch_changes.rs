//! Cambios pendientes de avisar, juntando los repetidos.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct CoalescedChange {
    pub(super) change_type: i32,
    pub(super) path: PathBuf,
    pub(super) c_id: Option<i64>,
}

pub(super) struct PendingChanges {
    pub(super) stopped: bool,
    /// Clave `(normalized_key, c_id)` -> índice en `order` o entrada activa.
    events: Vec<Option<CoalescedChange>>,
    pub(super) index: HashMap<(String, Option<i64>), usize>,
    pub(super) first_event_at: Option<Instant>,
}

impl PendingChanges {
    pub(super) fn new() -> Self {
        Self {
            stopped: false,
            events: Vec::new(),
            index: HashMap::new(),
            first_event_at: None,
        }
    }

    pub(super) fn push(&mut self, change_type: i32, path: PathBuf, c_id: Option<i64>) {
        if self.stopped {
            return;
        }
        let key = (path_lock_key(&path), c_id);
        if let Some(&idx) = self.index.get(&key) {
            if let Some(existing) = self.events[idx].as_mut() {
                match (existing.change_type, change_type) {
                    // ADDED + UPDATED => ADDED
                    (FILE_CHANGE_ADDED, FILE_CHANGE_UPDATED) => {}
                    // ADDED + DELETED => cancelar ambos
                    (FILE_CHANGE_ADDED, FILE_CHANGE_DELETED) => {
                        self.events[idx] = None;
                        self.index.remove(&key);
                    }
                    // DELETED + ADDED => UPDATED (reemplazo atómico)
                    (FILE_CHANGE_DELETED, FILE_CHANGE_ADDED) => {
                        existing.change_type = FILE_CHANGE_UPDATED;
                        existing.path = path;
                    }
                    // DELETED + UPDATED => UPDATED
                    (FILE_CHANGE_DELETED, FILE_CHANGE_UPDATED) => {
                        existing.change_type = FILE_CHANGE_UPDATED;
                        existing.path = path;
                    }
                    // Resto: prevalece el nuevo tipo
                    (_, new_type) => {
                        existing.change_type = new_type;
                        existing.path = path;
                    }
                }
            }
        } else {
            let idx = self.events.len();
            self.events.push(Some(CoalescedChange {
                change_type,
                path,
                c_id,
            }));
            self.index.insert(key, idx);
        }

        if self.first_event_at.is_none() && !self.index.is_empty() {
            self.first_event_at = Some(Instant::now());
        } else if self.index.is_empty() {
            self.first_event_at = None;
            self.events.clear();
        }
    }

    pub(super) fn drain(&mut self) -> Vec<CoalescedChange> {
        self.index.clear();
        self.first_event_at = None;
        self.events.drain(..).flatten().collect()
    }
}

pub(super) fn map_notify_event(ev: &Event) -> Vec<(i32, PathBuf)> {
    let mut out = Vec::new();
    match &ev.kind {
        EventKind::Create(_) => {
            for p in &ev.paths {
                out.push((FILE_CHANGE_ADDED, p.clone()));
            }
        }
        EventKind::Remove(_) => {
            for p in &ev.paths {
                out.push((FILE_CHANGE_DELETED, p.clone()));
            }
        }
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => {
                for p in &ev.paths {
                    out.push((FILE_CHANGE_DELETED, p.clone()));
                }
            }
            RenameMode::To => {
                for p in &ev.paths {
                    out.push((FILE_CHANGE_ADDED, p.clone()));
                }
            }
            RenameMode::Both => {
                if ev.paths.len() >= 2 {
                    out.push((FILE_CHANGE_DELETED, ev.paths[0].clone()));
                    out.push((FILE_CHANGE_ADDED, ev.paths[1].clone()));
                } else {
                    for p in &ev.paths {
                        let ct = if fs::symlink_metadata(p).is_ok() {
                            FILE_CHANGE_ADDED
                        } else {
                            FILE_CHANGE_DELETED
                        };
                        out.push((ct, p.clone()));
                    }
                }
            }
            RenameMode::Any | RenameMode::Other => {
                for p in &ev.paths {
                    let ct = if fs::symlink_metadata(p).is_ok() {
                        FILE_CHANGE_ADDED
                    } else {
                        FILE_CHANGE_DELETED
                    };
                    out.push((ct, p.clone()));
                }
            }
        },
        EventKind::Modify(_) => {
            for p in &ev.paths {
                out.push((FILE_CHANGE_UPDATED, p.clone()));
            }
        }
        EventKind::Access(_) | EventKind::Any | EventKind::Other => {}
    }
    out
}
