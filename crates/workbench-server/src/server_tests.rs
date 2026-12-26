//! Pruebas con sockets reales en 127.0.0.1 y tiempos cortos: reconexion de management y
//! endpoint de la clave de secretos. El cliente usa el mismo `Protocol` que el servidor.

use super::*;
use crate::protocol::{FrameAssembler, HEADER_LEN, RawFrame};
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

const TOKEN: &str = "token-de-prueba";
const RTOKEN: &str = "reconexion-de-prueba";
const LIMIT: Duration = Duration::from_secs(5);

// --- Canal de prueba ---

struct DropCount(Arc<AtomicUsize>);

impl Drop for DropCount {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct TestChannel {
    sinks: Mutex<Vec<EventSink>>,
    open: Mutex<bool>,
    gate: Condvar,
    dropped: Arc<AtomicUsize>,
}

impl TestChannel {
    fn emit(&self, n: i32) {
        for sink in self.sinks.lock().unwrap().iter() {
            sink(Value::Int(n));
        }
    }

    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.gate.notify_all();
    }
}

impl Channel for TestChannel {
    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        match command {
            "echo" => Ok(arg),
            "slow" => {
                let open = self.open.lock().unwrap();
                let _ = self.gate.wait_timeout_while(open, Duration::from_secs(10), |open| !*open).unwrap();
                Ok(arg)
            }
            _ => Err(IpcError::new("Error", "comando desconocido")),
        }
    }

    fn listen(&self, _event: &str, _arg: Value, sink: EventSink) -> Result<Subscription, IpcError> {
        self.sinks.lock().unwrap().push(sink);
        Ok(Box::new(DropCount(self.dropped.clone())))
    }
}

// --- Servidor de prueba ---

struct Harness {
    shared: Arc<Shared>,
    chan: Arc<TestChannel>,
    port: u16,
}

impl Harness {
    fn start(data_dir: &Path, grace: Duration) -> Self {
        let chan = Arc::new(TestChannel::default());
        let channel: Arc<dyn Channel> = chan.clone();
        let options = Options {
            workbench_dir: data_dir.to_path_buf(),
            exthost_entry: data_dir.join("bootstrap-exthost.js"),
            data_dir: data_dir.to_path_buf(),
            token: TOKEN.into(),
            port: 0,
            enable_workspace_trust: true,
            channels: Box::new(move |_| HashMap::from([("test".to_owned(), channel)])),
        };
        let timings = Timings { keepalive: Duration::from_millis(100), grace_time: grace, short_grace_time: grace };
        let server = Server::bind_with_timings(options, timings).unwrap();
        let shared = server.shared.clone();
        let port = shared.port;
        std::thread::spawn(move || {
            let _ = server.run();
        });
        Self { shared, chan, port }
    }

    fn sessions(&self) -> usize {
        self.shared.sessions.lock().unwrap().management.len()
    }

    fn dropped(&self) -> usize {
        self.chan.dropped.load(Ordering::SeqCst)
    }

