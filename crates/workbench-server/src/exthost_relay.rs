//! Conexion de tipo ExtensionHost: arranca el host real sobre Bun o Node y reenvia frames enteros
//! entre el WebSocket y su pipe, manteniendo vivo el host si el socket cae temporalmente.

use crate::protocol::{FrameAssembler, FrameKind, PAUSE_FRAME, Protocol, REPLAY_REQUEST_FRAME, RESUME_FRAME};
use crate::server::{WsWriter, short_token};
use crate::ws;
use exthost::pipe::{Listener, Stream, random_ipc_handle};
use exthost::{BackgroundJob, Runtime};
use serde_json::json;
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Lo que VS Code da a las extensiones para `deactivate`, mas un margen.
const GRACE: Duration = Duration::from_secs(6);
/// Lo que se espera a un host que no lee antes de darlo por colgado.
const HUNG_HOST: Duration = Duration::from_secs(30);

struct RelayState {
    generation: u64,
    disconnected_until: Option<Instant>,
}

struct ChildResources {
    child: Child,
    job: BackgroundJob,
}

/// Sesion de extension host que sobrevive a cortes del WebSocket sobre su pipe con Bun.
pub(crate) struct ExtHostSession {
    token: String,
    pipe_write: Mutex<Option<Stream>>,
    writer: Mutex<Option<Arc<WsWriter>>>,
    state: Mutex<RelayState>,
    child: Mutex<Option<ChildResources>>,
    disposed: AtomicBool,
}

