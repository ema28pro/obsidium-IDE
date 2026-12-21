//! `lsp-core` — cliente LSP en Rust puro (JSON-RPC sobre stdio, sin tokio).
//!
//! Lanza servidores de lenguaje (rust-analyzer, pyright, marksman…) como
//! procesos hijos, habla el protocolo LSP 3.x por sus stdin/stdout con el
//! framing `Content-Length: N\r\n\r\n`, y expone una API bloqueante y
//! thread-safe (`LspClient: Send + Sync`) pensada para los comandos de Tauri
//! (que la invocan desde `spawn_blocking`).
//!
//! Arquitectura:
//! - **Hilo escritor**: saca mensajes de un `mpsc::channel` y los escribe en
//!   el stdin del hijo. `LspClient::request`/`notify` solo encolan bytes.
//! - **Hilo lector**: acumula stdout en un buffer, extrae mensajes completos
//!   (`extract_message`) y los despacha: respuestas a peticiones propias por
//!   canales `mpsc::SyncSender` registrados en `pending`, solicitudes del
//!   servidor (se responden con `null` / `configuration` con `null`s) y
//!   notificaciones (`publishDiagnostics` → handler, resto → `ServerLog`).
//! - **Hilo de stderr**: cada línea se reenvía como `LspNotification::ServerLog`.
//!
//! Plan de la fase 2b (host de extensiones VSIX) vive en `ExtensionHost`.

pub use lsp_types;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use lsp_types::Url;
use serde_json::{json, Value};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Timeout del handshake `initialize` (algunos servidores tardan en arrancar).
const INIT_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout de las peticiones normales (completion, hover, shutdown…).
const REQ_TIMEOUT: Duration = Duration::from_secs(5);
/// Timeout "mejor esfuerzo" del shutdown implícito al soltar el cliente.
const DROP_TIMEOUT: Duration = Duration::from_millis(200);

/// Descriptor de un servidor de lenguaje asociado a uno o más tipos de archivo.
#[derive(Debug, Clone)]
pub struct ServerDescriptor {
    pub id: String,
    pub languages: Vec<String>,
    pub command: String,
    pub args: Vec<String>,
}

/// Eventos que el servidor envía hacia la aplicación.
#[derive(Debug)]
pub enum LspNotification {
    /// Diagnósticos publicados para una ruta absoluta del vault.
    Diagnostics {
        path: String,
        diagnostics: Vec<lsp_types::Diagnostic>,
    },
    /// Cualquier otra cosa: método de la notificación o línea de stderr.
    ServerLog(String),
}

/// Callback que recibe las notificaciones del servidor.
pub type NotificationHandler = Box<dyn Fn(LspNotification) + Send>;

/// Convierte una ruta absoluta a una URI `file://` (en Windows: `file:///C:/...`).
///
/// Usa `Url::from_file_path`; si falla (ruta relativa o con formato raro),
/// construye la URI manualmente con percent-encoding. Nunca entra en pánico.
pub fn file_url(path: &Path) -> Url {
    if let Ok(url) = Url::from_file_path(path) {
        return url;
    }
    // Ruta relativa o inusual: fallback manual, best-effort.
    // Normalizamos separadores y codificamos todo lo que no sea URL-safe.
    let text = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::from("file:///");
    for byte in text.as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    match Url::parse(&encoded) {
        Ok(url) => url,
        // Inalcanzable en la práctica: "file:///" es una URI estáticamente
        // válida; el expect documenta la invariant.
        Err(_) => Url::parse("file:///").expect("la URI file:/// es válida por construcción"),
    }
}

/// Comprueba si un ejecutable está disponible: busca `command` en el PATH
/// (con `.exe`/`.cmd`/`.bat` en Windows). Sin crates externas.
pub fn is_available(command: &str) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }
    let direct = Path::new(command);
    // Si el comando ya es una ruta (con separador o absoluta), se prueba tal cual.
    if command.contains('/') || command.contains('\\') || direct.is_absolute() {
        return executable_candidates(direct)
            .iter()
            .any(|c| looks_executable(c));
    }
    // Comando suelto: recorrer cada directorio del PATH.
    let Some(path_env) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_env) {
        let base = dir.join(command);
        if executable_candidates(&base).iter().any(|c| looks_executable(c)) {
            return true;
        }
    }
    false
}

/// Comprueba si una ruta es un archivo ejecutable.
#[cfg(windows)]
fn looks_executable(path: &Path) -> bool {
    path.is_file()
}

