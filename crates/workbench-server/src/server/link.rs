//! Escritura en el socket y reenvio de lo que no llego.

use super::*;

/// Limite para escrituras en un socket TCP colgado a medias.
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);

/// Escribe en orden en un socket TCP desde un hilo propio, con plazo para no colgarse.
pub(crate) struct WsWriter {
    tx: Mutex<Option<Sender<Vec<u8>>>>,
    pub(super) stream: Mutex<Option<TcpStream>>,
}

impl WsWriter {
    pub(crate) fn new(mut stream: TcpStream) -> Self {
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let handle = stream.try_clone().ok();
        let (tx, queue) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in queue {
                if let Err(error) = stream.write_all(&bytes) {
                    if !matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                    ) {
                        eprintln!("[workbench] cierre por error de escritura: {error}");
                    }
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
        });
        Self { tx: Mutex::new(Some(tx)), stream: Mutex::new(handle) }
    }

    pub(crate) fn send_raw(&self, bytes: Vec<u8>) -> bool {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|out| out.send(bytes).is_ok())
    }

    pub(crate) fn send_binary(&self, payload: &[u8]) -> bool {
        let guard = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        let Some(out) = guard.as_ref() else { return false };
        for frame in ws::binary_frames(payload) {
            if out.send(frame).is_err() {
                return false;
            }
        }
        true
    }

    /// Cierre ordenado: deja salir lo ya encolado antes de cerrar el socket.
    pub(crate) fn close(&self) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    /// Cierre inmediato: despierta al lector/escritor del socket viejo al reconectar.
    pub(crate) fn abort(&self) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(stream) = self.stream.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

struct LinkInner {
    protocol: Protocol,
    writer: Option<Arc<WsWriter>>,
    disposed: bool,
    last_keepalive: Instant,
}

/// Protege `Protocol` y el `WsWriter` activo con un unico candado para preservar el orden de ids.
pub(crate) struct Link {
    inner: Mutex<LinkInner>,
}

impl Link {
    pub(super) fn new(writer: Arc<WsWriter>) -> Self {
        Self {
            inner: Mutex::new(LinkInner {
                protocol: Protocol::new(),
                writer: Some(writer),
                disposed: false,
                last_keepalive: Instant::now(),
            }),
        }
    }

    pub(super) fn receive(&self, data: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let messages = inner.protocol.accept(data)?;
        let replay_req = inner.protocol.take_replay_request();
        let replay = inner.protocol.take_replay();
        let ack = inner.protocol.take_ack();
        if let Some(writer) = &inner.writer {
            if let Some(frame) = replay_req {
                let _ = writer.send_binary(&frame);
            }
            if let Some(frame) = replay {
                let _ = writer.send_binary(&frame);
            }
            if let Some(frame) = ack {
                let _ = writer.send_binary(&frame);
            }
        }
        Ok(messages)
    }

    pub(super) fn message(&self, header: &Value, body: &Value) -> bool {
        let mut bytes = Vec::new();
        encode(header, &mut bytes);
        encode(body, &mut bytes);
        // Con el candado tomado: el orden de los ids debe ser el de envio.
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let inner = &mut *guard;
        if inner.disposed {
            return false;
        }
        let ready = !inner.protocol.is_reconnecting() && !inner.protocol.is_paused();
        let frame = inner.protocol.queue_regular(&bytes);
        if let Some(writer) = inner.writer.as_ref().filter(|_| ready) {
            let _ = writer.send_binary(frame);
        }
        // Mientras la sesion siga viva, el mensaje queda guardado para reenviarse al reconectar.
        true
    }

    pub(super) fn send_keepalive_if_due(&self, interval: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.disposed || inner.protocol.is_reconnecting() || inner.last_keepalive.elapsed() < interval {
            return;
        }
        let Some(writer) = inner.writer.clone() else { return };
        inner.last_keepalive = Instant::now();
        let frame = inner.protocol.keep_alive();
        let _ = writer.send_binary(&frame);
    }

    pub(super) fn detach_writer(&self, expected: &Arc<WsWriter>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.writer.as_ref().is_some_and(|w| Arc::ptr_eq(w, expected)) {
            if let Some(old) = inner.writer.take() {
                old.close();
            }
        }
    }

    pub(super) fn reconnect(&self, new_writer: Arc<WsWriter>, initial_chunk: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.disposed {
            return Err(DecodeError("session disposed"));
        }
        if let Some(old) = inner.writer.replace(new_writer.clone()) {
            old.abort();
        }
        let messages = inner.protocol.begin_accept_reconnection(initial_chunk)?;
        let flush = inner.protocol.end_accept_reconnection();
        let replay_req = inner.protocol.take_replay_request();
        inner.last_keepalive = Instant::now();
        let _ = new_writer.send_binary(&flush);
        if let Some(frame) = replay_req {
            let _ = new_writer.send_binary(&frame);
        }
        Ok(messages)
    }

    pub(super) fn dispose(&self, send_disconnect: bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.disposed {
            return;
        }
        inner.disposed = true;
        if let Some(writer) = inner.writer.take() {
            if send_disconnect {
                let _ = writer.send_binary(&inner.protocol.send_disconnect());
            }
            writer.close();
        }
    }
}