impl ExtHostSession {
    pub(crate) fn start(
        entry: &Path,
        data_dir: &Path,
        token: String,
        writer: Arc<WsWriter>,
        on_exit: Box<dyn FnOnce() + Send>,
    ) -> io::Result<Arc<Self>> {
        let name = random_ipc_handle();
        let mut listener = Listener::bind(Path::new(&name))?;
        let (mut child, job) = spawn(entry, data_dir, &name).inspect_err(|error| {
            let mut proto = Protocol::new();
            let err = json!({ "type": "error", "reason": format!("No se pudo iniciar el extension host: {error}") });
            writer.send_binary(&proto.send_control(err.to_string().as_bytes()));
        })?;
        // El cliente pausa hasta que el host envie Resume por el pipe.
        let mut proto = Protocol::new();
        writer.send_binary(&PAUSE_FRAME);
        writer.send_binary(&proto.send_control(b"{}"));
        let pipe = accept(&mut listener, &mut child)?;
        drop(listener);

        let pipe_read = pipe.try_clone()?;
        pipe_read.set_read_timeout(Some(Duration::from_millis(500)))?;

        let session = Arc::new(Self {
            token,
            pipe_write: Mutex::new(Some(pipe)),
            writer: Mutex::new(Some(writer)),
            state: Mutex::new(RelayState { generation: 1, disconnected_until: None }),
            child: Mutex::new(Some(ChildResources { child, job })),
            disposed: AtomicBool::new(false),
        });

        let reader_session = Arc::clone(&session);
        let thread_name = format!("exthost-pipe-{}", short_token(&session.token));
        std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                reader_session.pump_from_host(pipe_read);
                reader_session.dispose();
                on_exit();
                reader_session.reap_child();
            })?;

        Ok(session)
    }

    fn pump_from_host(&self, pipe_read: Stream) {
        let short = short_token(&self.token);
        let mut assembler = FrameAssembler::default();
        let mut buffer = vec![0u8; 64 * 1024];
        while !self.disposed.load(Ordering::Acquire) {
            match (&pipe_read).read(&mut buffer) {
                Ok(0) => {
                    eprintln!("[workbench] exthost ({short}): el host cerro el pipe");
                    break;
                }
                Ok(read) => match assembler.push(&buffer[..read]) {
                    Ok(frames) => {
                        for frame in frames {
                            // Si no hay WebSocket activo, se descarta; el host reenviara al recibir ReplayRequest.
                            let writer = self.writer.lock().unwrap_or_else(|e| e.into_inner()).clone();
                            if let Some(writer) = writer {
                                let _ = writer.send_binary(&frame.bytes);
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("[workbench] exthost ({short}): frame invalido desde host: {error}");
                        break;
                    }
                },
                Err(error) if error.kind() == ErrorKind::TimedOut => {}
                Err(error) => {
                    eprintln!("[workbench] exthost ({short}): error leyendo pipe del host: {error}");
                    break;
                }
            }
        }
    }

    fn reap_child(&self) {
        let Some(mut res) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let deadline = Instant::now() + GRACE;
        while matches!(res.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            self.close_pipe();
            std::thread::sleep(Duration::from_millis(50));
        }
        // Cierra el job: Windows termina lo que quede del host y sus hijos.
        drop(res.job);
        let _ = res.child.wait();
    }

    /// Engancha un WebSocket nuevo al host vivo, envia Resume al cliente y pide replay a Bun.
    pub(crate) fn accept_reconnection(&self, new_writer: Arc<WsWriter>) -> Option<u64> {
        if self.disposed.load(Ordering::Acquire) {
            return None;
        }
        let generation = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if self.disposed.load(Ordering::Acquire) {
                return None;
            }
            state.generation += 1;
            state.disconnected_until = None;
            state.generation
        };
        let old = self.writer.lock().unwrap_or_else(|e| e.into_inner()).replace(new_writer.clone());
        if let Some(old) = old {
            old.abort();
        }
        let Some(mut pipe) = self.wait_for_pipe() else {
            eprintln!("[workbench] exthost ({}): el host no responde, se cierra", short_token(&self.token));
            self.dispose();
            return None;
        };
        // El handshake ya mando Pause y {}; ahora reanudamos al cliente y pedimos replay a Bun.
        let _ = new_writer.send_binary(&RESUME_FRAME);
        if let Some(pipe) = pipe.as_mut() {
            if let Err(error) = pipe.write_all(&REPLAY_REQUEST_FRAME) {
                eprintln!("[workbench] exthost ({}): fallo enviando ReplayRequest: {error}", short_token(&self.token));
            }
        }
        eprintln!("[workbench] exthost ({}): cliente reconectado al host vivo", short_token(&self.token));
        Some(generation)
    }

    /// Si el host no lee, una escritura anterior tiene el pipe tomado para siempre.
    fn wait_for_pipe(&self) -> Option<MutexGuard<'_, Option<Stream>>> {
        let deadline = Instant::now() + HUNG_HOST;
        loop {
            if let Ok(pipe) = self.pipe_write.try_lock() {
                return Some(pipe);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Asi se entera el host de que debe cerrarse. Si no lee, el pipe esta tomado: no se espera, y `reap_child` lo termina.
    fn close_pipe(&self) {
        if let Ok(mut pipe) = self.pipe_write.try_lock() {
            pipe.take();
        }
    }

    /// Lee frames del cliente y los escribe enteros al pipe. Devuelve `true` si llego `Disconnect`.
    pub(crate) fn serve_client(
        &self,
        reader: &mut BufReader<TcpStream>,
        writer: &Arc<WsWriter>,
        initial_chunk: &[u8],
        generation: u64,
        grace: Duration,
    ) -> io::Result<bool> {
        let short = short_token(&self.token);
        let mut assembler = FrameAssembler::default();
        if !initial_chunk.is_empty() && self.forward_to_host(&mut assembler, initial_chunk)? {
            return Ok(true);
        }
        loop {
            match ws::read(reader) {
                Ok(ws::Message::Data(data)) => match self.forward_to_host(&mut assembler, &data) {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("[workbench] exthost ({short}): error reenviando al host: {error}");
                        break;
                    }
                },
                Ok(ws::Message::Ping(data)) => {
                    let _ = writer.send_raw(ws::frame(10, &data));
                }
                Ok(ws::Message::Close) => {
                    eprintln!("[workbench] exthost ({short}): cliente cerro WebSocket");
                    let _ = writer.send_raw(ws::frame(8, &[]));
                    break;
                }
                Err(error) => {
                    eprintln!("[workbench] exthost ({short}): error leyendo WebSocket: {error}");
                    break;
                }
            }
        }
        self.on_socket_dropped(writer, generation, grace);
        Ok(false)
    }

    fn forward_to_host(&self, assembler: &mut FrameAssembler, chunk: &[u8]) -> io::Result<bool> {
        let frames = assembler
            .push(chunk)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
        for frame in frames {
            if frame.kind == FrameKind::Disconnect {
                eprintln!("[workbench] exthost ({}): Disconnect recibido", short_token(&self.token));
                return Ok(true);
            }
            let mut guard = self.pipe_write.lock().unwrap_or_else(|e| e.into_inner());
            let Some(pipe) = guard.as_mut() else {
                return Err(io::Error::new(ErrorKind::BrokenPipe, "pipe cerrado"));
            };
            pipe.write_all(&frame.bytes)?;
        }
        Ok(false)
    }

    fn on_socket_dropped(&self, writer: &Arc<WsWriter>, generation: u64, grace: Duration) {
        {
            let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|current| Arc::ptr_eq(current, writer)) {
                if let Some(old) = guard.take() {
                    old.close();
                }
            }
        }
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation == generation {
            state.disconnected_until = Some(Instant::now() + grace);
            eprintln!(
                "[workbench] exthost ({}): socket caido, host sigue vivo ({}s de gracia)",
                short_token(&self.token),
                grace.as_secs()
            );
        }
    }

    pub(crate) fn shorten_grace(&self, now: Instant, short_grace: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let shorter = now + short_grace;
        if let Some(deadline) = state.disconnected_until.as_mut().filter(|deadline| shorter < **deadline) {
            *deadline = shorter;
            eprintln!("[workbench] exthost ({}): espera de reconexion acortada a {}s", short_token(&self.token), short_grace.as_secs());
        }
    }

    pub(crate) fn is_grace_expired(&self, now: Instant) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .disconnected_until
            .is_some_and(|deadline| now >= deadline)
    }

    pub(crate) fn dispose(&self) {
        if self.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.state.lock().unwrap_or_else(|e| e.into_inner()).disconnected_until = None;
        if let Some(writer) = self.writer.lock().unwrap_or_else(|e| e.into_inner()).take() {
            writer.close();
        }
        self.close_pipe();
    }
}

