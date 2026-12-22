//! Servidor local que ve el workbench web: paginas, recursos y conexiones remotas.
//!
//! Solo escucha en 127.0.0.1. Todo lo que da acceso al equipo exige el token; los
//! archivos estaticos del workbench son publicos y no lo necesitan.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::http::{self, Request};
use crate::protocol::{Incoming, Protocol};
use crate::value::{Value, decode, encode};
use crate::ws;
use serde_json::json;
use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

pub struct Options {
    /// Carpeta `out-workbench`.
    pub workbench_dir: PathBuf,
    /// `out-exthost/bootstrap-exthost.js`.
    pub exthost_entry: PathBuf,
    pub data_dir: PathBuf,
    pub token: String,
    pub port: u16,
    pub enable_workspace_trust: bool,
    pub channels: Box<dyn FnOnce(&str) -> HashMap<String, Arc<dyn Channel>> + Send>,
}

struct Shared {
    workbench_dir: PathBuf,
    exthost_entry: PathBuf,
    data_dir: PathBuf,
    token: String,
    port: u16,
    enable_workspace_trust: bool,
    channels: HashMap<String, Arc<dyn Channel>>,
}

pub struct Server {
    listener: TcpListener,
    shared: Arc<Shared>,
}

impl Server {
    pub fn bind(options: Options) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port))?;
        let port = listener.local_addr()?.port();
        let channels = (options.channels)(&format!("127.0.0.1:{port}"));
        let shared = Shared {
            workbench_dir: options.workbench_dir,
            exthost_entry: options.exthost_entry,
            data_dir: options.data_dir,
            token: options.token,
            port,
            enable_workspace_trust: options.enable_workspace_trust,
            channels,
        };
        Ok(Self { listener, shared: Arc::new(shared) })
    }

    /// Direccion inicial; `folder` es una ruta de URI (`/c:/proyecto`).
    pub fn url(&self, folder: Option<&str>) -> String {
        let folder = folder.map(|f| format!("&folder={}", encode_component(f))).unwrap_or_default();
        format!("http://127.0.0.1:{}/?tkn={}{folder}", self.shared.port, self.shared.token)
    }

    pub fn run(self) -> io::Result<()> {
        for stream in self.listener.incoming() {
            // Un fallo al aceptar afecta a un cliente, no al servidor.
            let Ok(stream) = stream else { continue };
            let shared = self.shared.clone();
            std::thread::spawn(move || {
                if let Err(error) = shared.serve(stream) {
                    if !matches!(error.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe) {
                        eprintln!("[workbench] conexion: {error}");
                    }
                }
            });
        }
        Ok(())
    }
}

