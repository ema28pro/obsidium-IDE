//! Contrato entre el servidor IPC y cada canal (`IServerChannel` de VS Code).

use crate::value::Value;
use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Error que viaja como `ResponseType.PromiseError` ({ message, name, stack }).
/// Para archivos, `name` es `"<codigo> (FileSystemError)"`.
#[derive(Debug, Clone, PartialEq)]
pub struct IpcError {
    pub name: String,
    pub message: String,
}

impl IpcError {
    pub fn new(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self { name: name.into(), message: message.into() }
    }
}

/// Emite un evento al cliente. Devuelve `false` si la conexion ya se cerro.
pub type EventSink = Arc<dyn Fn(Value) -> bool + Send + Sync>;

/// Al soltarse, cancela la suscripcion (`EventDispose`).
pub type Subscription = Box<dyn Any + Send>;

pub trait Channel: Send + Sync + 'static {
    /// Puede bloquear: el servidor la ejecuta fuera del hilo de lectura.
    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError>;

    /// No debe bloquear.
    fn listen(&self, event: &str, arg: Value, sink: EventSink) -> Result<Subscription, IpcError>;

    /// Las llamadas con la misma clave se ejecutan de una en una y en orden de llegada.
    fn lane(&self, _command: &str, _arg: &Value) -> Option<i64> {
        None
    }

    /// Lo que la llamada deja abierto. Se suelta cuando la ventana se va, por si no llego a cerrarlo.
    fn held(&self, _command: &str, _reply: &Value) -> Option<Subscription> {
        None
    }
}

/// Trabajos largos que el cliente puede cancelar con el identificador que les puso.
#[derive(Default)]
pub struct Cancellations(Mutex<HashMap<String, Arc<AtomicBool>>>);

impl Cancellations {
    pub fn start(&self, id: &str) -> Running<'_> {
        let cancelled = Arc::<AtomicBool>::default();
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned(), cancelled.clone());
        Running { owner: self, id: id.to_owned(), cancelled }
    }

    pub fn cancel(&self, id: &str) {
        if let Some(cancelled) = self.0.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
            cancelled.store(true, Ordering::Relaxed);
        }
    }
}

pub struct Running<'a> {
    owner: &'a Cancellations,
    id: String,
    cancelled: Arc<AtomicBool>,
}

impl Running<'_> {
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.owner.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// Colas por clave. El hilo de cada una vive solo mientras tiene trabajo.
#[derive(Default)]
pub struct Lanes(Arc<Mutex<HashMap<(String, i64), VecDeque<Job>>>>);

impl Lanes {
    pub fn run(&self, key: (String, i64), job: Job) {
        let mut lanes = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(waiting) = lanes.get_mut(&key) {
            return waiting.push_back(job);
        }
        lanes.insert(key.clone(), VecDeque::from([job]));
        drop(lanes);
        let lanes = self.0.clone();
        std::thread::spawn(move || loop {
            let job = {
                let mut lanes = lanes.lock().unwrap_or_else(|e| e.into_inner());
                match lanes.get_mut(&key).and_then(VecDeque::pop_front) {
                    Some(job) => job,
                    None => {
                        lanes.remove(&key);
                        return;
                    }
                }
            };
            // Un panico no debe dejar la cola atascada.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn lanes_conserva_el_orden_y_no_bloquea_otras_claves() {
        let lanes = Lanes::default();
        let (sender, receiver) = mpsc::channel();
        let (release, blocked) = mpsc::channel::<()>();
        lanes.run(("t".into(), 1), Box::new(move || { let _ = blocked.recv_timeout(Duration::from_secs(10)); }));
        lanes.run(("t".into(), 1), Box::new(|| panic!("fallo a proposito")));
        for i in 0..500 {
            let sender = sender.clone();
            lanes.run(("t".into(), 1), Box::new(move || {
                if i % 50 == 0 { std::thread::sleep(Duration::from_millis(1)); }
                sender.send(i).unwrap();
            }));
        }
        let other = sender.clone();
        lanes.run(("t".into(), 2), Box::new(move || other.send(-1).unwrap()));
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).unwrap(), -1);
        release.send(()).unwrap();
        let got = (0..500).map(|_| receiver.recv_timeout(Duration::from_secs(5)).unwrap()).collect::<Vec<_>>();
        assert_eq!(got, (0..500).collect::<Vec<_>>());
    }
}
