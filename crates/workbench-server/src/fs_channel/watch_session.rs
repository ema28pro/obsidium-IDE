//! Vigilante de una ventana: eventos, repasos y rutas que aun no existen.

use super::*;

const WATCH_COALESCE_WINDOW: Duration = Duration::from_millis(75);
const WATCH_MONITOR_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_millis(5007)
};
const RESCAN_COALESCE_WINDOW: Duration = Duration::from_millis(15);
pub(super) const RESCAN_MAX_PER_REQUEST: usize = 200;

#[derive(Default)]
pub(super) struct MonitorState {
    pub(super) stopped: bool,
    has_items: bool,
    wakeup: bool,
    rescan_all: bool,
    rescan_paths: Vec<PathBuf>,
    generation: u64,
}

fn dispatch_notify_event(
    res: notify::Result<Event>,
    subs: &Mutex<Subs>,
    pending: &(Mutex<PendingChanges>, Condvar),
    monitor: &(Mutex<MonitorState>, Condvar),
) {
    // Con un error pudo perderse algun cambio: se repasa todo.
    let event = res.unwrap_or_else(|error| {
        eprintln!("[workbench] vigilante de archivos: {error}");
        Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)
    });
    if event.need_rescan() {
        let (lock, cvar) = monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            if event.paths.is_empty() {
                state.rescan_all = true;
            } else {
                state.rescan_paths.extend(event.paths.iter().cloned());
            }
            cvar.notify_one();
        }
        return;
    }
    let mapped = map_notify_event(&event);
    if mapped.is_empty() {
        return;
    }
    let mut collected = Vec::new();
    // Varias peticiones pueden cubrir el mismo archivo: cada cambio se entrega una sola vez.
    let mut seen = HashSet::new();
    let mut wake_monitor = false;
    {
        let mut subs_guard = subs.lock().unwrap_or_else(|e| e.into_inner());
        let has_active = !subs_guard.by_path.is_empty();
        let has_waiting = !subs_guard.waiting.is_empty();
        if has_active || has_waiting {
            for (change_type, ev_path) in mapped {
                let cleaned = strip_verbatim_prefix(&ev_path);
                if has_active {
                    for anc in cleaned.ancestors() {
                        let anc_key = path_lock_key(anc);
                        let Some(entries) = subs_guard.by_path.get_mut(&anc_key) else {
                            continue;
                        };
                        for entry in entries.iter_mut() {
                            if let Some(rel) = entry.filter.matches_and_rel(&cleaned) {
                                if rel.is_empty() {
                                    if change_type == FILE_CHANGE_DELETED {
                                        entry.deleted_emitted = true;
                                        if entry.filter.watched_is_dir
                                            && path_lock_key(&entry.root_path) == anc_key
                                        {
                                            wake_monitor = true;
                                        }
                                    } else if change_type == FILE_CHANGE_ADDED {
                                        entry.deleted_emitted = false;
                                    }
                                }
                                if !entry.filter.accepts_change_type(change_type) {
                                    continue;
                                }
                                // Con la ruta que pidio el cliente: la real no coincide si la carpeta es un enlace.
                                let reported = if rel.is_empty() {
                                    entry.requested_path.clone()
                                } else {
                                    entry.requested_path.join(rel)
                                };
                                let c_id = entry.filter.correlation_id;
                                if seen.insert((change_type, path_lock_key(&reported), c_id)) {
                                    collected.push((change_type, reported, c_id));
                                }
                            }
                        }
                    }
                }
                if has_waiting && change_type == FILE_CHANGE_ADDED {
                    let ev_key = path_lock_key(&cleaned);
                    for w in subs_guard.waiting.values_mut() {
                        if w.match_keys.iter().any(|k| k == &ev_key) {
                            let c_id = w.request.correlation_id;
                            let rep_key = path_lock_key(&w.request.path);
                            if accepts_change_type(w.request.event_filter, FILE_CHANGE_ADDED)
                                && seen.insert((FILE_CHANGE_ADDED, rep_key, c_id))
                            {
                                collected.push((
                                    FILE_CHANGE_ADDED,
                                    w.request.path.clone(),
                                    c_id,
                                ));
                            }
                            w.added_emitted = true;
                            wake_monitor = true;
                        }
                    }
                }
            }
        }
    }
    if !collected.is_empty() {
        let (lock, cvar) = pending;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            for (change_type, reported, c_id) in collected {
                state.push(change_type, reported, c_id);
            }
            cvar.notify_one();
        }
    }
    if wake_monitor {
        let (lock, cvar) = monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            state.wakeup = true;
            state.has_items = true;
            cvar.notify_one();
        }
    }
}