    fn wait_for(&self, what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + LIMIT;
        while !cond() {
            assert!(Instant::now() < deadline, "plazo agotado esperando: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Conexion de management. `resume` trae el estado de un cliente anterior.
    fn connect(&self, reconnection: bool, token: &str, resume: Option<(Protocol, Vec<Got>)>) -> Result<Client, String> {
        let mut client = Client::open(self.port, token, reconnection);
        if let Some((proto, got)) = resume {
            client.proto = proto;
            client.got = got;
        }
        client.handshake(reconnection)?;
        Ok(client)
    }

    /// Conexion nueva con el primer mensaje que pide el contexto.
    fn open_session(&self) -> Client {
        let mut client = self.connect(false, RTOKEN, None).unwrap();
        client.send_regular(&[0]);
        assert!(client.wait_until(|got| got.iter().any(|g| g.kind == 200)), "sin respuesta de contexto");
        client
    }
}

// --- Cliente de prueba ---

#[derive(Debug, Clone, PartialEq)]
struct Got {
    kind: i64,
    id: i64,
    body: Value,
}

fn events(got: &[Got]) -> Vec<i64> {
    got.iter().filter(|g| g.kind == 204).filter_map(|g| g.body.as_i64()).collect()
}

fn replies(got: &[Got]) -> Vec<i64> {
    let mut ids: Vec<i64> = got.iter().filter(|g| g.kind == 201).map(|g| g.id).collect();
    ids.sort_unstable();
    ids
}

fn parse_got(raw: &[u8]) -> Option<Got> {
    let mut input = raw;
    let Ok(Value::Array(header)) = decode(&mut input) else { return None };
    let number = |i: usize| header.get(i).and_then(Value::as_i64);
    let body = decode(&mut input).unwrap_or(Value::Undefined);
    Some(Got { kind: number(0)?, id: number(1).unwrap_or(0), body })
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// Frame binario de cliente: siempre enmascarado (con mascara en ceros).
fn masked_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x82];
    match payload.len() {
        len if len < 126 => out.push(0x80 | len as u8),
        len if len <= 0xffff => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(payload);
    out
}

/// Un mensaje WebSocket completo del servidor: (bytes usados, opcode, payload).
fn parse_ws(raw: &[u8]) -> Option<(usize, u8, Vec<u8>)> {
    if raw.len() < 2 {
        return None;
    }
    let (len, head) = match raw[1] & 0x7f {
        126 if raw.len() >= 4 => (u16::from_be_bytes([raw[2], raw[3]]) as usize, 4),
        127 if raw.len() >= 10 => (u64::from_be_bytes(raw[2..10].try_into().ok()?) as usize, 10),
        126 | 127 => return None,
        n => (n as usize, 2),
    };
    (raw.len() >= head + len).then(|| (head + len, raw[0] & 0x0f, raw[head..head + len].to_vec()))
}

struct Client {
    stream: TcpStream,
    raw: Vec<u8>,
    assembler: FrameAssembler,
    frames: VecDeque<RawFrame>,
    proto: Protocol,
    got: Vec<Got>,
    closed: bool,
}

impl Client {
    fn open(port: u16, token: &str, reconnection: bool) -> Self {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let request = format!(
            "GET /?reconnectionToken={token}&reconnection={reconnection}&skipWebSocketFrames=false HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        let deadline = Instant::now() + LIMIT;
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            assert!(Instant::now() < deadline, "sin respuesta al upgrade");
            match stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                Ok(_) => panic!("el servidor cerro durante el upgrade"),
                Err(error) if is_timeout(&error) => {}
                Err(error) => panic!("error en el upgrade: {error}"),
            }
        }
        assert!(head.starts_with(b"HTTP/1.1 101"), "upgrade rechazado");
        Self {
            stream,
            raw: Vec::new(),
            assembler: FrameAssembler::default(),
            frames: VecDeque::new(),
            proto: Protocol::new(),
            got: Vec::new(),
            closed: false,
        }
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        // El socket puede estar muerto a proposito: el protocolo reenvia al reconectar.
        let _ = self.stream.write_all(&masked_frame(bytes));
    }

    fn send_control(&mut self, value: serde_json::Value) {
        let frame = Protocol::new().send_control(value.to_string().as_bytes());
        self.send_raw(&frame);
    }

    /// Lee del socket una vez y reparte los frames completos.
    fn pump(&mut self) {
        let mut buffer = [0u8; 16 * 1024];
        match self.stream.read(&mut buffer) {
            Ok(0) => self.closed = true,
            Ok(n) => self.raw.extend_from_slice(&buffer[..n]),
            Err(error) if is_timeout(&error) => {}
            Err(_) => self.closed = true,
        }
        while let Some((used, opcode, payload)) = parse_ws(&self.raw) {
            self.raw.drain(..used);
            match opcode {
                0 | 2 => self.frames.extend(self.assembler.push(&payload).expect("frames del servidor")),
                8 => self.closed = true,
                _ => {}
            }
        }
    }

    fn next_control(&mut self) -> Result<serde_json::Value, String> {
        let deadline = Instant::now() + LIMIT;
        loop {
            while let Some(frame) = self.frames.pop_front() {
                if frame.kind == crate::protocol::FrameKind::Control {
                    return serde_json::from_slice(&frame.bytes[HEADER_LEN..]).map_err(|e| e.to_string());
                }
            }
            if self.closed {
                return Err("socket cerrado durante el handshake".into());
            }
            if Instant::now() > deadline {
                return Err("plazo agotado en el handshake".into());
            }
            self.pump();
        }
    }

    fn handshake(&mut self, reconnection: bool) -> Result<(), String> {
        self.send_control(json!({ "type": "auth", "auth": TOKEN, "data": "x" }));
        let sign = self.next_control()?;
        if sign["type"] != "sign" {
            return Err(format!("se esperaba sign: {sign}"));
        }
        self.send_control(json!({ "type": "connectionType", "desiredConnectionType": 1, "signedData": "obsidium" }));
        let reply = self.next_control()?;
        if reply["type"] != "ok" {
            return Err(reply["reason"].as_str().unwrap_or("sin motivo").to_owned());
        }
        let rest: Vec<u8> = self.frames.drain(..).flat_map(|f| f.bytes).collect();
        if reconnection {
            let messages = self.proto.begin_accept_reconnection(&rest).expect("reconexion del cliente");
            self.take(messages);
            // Como VS Code: ack de lo recibido y reenvio de lo que el servidor no confirmo.
            let resend = self.proto.end_accept_reconnection();
            self.send_raw(&resend);
        } else if !rest.is_empty() {
            let messages = self.proto.accept(&rest).expect("datos iniciales");
            self.take(messages);
        }
        Ok(())
    }

    fn take(&mut self, messages: Vec<Incoming>) {
        for message in messages {
            if let Incoming::Regular(raw) = message {
                self.got.extend(parse_got(&raw));
            }
        }
    }

    /// Procesa lo recibido y contesta acks y peticiones de replay.
    fn poll(&mut self, wait: Duration) {
        let deadline = Instant::now() + wait;
        loop {
            self.pump();
            while let Some(frame) = self.frames.pop_front() {
                let messages = self.proto.accept(&frame.bytes).expect("protocolo del servidor");
                self.take(messages);
            }
            let mut out = Vec::new();
            out.extend(self.proto.take_replay_request().unwrap_or_default());
            out.extend(self.proto.take_replay().unwrap_or_default());
            out.extend(self.proto.take_ack().unwrap_or_default());
            if !out.is_empty() {
                self.send_raw(&out);
            }
            if Instant::now() >= deadline {
                return;
            }
        }
    }

    fn wait_until(&mut self, done: impl Fn(&[Got]) -> bool) -> bool {
        let deadline = Instant::now() + LIMIT;
        while !done(&self.got) {
            if Instant::now() > deadline {
                return false;
            }
            self.poll(Duration::from_millis(50));
        }
        true
    }

    fn send_regular(&mut self, body: &[u8]) {
        let frame = self.proto.send_regular(body);
        self.send_raw(&frame);
    }

    fn request(&mut self, kind: i32, id: i32, command: &str, arg: Value) {
        let header = Value::Array(vec![
            Value::Int(kind),
            Value::Int(id),
            Value::String("test".into()),
            Value::String(command.into()),
        ]);
        let mut bytes = Vec::new();
        encode(&header, &mut bytes);
        encode(&arg, &mut bytes);
        self.send_regular(&bytes);
    }

    fn call(&mut self, id: i32, command: &str, text: &str) {
        self.request(100, id, command, Value::String(text.into()));
    }

    fn listen(&mut self, id: i32) {
        self.request(102, id, "evento", Value::Undefined);
    }

    fn drop_socket(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    fn disconnect(&mut self) {
        let frame = self.proto.send_disconnect();
        self.send_raw(&frame);
    }

    fn state(&self) -> (Protocol, Vec<Got>) {
        (self.proto.clone(), self.got.clone())
    }
}

// --- Reconexion ---

#[test]
fn corte_con_peticion_y_eventos_en_vuelo_no_pierde_ni_repite() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(20));
    let mut client = h.open_session();
    client.listen(1);
    client.call(2, "echo", "hola");
    assert!(client.wait_until(|got| replies(got) == [2]));
    h.chan.emit(1);
    h.chan.emit(2);
    assert!(client.wait_until(|got| events(got).len() == 2));

    // Peticion lenta y rapida enviadas justo antes del corte, y eventos durante el corte.
    client.call(3, "slow", "lenta");
    client.call(4, "echo", "rapida");
    client.drop_socket();
    h.chan.emit(3);
    h.chan.emit(4);
    h.chan.emit(5);
    std::thread::sleep(Duration::from_millis(150));
    h.chan.release();
    std::thread::sleep(Duration::from_millis(100));

    let mut client = h.connect(true, RTOKEN, Some(client.state())).expect("reconexion rechazada");
    h.chan.emit(6);
    assert!(client.wait_until(|got| events(got).len() >= 6 && replies(got).len() >= 3), "faltan mensajes: {:?}", client.got);
    client.poll(Duration::from_millis(500));
    assert_eq!(events(&client.got), [1, 2, 3, 4, 5, 6]);
    assert_eq!(replies(&client.got), [2, 3, 4]);
    assert_eq!(h.sessions(), 1);
    assert_eq!(h.dropped(), 0);
}

#[test]
fn vencida_la_gracia_se_libera_y_una_reconexion_posterior_se_rechaza() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_millis(400));
    let mut client = h.open_session();
    client.listen(1);
    client.call(2, "echo", "hola");
    assert!(client.wait_until(|got| replies(got) == [2]));
    assert_eq!(h.sessions(), 1);
    client.drop_socket();

    h.wait_for("sesion liberada", || h.sessions() == 0);
    h.wait_for("suscripcion liberada", || h.dropped() == 1);
    let error = h.connect(true, RTOKEN, Some(client.state())).err().expect("debia rechazarse");
    assert!(error.contains("seen before"), "motivo: {error}");
}

