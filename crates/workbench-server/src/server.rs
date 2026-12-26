//! Servidor local que ve el workbench web: paginas, recursos y conexiones remotas.
//!
//! Solo escucha en 127.0.0.1. Todo lo que da acceso al equipo exige el token; los
//! archivos estaticos del workbench son publicos y no lo necesitan.

mod link;
#[cfg(test)]
mod net_tests;
mod pages;
mod session;
mod sockets;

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

use link::*;
use pages::*;
use session::*;
use sockets::*;
pub(crate) use link::WsWriter;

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

pub(crate) fn short_token(token: &str) -> &str {
    let end = token.len().min(8);
    let mut boundary = end;
    while boundary > 0 && !token.is_char_boundary(boundary) {
        boundary -= 1;
    }
    &token[..boundary]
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
}

#[cfg(test)]
mod tests;