pub(super) fn start_watcher(
    subs: Arc<Mutex<Subs>>,
    pending: Arc<(Mutex<PendingChanges>, Condvar)>,
    monitor: Arc<(Mutex<MonitorState>, Condvar)>,
) -> Result<RecommendedWatcher, IpcError> {
    notify::recommended_watcher(move |res: notify::Result<Event>| {
        dispatch_notify_event(res, &subs, &pending, &monitor);
    })
    .map_err(|e| fs_error(FsErrorCode::Unknown, e.to_string()))
}

struct RootSnap {
    key: String,
    path: PathBuf,
    identity: Option<(u64, u64)>,
    attached: bool,
}

struct WaitingSnap {
    req_id: String,
    path: PathBuf,
    added_emitted: bool,
}

/// Una ruta que se esperaba y ya existe.
struct Found {
    req_id: String,
    path: PathBuf,
    is_dir: bool,
    canonical: PathBuf,
}

struct SubEntrySnapshot {
    req_id: String,
    requested_path: PathBuf,
    filter: WatchFilterConfig,
}

fn rescan_affects_entry(rescan_paths: &[PathBuf], entry: &SubEntry) -> bool {
    rescan_paths.iter().any(|rp| {
        let cleaned = strip_verbatim_prefix(rp);
        path_lock_key(&cleaned) == path_lock_key(&entry.root_path)
            || path_lock_key(&cleaned) == path_lock_key(&entry.requested_path)
            || is_ancestor_path(&cleaned, &entry.root_path)
            || (entry.filter.recursive && is_ancestor_path(&entry.root_path, &cleaned))
    })
}

fn run_watch_monitor(
    session_weak: Weak<WatchSession>,
    monitor: Arc<(Mutex<MonitorState>, Condvar)>,
) {
    loop {
        let (generation, rescan_all, rescan_paths) = {
            let (lock, cvar) = &*monitor;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.stopped {
                    return;
                }
                if state.rescan_all || !state.rescan_paths.is_empty() {
                    let until = Instant::now() + RESCAN_COALESCE_WINDOW;
                    while !state.stopped {
                        let rem = until.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (g, res) = cvar
                            .wait_timeout(state, rem)
                            .unwrap_or_else(|e| e.into_inner());
                        state = g;
                        if res.timed_out() {
                            break;
                        }
                    }
                    if state.stopped {
                        return;
                    }
                    let all = std::mem::take(&mut state.rescan_all);
                    let paths = std::mem::take(&mut state.rescan_paths);
                    state.wakeup = false;
                    break (state.generation, all, paths);
                }
                if state.wakeup {
                    state.wakeup = false;
                    break (state.generation, false, Vec::new());
                }
                if !state.has_items {
                    state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                } else {
                    let (g, res) = cvar
                        .wait_timeout(state, WATCH_MONITOR_INTERVAL)
                        .unwrap_or_else(|e| e.into_inner());
                    state = g;
                    if res.timed_out() {
                        break (state.generation, false, Vec::new());
                    }
                }
            }
        };

        let Some(sess) = session_weak.upgrade() else {
            return;
        };
        if rescan_all || !rescan_paths.is_empty() {
            sess.run_rescan_pass(rescan_all, &rescan_paths);
        }
        let still_has_items = sess.poll_roots_and_waiting();
        let (lock, _) = &*monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation == generation && !state.wakeup && !state.rescan_all && state.rescan_paths.is_empty() {
            state.has_items = still_has_items;
        }
    }
}

pub(super) struct WatchSession {
    pub(super) watcher_ctl: Mutex<WatcherCtl>,
    pub(super) subs: Arc<Mutex<Subs>>,
    pub(super) pending: Arc<(Mutex<PendingChanges>, Condvar)>,
    pub(super) monitor: Arc<(Mutex<MonitorState>, Condvar)>,
    coalescer_thread: Mutex<Option<JoinHandle<()>>>,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
    #[cfg(test)]
    rescan_passes: AtomicUsize,
}

