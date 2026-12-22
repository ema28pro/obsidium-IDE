//! Contrato entre el servidor IPC y cada canal (`IServerChannel` de VS Code).

use crate::value::Value;
use std::any::Any;
use std::sync::Arc;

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
}