/// En Unix exigimos el bit de ejecución.
#[cfg(not(windows))]
fn looks_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

/// Variantes de nombre a probar para una ruta de ejecutable.
/// En Windows: tal cual + `.exe`, `.cmd` y `.bat` si no tiene extensión
/// (npm instala shims como `typescript-language-server.cmd`).
fn executable_candidates(base: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = vec![base.to_path_buf()];
        if base.extension().is_none() {
            for ext in ["exe", "cmd", "bat"] {
                let mut with_ext = base.as_os_str().to_os_string();
                with_ext.push(format!(".{ext}"));
                candidates.push(PathBuf::from(with_ext));
            }
        }
        candidates
    }
    #[cfg(not(windows))]
    {
        vec![base.to_path_buf()]
    }
}

// ---------------------------------------------------------------------------
// Internos: estado compartido y hilos
// ---------------------------------------------------------------------------

/// Estado compartido entre el `LspClient` y los hilos lector/escritor.
struct Inner {
    /// Raíz del workspace pasada en `spawn` (para `initialize`).
    root: PathBuf,
    /// El stdin del hijo se saca de aquí al hacer shutdown/drop para cerrarlo.
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    /// Peticiones propias en vuelo: id → canal donde llega la respuesta.
    pending: Mutex<HashMap<i64, SyncSender<Result<Value, String>>>>,
    /// Id incremental para las peticiones salientes.
    next_id: AtomicI64,
    /// Canal hacia el hilo escritor (bytes ya enmarcados).
    outbox: Sender<Vec<u8>>,
}

/// Envoltorio `Send + Sync` para el handler: `Box<dyn Fn + Send>` no es `Sync`,
/// pero lo comparten el hilo lector y el hilo de stderr.
struct SharedHandler(Mutex<Box<dyn Fn(LspNotification) + Send>>);

impl SharedHandler {
    fn call(&self, notification: LspNotification) {
        // Si otro hilo entró en pánico mientras sostenía el lock, seguimos.
        let handler = lock(&self.0);
        handler(notification);
    }
}

/// Bloquea un `Mutex` tolerando el envenenamiento por pánico en otros hilos.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Cliente LSP bloqueante y thread-safe (`Send + Sync`).
pub struct LspClient {
    inner: Arc<Inner>,
}