fn encode_component(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn html_attribute(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Comparacion que no revela por tiempo cuantos caracteres coinciden.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Shared {
    fn authority(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn cookie_name(&self) -> String {
        format!("obsidium-tkn-{}", self.port)
    }

    fn authorized(&self, request: &Request) -> bool {
        request
            .param("tkn")
            .or_else(|| request.cookie(&self.cookie_name()))
            .is_some_and(|token| same_secret(token, &self.token))
    }

    fn serve(self: Arc<Self>, stream: TcpStream) -> io::Result<()> {
        stream.set_nodelay(true)?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::with_capacity(64 * 1024, stream);
        while let Some(request) = Request::read(&mut reader)? {
            // El Host fijo frena el DNS rebinding. Las webviews usan <uuid>.localhost para
            // quedar en otro origen, y ahi solo se sirven estaticos.
            let host = request.header("host").unwrap_or("").to_owned();
            let main_host = host == self.authority();
            let webview_host = host.strip_suffix(&format!(":{}", self.port)).is_some_and(|h| h.ends_with(".localhost"));
            if !main_host && !webview_host {
                return http::respond(&mut writer, "403 Forbidden", &[("Connection", "close")], b"Host no permitido");
            }
            if request.header("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
                let origin_ok = request.header("origin") == Some(&format!("http://{}", self.authority()));
                let (true, true, Some(key)) = (main_host, origin_ok, request.header("sec-websocket-key")) else {
                    return http::respond(&mut writer, "403 Forbidden", &[("Connection", "close")], b"Origen no permitido");
                };
                let answer = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    ws::accept_key(key)
                );
                writer.write_all(answer.as_bytes())?;
                return self.connection(reader, writer, request.param("reconnection") == Some("true"));
            }
            self.page(&request, main_host, &mut writer)?;
        }
        Ok(())
    }

    fn page(&self, request: &Request, main_host: bool, out: &mut TcpStream) -> io::Result<()> {
        if request.method != "GET" {
            return http::respond(out, "405 Method Not Allowed", &[], b"");
        }
        if let Some(rest) = request.path.strip_prefix("/static/") {
            return match http::safe_join(&self.workbench_dir, rest) {
                Some(path) => http::respond_file(out, &path, &[("Cache-Control", "no-cache"), ("Access-Control-Allow-Origin", "*")]),
                None => http::respond(out, "400 Bad Request", &[], b""),
            };
        }
        if !main_host || !self.authorized(request) {
            return http::respond(out, "403 Forbidden", &[], b"Falta el token de Obsidium");
        }
        match request.path.as_str() {
            "/" => {
                let cookie = format!("{}={}; HttpOnly; SameSite=Strict; Path=/", self.cookie_name(), self.token);
                let headers = [("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-store"), ("Set-Cookie", &cookie), ("X-Frame-Options", "SAMEORIGIN")];
                http::respond(out, "200 OK", &headers, self.html().as_bytes())
            }
            // Prefijo `calidad-commit` del producto, ver `getServerRootPath`.
            "/vscode-remote-resource" | "/oss-dev/vscode-remote-resource" => {
                let path = request.param("path").unwrap_or("");
                let native = if cfg!(windows) { path.trim_start_matches('/') } else { path };
                let path = PathBuf::from(native);
                if !path.is_absolute() {
                    return http::respond(out, "400 Bad Request", &[], b"");
                }
                http::respond_file(out, &path, &[("Cache-Control", "no-cache")])
            }
            _ => http::respond(out, "404 Not Found", &[], b""),
        }
    }

    fn html(&self) -> String {
        let authority = self.authority();
        let config = json!({
            "remoteAuthority": authority,
            "connectionToken": self.token,
            "serverBasePath": "/",
            "callbackRoute": "/callback",
            "webviewEndpoint": format!("http://{{{{uuid}}}}.localhost:{}/static/out/vs/workbench/contrib/webview/browser/pre/", self.port),
            "enableWorkspaceTrust": self.enable_workspace_trust,
            "windowIndicator": { "label": "Obsidium", "tooltip": "Obsidium" },
            "configurationDefaults": {
                "telemetry.telemetryLevel": "off",
                "workbench.enableExperiments": false,
                "extensions.autoCheckUpdates": false,
                "workbench.startupEditor": "none",
                "window.menuBarVisibility": "classic"
            },
        });
        format!(
            r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, minimum-scale=1.0, user-scalable=no">
<meta id="vscode-workbench-web-configuration" data-settings="{config}">
<link rel="stylesheet" href="/static/out/vs/code/browser/workbench/workbench.css">
<title>Obsidium</title>
</head>
<body aria-label="">
<script>performance.mark('code/didStartRenderer'); globalThis._VSCODE_FILE_ROOT = location.origin + '/static/out/';</script>
<script type="module" src="/static/out/vs/code/browser/workbench/workbench.js"></script>
</body>
</html>
"#,
            config = html_attribute(&config.to_string())
        )
    }

    /// Saludo de `remoteAgentConnection.ts`: auth -> sign -> connectionType -> ok.
    fn connection(self: Arc<Self>, mut reader: BufReader<TcpStream>, stream: TcpStream, reconnection: bool) -> io::Result<()> {
        let link = Arc::new(Link::new(stream));
        let result = self.management(&mut reader, &link, reconnection);
        link.close();
        result
    }

    fn management(&self, reader: &mut BufReader<TcpStream>, link: &Arc<Link>, reconnection: bool) -> io::Result<()> {
        enum State {
            Auth,
            Type,
            Context,
            Ready,
        }
        let reject = |reason: &str| {
            link.control(&json!({ "type": "error", "reason": reason }));
            Err(io::Error::other(reason.to_owned()))
        };
        let mut state = State::Auth;
        let ipc = Arc::new(Ipc { link: link.clone(), active: Mutex::default() });
        loop {
            let data = match ws::read(reader)? {
                ws::Message::Data(data) => data,
                ws::Message::Ping(data) => {
                    link.raw(ws::frame(10, &data));
                    continue;
                }
                ws::Message::Close => return Ok(()),
            };
            let messages = link.receive(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
            for message in messages {
                match (&state, message) {
                    (_, Incoming::Disconnect) => return Ok(()),
                    (State::Auth, Incoming::Control(raw)) => {
                        let message: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                        if message["type"] != "auth" || !message["auth"].as_str().is_some_and(|t| same_secret(t, &self.token)) {
                            return reject("Unauthorized client refused");
                        }
                        link.control(&json!({ "type": "sign", "data": "obsidium", "signedData": "obsidium" }));
                        state = State::Type;
                    }
                    (State::Type, Incoming::Control(raw)) => {
                        let message: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                        if message["type"] != "connectionType" {
                            return reject("Invalid second message");
                        }
                        if reconnection {
                            return reject("Unknown reconnection token (never seen)");
                        }
                        #[cfg(windows)]
                        if message["desiredConnectionType"] == 2 {
                            return crate::exthost_relay::run(&self.exthost_entry, &self.data_dir, reader, link);
                        }
                        if message["desiredConnectionType"] != 1 {
                            return reject("Tipo de conexion no disponible todavia");
                        }
                        link.control(&json!({ "type": "ok" }));
                        state = State::Context;
                    }
                    (State::Context, Incoming::Regular(_)) => {
                        link.message(&Value::Array(vec![Value::Int(200)]), &Value::Undefined);
                        state = State::Ready;
                    }
                    (State::Ready, Incoming::Regular(raw)) => self.request(&ipc, &raw),
                    _ => {}
                }
            }
        }
    }

    fn request(&self, ipc: &Arc<Ipc>, raw: &[u8]) {
        let mut input = raw;
        let Ok(Value::Array(header)) = decode(&mut input) else { return };
        let number = |i: usize| header.get(i).and_then(Value::as_i64);
        let text = |i: usize| header.get(i).and_then(Value::as_str).unwrap_or("").to_owned();
        let (Some(kind), Some(id)) = (number(0), number(1)) else { return };
        match kind {
            100 => {
                let Ok(arg) = decode(&mut input) else { return };
                let (channel, command) = (text(2), text(3));
                let Some(target) = self.channels.get(&channel).cloned() else {
                    eprintln!("[workbench] canal sin implementar: {channel}.{command}");
                    return ipc.fail(id, &IpcError::new("Unknown channel", format!("Canal desconocido: {channel}")));
                };
                let ipc = ipc.clone();
                std::thread::spawn(move || match target.call(&command, arg) {
                    Ok(value) => {
                        ipc.reply(201, id, &value);
                    }
                    Err(error) => {
                        // Que un archivo no exista es una respuesta normal, no un fallo.
                        if !error.name.contains("FileSystemError") {
                            eprintln!("[workbench] {channel}.{command}: {}", error.message);
                        }
                        ipc.fail(id, &error)
                    }
                });
            }
            102 => {
                let Ok(arg) = decode(&mut input) else { return };
                let (channel, event) = (text(2), text(3));
                let Some(target) = self.channels.get(&channel) else {
                    return eprintln!("[workbench] evento sin implementar: {channel}.{event}");
                };
                let weak = Arc::downgrade(ipc);
                let sink: EventSink = Arc::new(move |value| weak.upgrade().is_some_and(|ipc| ipc.reply(204, id, &value)));
                match target.listen(&event, arg, sink) {
                    Ok(subscription) => {
                        ipc.active.lock().unwrap().insert(id, subscription);
                    }
                    Err(error) => eprintln!("[workbench] {channel}.{event}: {}", error.message),
                }
            }
            103 => {
                // Fuera del candado: soltar la suscripcion puede ejecutar codigo del canal.
                let subscription = ipc.active.lock().unwrap().remove(&id);
                drop(subscription);
            }
            _ => {}
        }
    }
}

struct Ipc {
    link: Arc<Link>,
    active: Mutex<HashMap<i64, Subscription>>,
}

impl Ipc {
    fn reply(&self, kind: i32, id: i64, body: &Value) -> bool {
        self.link.message(&Value::Array(vec![Value::Int(kind), Value::Int(id as i32)]), body)
    }

    fn fail(&self, id: i64, error: &IpcError) {
        self.reply(202, id, &Value::Json(json!({ "message": error.message, "name": error.name })));
    }
}

/// Escribe en orden desde un unico hilo, asi leer nunca espera a que el cliente lea.
pub(crate) struct Link {
    protocol: Mutex<Protocol>,
    out: Mutex<Option<Sender<Vec<u8>>>>,
}

impl Link {
    fn new(mut stream: TcpStream) -> Self {
        let (out, queue) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in queue {
                if stream.write_all(&bytes).is_err() {
                    break;
                }
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
        Self { protocol: Mutex::new(Protocol::new()), out: Mutex::new(Some(out)) }
    }

    pub(crate) fn raw(&self, bytes: Vec<u8>) -> bool {
        self.out.lock().unwrap().as_ref().is_some_and(|out| out.send(bytes).is_ok())
    }

    pub(crate) fn close(&self) {
        self.out.lock().unwrap().take();
    }

    fn receive(&self, data: &[u8]) -> Result<Vec<Incoming>, crate::value::DecodeError> {
        let mut protocol = self.protocol.lock().unwrap();
        let messages = protocol.push(data)?;
        if let Some(ack) = protocol.take_ack() {
            self.raw(ws::frame(2, &ack));
        }
        Ok(messages)
    }

    pub(crate) fn control(&self, message: &serde_json::Value) {
        let mut protocol = self.protocol.lock().unwrap();
        let bytes = protocol.send_control(message.to_string().as_bytes());
        self.raw(ws::frame(2, &bytes));
    }

    fn message(&self, header: &Value, body: &Value) -> bool {
        let mut bytes = Vec::new();
        encode(header, &mut bytes);
        encode(body, &mut bytes);
        // Con el candado tomado: el orden de los ids debe ser el de envio.
        let mut protocol = self.protocol.lock().unwrap();
        let frame = protocol.send_regular(&bytes);
        self.raw(ws::frame(2, &frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secretos_y_urls() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "ab"));
        assert_eq!(encode_component("/c:/mi carpeta"), "/c%3A/mi%20carpeta");
        assert_eq!(html_attribute("\"<&"), "&quot;&lt;&amp;");
    }

    #[test]
    fn workspace_trust_activo_por_defecto_y_configurable() {
        let dir = tempfile::tempdir().unwrap();
        let on = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("d1"), 0).unwrap();
        assert!(on.shared.html().contains("&quot;enableWorkspaceTrust&quot;:true"));
        let off = crate::bind_with_trust(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("d2"), 0, false).unwrap();
        assert!(off.shared.html().contains("&quot;enableWorkspaceTrust&quot;:false"));
    }
}
