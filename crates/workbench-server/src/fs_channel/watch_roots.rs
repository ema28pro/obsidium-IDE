//! Carpetas vigiladas, compartidas entre peticiones.

use super::*;

// Orden de bloqueos: sessions -> watcher_ctl -> subs -> pending -> monitor (no llamar a notify con subs o pending bloqueados).

pub(super) struct WatchRoot {
    pub(super) path: PathBuf,
    pub(super) identity: Option<(u64, u64)>,
    pub(super) recursive: bool,
    pub(super) count: usize,
    pub(super) attached: bool,
}

pub(super) struct WatcherCtl {
    pub(super) stopped: bool,
    pub(super) watcher: Option<RecommendedWatcher>,
    pub(super) roots: BTreeMap<String, WatchRoot>,
}

pub(super) struct SubEntry {
    pub(super) req_id: String,
    pub(super) filter: WatchFilterConfig,
    pub(super) requested_path: PathBuf,
    /// Carpeta que se vigila en el sistema para esta peticion.
    pub(super) root_path: PathBuf,
    pub(super) requested_recursive: bool,
    pub(super) deleted_emitted: bool,
}

/// Lo que la ventana pide vigilar.
#[derive(Clone)]
pub(super) struct WatchRequest {
    pub(super) req_id: String,
    pub(super) path: PathBuf,
    pub(super) recursive: bool,
    pub(super) excludes: Excludes,
    pub(super) correlation_id: Option<i64>,
    pub(super) event_filter: Option<u32>,
}

/// Una ruta que aun no existe.
pub(super) struct WaitingEntry {
    pub(super) request: WatchRequest,
    pub(super) match_keys: Vec<String>,
    pub(super) added_emitted: bool,
}

#[derive(Default)]
pub(super) struct Subs {
    pub(super) by_path: HashMap<String, Vec<SubEntry>>,
    pub(super) by_req: HashMap<String, String>,
    pub(super) waiting: HashMap<String, WaitingEntry>,
}

impl Subs {
    pub(super) fn insert_replacing(&mut self, key: String, entry: SubEntry) -> Option<PathBuf> {
        let old = self.remove(&entry.req_id);
        self.by_req.insert(entry.req_id.clone(), key.clone());
        self.by_path.entry(key).or_default().push(entry);
        old
    }

    pub(super) fn insert_waiting_replacing(&mut self, entry: WaitingEntry) -> Option<PathBuf> {
        let old = self.remove(&entry.request.req_id);
        self.waiting.insert(entry.request.req_id.clone(), entry);
        old
    }

    pub(super) fn remove(&mut self, req_id: &str) -> Option<PathBuf> {
        if self.waiting.remove(req_id).is_some() {
            return None;
        }
        let key = self.by_req.remove(req_id)?;
        let entries = self.by_path.get_mut(&key)?;
        let pos = entries.iter().position(|e| e.req_id == req_id)?;
        let removed = entries.swap_remove(pos);
        if entries.is_empty() {
            self.by_path.remove(&key);
        }
        Some(removed.root_path)
    }