impl LspClient {
    /// Lanza el servidor de lenguaje y arma los hilos de E/S.
    ///
    /// No bloquea: el handshake se hace aparte con [`LspClient::initialize`].
    pub fn spawn(
        desc: &ServerDescriptor,
        root: &Path,
        on_notification: NotificationHandler,
    ) -> Result<Self, String> {
        let mut child = Command::new(&desc.command)
            .args(&desc.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "no se pudo lanzar el servidor '{}' (id {}): {e}",
                    desc.command, desc.id
                )
            })?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "stdout del servidor no disponible".to_string())?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "stdin del servidor no disponible".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "stderr del servidor no disponible".to_string())?;

        let (outbox_tx, outbox_rx) = channel::<Vec<u8>>();
        let inner = Arc::new(Inner {
            root: root.to_path_buf(),
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(child)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            outbox: outbox_tx,
        });

        let handler = Arc::new(SharedHandler(Mutex::new(on_notification)));

        // Hilo escritor: consume el canal y escribe en el stdin del hijo.
        std::thread::spawn({
            let inner = inner.clone();
            move || writer_loop(outbox_rx, inner)
        });

        // Hilo lector: parsea stdout y despacha respuestas y notificaciones.
        std::thread::spawn({
            let inner = inner.clone();
            let handler = handler.clone();
            move || reader_loop(stdout, inner, handler)
        });

        // Hilo de stderr: cada línea se reenvía como ServerLog.
        std::thread::spawn(move || stderr_loop(stderr, handler));

        Ok(LspClient { inner })
    }

    /// Handshake `initialize` → `initialized`. Bloqueante (hasta 30 s).
    pub fn initialize(&self) -> Result<(), String> {
        let params = build_initialize_params(&self.inner.root);
        self.request("initialize", to_params(&params)?, INIT_TIMEOUT)?;
        self.notify("initialized", json!({}))?;
        Ok(())
    }

    /// Notifica la apertura de un documento (texto completo, versión 1).
    pub fn did_open(&self, path: &Path, language_id: &str, text: &str) -> Result<(), String> {
        let params = lsp_types::DidOpenTextDocumentParams {
            text_document: lsp_types::TextDocumentItem {
                uri: file_url(path),
                language_id: language_id.to_string(),
                version: 1,
                text: text.to_string(),
            },
        };
        self.notify("textDocument/didOpen", to_params(&params)?)
    }

    /// Notifica un cambio con el texto completo (sync tipo Full).
    pub fn did_change(&self, path: &Path, text: &str, version: i32) -> Result<(), String> {
        let params = lsp_types::DidChangeTextDocumentParams {
            text_document: lsp_types::VersionedTextDocumentIdentifier {
                uri: file_url(path),
                version,
            },
            content_changes: vec![lsp_types::TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.to_string(),
            }],
        };
        self.notify("textDocument/didChange", to_params(&params)?)
    }

    /// Notifica que el documento se guardó en disco (sin el texto; los
    /// servidores que lo necesiten ya lo recibieron por `didChange`).
    pub fn did_save(&self, path: &Path) -> Result<(), String> {
        let params = lsp_types::DidSaveTextDocumentParams {
            text_document: lsp_types::TextDocumentIdentifier {
                uri: file_url(path),
            },
            text: None,
        };
        self.notify("textDocument/didSave", to_params(&params)?)
    }

    /// Notifica que el documento se cerró en el editor.
    pub fn did_close(&self, path: &Path) -> Result<(), String> {
        let params = lsp_types::DidCloseTextDocumentParams {
            text_document: lsp_types::TextDocumentIdentifier {
                uri: file_url(path),
            },
        };
        self.notify("textDocument/didClose", to_params(&params)?)
    }

    /// Pide autocompletado en una posición y normaliza la respuesta a items.
    pub fn completion(
        &self,
        path: &Path,
        line: u32,
        character: u32,
    ) -> Result<Vec<lsp_types::CompletionItem>, String> {
        let result = self.request("textDocument/completion", position_params(path, line, character)?, REQ_TIMEOUT)?;
        if result.is_null() {
            return Ok(Vec::new());
        }
        let response: lsp_types::CompletionResponse = serde_json::from_value(result)
            .map_err(|e| format!("respuesta de completion no válida: {e}"))?;
        Ok(match response {
            lsp_types::CompletionResponse::Array(items) => items,
            lsp_types::CompletionResponse::List(list) => list.items,
        })
    }

    /// Pide hover en una posición (`None` si el servidor no devuelve nada).
    pub fn hover(
        &self,
        path: &Path,
        line: u32,
        character: u32,
    ) -> Result<Option<lsp_types::Hover>, String> {
        let result = self.request("textDocument/hover", position_params(path, line, character)?, REQ_TIMEOUT)?;
        serde_json::from_value(result).map_err(|e| format!("respuesta de hover no válida: {e}"))
    }

    /// Handshake de apagado: `shutdown` (espera respuesta) + `exit`, y mata
    /// al proceso hijo. Es idempotente (si ya está apagado, no reintentar).
    pub fn shutdown(&mut self) -> Result<(), String> {
        let outcome = self.request("shutdown", Value::Null, REQ_TIMEOUT);
        let _ = self.notify("exit", Value::Null);
        self.kill_child();
        outcome.map(|_| ())
    }

    // -- Internos -----------------------------------------------------------

    /// Petición JSON-RPC bloqueante con respuesta registrada en `pending`.
    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = sync_channel::<Result<Value, String>>(1);
        lock(&self.inner.pending).insert(id, tx);

        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if self
            .inner
            .outbox
            .send(encode_message(&message.to_string()).into_bytes())
            .is_err()
        {
            lock(&self.inner.pending).remove(&id);
            return Err(format!(
                "no se pudo enviar '{method}' al servidor: el proceso no está activo"
            ));
        }

        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                lock(&self.inner.pending).remove(&id);
                Err(format!("timeout ({timeout:?}) esperando la respuesta a '{method}'"))
            }
            Err(RecvTimeoutError::Disconnected) => {
                lock(&self.inner.pending).remove(&id);
                Err(format!("el lector se detuvo mientras se esperaba '{method}'"))
            }
        }
    }

    /// Notificación JSON-RPC (sin id, sin respuesta).
    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.inner
            .outbox
            .send(encode_message(&message.to_string()).into_bytes())
            .map_err(|_| {
                format!("no se pudo enviar '{method}' al servidor: el proceso no está activo")
            })
    }

    /// Cierra el stdin y mata al hijo, recogiéndolo para evitar zombis.
    fn kill_child(&self) {
        *lock(&self.inner.stdin) = None; // el hilo escritor vea None y sale
        if let Some(mut child) = lock(&self.inner.child).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        // Mejor esfuerzo: shutdown + exit sin bloquear más de ~200 ms.
        // Si ya se llamó a `shutdown`, el hijo no está y no hay nada que hacer.
        if lock(&self.inner.child).is_some() {
            let _ = self.request("shutdown", Value::Null, DROP_TIMEOUT);
            let _ = self.notify("exit", Value::Null);
        }
        self.kill_child();
    }
}

