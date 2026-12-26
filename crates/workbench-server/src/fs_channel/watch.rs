//! Peticiones de vigilancia de cada ventana.

use super::*;

struct FileChangeSubscription {
    session_id: String,
    session: Arc<WatchSession>,
    sessions: Arc<Mutex<HashMap<String, Arc<WatchSession>>>>,
}

impl Drop for FileChangeSubscription {
    fn drop(&mut self) {
        {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(current) = map.get(&self.session_id) {
                if Arc::ptr_eq(current, &self.session) {
                    map.remove(&self.session_id);
                }
            }
        }
        self.session.shutdown();
    }
}

impl FsChannel {
    pub(super) fn cmd_watch(&self, args: &[Value]) -> Result<Value, IpcError> {
        let session_id = value_as_string(arg_at(args, 0)?)?;
        let req_id = value_as_id_string(arg_at(args, 1)?)?;
        let path = uri_to_fs_path(arg_at(args, 2)?, false)?;
        let opts = opt_json_object(args, 3);

        let recursive = json_bool(opts, "recursive", false);
        let excludes: Vec<String> = opts
            .and_then(|m| m.get("excludes"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let correlation_id = opts
            .and_then(|m| m.get("correlationId"))
            .and_then(|v| v.as_i64());
        let event_filter = opts
            .and_then(|m| m.get("filter"))
            .and_then(|v| v.as_u64())
            .map(|v| v as u32);

        let session = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&session_id).cloned()
        };

        let Some(session) = session else {
            return Ok(Value::Undefined);
        };

        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut ctl = session
                    .watcher_ctl
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if ctl.stopped {
                    return Ok(Value::Undefined);
                }
                let match_keys = missing_match_keys(&path);
                let old_root = {
                    let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
                    subs.insert_waiting_replacing(WaitingEntry {
                        req_id,
                        requested_path: path,
                        match_keys,
                        recursive,
                        excludes,
                        correlation_id,
                        event_filter,
                        added_emitted: false,
                    })
                };
                if let Some(old) = old_root {
                    ctl.release_root(&old);
                }
                drop(ctl);
                WatchSession::ensure_monitor_started(&session);
                session.wake_monitor_items();
                return Ok(Value::Undefined);
            }
            Err(err) => return Err(to_fs_error(err)),
        };

        let watched_is_dir = meta.is_dir();
        let effective_recursive = recursive && watched_is_dir;

        // Canonicalizar si es posible para que coincida con las rutas que entrega notify
        // (p. ej. nombres cortos 8.3 en Windows o enlaces en /tmp en Linux).
        let canonical_watch = canonicalize_stripped(&path);

        let filter_cfg = WatchFilterConfig {
            watched_norm: normalize_path_for_comparison(&canonical_watch),
            watched_is_dir,
            recursive: effective_recursive,
            excludes,
            correlation_id,
            event_filter,
        };

        let key = path_lock_key(&canonical_watch);

        let mut ctl = session
            .watcher_ctl
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if ctl.stopped {
            return Ok(Value::Undefined);
        }
        if ctl.watcher.is_none() {
            ctl.watcher = Some(start_watcher(
                Arc::clone(&session.subs),
                Arc::clone(&session.pending),
                Arc::clone(&session.monitor),
            )?);
        }
        // Un archivo se vigila desde su carpeta, como ya hace notify en Windows: con dos vigilantes
        // sobre la misma carpeta cada cambio llegaria dos veces.
        let root_path = match canonical_watch.parent() {
            Some(parent) if !watched_is_dir => parent.to_path_buf(),
            _ => canonical_watch,
        };
        ctl.acquire_root(&root_path, effective_recursive)?;

        let old_root = {
            let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
            subs.insert_replacing(
                key,
                SubEntry {
                    req_id,
                    filter: filter_cfg,
                    requested_path: path,
                    root_path,
                    requested_recursive: recursive,
                    deleted_emitted: false,
                },
            )
        };
        if let Some(old) = old_root {
            ctl.release_root(&old);
        }
        drop(ctl);
        WatchSession::ensure_monitor_started(&session);
        session.wake_monitor_items();

        Ok(Value::Undefined)
    }

    pub(super) fn cmd_unwatch(&self, args: &[Value]) -> Result<Value, IpcError> {
        let session_id = value_as_string(arg_at(args, 0)?)?;
        let req_id = value_as_id_string(arg_at(args, 1)?)?;

        let session = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&session_id).cloned()
        };

        if let Some(session) = session {
            let mut ctl = session
                .watcher_ctl
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !ctl.stopped {
                let old_root = {
                    let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
                    subs.remove(&req_id)
                };
                if let Some(old) = old_root {
                    ctl.release_root(&old);
                }
            }
        }

        Ok(Value::Undefined)
    }

    #[cfg(test)]
    pub(super) fn session_root_count(&self, session_id: &str) -> usize {
        let sess = self.session(session_id);
        sess.map_or(0, |s| s.root_count())
    }

    #[cfg(test)]
    pub(super) fn session_waiting_count(&self, session_id: &str) -> usize {
        let sess = self.session(session_id);
        sess.map_or(0, |s| s.waiting_count())
    }

    #[cfg(test)]
    pub(super) fn session(&self, session_id: &str) -> Option<Arc<WatchSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .cloned()
    }

    pub(super) fn listen_file_change(
        &self,
        args: &[Value],
        sink: EventSink,
    ) -> Result<Subscription, IpcError> {
        let session_id = value_as_string(arg_at(args, 0)?)?;
        let sink = match self.authority.clone() {
            Some(authority) => remote_uris(sink, authority),
            None => sink,
        };
        let session = WatchSession::new(session_id.clone(), sink, Arc::clone(&self.sessions));

        let prev = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(session_id.clone(), Arc::clone(&session))
        };
        if let Some(old) = prev {
            old.shutdown();
        }

        Ok(Box::new(FileChangeSubscription {
            session_id,
            session,
            sessions: Arc::clone(&self.sessions),
        }))
    }
}
