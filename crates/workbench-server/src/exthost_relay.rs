//! Conexion de tipo ExtensionHost: arranca el host real sobre Bun y reenvia bytes entre
//! el WebSocket y su pipe. El workbench habla directamente con el, sin traduccion.

use crate::server::Link;
use crate::ws;
use exthost::pipe::{Listener, Stream, random_ipc_handle};
use exthost::{BackgroundJob, Runtime};
use serde_json::json;
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Lo que VS Code da a las extensiones para `deactivate`, mas un margen.
const GRACE: Duration = Duration::from_secs(6);

/// Frame `Pause` de PersistentProtocol: el cliente no envia nada hasta el `Resume` del host.
const PAUSE: [u8; 13] = [7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

pub(crate) fn run(entry: &Path, data_dir: &Path, reader: &mut BufReader<TcpStream>, link: &Arc<Link>) -> io::Result<()> {
    let name = random_ipc_handle();
    let mut listener = Listener::bind(Path::new(&name))?;
    let (mut child, job) = spawn(entry, data_dir, &name).inspect_err(|error| {
        link.control(&json!({ "type": "error", "reason": format!("No se pudo iniciar Bun: {error}") }));
    })?;
    link.raw(ws::frame(2, &PAUSE));
    link.control(&json!({}));
    let pipe = accept(&mut listener, &mut child)?;
    drop(listener);

    let closing = Arc::new(AtomicBool::new(false));
    let to_client = {
        let (pipe, link, closing) = (pipe.try_clone()?, link.clone(), closing.clone());
        // El plazo permite notar que el cliente se fue aunque el host este callado.
        pipe.set_read_timeout(Some(Duration::from_millis(500)))?;
        std::thread::spawn(move || {
            let mut buffer = vec![0u8; 64 * 1024];
            while !closing.load(Ordering::Relaxed) {
                match (&pipe).read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if !link.raw(ws::frame(2, &buffer[..read])) {
                            break;
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::TimedOut => {}
                    Err(_) => break,
                }
            }
            // Si el host murio, el workbench debe enterarse para ofrecer reiniciarlo.
            link.close();
        })
    };

    let result = loop {
        match ws::read(reader) {
            Ok(ws::Message::Data(data)) => {
                if let Err(error) = (&pipe).write_all(&data) {
                    break Err(error);
                }
            }
            Ok(ws::Message::Ping(data)) => {
                link.raw(ws::frame(10, &data));
            }
            Ok(ws::Message::Close) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    closing.store(true, Ordering::Relaxed);
    drop(pipe);
    let _ = to_client.join();
    let deadline = Instant::now() + GRACE;
    while child.try_wait()?.is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Cierra el job: Windows termina lo que quede del host y sus hijos.
    drop(job);
    let _ = child.wait();
    result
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

pub(crate) fn needs_file_root_preload(entry: &Path) -> bool {
    entry.parent().is_some_and(|dir| dir.join("node_modules").is_dir())
}

fn spawn(entry: &Path, data_dir: &Path, pipe: &str) -> io::Result<(Child, BackgroundJob)> {
    let mut command = Command::new(Runtime::Bun.executable());
    // Mismos argumentos que `Runtime::runtime_args`: sin .env del proyecto y con el export que pide git.
    command.args(["--conditions=module-sync", "--no-env-file"]);
    if needs_file_root_preload(entry) {
        let preload = data_dir.join("exthost-preload.mjs");
        std::fs::write(&preload, FILE_ROOT_PRELOAD)?;
        command.arg("--preload").arg(preload);
    }
    command
        .arg(entry)
        .args(["--type=extensionHost", "--transformURIs", "--useHostProxy=false", "--skipWorkspaceStorageLock"])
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
