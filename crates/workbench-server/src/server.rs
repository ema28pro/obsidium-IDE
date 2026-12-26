//! Servidor local que ve el workbench web: paginas, recursos y conexiones remotas.
//!
//! Solo escucha en 127.0.0.1. Todo lo que da acceso al equipo exige el token; los
//! archivos estaticos del workbench son publicos y no lo necesitan.

use crate::channel::{Channel, EventSink, IpcError, Lanes, Subscription};
use crate::http::{self, Request};
use crate::importar::{self, RegistroImportar};
use crate::nls::{self, Nls};
use crate::protocol::{
    Incoming, KEEP_ALIVE_INTERVAL, PAUSE_FRAME, Protocol, RECONNECTION_GRACE_TIME,
    RECONNECTION_SHORT_GRACE_TIME,
};
use crate::secret_key::{SECRET_KEY_PATH, SECRET_KEY_PATH_COOKIE, SecretKey};
use crate::value::{DecodeError, Value, decode, encode};
use crate::ws;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// Limite para escrituras en un socket TCP colgado a medias.
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);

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

/// Lo que se espera a quien estaba sin conexion cuando se cierra una ventana: otra que se este reconectando tiene tiempo.
const CLOSED_WINDOW_GRACE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy)]
pub(crate) struct Timings {
    pub(crate) keepalive: Duration,
    pub(crate) grace_time: Duration,
    pub(crate) short_grace_time: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            keepalive: KEEP_ALIVE_INTERVAL,
            grace_time: RECONNECTION_GRACE_TIME,
            short_grace_time: RECONNECTION_SHORT_GRACE_TIME,
        }
    }
}

#[derive(Default)]
struct Sessions {
    management: HashMap<String, Arc<ManagementSession>>,
    #[cfg(windows)]
    exthosts: HashMap<String, Arc<crate::exthost_relay::ExtHostSession>>,
    all_tokens: HashSet<String>,
}

struct Shared {
    workbench_dir: PathBuf,
    exthost_entry: PathBuf,
    data_dir: PathBuf,
    token: String,
    secret_key: SecretKey,
    nls: Nls,
    port: u16,
    enable_workspace_trust: bool,
    channels: HashMap<String, Arc<dyn Channel>>,
    lanes: Lanes,
    timings: Timings,
    sessions: Mutex<Sessions>,
    stop: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        *self.stop.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.stop.1.notify_all();
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let management: Vec<_> = sessions.management.drain().map(|(_, s)| s).collect();
        #[cfg(windows)]
        let exthosts: Vec<_> = sessions.exthosts.drain().map(|(_, s)| s).collect();
        drop(sessions);
        for session in management {
            session.dispose(false);
        }
        #[cfg(windows)]
        for session in exthosts {
            session.dispose();
        }
    }
}

pub struct Server {
    listener: TcpListener,
    shared: Arc<Shared>,
}

impl Server {
    pub fn bind(options: Options) -> io::Result<Self> {
        Self::bind_with_timings(options, Timings::default())
    }

    pub(crate) fn bind_with_timings(options: Options, timings: Timings) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port))?;
        let port = listener.local_addr()?.port();
        let secret_key = SecretKey::load_or_create(&options.data_dir)?;
        let channels = (options.channels)(&format!("127.0.0.1:{port}"));
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let nls = Nls::new(options.workbench_dir.join("out"), options.data_dir.join("extensions"));
        let shared = Arc::new(Shared {
            workbench_dir: options.workbench_dir,
            exthost_entry: options.exthost_entry,
            data_dir: options.data_dir,
            token: options.token,
            secret_key,
            nls,
            port,
            enable_workspace_trust: options.enable_workspace_trust,
            channels,
            lanes: Lanes::default(),
            timings,
            sessions: Mutex::new(Sessions::default()),
            stop: Arc::clone(&stop),
        });
        spawn_timer_thread(Arc::downgrade(&shared), stop, timings);
        Ok(Self { listener, shared })
    }

    /// Direccion inicial; `folder` es una ruta de URI (`/c:/proyecto`).
    pub fn url(&self, folder: Option<&str>) -> String {
        let folder = folder.map(|f| format!("&folder={}", encode_component(f))).unwrap_or_default();
        format!("http://127.0.0.1:{}/?tkn={}{folder}", self.shared.port, self.shared.token)
    }

    /// Avisa de que se cerro una ventana. Al destruirla la pagina no siempre se despide, y su motor de extensiones
    /// seguiria vivo las horas que se espera a una reconexion.
    pub fn window_closed(&self) -> impl Fn() + Send + Sync + use<> {
        let shared = Arc::downgrade(&self.shared);
        move || {
            let shared = shared.clone();
            std::thread::spawn(move || {
                // Las conexiones de la ventana tardan un momento en caer. Las de las demas siguen abiertas.
                std::thread::sleep(Duration::from_secs(3));
                if let Some(shared) = shared.upgrade() {
                    shared.shorten_grace_times(CLOSED_WINDOW_GRACE);
                }
            });
        }
    }

    pub fn run(self) -> io::Result<()> {
        for stream in self.listener.incoming() {
            // Un fallo al aceptar afecta a un cliente, no al servidor.
            let Ok(stream) = stream else { continue };
            let shared = self.shared.clone();
            std::thread::spawn(move || {
                if let Err(error) = shared.serve(stream) {
                    if !matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::BrokenPipe
                    ) {
                        eprintln!("[workbench] conexion: {error}");
                    }
                }
            });
        }
        Ok(())
    }
}