impl WatchSession {
    pub(super) fn new(
        session_id: String,
        sink: EventSink,
        sessions: Arc<Mutex<HashMap<String, Arc<WatchSession>>>>,
    ) -> Result<Arc<Self>, IpcError> {
        let pending = Arc::new((Mutex::new(PendingChanges::new()), Condvar::new()));
        let monitor = Arc::new((Mutex::new(MonitorState::default()), Condvar::new()));
        let session = Arc::new(Self {
            watcher_ctl: Mutex::new(WatcherCtl {
                stopped: false,
                watcher: None,
                roots: BTreeMap::new(),
            }),
            subs: Arc::new(Mutex::new(Subs::default())),
            pending: Arc::clone(&pending),
            monitor,
            coalescer_thread: Mutex::new(None),
            monitor_thread: Mutex::new(None),
            #[cfg(test)]
            rescan_passes: AtomicUsize::new(0),
        });

        let session_weak = Arc::downgrade(&session);
        let thread_pending = Arc::clone(&pending);
        let handle = thread::Builder::new()
            .name("fs-watch-coalescer".to_string())
            .spawn(move || {
                let (lock, cvar) = &*thread_pending;
                loop {
                    let batch = {
                        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while !state.stopped && state.index.is_empty() {
                            state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                        if state.stopped {
                            break;
                        }
                        loop {
                            if state.stopped {
                                break;
                            }
                            let Some(start) = state.first_event_at else {
                                break;
                            };
                            let elapsed = start.elapsed();
                            if elapsed >= WATCH_COALESCE_WINDOW {
                                break;
                            }
                            let remaining = WATCH_COALESCE_WINDOW - elapsed;
                            let (guard, timeout_res) = cvar
                                .wait_timeout(state, remaining)
                                .unwrap_or_else(|e| e.into_inner());
                            state = guard;
                            if timeout_res.timed_out() {
                                break;
                            }
                        }
                        if state.stopped {
                            break;
                        }
                        state.drain()
                    };

                    if batch.is_empty() {
                        continue;
                    }

                    let json_events: Vec<JsonValue> = batch
                        .into_iter()
                        .map(|ev| {
                            let mut obj = JsonMap::new();
                            obj.insert("type".to_string(), json!(ev.change_type));
                            obj.insert("resource".to_string(), fs_path_to_uri_json(&ev.path));
                            if let Some(cid) = ev.c_id {
                                obj.insert("cId".to_string(), json!(cid));
                            }
                            JsonValue::Object(obj)
                        })
                        .collect();

                    if !sink(Value::Json(JsonValue::Array(json_events))) {
                        // El cliente cerró la conexión: limpiar la sesión completa.
                        if let Some(sess) = session_weak.upgrade() {
                            let mut map = sessions.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(current) = map.get(&session_id) {
                                if Arc::ptr_eq(current, &sess) {
                                    map.remove(&session_id);
                                }
                            }
                            drop(map);
                            sess.stop_watchers_and_queue();
                        }
                        break;
                    }
                }
            })
            .map_err(to_fs_error)?;
        *session
            .coalescer_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);

        Ok(session)
    }

    /// Empieza a vigilar algo que existe. Devuelve la carpeta que ocupaba antes esa peticion, y si ya se habia avisado de que existe.
    pub(super) fn attach(&self, ctl: &mut WatcherCtl, request: WatchRequest, watched_is_dir: bool, canonical: PathBuf) -> Result<(Option<PathBuf>, bool), IpcError> {
        if ctl.watcher.is_none() {
            ctl.watcher = Some(start_watcher(
                Arc::clone(&self.subs),
                Arc::clone(&self.pending),
                Arc::clone(&self.monitor),
            )?);
        }
        let key = path_lock_key(&canonical);
        let filter = WatchFilterConfig {
            watched_norm: normalize_path_for_comparison(&canonical),
            watched_is_dir,
            recursive: request.recursive && watched_is_dir,
            excludes: request.excludes,
            correlation_id: request.correlation_id,
            event_filter: request.event_filter,
        };
        // Un archivo se vigila desde su carpeta, como ya hace notify en Windows: con dos vigilantes
        // sobre la misma carpeta cada cambio llegaria dos veces.
        let root_path = match canonical.parent() {
            Some(parent) if !watched_is_dir => parent.to_path_buf(),
            _ => canonical,
        };
        ctl.acquire_root(&root_path, filter.recursive)?;

        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        let announced = subs.waiting.get(&request.req_id).is_some_and(|w| w.added_emitted);
        let old_root = subs.insert_replacing(
            key,
            SubEntry {
                req_id: request.req_id,
                filter,
                requested_path: request.path,
                root_path,
                requested_recursive: request.recursive,
                deleted_emitted: false,
            },
        );
        Ok((old_root, announced))
    }

