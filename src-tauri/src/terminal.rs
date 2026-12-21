//! Terminal integrada (fase de "muebles finos") — PTY real con `portable-pty`.
//!
//! Cada sesión abre una ConPTY (Windows) con PowerShell, un hilo lector
//! emite `terminal-output` { id, data } al frontend (xterm.js) y los
//! comandos `terminal_write/resize/close` controlan la sesión.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use tauri::{AppHandle, Emitter, Manager};

struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    _child: Box<dyn Child + Send + Sync>,
}

static TERMINALS: OnceLock<Mutex<HashMap<String, TerminalSession>>> = OnceLock::new();

fn terminals() -> &'static Mutex<HashMap<String, TerminalSession>> {
    TERMINALS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn default_shell() -> CommandBuilder {
    // PowerShell por defecto en Windows; CMD como fallback si falta.
    let shell = if which("powershell.exe") || which("pwsh.exe") {
        "powershell.exe"
    } else {
        "cmd.exe"
    };
    let mut cmd = CommandBuilder::new(shell);
    if let Some(comspec) = std::env::var_os("COMSPEC") {
        cmd.env("COMSPEC", comspec);
    }
    cmd
}

fn which(name: &str) -> bool {
    let paths = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&paths)
        .map(|p| p.join(name))
        .any(|p| p.is_file())
}

/// Crea una sesión de terminal en `cwd` (o el vault si no se pasa cwd).
#[tauri::command]
pub async fn terminal_create(
    app: AppHandle,
    id: String,
    cwd: Option<String>,
) -> Result<(), String> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| e.to_string())?;

    let mut cmd = default_shell();
    let workdir = match cwd {
        Some(c) => Some(PathBuf::from(c)),
        None => {
            // cwd por defecto: la raíz del vault si hay uno abierto
            let state = app.try_state::<crate::state::AppState>();
            state
                .and_then(|s| s.vault.lock().unwrap().clone())
        }
    };
    if let Some(dir) = workdir {
        if dir.is_dir() {
            cmd.cwd(dir);
        }
    }

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("no se pudo abrir la terminal: {e}"))?;

    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let master = pair.master;

    // Hilo lector: bytes de la PTY → evento al frontend.
    let app2 = app.clone();
    let session_id = id.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let data = String::from_utf8_lossy(&buf[..n]).to_string();
                    let _ = app2.emit(
                        "terminal-output",
                        serde_json::json!({ "id": session_id, "data": data }),
                    );
                }
                Err(_) => break,
            }
        }
        // El proceso terminó: avisamos al frontend.
        let _ = app2.emit(
            "terminal-exit",
            serde_json::json!({ "id": session_id }),
        );
        terminals().lock().unwrap().remove(&session_id);
    });

    terminals().lock().unwrap().insert(
        id,
        TerminalSession {
            master,
            writer,
            _child: child,
        },
    );
    Ok(())
}

/// Escribe datos crudos (teclas del usuario) en la PTY.
#[tauri::command]
pub async fn terminal_write(id: String, data: String) -> Result<(), String> {
    let mut terminals = terminals().lock().unwrap();
    let Some(session) = terminals.get_mut(&id) else {
        return Err("sesión de terminal no encontrada".into());
    };
    session
        .writer
        .write_all(data.as_bytes())
        .and_then(|_| session.writer.flush())
        .map_err(|e| e.to_string())
}

/// Redimensiona la PTY (desde el evento onResize de xterm.js).
#[tauri::command]
pub async fn terminal_resize(id: String, cols: u16, rows: u16) -> Result<(), String> {
    let terminals = terminals().lock().unwrap();
    let Some(session) = terminals.get(&id) else {
        return Err("sesión de terminal no encontrada".into());
    };
    session
        .master
        .resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| e.to_string())
}

/// Cierra la sesión (mata el proceso hijo).
#[tauri::command]
pub async fn terminal_close(id: String) -> Result<(), String> {
    let mut terminals = terminals().lock().unwrap();
    if let Some(mut session) = terminals.remove(&id) {
        let _ = session._child.kill();
    }
    Ok(())
}