fn spawn_timer_thread(
    shared: Weak<Shared>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    timings: Timings,
) {
    let min_step = timings
        .keepalive
        .min(timings.grace_time)
        .min(timings.short_grace_time)
        / 2;
    let tick = min_step.clamp(Duration::from_millis(10), Duration::from_secs(1));
    let _ = std::thread::Builder::new()
        .name("workbench-timer".into())
        .spawn(move || {
            let (lock, cvar) = &*stop;
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if *stopped {
                    break;
                }
                let (guard, _) = cvar.wait_timeout(stopped, tick).unwrap_or_else(|e| e.into_inner());
                stopped = guard;
                if *stopped {
                    break;
                }
                let Some(shared) = shared.upgrade() else { break };
                drop(stopped);
                shared.tick();
                stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            }
        });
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

pub(crate) fn short_token(token: &str) -> &str {
    let end = token.len().min(8);
    let mut boundary = end;
    while boundary > 0 && !token.is_char_boundary(boundary) {
        boundary -= 1;
    }
    &token[..boundary]
}

fn random_reconnection_token() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

    fn tick(&self) {
        let now = Instant::now();
        let (management, expired_mgmt) = {
            let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let all: Vec<_> = sessions.management.values().cloned().collect();
            let expired: Vec<String> = sessions
                .management
                .iter()
                .filter(|(_, s)| s.is_grace_expired(now))
                .map(|(k, _)| k.clone())
                .collect();
            (all, expired)
        };
        for session in management {
            session.ipc.link.send_keepalive_if_due(self.timings.keepalive);
        }
        for token in expired_mgmt {
            eprintln!(
                "[workbench] management ({}): plazo de reconexion vencido, liberando sesion",
                short_token(&token)
            );
            self.dispose_management(&token, true);
        }
        #[cfg(windows)]
        {
            let expired_ext: Vec<String> = {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                sessions
                    .exthosts
                    .iter()
                    .filter(|(_, s)| s.is_grace_expired(now))
                    .map(|(k, _)| k.clone())
                    .collect()
            };
            for token in expired_ext {
                eprintln!(
                    "[workbench] exthost ({}): plazo de reconexion vencido, terminando host",
                    short_token(&token)
                );
                self.dispose_exthost(&token);
            }
        }
    }

    fn shorten_grace_times(&self, short_grace: Duration) {
        let now = Instant::now();
        let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        for session in sessions.management.values() {
            session.shorten_grace(now, short_grace);
        }
        #[cfg(windows)]
        for session in sessions.exthosts.values() {
            session.shorten_grace(now, short_grace);
        }
    }

    fn dispose_management(&self, token: &str, send_disconnect: bool) {
        let removed = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .management
            .remove(token);
        if let Some(session) = removed {
            session.dispose(send_disconnect);
        }
    }

    #[cfg(windows)]
    fn dispose_exthost(&self, token: &str) {
        let removed = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .exthosts
            .remove(token);
        if let Some(session) = removed {
            session.dispose();
        }
    }

    fn serve(self: Arc<Self>, stream: TcpStream) -> io::Result<()> {
        stream.set_nodelay(true)?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::with_capacity(64 * 1024, stream);
        while let Some(request) = Request::read(&mut reader)? {
            // El Host fijo frena el DNS rebinding. Las webviews usan <uuid>.localhost para
            // quedar en otro origen (`localhost` a secas, la de Antigravity), y ahi solo se sirven estaticos.
            let host = request.header("host").unwrap_or("").to_owned();
            let main_host = host == self.authority();
            let webview_host = host.strip_suffix(&format!(":{}", self.port)).is_some_and(|h| h == "localhost" || h.ends_with(".localhost"));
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
                let reconnection = request.param("reconnection") == Some("true");
                let reconnection_token = request
                    .param("reconnectionToken")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(random_reconnection_token);
                return self.handle_ws(reader, writer, reconnection, reconnection_token);
            }
            if !self.page(&request, main_host, &mut writer)? {
                break;
            }
        }
        Ok(())
    }

    /// Devuelve `false` cuando conviene cerrar la conexion TCP tras responder.
    fn page(&self, request: &Request, main_host: bool, out: &mut TcpStream) -> io::Result<bool> {
        if request.method == "POST" {
            return self.post(request, main_host, out);
        }
        if !matches!(request.method.as_str(), "GET" | "DELETE") {
            http::respond(out, "405 Method Not Allowed", &[], b"")?;
            return Ok(true);
        }
        if request.method == "GET" {
            if let Some(rest) = request.path.strip_prefix("/static/") {
                match http::safe_join(&self.workbench_dir, rest) {
                    Some(path) => http::respond_file(out, &request, &path, &[("Cache-Control", "no-cache"), ("Access-Control-Allow-Origin", "*")]),
                    None => http::respond(out, "400 Bad Request", &[], b""),
                }?;
                return Ok(true);
            }
        }
        if !main_host || !self.authorized(request) {
            http::respond(out, "403 Forbidden", &[], b"Falta el token de Obsidium")?;
            return Ok(true);
        }
        if request.method == "DELETE" {
            if request.path == "/importar" {
                importar::RegistroWindows.borrar();
                http::respond(out, "204 No Content", &[("Cache-Control", "no-store")], b"")?;
            } else {
                http::respond(out, "405 Method Not Allowed", &[], b"")?;
            }
            return Ok(true);
        }
        match request.path.as_str() {
            "/" => {
                let cookie = format!("{}={}; HttpOnly; SameSite=Strict; Path=/", self.cookie_name(), self.token);
                // `workbench.ts` lee esta cookie desde JS para saber donde pedir la clave.
                let secret_path = format!("{SECRET_KEY_PATH_COOKIE}={SECRET_KEY_PATH}; SameSite=Strict; Path=/");
                let headers = [
                    ("Content-Type", "text/html; charset=utf-8"),
                    ("Cache-Control", "no-store"),
                    ("Set-Cookie", cookie.as_str()),
                    ("Set-Cookie", secret_path.as_str()),
                    ("X-Frame-Options", "SAMEORIGIN"),
                ];
                http::respond(out, "200 OK", &headers, self.html_with(&self.nls_tag(request)).as_bytes())?;
            }
            // Textos del idioma elegido: el script que apunta `html_with`, validado por el ETag.
            "/nls.js" => {
                let language = request.param("l").unwrap_or_default();
                let etag = self.nls.version(language).map(|(_, tag)| format!("\"{tag}\"")).unwrap_or_default();
                let mut headers = vec![("Cache-Control", "no-cache"), ("ETag", etag.as_str())];
                if !etag.is_empty() && request.header("if-none-match") == Some(etag.as_str()) {
                    http::respond(out, "304 Not Modified", &headers, b"")?;
                } else {
                    let Some(script) = self.nls.script(language) else {
                        http::respond(out, "404 Not Found", &[], b"")?;
                        return Ok(true);
                    };
                    headers.push(("Content-Type", "text/javascript"));
                    http::respond(out, "200 OK", &headers, script.body.as_bytes())?;
                }
            }
            // Prefijo `calidad-commit` del producto, ver `getServerRootPath`.
            "/vscode-remote-resource" | "/oss-dev/vscode-remote-resource" => {
                let path = request.param("path").unwrap_or("");
                let native = if cfg!(windows) { path.trim_start_matches('/') } else { path };
                let path = PathBuf::from(native);
                if !path.is_absolute() {
                    http::respond(out, "400 Bad Request", &[], b"")?;
                    return Ok(true);
                }
                http::respond_file(out, &request, &path, &[("Cache-Control", "no-cache")])?;
            }
            "/importar" => {
                let body = importar::estado_sistema(&importar::RegistroWindows).to_string();
                http::respond(
                    out,
                    "200 OK",
                    &[("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")],
                    body.as_bytes(),
                )?;
            }
            SECRET_KEY_PATH => {
                http::respond(out, "405 Method Not Allowed", &[], b"")?;
            }
            _ => {
                if let Some(id) = request.path.strip_prefix("/importar/") {
                    match importar::leer_editor_sistema(id) {
                        Some(data) => {
                            let body = data.to_string();
                            http::respond(
                                out,
                                "200 OK",
                                &[("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")],
                                body.as_bytes(),
                            )?;
                        }
                        None => http::respond(out, "404 Not Found", &[], b"")?,
                    }
                } else {
                    http::respond(out, "404 Not Found", &[], b"")?;
                }
            }
        }
        Ok(true)
    }

    fn post(&self, request: &Request, main_host: bool, out: &mut TcpStream) -> io::Result<bool> {
        let has_body = request.header("transfer-encoding").is_some()
            || request.header("content-length").is_some_and(|v| v.trim() != "0");
        if has_body {
            http::respond(out, "400 Bad Request", &[("Connection", "close")], b"")?;
            return Ok(false);
        }
        let import = request.path.strip_prefix("/importar/");
        if request.path != SECRET_KEY_PATH && import.is_none() {
            http::respond(out, "405 Method Not Allowed", &[], b"")?;
            return Ok(true);
        }
        let expected_origin = format!("http://{}", self.authority());
        let origin_ok = request.header("origin") == Some(expected_origin.as_str());
        let fetch_site_bad = request
            .header("sec-fetch-site")
            .is_some_and(|s| s == "cross-site" || s == "same-site");
        if !main_host || !origin_ok || fetch_site_bad || !self.authorized(request) {
            http::respond(out, "403 Forbidden", &[("Connection", "close")], b"Origen o token no permitido")?;
            return Ok(false);
        }
        if let Some(id) = import {
            let copied = importar::Destino::new(&self.data_dir.join("User"), |name| request.param(name))
                .and_then(|to| importar::copiar_ajustes_sistema(id, &to));
            match copied {
                Some(Ok(copied)) => {
                    let headers = [("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")];
                    http::respond(out, "200 OK", &headers, json!({ "copiados": copied }).to_string().as_bytes())?;
                }
                Some(Err(error)) => {
                    eprintln!("[workbench] no se pudieron copiar los ajustes de {id}: {error}");
                    http::respond(out, "500 Internal Server Error", &[], b"")?;
                }
                None => http::respond(out, "404 Not Found", &[], b"")?,
            }
            return Ok(true);
        }
        let headers = [
            ("Content-Type", "application/octet-stream"),
            ("Cache-Control", "no-store"),
        ];
        http::respond(out, "200 OK", &headers, self.secret_key.as_bytes())?;
        Ok(true)
    }

    /// Etiqueta `<script>` del idioma de la cookie si hay un paquete instalado; vacia (ingles) en cualquier otro caso.
    fn nls_tag(&self, request: &Request) -> String {
        let Some((language, tag)) = request.cookie(nls::COOKIE).and_then(|raw| self.nls.version(raw)) else { return String::new() };
        format!("<script src=\"/nls.js?l={language}&v={tag}\"></script>\n")
    }

    #[cfg(test)]
    fn html(&self) -> String {
        self.html_with("")
    }

    fn html_with(&self, nls: &str) -> String {
        let authority = self.authority();
        let has_copilot = self.workbench_dir.join("extensions/copilot/package.json").is_file();
        let mut config = json!({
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
                "window.menuBarVisibility": "classic",
                // Sin el segundo proceso de TypeScript, solo para la sintaxis mientras carga el proyecto: unos 220 MB.
                "typescript.tsserver.useSyntaxServer": "never",
                "js/ts.tsserver.useSyntaxServer": "never"
            },
        });
        if !has_copilot {
            config["productConfiguration"] = json!({
                "defaultChatAgent": null,
                "builtInExtensionsEnabledWithAutoUpdates": []
            });
        }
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
{nls}<script type="module" src="/static/out/vs/code/browser/workbench/workbench.js"></script>
</body>
</html>
"#,
            config = html_attribute(&config.to_string())
        )
    }

    /// Saludo de `remoteAgentConnection.ts`: auth -> sign -> connectionType -> ok / relay.
    fn handle_ws(
        self: Arc<Self>,
        mut reader: BufReader<TcpStream>,
        stream: TcpStream,
        reconnection: bool,
        reconnection_token: String,
    ) -> io::Result<()> {
        let writer = Arc::new(WsWriter::new(stream));
        let mut handshake = Protocol::new();
        let Some((desired_type, initial_chunk)) =
            self.run_handshake(&mut reader, &writer, &mut handshake, &reconnection_token)?
        else {
            writer.close();
            return Ok(());
        };

        // Llego una conexion valida: acorta el plazo de sesiones desconectadas antiguas.
        self.shorten_grace_times(self.timings.short_grace_time);

        match desired_type {
            Some(1) => self.handle_management(&mut reader, writer, &mut handshake, reconnection, reconnection_token, initial_chunk),
            #[cfg(windows)]
            Some(2) => self.handle_exthost(&mut reader, writer, &mut handshake, reconnection, reconnection_token, initial_chunk),
            _ => {
                reject_ws(&writer, &mut handshake, &reconnection_token, "Tipo de conexion no disponible todavia");
                Ok(())
            }
        }
    }

    fn run_handshake(
        &self,
        reader: &mut BufReader<TcpStream>,
        writer: &Arc<WsWriter>,
        handshake: &mut Protocol,
        token: &str,
    ) -> io::Result<Option<(Option<i64>, Vec<u8>)>> {
        let mut waiting_type = false;
        let short = short_token(token);
        loop {
            let data = match ws::read(reader) {
                Ok(ws::Message::Data(data)) => data,
                Ok(ws::Message::Ping(data)) => {
                    let _ = writer.send_raw(ws::frame(10, &data));
                    continue;
                }
                Ok(ws::Message::Close) => {
                    eprintln!("[workbench] handshake ({short}): cliente cerro WebSocket");
                    let _ = writer.send_raw(ws::frame(8, &[]));
                    return Ok(None);
                }
                Err(error) => {
                    eprintln!("[workbench] handshake ({short}): error leyendo WebSocket: {error}");
                    return Err(error);
                }
            };
            let messages = match handshake.accept(&data) {
                Ok(messages) => messages,
                Err(error) => {
                    eprintln!("[workbench] handshake ({short}): error de protocolo: {error}");
                    return Err(io::Error::new(io::ErrorKind::InvalidData, error.to_string()));
                }
            };
            for message in messages {
                match (waiting_type, message) {
                    (_, Incoming::Disconnect) => {
                        eprintln!("[workbench] handshake ({short}): Disconnect recibido");
                        return Ok(None);
                    }
                    (false, Incoming::Control(raw)) => {
                        let msg: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                        if msg["type"] != "auth" || !msg["auth"].as_str().is_some_and(|t| same_secret(t, &self.token)) {
                            reject_ws(writer, handshake, token, "Unauthorized client refused");
                            return Ok(None);
                        }
                        let sign = json!({ "type": "sign", "data": "obsidium", "signedData": "obsidium" });
                        let _ = writer.send_binary(&handshake.send_control(sign.to_string().as_bytes()));
                        waiting_type = true;
                    }
                    (true, Incoming::Control(raw)) => {
                        let msg: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                        if msg["type"] != "connectionType" {
                            reject_ws(writer, handshake, token, "Invalid second message");
                            return Ok(None);
                        }
                        let desired = msg["desiredConnectionType"].as_i64();
                        return Ok(Some((desired, handshake.take_buffer())));
                    }
                    _ => {}
                }
            }
        }
    }

    fn handle_management(
        &self,
        reader: &mut BufReader<TcpStream>,
        writer: Arc<WsWriter>,
        handshake: &mut Protocol,
        reconnection: bool,
        reconnection_token: String,
        initial_chunk: Vec<u8>,
    ) -> io::Result<()> {
        let short = short_token(&reconnection_token);
        let (session, generation, mut awaiting_context, initial_messages) = if reconnection {
            let (existing, seen_before) = {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                (
                    sessions.management.get(&reconnection_token).cloned(),
                    sessions.all_tokens.contains(&reconnection_token),
                )
            };
            let Some(session) = existing else {
                let reason = if seen_before {
                    "Unknown reconnection token (seen before)"
                } else {
                    "Unknown reconnection token (never seen)"
                };
                reject_ws(&writer, handshake, &reconnection_token, reason);
                return Ok(());
            };
            let _ = writer.send_binary(&handshake.send_control(br#"{"type":"ok"}"#));
            let Some((generation, initial_messages)) = session.accept_reconnection(writer.clone(), &initial_chunk) else {
                reject_ws(&writer, handshake, &reconnection_token, "Unknown reconnection token (seen before)");
                return Ok(());
            };
            eprintln!("[workbench] management ({short}): cliente reconectado");
            (session, generation, false, initial_messages)
        } else {
            let session = {
                let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                if sessions.management.contains_key(&reconnection_token) {
                    drop(sessions);
                    reject_ws(&writer, handshake, &reconnection_token, "Duplicate reconnection token");
                    return Ok(());
                }
                let _ = writer.send_binary(&handshake.send_control(br#"{"type":"ok"}"#));
                let session = Arc::new(ManagementSession::new(reconnection_token.clone(), writer.clone()));
                sessions.management.insert(reconnection_token.clone(), session.clone());
                sessions.all_tokens.insert(reconnection_token.clone());
                session
            };
            let initial_messages = if initial_chunk.is_empty() {
                Vec::new()
            } else {
                match session.ipc.link.receive(&initial_chunk) {
                    Ok(msgs) => msgs,
                    Err(error) => {
                        eprintln!("[workbench] management ({short}): error en datos iniciales: {error}");
                        session.on_socket_dropped(&writer, 1, self.timings.grace_time);
                        return Ok(());
                    }
                }
            };
            (session, 1, true, initial_messages)
        };

        if self.dispatch_management(&session, &mut awaiting_context, initial_messages) {
            return Ok(());
        }

        loop {
            let data = match ws::read(reader) {
                Ok(ws::Message::Data(data)) => data,
                Ok(ws::Message::Ping(data)) => {
                    let _ = writer.send_raw(ws::frame(10, &data));
                    continue;
                }
                Ok(ws::Message::Close) => {
                    eprintln!("[workbench] management ({short}): cliente cerro WebSocket");
                    let _ = writer.send_raw(ws::frame(8, &[]));
                    break;
                }
                Err(error) => {
                    eprintln!("[workbench] management ({short}): error leyendo WebSocket: {error}");
                    break;
                }
            };
            let messages = match session.ipc.link.receive(&data) {
                Ok(messages) => messages,
                Err(error) => {
                    eprintln!("[workbench] management ({short}): error de protocolo: {error}");
                    break;
                }
            };
            if self.dispatch_management(&session, &mut awaiting_context, messages) {
                return Ok(());
            }
        }

        session.on_socket_dropped(&writer, generation, self.timings.grace_time);
        Ok(())
    }

    /// Procesa mensajes de management; devuelve `true` si llego `Disconnect`.
    fn dispatch_management(
        &self,
        session: &Arc<ManagementSession>,
        awaiting_context: &mut bool,
        messages: Vec<Incoming>,
    ) -> bool {
        for message in messages {
            match message {
                Incoming::Disconnect => {
                    eprintln!("[workbench] management ({}): Disconnect recibido", short_token(&session.token));
                    self.dispose_management(&session.token, false);
                    return true;
                }
                Incoming::Regular(raw) => {
                    if *awaiting_context {
                        *awaiting_context = false;
                        session.ipc.link.message(&Value::Array(vec![Value::Int(200)]), &Value::Undefined);
                    } else {
                        self.request(&session.ipc, &raw);
                    }
                }
                Incoming::Control(_) => {}
            }
        }
        false
    }

    #[cfg(windows)]
    fn handle_exthost(
        self: Arc<Self>,
        reader: &mut BufReader<TcpStream>,
        writer: Arc<WsWriter>,
        handshake: &mut Protocol,
        reconnection: bool,
        reconnection_token: String,
        initial_chunk: Vec<u8>,
    ) -> io::Result<()> {
        let (session, generation) = if reconnection {
            let (existing, seen_before) = {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                (
                    sessions.exthosts.get(&reconnection_token).cloned(),
                    sessions.all_tokens.contains(&reconnection_token),
                )
            };
            let Some(session) = existing else {
                let reason = if seen_before {
                    "Unknown reconnection token (seen before)"
                } else {
                    "Unknown reconnection token (never seen)"
                };
                reject_ws(&writer, handshake, &reconnection_token, reason);
                return Ok(());
            };
            // Igual que VS Code: pausa al cliente, confirma handshake y reanuda contra el host vivo.
            let _ = writer.send_binary(&PAUSE_FRAME);
            let _ = writer.send_binary(&handshake.send_control(b"{}"));
            let Some(generation) = session.accept_reconnection(writer.clone()) else {
                reject_ws(&writer, handshake, &reconnection_token, "Unknown reconnection token (seen before)");
                return Ok(());
            };
            (session, generation)
        } else {
            {
                let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                if sessions.exthosts.contains_key(&reconnection_token) {
                    drop(sessions);
                    reject_ws(&writer, handshake, &reconnection_token, "Duplicate reconnection token");
                    return Ok(());
                }
            }
            let weak_shared = Arc::downgrade(&self);
            let exit_token = reconnection_token.clone();
            let on_exit = Box::new(move || {
                if let Some(shared) = weak_shared.upgrade() {
                    shared
                        .sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .exthosts
                        .remove(&exit_token);
                }
            });
            let session = match crate::exthost_relay::ExtHostSession::start(
                &self.exthost_entry,
                &self.data_dir,
                reconnection_token.clone(),
                writer.clone(),
                on_exit,
            ) {
                Ok(session) => session,
                Err(error) => {
                    eprintln!("[workbench] exthost ({}): fallo al iniciar: {error}", short_token(&reconnection_token));
                    writer.close();
                    return Err(error);
                }
            };
            let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            sessions.exthosts.insert(reconnection_token.clone(), session.clone());
            sessions.all_tokens.insert(reconnection_token.clone());
            (session, 1)
        };

        let disconnected = session.serve_client(reader, &writer, &initial_chunk, generation, self.timings.grace_time)?;
        if disconnected {
            self.dispose_exthost(&reconnection_token);
        }
        Ok(())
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
                let lane = target.lane(&command, &arg).map(|key| (channel.clone(), key));
                let job = move || match target.call(&command, arg) {
                    Ok(value) => {
                        if let Some(held) = target.held(&command, &value) {
                            // Clave negativa: las del cliente no lo son.
                            ipc.active.lock().unwrap_or_else(|e| e.into_inner()).insert(-1 - id, held);
                        }
                        ipc.reply(201, id, &value);
                    }
                    Err(error) => {
                        // Que un archivo no exista es una respuesta normal, no un fallo.
                        if !error.name.contains("FileSystemError") {
                            eprintln!("[workbench] {channel}.{command}: {}", error.message);
                        }
                        ipc.fail(id, &error)
                    }
                };
                match lane {
                    Some(key) => self.lanes.run(key, Box::new(job)),
                    None => {
                        std::thread::spawn(job);
                    }
                }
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
                        ipc.active.lock().unwrap_or_else(|e| e.into_inner()).insert(id, subscription);
                    }
                    Err(error) => eprintln!("[workbench] {channel}.{event}: {}", error.message),
                }
            }
            103 => {
                // Fuera del candado: soltar la suscripcion puede ejecutar codigo del canal.
                let subscription = ipc.active.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                drop(subscription);
            }
            _ => {}
        }
    }
}