#[test]
fn al_cerrar_una_ventana_solo_se_libera_la_suya() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(3600));
    let mut closed = h.open_session();
    let mut open = h.connect(false, "otra-ventana", None).unwrap();
    open.send_regular(&[0]);
    assert!(open.wait_until(|got| got.iter().any(|g| g.kind == 200)));
    closed.drop_socket();
    // El corte tarda un momento en notarse.
    std::thread::sleep(Duration::from_millis(300));
    h.shared.shorten_grace_times(Duration::from_millis(100));
    h.wait_for("liberar la ventana cerrada", || h.sessions() == 1);
    std::thread::sleep(Duration::from_millis(300));
    open.call(2, "echo", "sigo aqui");
    assert!(open.wait_until(|got| replies(got) == [2]));
}

#[test]
fn disconnect_libera_la_sesion_de_inmediato() {
    let dir = tempfile::tempdir().unwrap();
    // Gracia larga: si se libera, no fue por el plazo.
    let h = Harness::start(dir.path(), Duration::from_secs(60));
    let mut client = h.open_session();
    client.listen(1);
    client.call(2, "echo", "hola");
    assert!(client.wait_until(|got| replies(got) == [2]));
    client.disconnect();

    h.wait_for("sesion liberada", || h.sessions() == 0);
    h.wait_for("suscripcion liberada", || h.dropped() == 1);
    let error = h.connect(true, RTOKEN, Some(client.state())).err().expect("debia rechazarse");
    assert!(error.contains("seen before"), "motivo: {error}");
}

