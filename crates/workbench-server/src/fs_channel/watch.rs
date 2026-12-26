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

        let request = WatchRequest {
            req_id,
            path,
            recursive: json_bool(opts, "recursive", false),
            excludes: Excludes::new(opts.and_then(|m| m.get("excludes")).and_then(JsonValue::as_array).into_iter().flatten().filter_map(JsonValue::as_str)),
            correlation_id: opts.and_then(|m| m.get("correlationId")).and_then(JsonValue::as_i64),
            event_filter: opts.and_then(|m| m.get("filter")).and_then(JsonValue::as_u64).map(|v| v as u32),
        };

        let session = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&session_id).cloned()
        };

        let Some(session) = session else {
            return Ok(Value::Undefined);
        };

        // El disco, antes de tomar los candados.
        let found = match fs::metadata(&request.path) {
            // Canonicalizar si es posible para que coincida con las rutas que entrega notify
            // (p. ej. nombres cortos 8.3 en Windows o enlaces en /tmp en Linux).
            Ok(meta) => Ok((meta.is_dir(), canonicalize_stripped(&request.path))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Err(missing_match_keys(&request.path)),
            Err(err) => return Err(to_fs_error(err)),
        };

        let mut ctl = session
            .watcher_ctl
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if ctl.stopped {
            return Ok(Value::Undefined);
        }
        let old_root = match found {
            Ok((is_dir, canonical)) => session.attach(&mut ctl, request, is_dir, canonical)?.0,
            Err(match_keys) => {
                let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
                subs.insert_waiting_replacing(WaitingEntry { request, match_keys, added_emitted: false })
            }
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
        let session = WatchSession::new(session_id.clone(), sink, Arc::clone(&self.sessions))?;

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