    pub(super) fn ensure_monitor_started(session: &Arc<Self>) {
        let mut guard = session
            .monitor_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        if session
            .monitor
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopped
        {
            return;
        }
        let session_weak = Arc::downgrade(session);
        let monitor = Arc::clone(&session.monitor);
        match thread::Builder::new()
            .name("fs-watch-monitor".to_string())
            .spawn(move || run_watch_monitor(session_weak, monitor))
        {
            Ok(h) => *guard = Some(h),
            Err(error) => eprintln!("[workbench] vigilante de archivos: {error}"),
        }
    }

    pub(super) fn wake_monitor_items(&self) {
        let (lock, cvar) = &*self.monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return;
        }
        let was_idle = !state.has_items;
        state.has_items = true;
        state.generation = state.generation.wrapping_add(1);
        if was_idle {
            cvar.notify_one();
        }
    }

    #[cfg(test)]
    pub(super) fn handle_notify_event(&self, res: notify::Result<Event>) {
        dispatch_notify_event(res, &self.subs, &self.pending, &self.monitor);
    }

    fn run_rescan_pass(&self, rescan_all: bool, rescan_paths: &[PathBuf]) {
        #[cfg(test)]
        self.rescan_passes.fetch_add(1, Ordering::SeqCst);

        let entries: Vec<SubEntrySnapshot> = {
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            if subs.by_path.is_empty() {
                return;
            }
            subs.by_path
                .values()
                .flat_map(|list| list.iter())
                .filter(|entry| {
                    entry.filter.accepts_change_type(FILE_CHANGE_UPDATED)
                        && (rescan_all || rescan_affects_entry(rescan_paths, entry))
                })
                .map(|entry| SubEntrySnapshot {
                    req_id: entry.req_id.clone(),
                    requested_path: entry.requested_path.clone(),
                    filter: entry.filter.clone(),
                })
                .collect()
        };
        if entries.is_empty() {
            return;
        }

        let mut collected: Vec<(String, PathBuf, Option<i64>)> = Vec::new();
        for entry in entries {
            let Ok(meta) = fs::metadata(&entry.requested_path) else {
                continue;
            };
            let c_id = entry.filter.correlation_id;
            let mut emitted_for_req = 0usize;
            collected.push((entry.req_id.clone(), entry.requested_path.clone(), c_id));
            emitted_for_req += 1;

            if entry.filter.watched_is_dir && meta.is_dir() && emitted_for_req < RESCAN_MAX_PER_REQUEST {
                if let Ok(read_dir) = fs::read_dir(&entry.requested_path) {
                    for item in read_dir {
                        if emitted_for_req >= RESCAN_MAX_PER_REQUEST {
                            break;
                        }
                        let Ok(dir_entry) = item else {
                            continue;
                        };
                        let name = dir_entry.file_name();
                        let name_lossy = name.to_string_lossy();
                        if entry.filter.excludes_direct_child(&name_lossy) {
                            continue;
                        }
                        collected.push((
                            entry.req_id.clone(),
                            entry.requested_path.join(&name),
                            c_id,
                        ));
                        emitted_for_req += 1;
                    }
                }
            }
        }
        if collected.is_empty() {
            return;
        }

        let active_ids: HashSet<String> = {
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            subs.by_req.keys().cloned().collect()
        };
        let (lock, cvar) = &*self.pending;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return;
        }
        let mut pushed = false;
        for (req_id, path, c_id) in collected {
            if active_ids.contains(&req_id) {
                state.push(FILE_CHANGE_UPDATED, path, c_id);
                pushed = true;
            }
        }
        if pushed {
            cvar.notify_one();
        }
    }

    fn poll_roots_and_waiting(&self) -> bool {
        let (roots_snap, waiting_snap) = {
            let ctl = self.watcher_ctl.lock().unwrap_or_else(|e| e.into_inner());
            if ctl.stopped {
                return false;
            }
            let r_snap: Vec<RootSnap> = ctl
                .roots
                .iter()
                .map(|(k, r)| RootSnap {
                    key: k.clone(),
                    path: r.path.clone(),
                    identity: r.identity,
                    attached: r.attached,
                })
                .collect();
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            let w_snap: Vec<WaitingSnap> = subs
                .waiting
                .values()
                .map(|w| WaitingSnap {
                    req_id: w.request.req_id.clone(),
                    path: w.request.path.clone(),
                    added_emitted: w.added_emitted,
                })
                .collect();
            (r_snap, w_snap)
        };

        if roots_snap.is_empty() && waiting_snap.is_empty() {
            return false;
        }

        let root_probes: Vec<(RootSnap, PathProbe)> = roots_snap
            .into_iter()
            .map(|snap| {
                let probe = probe_path_identity(&snap.path);
                (snap, probe)
            })
            .collect();

        let mut waiting_found: Vec<Found> = Vec::new();
        let mut waiting_missing_reset: Vec<String> = Vec::new();
        for w in waiting_snap {
            match fs::metadata(&w.path) {
                Ok(meta) => waiting_found.push(Found {
                    req_id: w.req_id,
                    is_dir: meta.is_dir(),
                    canonical: canonicalize_stripped(&w.path),
                    path: w.path,
                }),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    if w.added_emitted {
                        waiting_missing_reset.push(w.req_id);
                    }
                }
                Err(_) => {}
            }
        }

        let has_root_changes = root_probes.iter().any(|(snap, probe)| match probe {
            PathProbe::Missing => true,
            PathProbe::Present(new_id) => {
                !snap.attached || (new_id.is_some() && *new_id != snap.identity)
            }
            PathProbe::Error => false,
        });

        if !has_root_changes && waiting_found.is_empty() && waiting_missing_reset.is_empty() {
            return true;
        }

        waiting_found.sort_by_key(|found| found.path.as_os_str().len());
        let mut events_to_emit: Vec<(i32, PathBuf, Option<i64>)> = Vec::new();

        let still_has_items = {
            let mut ctl = self.watcher_ctl.lock().unwrap_or_else(|e| e.into_inner());
            if ctl.stopped {
                return false;
            }

            if !waiting_missing_reset.is_empty() {
                let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                for req_id in waiting_missing_reset {
                    if let Some(w) = subs.waiting.get_mut(&req_id) {
                        w.added_emitted = false;
                    }
                }
            }

            self.reconcile_roots(&mut ctl, root_probes, &mut events_to_emit);
            self.promote_waiting(&mut ctl, waiting_found, &mut events_to_emit);

            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            !ctl.roots.is_empty() || !subs.waiting.is_empty()
        };

        if !events_to_emit.is_empty() {
            let (lock, cvar) = &*self.pending;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !state.stopped {
                for (change_type, path, c_id) in events_to_emit {
                    state.push(change_type, path, c_id);
                }
                cvar.notify_one();
            }
        }

        still_has_items
    }

    /// Suelta las carpetas que ya no existen y vuelve a enganchar las que se borraron y han vuelto.
    fn reconcile_roots(&self, ctl: &mut WatcherCtl, probes: Vec<(RootSnap, PathProbe)>, events: &mut Vec<(i32, PathBuf, Option<i64>)>) {
        for (snap, probe) in probes {
            // Pudo cambiar a recursiva desde que se miro el disco: vale lo de ahora.
            let Some(recursive) = ctl.roots.get(&snap.key).map(|r| r.recursive) else {
                continue;
            };
            let reattach_id = match probe {
                PathProbe::Missing => match probe_path_identity(&snap.path) {
                    PathProbe::Missing => {
                        if let Some(removed) = ctl.roots.remove(&snap.key) {
                            if let Some(w) = ctl.watcher.as_mut() {
                                let _ = w.unwatch(&removed.path);
                            }
                            let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                            subs.move_root_entries_to_waiting(
                                &snap.key,
                                &removed.path,
                                removed.recursive,
                                events,
                            );
                        }
                        None
                    }
                    PathProbe::Present(new_id) => Some(new_id),
                    PathProbe::Error => None,
                },
                PathProbe::Present(new_id) => Some(new_id),
                PathProbe::Error => None,
            };

            if let Some(new_id) = reattach_id {
                let needs_reattach = !snap.attached
                    || (new_id.is_some() && new_id != snap.identity);
                if needs_reattach {
                    if let Some(w) = ctl.watcher.as_mut() {
                        let _ = w.unwatch(&snap.path);
                    }
                    if ctl.watch_native(&snap.path, recursive).is_ok() {
                        if let Some(r) = ctl.roots.get_mut(&snap.key) {
                            r.identity = new_id;
                            r.attached = true;
                        }
                        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                        for entries in subs.by_path.values_mut() {
                            for entry in entries.iter_mut() {
                                if root_owns_entry(
                                    &snap.key,
                                    &snap.path,
                                    recursive,
                                    entry,
                                ) && entry.deleted_emitted
                                    && ((entry.filter.watched_is_dir
                                        && path_lock_key(&entry.root_path) == snap.key)
                                        || fs::metadata(&entry.requested_path).is_ok())
                                {
                                    entry.deleted_emitted = false;
                                    if entry.filter.accepts_change_type(FILE_CHANGE_ADDED) {
                                        events.push((
                                            FILE_CHANGE_ADDED,
                                            entry.requested_path.clone(),
                                            entry.filter.correlation_id,
                                        ));
                                    }
                                }
                            }
                        }
                    } else if let Some(r) = ctl.roots.get_mut(&snap.key) {
                        r.attached = false;
                        r.identity = None;
                    }
                }
            }
        }
    }

    /// Empieza a vigilar las rutas que se esperaban y ya existen.
    fn promote_waiting(&self, ctl: &mut WatcherCtl, waiting_found: Vec<Found>, events: &mut Vec<(i32, PathBuf, Option<i64>)>) {
        for found in waiting_found {
            let request = {
                let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                subs.waiting
                    .get(&found.req_id)
                    .map(|w| w.request.clone())
                    .filter(|request| path_lock_key(&request.path) == path_lock_key(&found.path))
            };
            let Some(request) = request else {
                continue;
            };
            let Ok((_, announced)) = self.attach(ctl, request.clone(), found.is_dir, found.canonical) else {
                continue;
            };
            if !announced && accepts_change_type(request.event_filter, FILE_CHANGE_ADDED) {
                events.push((FILE_CHANGE_ADDED, request.path, request.correlation_id));
            }
        }
    }

    fn stop_watchers_and_queue(&self) {
        {
            let (lock, cvar) = &*self.pending;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            state.drain();
            cvar.notify_all();
        }
        {
            let (lock, cvar) = &*self.monitor;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            cvar.notify_all();
        }
        // Soltar el vigilante fuera de subs y pending para evitar interbloqueos con el hilo de notify.
        let watcher = {
            let mut ctl = self.watcher_ctl.lock().unwrap_or_else(|e| e.into_inner());
            ctl.stopped = true;
            ctl.roots.clear();
            ctl.watcher.take()
        };
        {
            let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            subs.clear();
        }
        drop(watcher);
    }

    #[cfg(test)]
    pub(super) fn root_count(&self) -> usize {
        self.watcher_ctl
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .roots
            .len()
    }

    #[cfg(test)]
    pub(super) fn waiting_count(&self) -> usize {
        self.subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .waiting
            .len()
    }

    #[cfg(test)]
    pub(super) fn rescan_pass_count(&self) -> usize {
        self.rescan_passes.load(Ordering::SeqCst)
    }

    pub(super) fn shutdown(&self) {
        self.stop_watchers_and_queue();
        let handle = self
            .coalescer_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = handle {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
        let monitor_handle = self
            .monitor_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = monitor_handle {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
    }
}