#[test]
fn token_desconocido_se_rechaza() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(20));
    let error = h.connect(true, "nunca-visto", None).err().expect("debia rechazarse");
    assert!(error.contains("never seen"), "motivo: {error}");
    assert_eq!(h.sessions(), 0);
}

#[test]
fn un_segundo_socket_reemplaza_al_primero_de_una_sesion_viva() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(20));
    let mut first = h.open_session();
    first.listen(1);
    first.call(2, "echo", "hola");
    assert!(first.wait_until(|got| replies(got) == [2]));

    let mut second = h.connect(true, RTOKEN, Some(first.state())).expect("toma de control rechazada");
    h.chan.emit(1);
    assert!(second.wait_until(|got| events(got) == [1]), "el nuevo socket no recibe: {:?}", second.got);

    // El socket viejo se cierra y su cierre no cuenta como corte de la sesion.
    let deadline = Instant::now() + LIMIT;
    while !first.closed && Instant::now() < deadline {
        first.poll(Duration::from_millis(50));
    }
    assert!(first.closed, "el socket viejo sigue abierto");
    std::thread::sleep(Duration::from_millis(300));
    h.chan.emit(2);
    assert!(second.wait_until(|got| events(got) == [1, 2]));
    assert!(events(&first.got).is_empty(), "el socket viejo recibio eventos: {:?}", first.got);
    assert_eq!(h.sessions(), 1);
    assert_eq!(h.dropped(), 0);
    let sessions = h.shared.sessions.lock().unwrap();
    let state = sessions.management.get(RTOKEN).unwrap().state.lock().unwrap();
    assert!(state.disconnected_until.is_none(), "el cierre del socket viejo inicio la gracia");
}