// ---------------------------------------------------------------------------
// Hilos de E/S
// ---------------------------------------------------------------------------

/// Hilo escritor: escribe en el stdin del hijo los mensajes que llegan por el
/// canal. Sale si el stdin se cierra (shutdown/drop) o si la escritura falla
/// (proceso muerto); a partir de ahí, los envíos fallarán por canal cerrado.
fn writer_loop(rx: Receiver<Vec<u8>>, inner: Arc<Inner>) {
    while let Ok(bytes) = rx.recv() {
        let mut guard = lock(&inner.stdin);
        let Some(stream) = guard.as_mut() else { break };
        if stream.write_all(&bytes).is_err() || stream.flush().is_err() {
            break;
        }
    }
}

/// Hilo lector: acumula stdout, extrae mensajes completos y los despacha.
fn reader_loop(mut stdout: ChildStdout, inner: Arc<Inner>, handler: Arc<SharedHandler>) {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stdout.read(&mut chunk) {
            Ok(0) => break, // EOF: el servidor cerró stdout
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        loop {
            match extract_message(&mut buffer) {
                Ok(Some(body)) => dispatch(&body, &inner, &handler),
                Ok(None) => break, // mensaje incompleto: esperar más bytes
                Err(_) => {
                    // Framing corrupto: descartar el buffer para no atascarnos.
                    buffer.clear();
                    break;
                }
            }
        }
    }
    // El servidor se apagó: liberar las peticiones pendientes con error.
    let pending: Vec<_> = lock(&inner.pending).drain().collect();
    for (_id, tx) in pending {
        let _ = tx.send(Err("el servidor dejó de responder".to_string()));
    }
}

