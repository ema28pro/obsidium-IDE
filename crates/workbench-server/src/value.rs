//! Valores del IPC de VS Code (`serialize`/`deserialize` de `ipc.ts`).

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    String(String),
    /// `Uint8Array` nativo.
    Buffer(Vec<u8>),
    /// `VSBuffer`.
    VsBuffer(Vec<u8>),
    Array(Vec<Value>),
    /// Entero de 32 bits (VQL).
    Int(i32),
    /// Todo lo demas viaja como JSON: objetos, null, booleanos, decimales.
    Json(serde_json::Value),
}