// --- Endpoint de la clave de secretos ---

fn http_path(port: u16, method: &str, path: &str, host: Option<&str>, cookie: Option<&str>, origin: Option<&str>, extra: &str) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\n", host.unwrap_or(&format!("127.0.0.1:{port}")));
    if let Some(cookie) = cookie {
        request.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(origin) = origin {
        request.push_str(&format!("Origin: {origin}\r\n"));
    }
    request.push_str(extra);
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();

    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&raw).into_owned();
        if let Some((head, _)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                .unwrap_or(0);
            let start = head.len() + 4;
            if raw.len() >= start + length {
                let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
                return (status, raw[start..start + length].to_vec());
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) => panic!("conexion cerrada antes de la respuesta completa"),
            Ok(n) => raw.extend_from_slice(&buffer[..n]),
            Err(error) => panic!("error leyendo la respuesta: {error}"),
        }
    }
}

fn http(port: u16, method: &str, host: Option<&str>, cookie: Option<&str>, origin: Option<&str>, extra: &str) -> (u16, Vec<u8>) {
    http_path(port, method, SECRET_KEY_PATH, host, cookie, origin, extra)
}

#[test]
fn endpoint_de_la_clave_exige_token_origen_y_metodo() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(20));
    let port = h.port;
    let cookie = format!("{}={TOKEN}", h.shared.cookie_name());
    let wrong_cookie = format!("{}=otro", h.shared.cookie_name());
    let origin = format!("http://127.0.0.1:{port}");
    let post = |host: Option<&str>, cookie: Option<&str>, origin: Option<&str>, extra: &str| http(port, "POST", host, cookie, origin, extra);

    // Sin cookie, con cookie ajena o con otro nombre de cookie.
    assert_eq!(post(None, None, Some(&origin), "").0, 403);
    assert_eq!(post(None, Some(&wrong_cookie), Some(&origin), "").0, 403);
    assert_eq!(post(None, Some(&format!("otra={TOKEN}")), Some(&origin), "").0, 403);
    // Origin ausente, de otro sitio o de otro puerto.
    assert_eq!(post(None, Some(&cookie), None, "").0, 403);
    assert_eq!(post(None, Some(&cookie), Some("http://evil.example"), "").0, 403);
    assert_eq!(post(None, Some(&cookie), Some("http://127.0.0.1:1"), "").0, 403);
    // Peticion marcada como de otro sitio, y Host distinto.
    assert_eq!(post(None, Some(&cookie), Some(&origin), "Sec-Fetch-Site: cross-site\r\n").0, 403);
    assert_eq!(post(Some("evil.example"), Some(&cookie), Some(&origin), "").0, 403);
    // Con cuerpo no se acepta.
    assert_eq!(post(None, Some(&cookie), Some(&origin), "Content-Length: 4\r\n").0, 400);
    // Otros metodos.
    for method in ["PUT", "DELETE", "PATCH"] {
        assert_eq!(http(port, method, None, Some(&cookie), Some(&origin), "").0, 405, "{method}");
    }
    let (status, _) = http(port, "GET", None, Some(&cookie), Some(&origin), "");
    assert_eq!(status, 405);
    assert_ne!(http(port, "GET", None, None, None, "").0, 200);

    // La peticion correcta devuelve la clave de 32 bytes, y nada de lo anterior la filtro.
    let (status, key) = post(None, Some(&cookie), Some(&origin), "");
    assert_eq!(status, 200);
    assert_eq!(key.len(), 32);
    assert_eq!(key.as_slice(), h.shared.secret_key.as_bytes());
}