/// `bootstrap-exthost.js` vive en `out-exthost/` junto a `node_modules/`, pero VS Code
/// resuelve `vs/../../node_modules` asumiendo que `_VSCODE_FILE_ROOT` apunta a `<appRoot>/out`.
const FILE_ROOT_PRELOAD: &str = r#"import { existsSync } from "node:fs";
import { join } from "node:path";
let root;
Object.defineProperty(globalThis, "_VSCODE_FILE_ROOT", {
  configurable: true,
  enumerable: true,
  get: () => root,
  set: (v) => { root = typeof v === "string" && existsSync(join(v, "node_modules")) ? join(v, "out") : v; },
});
"#;

/// Solo se escribe si cambia: al abrir varias ventanas a la vez, otro host puede estar leyendolo.
fn write_preload(cwd: &Path) -> io::Result<PathBuf> {
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let path = cwd.join("exthost-preload.mjs");
    if !std::fs::read(&path).is_ok_and(|current| current == FILE_ROOT_PRELOAD.as_bytes()) {
        std::fs::write(&path, FILE_ROOT_PRELOAD)?;
    }
    Ok(path)
}

pub(crate) fn needs_file_root_preload(entry: &Path) -> bool {
    entry.parent().is_some_and(|dir| dir.join("node_modules").is_dir())
}

/// Carpeta de trabajo del host: la de datos, que siempre existe y no es un repo ni un proyecto.
/// Sin esto Bun hereda la de obsidium.exe (el repo de Obsidium) y git o las extensiones
/// podrian descubrirla y pedir confianza para ella.
pub(crate) fn host_cwd(data_dir: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(data_dir)?;
    std::path::absolute(data_dir)
}

fn file_url(path: &Path) -> String {
    let encoded: String = crate::environment::uri_path(path)
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("file://{encoded}")
}

pub(crate) fn spawn_args(
    runtime: Runtime,
    entry: &Path,
    preload: Option<&Path>,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> =
        runtime.runtime_args().iter().map(Into::into).collect();
    if let Some(preload) = preload {
        match runtime {
            Runtime::Bun => {
                args.push("--preload".into());
                args.push(preload.as_os_str().to_owned());
            }
            Runtime::Node => {
                args.push("--import".into());
                args.push(file_url(preload).into());
            }
        }
    }
    args.push(entry.as_os_str().to_owned());
    args.extend(
        [
            "--type=extensionHost",
            "--transformURIs",
            "--useHostProxy=false",
            "--skipWorkspaceStorageLock",
        ]
        .into_iter()
        .map(Into::into),
    );
    args
}