/// Hilo de stderr: cada línea no vacía se reporta como `ServerLog`.
fn stderr_loop(stderr: ChildStderr, handler: Arc<SharedHandler>) {
    for line in BufReader::new(stderr).lines() {
        match line {
            Ok(line) if !line.trim().is_empty() => {
                handler.call(LspNotification::ServerLog(line));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

/// Despacha un mensaje JSON-RPC ya extraído del stream.
fn dispatch(body: &[u8], inner: &Arc<Inner>, handler: &SharedHandler) {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return; // JSON inválido: ignorar en silencio
    };
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).map(str::to_owned);

    match (id, method) {
        // Solicitud servidor→cliente: responder para no estancar al servidor.
        (Some(id), Some(method)) => {
            let result = if method == "workspace/configuration" {
                // Un `null` por cada ítem pedido (LSP permite null en la config).
                let items = message
                    .pointer("/params/items")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(1);
                Value::Array(std::iter::repeat(Value::Null).take(items.max(1)).collect())
            } else {
                Value::Null
            };
            let response = json!({ "jsonrpc": "2.0", "id": id, "result": result });
            let _ = inner.outbox.send(encode_message(&response.to_string()).into_bytes());
        }
        // Respuesta a una petición nuestra.
        (Some(id), None) => {
            let Some(id) = id.as_i64() else { return };
            let Some(tx) = lock(&inner.pending).remove(&id) else { return };
            let outcome = match message.get("error") {
                Some(error) => Err(format!("el servidor devolvió un error (id {id}): {error}")),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(outcome);
        }
        // Notificación servidor→cliente.
        (None, Some(method)) => handle_notification(&method, message.get("params"), handler),
        _ => {}
    }
}

/// Notificaciones del servidor: `publishDiagnostics` va al handler (con la URI
/// convertida a ruta absoluta); el resto se reporta como log, salvo las
/// internas del protocolo (`$/...`) que se ignoran.
fn handle_notification(method: &str, params: Option<&Value>, handler: &SharedHandler) {
    if method == "textDocument/publishDiagnostics" {
        let params = params.cloned().unwrap_or(Value::Null);
        let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
        let diagnostics: Vec<lsp_types::Diagnostic> = serde_json::from_value(
            params.get("diagnostics").cloned().unwrap_or(Value::Null),
        )
        .unwrap_or_default(); // si el servidor manda basura, no bloqueamos la UI
        handler.call(LspNotification::Diagnostics {
            path: uri_to_path(uri),
            diagnostics,
        });
    } else if !method.starts_with("$/") {
        handler.call(LspNotification::ServerLog(method.to_string()));
    }
}

/// Convierte una URI `file://` a ruta absoluta; si no es convertible, la
/// devuelve tal cual (mejor un path crudo que perder los diagnósticos).
fn uri_to_path(uri: &str) -> String {
    Url::parse(uri)
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| uri.to_string())
}

// ---------------------------------------------------------------------------
// Framing y helpers
// ---------------------------------------------------------------------------

/// Parámetros del handshake `initialize`. En helper aparte porque `root_uri`
/// está marcado como deprecado en `lsp-types` (a favor de `workspace_folders`),
/// pero sigue siendo lo que esperan los servidores clásicos.
#[allow(deprecated)]
fn build_initialize_params(root: &Path) -> lsp_types::InitializeParams {
    lsp_types::InitializeParams {
        process_id: Some(std::process::id()),
        root_uri: Some(file_url(root)),
        capabilities: lsp_types::ClientCapabilities::default(),
        ..Default::default()
    }
}

/// Parámetros `TextDocumentPositionParams` (completion, hover…).
fn position_params(path: &Path, line: u32, character: u32) -> Result<Value, String> {
    let params = lsp_types::CompletionParams {
        text_document_position: lsp_types::TextDocumentPositionParams {
            text_document: lsp_types::TextDocumentIdentifier {
                uri: file_url(path),
            },
            position: lsp_types::Position { line, character },
        },
        work_done_progress_params: lsp_types::WorkDoneProgressParams::default(),
        partial_result_params: lsp_types::PartialResultParams::default(),
        context: None,
    };
    to_params(&params)
}

/// Serializa parámetros tipados de `lsp-types` a JSON.
fn to_params<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| format!("no se pudieron serializar los parámetros: {e}"))
}

/// Enmarca un mensaje LSP: cabecera `Content-Length` (en **bytes**) + cuerpo.
pub(crate) fn encode_message(body: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

/// Extrae del buffer acumulado el siguiente mensaje completo.
///
/// - `Ok(Some(body))`: hay un mensaje; se consume del buffer (cabecera + cuerpo).
/// - `Ok(None)`: aún no hay un mensaje completo; el buffer queda intacto.
/// - `Err(_)`: cabecera sin `Content-Length` (o ilegible); se drena la
///   cabecera corrupta para no bloquear el stream para siempre.
pub(crate) fn extract_message(buffer: &mut Vec<u8>) -> Result<Option<Vec<u8>>, String> {
    let Some(header_end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None); // todavía no llega la cabecera completa
    };
    let headers = String::from_utf8_lossy(&buffer[..header_end]);
    let mut content_length: Option<usize> = None;
    for line in headers.split("\r\n") {
        // Los nombres de cabecera son case-insensitive según la spec.
        let lower = line.trim().to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            content_length = value.trim().parse().ok();
        }
    }
    let body_start = header_end + 4;
    let Some(content_length) = content_length else {
        buffer.drain(..body_start);
        return Err("cabecera LSP sin Content-Length".to_string());
    };
    let total = body_start + content_length;
    if buffer.len() < total {
        return Ok(None); // falta cuerpo: esperar más bytes
    }
    let body = buffer[body_start..total].to_vec();
    buffer.drain(..total);
    Ok(Some(body))
}

// ---------------------------------------------------------------------------
// Esqueleto fase 2b: host de extensiones VSIX (contrato mínimo)
// ---------------------------------------------------------------------------

/// Contrato mínimo que cumplirá el host de extensiones.
pub trait ExtensionHost {
    fn name(&self) -> &str;
    fn start(&mut self) -> Result<(), String>;
    fn shutdown(&mut self) -> Result<(), String>;
}

/// Host no-op: evita que la app dependa de Node.js durante la fase 1.
pub struct NullHost;