#[test]
fn la_clave_es_la_misma_tras_reiniciar_con_la_misma_carpeta_de_datos() {
    let dir = tempfile::tempdir().unwrap();
    let fetch = |h: &Harness| {
        let cookie = format!("{}={TOKEN}", h.shared.cookie_name());
        let origin = format!("http://127.0.0.1:{}", h.port);
        let (status, key) = http(h.port, "POST", None, Some(&cookie), Some(&origin), "");
        assert_eq!(status, 200);
        key
    };
    let first = fetch(&Harness::start(dir.path(), Duration::from_secs(20)));
    let second = fetch(&Harness::start(dir.path(), Duration::from_secs(20)));
    assert_eq!(first.len(), 32);
    assert_eq!(first, second);

    let other = tempfile::tempdir().unwrap();
    assert_ne!(first, fetch(&Harness::start(other.path(), Duration::from_secs(20))));
}

#[test]
fn rutas_importar_exigen_token_y_rechazan_id_desconocido() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(20));
    let port = h.port;
    let cookie = format!("{}={TOKEN}", h.shared.cookie_name());

    assert_eq!(http_path(port, "GET", "/importar", None, None, None, "").0, 403);
    assert_eq!(http_path(port, "GET", "/importar/Code", None, None, None, "").0, 403);
    assert_eq!(http_path(port, "DELETE", "/importar", None, None, None, "").0, 403);

    let (status, body) = http_path(port, "GET", "/importar", None, Some(&cookie), None, "");
    assert_eq!(status, 200);
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(parsed["editores"].is_array());
    assert!(parsed.get("pendiente").is_some());

    assert_eq!(http_path(port, "GET", "/importar/Desconocido", None, Some(&cookie), None, "").0, 404);
    assert_eq!(http_path(port, "GET", "/importar/../Code", None, Some(&cookie), None, "").0, 404);

    // Copiar ajustes escribe: ademas del token, exige que lo pida la propia ventana.
    let origin = format!("http://127.0.0.1:{port}");
    assert_eq!(http_path(port, "POST", "/importar/Desconocido", None, None, Some(&origin), "").0, 403);
    assert_eq!(http_path(port, "POST", "/importar/Desconocido", None, Some(&cookie), Some("http://otro.example"), "").0, 403);
    assert_eq!(http_path(port, "POST", "/importar/Desconocido", None, Some(&cookie), Some(&origin), "").0, 404);
    assert_eq!(http_path(port, "POST", "/importar/Code?settings=..", None, Some(&cookie), Some(&origin), "").0, 404);
}

#[test]
fn localhost_solo_sirve_estaticos() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::start(dir.path(), Duration::from_secs(20));
    let cookie = format!("{}={TOKEN}", h.shared.cookie_name());
    for host in [format!("localhost:{}", h.port), format!("abc.localhost:{}", h.port)] {
        assert_eq!(http_path(h.port, "GET", "/static/no-existe.js", Some(&host), None, None, "").0, 404, "{host}");
        // Ni con el token: desde el origen de una webview no se llega a nada mas.
        assert_eq!(http_path(h.port, "GET", "/", Some(&host), Some(&cookie), None, "").0, 403, "{host}");
    }
    let ajeno = format!("maliciosolocalhost:{}", h.port);
    assert_eq!(http_path(h.port, "GET", "/static/no-existe.js", Some(&ajeno), None, None, "").0, 403);
}