fn spawn(entry: &Path, data_dir: &Path, pipe: &str) -> io::Result<(Child, BackgroundJob)> {
    let cwd = host_cwd(data_dir)?;
    // Con otra carpeta de trabajo, las rutas relativas dejarian de apuntar al mismo sitio.
    let entry = std::path::absolute(entry)?;
    let runtime = Runtime::bundled();
    let preload = if needs_file_root_preload(&entry) {
        Some(write_preload(&cwd)?)
    } else {
        None
    };
    let mut command = Command::new(runtime.executable());
    command.current_dir(&cwd);
    command.args(spawn_args(runtime, &entry, preload.as_deref()));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    // Si se abre desde la terminal de otro VS Code, sus variables no deben llegar al host.
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("VSCODE_") || name == "ELECTRON_RUN_AS_NODE" || name == "NODE_OPTIONS" {
            command.env_remove(&key);
        }
    }
    command
        .env("VSCODE_EXTHOST_IPC_HOOK", pipe)
        .env("VSCODE_HANDLES_UNCAUGHT_ERRORS", "true")
        .env("DO_NOT_TRACK", "1");
    BackgroundJob::spawn_host(&mut command)
}

fn accept(listener: &mut Listener, child: &mut Child) -> io::Result<Stream> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match listener.accept(Some(Duration::from_millis(200))) {
            Err(error) if error.kind() == ErrorKind::TimedOut => {
                if let Some(status) = child.try_wait()? {
                    return Err(io::Error::other(format!("el extension host termino al arrancar: {status}")));
                }
                if Instant::now() > deadline {
                    return Err(error);
                }
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seleccion_y_argumentos_por_motor() {
        let dir = tempfile::tempdir().unwrap();
        let suffix = std::env::consts::EXE_SUFFIX;
        let exe = dir.path().join(format!("obsidium{suffix}"));
        let bun = dir.path().join(format!("bun{suffix}"));
        let node = dir.path().join(format!("node{suffix}"));

        assert_eq!(Runtime::bundled_for(&exe), Runtime::Bun);
        std::fs::write(&node, b"").unwrap();
        assert_eq!(Runtime::bundled_for(&exe), Runtime::Node);
        std::fs::write(&bun, b"").unwrap();
        assert_eq!(Runtime::bundled_for(&exe), Runtime::Bun);

        #[cfg(windows)]
        let (entry, preload, expected_url) = (
            Path::new(r"C:\app\out-exthost\bootstrap-exthost.js"),
            Path::new(r"C:\datos\Mi Carpeta\exthost-preload.mjs"),
            "file:///c:/datos/Mi%20Carpeta/exthost-preload.mjs",
        );
        #[cfg(not(windows))]
        let (entry, preload, expected_url) = (
            Path::new("/app/out-exthost/bootstrap-exthost.js"),
            Path::new("/datos/Mi Carpeta/exthost-preload.mjs"),
            "file:///datos/Mi%20Carpeta/exthost-preload.mjs",
        );

        let entry_s = entry.to_str().unwrap();
        let preload_s = preload.to_str().unwrap();

        let bun_args: Vec<String> = spawn_args(Runtime::Bun, entry, Some(preload))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            bun_args,
            [
                "--conditions=module-sync",
                "--no-env-file",
                "--preload",
                preload_s,
                entry_s,
                "--type=extensionHost",
                "--transformURIs",
                "--useHostProxy=false",
                "--skipWorkspaceStorageLock",
            ]
        );

        let node_args: Vec<String> = spawn_args(Runtime::Node, entry, Some(preload))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            node_args,
            [
                "--import",
                expected_url,
                entry_s,
                "--type=extensionHost",
                "--transformURIs",
                "--useHostProxy=false",
                "--skipWorkspaceStorageLock",
            ]
        );

        let node_sin_preload: Vec<String> = spawn_args(Runtime::Node, entry, None)
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(node_sin_preload[0], entry_s);
    }
}
