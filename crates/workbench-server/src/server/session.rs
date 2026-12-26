//! Conexion de una ventana, que sobrevive a los cortes.

use super::*;

pub(super) struct ManagementState {
    generation: u64,
    pub(super) disconnected_until: Option<Instant>,
    pub(super) disposed: bool,
}

pub(super) struct ManagementSession {
    pub(super) token: String,
    pub(super) ipc: Arc<Ipc>,
    pub(super) state: Mutex<ManagementState>,
}

impl ManagementSession {
    pub(super) fn new(token: String, writer: Arc<WsWriter>) -> Self {
        let link = Arc::new(Link::new(writer));
        let ipc = Arc::new(Ipc { link, active: Mutex::default() });
        Self {
            token,
            ipc,
            state: Mutex::new(ManagementState { generation: 1, disconnected_until: None, disposed: false }),
        }
    }

    pub(super) fn accept_reconnection(&self, new_writer: Arc<WsWriter>, initial_chunk: &[u8]) -> Option<(u64, Vec<Incoming>)> {
        let generation = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.disposed {
                return None;
            }
            state.generation += 1;
            state.disconnected_until = None;
            state.generation
        };
        let messages = self.ipc.link.reconnect(new_writer, initial_chunk).ok()?;
        Some((generation, messages))
    }

    pub(super) fn on_socket_dropped(&self, writer: &Arc<WsWriter>, generation: u64, grace: Duration) {
        self.ipc.link.detach_writer(writer);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.disposed || state.generation != generation {
            return;
        }
        state.disconnected_until = Some(Instant::now() + grace);
        eprintln!(
            "[workbench] management ({}): socket caido, esperando reconexion {}s",
            short_token(&self.token),
            grace.as_secs()
        );
    }

    pub(super) fn shorten_grace(&self, now: Instant, short_grace: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let shorter = now + short_grace;
        if let Some(deadline) = state.disconnected_until.as_mut().filter(|deadline| shorter < **deadline) {
            *deadline = shorter;
            eprintln!("[workbench] management ({}): espera de reconexion acortada a {}s", short_token(&self.token), short_grace.as_secs());
        }
    }

    pub(super) fn is_grace_expired(&self, now: Instant) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disconnected_until
            .is_some_and(|deadline| now >= deadline)
    }

    pub(super) fn dispose(&self, send_disconnect: bool) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.disposed {
                return;
            }
            state.disposed = true;
            state.disconnected_until = None;
        }
        self.ipc.link.dispose(send_disconnect);
        // Fuera del candado: liberar watchers y listeners del canal.
        let subscriptions: Vec<Subscription> = self
            .ipc
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, sub)| sub)
            .collect();
        drop(subscriptions);
    }
}

pub(super) struct Ipc {
    pub(super) link: Arc<Link>,
    pub(super) active: Mutex<HashMap<i64, Subscription>>,
}

impl Ipc {
    pub(super) fn reply(&self, kind: i32, id: i64, body: &Value) -> bool {
        self.link.message(&Value::Array(vec![Value::Int(kind), Value::Int(id as i32)]), body)
    }

    pub(super) fn fail(&self, id: i64, error: &IpcError) {
        self.reply(202, id, &Value::Json(json!({ "message": error.message, "name": error.name })));
    }
}