fn reject_ws(writer: &WsWriter, handshake: &mut Protocol, token: &str, reason: &str) {
    eprintln!("[workbench] conexion rechazada ({}): {reason}", short_token(token));
    let err = json!({ "type": "error", "reason": reason });
    let _ = writer.send_binary(&handshake.send_control(err.to_string().as_bytes()));
    writer.close();
}

struct ManagementState {
    generation: u64,
    disconnected_until: Option<Instant>,
    disposed: bool,
}

struct ManagementSession {
    token: String,
    ipc: Arc<Ipc>,
    state: Mutex<ManagementState>,
}

impl ManagementSession {
    fn new(token: String, writer: Arc<WsWriter>) -> Self {
        let link = Arc::new(Link::new(writer));
        let ipc = Arc::new(Ipc { link, active: Mutex::default() });
        Self {
            token,
            ipc,
            state: Mutex::new(ManagementState { generation: 1, disconnected_until: None, disposed: false }),
        }
    }

    fn accept_reconnection(&self, new_writer: Arc<WsWriter>, initial_chunk: &[u8]) -> Option<(u64, Vec<Incoming>)> {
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

    fn on_socket_dropped(&self, writer: &Arc<WsWriter>, generation: u64, grace: Duration) {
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

    fn shorten_grace(&self, now: Instant, short_grace: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let shorter = now + short_grace;
        if let Some(deadline) = state.disconnected_until.as_mut().filter(|deadline| shorter < **deadline) {
            *deadline = shorter;
            eprintln!("[workbench] management ({}): espera de reconexion acortada a {}s", short_token(&self.token), short_grace.as_secs());
        }
    }

    fn is_grace_expired(&self, now: Instant) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disconnected_until
            .is_some_and(|deadline| now >= deadline)
    }

    fn dispose(&self, send_disconnect: bool) {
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

/// Escribe en orden en un socket TCP desde un hilo propio, con plazo para no colgarse.
pub(crate) struct WsWriter {
    tx: Mutex<Option<Sender<Vec<u8>>>>,
    stream: Mutex<Option<TcpStream>>,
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
    fn new(writer: Arc<WsWriter>) -> Self {
        Self {
            inner: Mutex::new(LinkInner {
                protocol: Protocol::new(),
                writer: Some(writer),
                disposed: false,
                last_keepalive: Instant::now(),
            }),
        }
    }

    fn receive(&self, data: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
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

    fn message(&self, header: &Value, body: &Value) -> bool {
        let mut bytes = Vec::new();
        encode(header, &mut bytes);
        encode(body, &mut bytes);
        // Con el candado tomado: el orden de los ids debe ser el de envio.
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.disposed {
            return false;
        }
        let frame = inner.protocol.send_regular(&bytes);
        if !inner.protocol.is_reconnecting() && !inner.protocol.is_paused() {
            if let Some(writer) = &inner.writer {
                let _ = writer.send_binary(&frame);
            }
        }
        // Mientras la sesion siga viva, el mensaje queda guardado para reenviarse al reconectar.
        true
    }

    fn send_keepalive_if_due(&self, interval: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.disposed || inner.protocol.is_reconnecting() || inner.last_keepalive.elapsed() < interval {
            return;
        }
        let Some(writer) = inner.writer.clone() else { return };
        inner.last_keepalive = Instant::now();
        let frame = inner.protocol.keep_alive();
        let _ = writer.send_binary(&frame);
    }

    fn detach_writer(&self, expected: &Arc<WsWriter>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.writer.as_ref().is_some_and(|w| Arc::ptr_eq(w, expected)) {
            if let Some(old) = inner.writer.take() {
                old.close();
            }
        }
    }

    fn reconnect(&self, new_writer: Arc<WsWriter>, initial_chunk: &[u8]) -> Result<Vec<Incoming>, DecodeError> {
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

    fn dispose(&self, send_disconnect: bool) {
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

#[cfg(test)]
#[path = "server_tests.rs"]
mod net_tests;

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
    fn nls_solo_con_paquete_instalado() {
        let dir = tempfile::tempdir().unwrap();
        let server = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("datos"), 0).unwrap();
        let get = |cookie: &str| {
            let raw = format!("GET / HTTP/1.1\r\nCookie: {cookie}\r\n\r\n");
            Request::read(&mut raw.as_bytes()).unwrap().unwrap()
        };
        let english = server.shared.html();
        assert_eq!(server.shared.nls_tag(&get("vscode.nls.locale=es")), "");
        std::fs::create_dir_all(dir.path().join("out")).unwrap();
        std::fs::write(dir.path().join("out/nls.keys.json"), r#"[["vs/a",["uno"]]]"#).unwrap();
        std::fs::write(dir.path().join("out/nls.messages.json"), r#"["One"]"#).unwrap();
        let pack = dir.path().join("datos/extensions/pack-es");
        std::fs::create_dir_all(pack.join("t")).unwrap();
        std::fs::write(pack.join("t/main.json"), r#"{"contents":{"vs/a":{"uno":"Uno"}}}"#).unwrap();
        let manifest = r#"{"version":"1.0.0","contributes":{"localizations":[{"languageId":"es","translations":[{"id":"vscode","path":"./t/main.json"}]}]}}"#;
        std::fs::write(pack.join("package.json"), manifest).unwrap();
        let tag = server.shared.nls_tag(&get("a=b; vscode.nls.locale=es"));
        assert!(tag.starts_with("<script src=\"/nls.js?l=es&v="), "{tag}");
        let html = server.shared.html_with(&tag);
        assert!(html.find("/nls.js").unwrap() < html.find("workbench.js").unwrap());
        assert_eq!(server.shared.html_with(&server.shared.nls_tag(&get("vscode.nls.locale=en"))), english);
        assert_eq!(server.shared.html_with(&server.shared.nls_tag(&get("vscode.nls.locale=../es"))), english);
    }

    #[test]
    fn workspace_trust_activo_por_defecto_y_configurable() {
        let dir = tempfile::tempdir().unwrap();
        let on = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("d1"), 0).unwrap();
        assert!(on.shared.html().contains("&quot;enableWorkspaceTrust&quot;:true"));
        let off = crate::bind_with_trust(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("d2"), 0, false).unwrap();
        assert!(off.shared.html().contains("&quot;enableWorkspaceTrust&quot;:false"));
    }

    #[test]
    fn sin_copilot_desactiva_chat_en_product_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let server = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("datos"), 0).unwrap();
        assert!(server.shared.html().contains("&quot;defaultChatAgent&quot;:null"));

        let copilot_dir = dir.path().join("extensions/copilot");
        std::fs::create_dir_all(&copilot_dir).unwrap();
        std::fs::write(copilot_dir.join("package.json"), "{}").unwrap();
        assert!(!server.shared.html().contains("defaultChatAgent"));
    }
}