impl ExtensionHost for NullHost {
    fn name(&self) -> &str {
        "null"
    }
    fn start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn shutdown(&mut self) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }

    #[test]
    fn encode_message_inserta_content_length_correcto() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#;
        let message = encode_message(body);
        assert_eq!(
            message,
            format!("Content-Length: {}\r\n\r\n{body}", body.len())
        );
    }

    #[test]
    fn encode_message_cuenta_bytes_utf8_no_caracteres() {
        // 'ñ' ocupa 2 bytes: el header debe contar bytes, no chars.
        let body = "{\"a\":\"ñ\"}";
        let message = encode_message(body);
        assert_eq!(
            message,
            format!("Content-Length: {}\r\n\r\n{body}", body.len())
        );
        assert!(message.starts_with("Content-Length: 10\r\n\r\n"));
    }

    #[test]
    fn extract_message_extrae_varios_y_conserva_parciales() {
        let m1 = encode_message("{\"id\":1}");
        let m2 = encode_message("{\"id\":22}");
        let mut buffer: Vec<u8> = Vec::new();
        buffer.extend_from_slice(m1.as_bytes());
        let partial = &m2.as_bytes()[..8]; // segunda cabecera incompleta
        buffer.extend_from_slice(partial);

        // Primer mensaje completo.
        let first = extract_message(&mut buffer)
            .expect("cabecera válida")
            .expect("mensaje completo");
        assert_eq!(first, b"{\"id\":1}");
        // El segundo aún no está completo: None y el buffer conserva el resto.
        assert_eq!(extract_message(&mut buffer).expect("sin error"), None);
        assert_eq!(buffer, partial.to_vec());

        // Al completar la llegada, se extrae y el buffer queda vacío.
        buffer.extend_from_slice(&m2.as_bytes()[8..]);
        let second = extract_message(&mut buffer)
            .expect("cabecera válida")
            .expect("mensaje completo");
        assert_eq!(second, b"{\"id\":22}");
        assert!(buffer.is_empty());
    }

    #[test]
    fn extract_message_acepta_cabeceras_case_insensitive() {
        let mut buffer = b"content-length: 2\r\n\r\nok".to_vec();
        let body = extract_message(&mut buffer)
            .expect("cabecera válida")
            .expect("mensaje completo");
        assert_eq!(body, b"ok");
        assert!(buffer.is_empty());
    }

    #[test]
    fn extract_message_rechaza_cabecera_malformada() {
        let mut buffer = b"not-lsp\r\n\r\nbody".to_vec();
        assert!(extract_message(&mut buffer).is_err());
        // La cabecera corrupta se drena para desbloquear el stream.
        assert_eq!(buffer, b"body".to_vec());
    }

    #[test]
    fn file_url_produce_uri_file_de_ruta_absoluta() {
        #[cfg(windows)]
        {
            let url = file_url(Path::new("C:\\Users\\algo\\nota.md"));
            assert_eq!(url.as_str(), "file:///C:/Users/algo/nota.md");
        }
        #[cfg(not(windows))]
        {
            let url = file_url(Path::new("/tmp/nota.md"));
            assert_eq!(url.as_str(), "file:///tmp/nota.md");
        }
    }

    #[test]
    fn file_url_tolera_caracteres_especiales() {
        // Ruta relativa: from_file_path falla y actúa el fallback manual.
        let url = file_url(Path::new("carpeta con espacios/nota.md"));
        assert!(url.as_str().starts_with("file:///"));
        assert!(url.as_str().contains("%20"));
    }

    #[test]
    fn uri_to_path_convierte_file_uri() {
        #[cfg(windows)]
        {
            assert_eq!(
                uri_to_path("file:///C:/Users/algo/nota.md"),
                "C:\\Users\\algo\\nota.md"
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(uri_to_path("file:///tmp/nota.md"), "/tmp/nota.md");
        }
        // No convertible: se devuelve la URI original.
        assert_eq!(uri_to_path("https://ejemplo.com/nota.md"), "https://ejemplo.com/nota.md");
    }

    #[test]
    fn lsp_client_es_send_sync() {
        // `state.rs` guarda Arc<LspClient> en un Mutex compartido entre hilos
        // de Tauri: la aserción falla en compilación si deja de cumplirse.
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<LspClient>();
    }

    #[test]
    fn is_available_false_para_comandos_inexistentes() {
        assert!(!is_available(""));
        assert!(!is_available("definitivamente-no-existe-xyz-12345"));
        assert!(!is_available("definitivamente-no-existe-xyz-12345.exe"));
    }
}