    pub(super) fn move_root_entries_to_waiting(
        &mut self,
        root_key: &str,
        root_path: &Path,
        root_recursive: bool,
        events_to_emit: &mut Vec<(i32, PathBuf, Option<i64>)>,
    ) {
        let keys: Vec<String> = self.by_path.keys().cloned().collect();
        for k in keys {
            let Some(entries) = self.by_path.get_mut(&k) else {
                continue;
            };
            let mut idx = 0;
            while idx < entries.len() {
                if root_owns_entry(root_key, root_path, root_recursive, &entries[idx]) {
                    let entry = entries.swap_remove(idx);
                    self.by_req.remove(&entry.req_id);
                    if !entry.deleted_emitted
                        && entry.filter.accepts_change_type(FILE_CHANGE_DELETED)
                    {
                        events_to_emit.push((
                            FILE_CHANGE_DELETED,
                            entry.requested_path.clone(),
                            entry.filter.correlation_id,
                        ));
                    }
                    let match_keys = missing_match_keys(&entry.requested_path);
                    self.waiting.insert(
                        entry.req_id.clone(),
                        WaitingEntry {
                            request: WatchRequest {
                                req_id: entry.req_id,
                                path: entry.requested_path,
                                recursive: entry.requested_recursive,
                                excludes: entry.filter.excludes,
                                correlation_id: entry.filter.correlation_id,
                                event_filter: entry.filter.event_filter,
                            },
                            match_keys,
                            added_emitted: false,
                        },
                    );
                } else {
                    idx += 1;
                }
            }
            if entries.is_empty() {
                self.by_path.remove(&k);
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.by_path.clear();
        self.by_req.clear();
        self.waiting.clear();
    }
}

pub(super) fn root_owns_entry(
    root_key: &str,
    root_path: &Path,
    root_recursive: bool,
    entry: &SubEntry,
) -> bool {
    path_lock_key(&entry.root_path) == root_key
        || (root_recursive && is_ancestor_path(root_path, &entry.root_path))
}

// Adaptada de RSCode (native/crates/files/src/watcher.rs), Apache 2.0.
fn resolve_missing_path(path: &Path) -> Option<PathBuf> {
    let mut suffix = Vec::new();
    let mut current = path;
    loop {
        let name = current.file_name()?;
        suffix.push(name.to_os_string());
        current = current.parent()?;
        match fs::canonicalize(current) {
            Ok(real_ancestor) => {
                if !real_ancestor.is_dir() {
                    return None;
                }
                let mut resolved = strip_verbatim_prefix(&real_ancestor);
                for component in suffix.into_iter().rev() {
                    resolved.push(component);
                }
                return Some(resolved);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(current).is_ok() {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

pub(super) fn missing_match_keys(path: &Path) -> Vec<String> {
    let cleaned = strip_verbatim_prefix(path);
    let mut keys = vec![path_lock_key(&cleaned)];
    if let Some(resolved) = resolve_missing_path(&cleaned) {
        let rk = path_lock_key(&resolved);
        if rk != keys[0] {
            keys.push(rk);
        }
    }
    keys
}

impl WatcherCtl {
    fn absorb_covered(&mut self, parent_key: &str) -> usize {
        let prefix = child_prefix(parent_key);
        let covered: Vec<String> = self
            .roots
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| k.as_str() != parent_key)
            .map(|(k, _)| k.clone())
            .collect();
        let mut absorbed = 0usize;
        for k in covered {
            if let Some(root) = self.roots.remove(&k) {
                // En notify 9, unwatch sobre la hija bajo raiz madre la convierte en heredada sin cegar la madre.
                if let Some(w) = self.watcher.as_mut() {
                    let _ = w.unwatch(&root.path);
                }
                absorbed += root.count;
            }
        }
        absorbed
    }

    /// Vigila en el sistema; si falla no deja nada a medias.
    pub(super) fn watch_native(&mut self, path: &Path, recursive: bool) -> Result<(), IpcError> {
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        let Some(w) = self.watcher.as_mut() else {
            return Ok(());
        };
        if let Err(e) = w.watch(path, mode) {
            let _ = w.unwatch(path);
            #[cfg(not(windows))]
            if recursive {
                let prefix = child_prefix(&path_lock_key(path));
                for (_, root) in self
                    .roots
                    .range(prefix.clone()..)
                    .take_while(|(k, _)| k.starts_with(&prefix))
                {
                    let mode = if root.recursive {
                        RecursiveMode::Recursive
                    } else {
                        RecursiveMode::NonRecursive
                    };
                    let _ = w.watch(&root.path, mode);
                }
            }
            let code = match &e.kind {
                notify::ErrorKind::PathNotFound => FsErrorCode::FileNotFound,
                notify::ErrorKind::Io(ioe) => io_error_code(ioe),
                _ => FsErrorCode::Unknown,
            };
            return Err(fs_error(code, e.to_string()));
        }
        Ok(())
    }

    /// Suma una peticion a una raiz que ya existe. Si no estaba enganchada o su carpeta
    /// se borro y se creo otra vez, se reengancha; si sigue igual no se toca.
    fn reuse_root(&mut self, key: &str) -> Result<(), IpcError> {
        let Some(root) = self.roots.get(key) else {
            return Ok(());
        };
        let (path, recursive, was_attached, old_identity) =
            (root.path.clone(), root.recursive, root.attached, root.identity);
        let identity = path_identity(&path);
        if !was_attached || (identity.is_some() && identity != old_identity) {
            if let Some(w) = self.watcher.as_mut() {
                let _ = w.unwatch(&path);
            }
            if let Err(e) = self.watch_native(&path, recursive) {
                if let Some(root) = self.roots.get_mut(key) {
                    root.attached = false;
                    root.identity = None;
                }
                return Err(e);
            }
        }
        if let Some(root) = self.roots.get_mut(key) {
            root.identity = identity;
            root.attached = true;
            root.count += 1;
        }
        Ok(())
    }

    pub(super) fn acquire_root(&mut self, canonical: &Path, want_recursive: bool) -> Result<(), IpcError> {
        let key = path_lock_key(canonical);

        for (idx, anc) in canonical.ancestors().enumerate() {
            let anc_key = if idx == 0 {
                key.clone()
            } else {
                path_lock_key(anc)
            };
            let Some(existing) = self.roots.get(&anc_key) else {
                continue;
            };
            if idx == 0 {
                if existing.recursive || !want_recursive {
                    return self.reuse_root(&anc_key);
                }
                // Sustituir raiz no recursiva en la misma ruta; unwatch antes para evitar conflictos en notify.
                let old_path = existing.path.clone();
                if let Some(w) = self.watcher.as_mut() {
                    let _ = w.unwatch(&old_path);
                }
                if let Err(e) = self.watch_native(canonical, true) {
                    if self.watch_native(&old_path, false).is_err() {
                        // Sin vigilante: attached=false hace que la proxima peticion o revision lo reintente.
                        if let Some(root) = self.roots.get_mut(&key) {
                            root.attached = false;
                            root.identity = None;
                        }
                    } else if let Some(root) = self.roots.get_mut(&key) {
                        root.attached = true;
                    }
                    return Err(e);
                }
                let absorbed = self.absorb_covered(&key);
                if let Some(root) = self.roots.get_mut(&key) {
                    root.path = canonical.to_path_buf();
                    root.identity = path_identity(canonical);
                    root.recursive = true;
                    root.attached = true;
                    root.count += 1 + absorbed;
                }
                return Ok(());
            } else if existing.recursive {
                return self.reuse_root(&anc_key);
            }
        }

        self.watch_native(canonical, want_recursive)?;
        let absorbed = if want_recursive {
            self.absorb_covered(&key)
        } else {
            0
        };
        self.roots.insert(
            key,
            WatchRoot {
                path: canonical.to_path_buf(),
                identity: path_identity(canonical),
                recursive: want_recursive,
                count: 1 + absorbed,
                attached: true,
            },
        );
        Ok(())
    }

    pub(super) fn release_root(&mut self, canonical: &Path) {
        for (idx, anc) in canonical.ancestors().enumerate() {
            let anc_key = path_lock_key(anc);
            let matches = self
                .roots
                .get(&anc_key)
                .is_some_and(|r| idx == 0 || r.recursive);
            if !matches {
                continue;
            }
            let remove = if let Some(root) = self.roots.get_mut(&anc_key) {
                root.count = root.count.saturating_sub(1);
                root.count == 0
            } else {
                false
            };
            if remove {
                if let Some(removed) = self.roots.remove(&anc_key) {
                    if let Some(w) = self.watcher.as_mut() {
                        let _ = w.unwatch(&removed.path);
                    }
                }
            }
            return;
        }
    }
}
