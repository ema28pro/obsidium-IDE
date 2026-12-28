//! Un terminal: arranque, salida, reenvio y cierre.

use super::*;

const HIGH_WATERMARK: usize = 100_000;
const REPLAY_LIMIT: usize = 512 * 1024;
const DATA_WINDOW: Duration = Duration::from_millis(5);
/// Lo que cabe en el pipe de la terminal en Windows.
const PIPE_SIZE: usize = 4096;
/// Limite para `taskkill`/`kill`: cerrar una ventana nunca debe bloquearse.
const KILL_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub(super) struct Launch {
    pub(super) executable: String,
    pub(super) args: Vec<String>,
    /// Argumentos que cargan la integracion con el editor, o por que no se carga.
    pub(super) injected: Result<Vec<String>, &'static str>,
    pub(super) nonce: String,
    pub(super) cwd: PathBuf,
    pub(super) env: HashMap<String, String>,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) persistent: bool,
    pub(super) workspace_id: String,
    pub(super) workspace_name: String,
}

pub(super) struct ProcessState {
    pub(super) master: Option<Box<dyn MasterPty + Send>>,
    pub(super) killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    pub(super) pid: u32,
    pub(super) started: bool,
    pub(super) exited: bool,
    pub(super) exit_code: Option<i32>,
    pub(super) orphan: bool,
    pub(super) answered: bool,
    pub(super) paused: bool,
    pub(super) unacknowledged: usize,
    pub(super) replay: String,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) title: String,
    pub(super) title_source: i32,
    pub(super) icon: Json,
    pub(super) color: Json,
    pub(super) fixed_dimensions: Json,
}

pub(super) struct Terminal {
    pub(super) id: i32,
    pub(super) launch: Launch,
    pub(super) state: Mutex<ProcessState>,
    /// Aparte de `state`: escribir puede bloquear hasta que el programa lea.
    pub(super) writer: Mutex<Option<Box<dyn Write + Send>>>,
    pub(super) flow: Condvar,
    pub(super) listeners: Listeners,
    pub(super) processes: Weak<Mutex<HashMap<i32, Arc<Terminal>>>>,
}

impl Terminal {
    pub(super) fn emit(&self, event: &str, value: Json) {
        let sinks = self.listeners.lock().map(|all| {
            all.get(event)
                .map(|sinks| sinks.values().cloned().collect::<Vec<_>>())
                .unwrap_or_default()
        }).unwrap_or_default();
        let value = Value::Json(value);
        for sink in sinks {
            let _ = sink(value.clone());
        }
    }

    fn emit_data(&self, data: String) {
        if data.is_empty() {
            return;
        }
        let count = data.encode_utf16().count();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.replay.push_str(&data);
        if state.replay.len() > REPLAY_LIMIT {
            let mut start = state.replay.len() - REPLAY_LIMIT;
            while !state.replay.is_char_boundary(start) {
                start += 1;
            }
            state.replay.drain(..start);
        }
        state.unacknowledged = state.unacknowledged.saturating_add(count);
        if state.unacknowledged > HIGH_WATERMARK {
            state.paused = true;
        }
        drop(state);
        self.emit(
            "$onProcessDataEvent",
            json!({ "id": self.id, "event": data }),
        );
    }

    fn emit_ready_and_properties(&self, pid: u32, title: &str) {
        let windows_pty = if cfg!(windows) {
            json!({ "backend": "conpty", "buildNumber": windows_build_number() })
        } else {
            Json::Null
        };
        let mut ready = json!({ "id": self.id, "event": { "pid": pid, "cwd": self.launch.cwd.to_string_lossy(), "windowsPty": windows_pty } });
        if !cfg!(windows) {
            if let Some(event) = ready.get_mut("event").and_then(Json::as_object_mut) {
                event.remove("windowsPty");
            }
        }
        self.emit("$onProcessReadyEvent", ready);
        let property = |name: &str, value: Json| self.emit("$onDidChangeProperty", json!({ "id": self.id, "property": { "type": name, "value": value } }));
        property("title", json!(title));
        match self.launch.injected {
            Ok(_) => property("usedShellIntegrationInjection", json!(true)),
            Err(reason) => {
                property("failedShellIntegrationActivation", json!(true));
                property("shellIntegrationInjectionFailureReason", json!(reason));
            }
        }
        if let Some(shell_type) = shell_type_for(&self.launch.executable) {
            property("shellType", json!(shell_type));
        }
    }

    fn trigger_replay(&self) {
        let replay = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let event = json!({
                "id": self.id,
                "event": {
                    "events": [{ "cols": state.cols, "rows": state.rows, "data": state.replay }],
                    "commands": { "isWindowsPty": cfg!(windows), "hasRichCommandDetection": false, "commands": [], "promptInputModel": null }
                }
            });
            state.unacknowledged = 0;
            if state.paused {
                state.paused = false;
                self.flow.notify_all();
            }
            event
        };
        self.emit("$onProcessReplayEvent", replay);
    }

    pub(super) fn start(self: &Arc<Self>) -> Result<Json, IpcError> {
        let already_started = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.exited {
                return Ok(json!({ "message": "Terminal process has already exited" }));
            }
            if state.started {
                Some((state.pid, state.title.clone()))
            } else {
                state.started = true;
                None
            }
        };
        if let Some((pid, title)) = already_started {
            // Proceso ya vivo tras recargar: re-emite listo, propiedades y replay (`ptyService.ts`).
            self.emit_ready_and_properties(pid, &title);
            self.trigger_replay();
            return Ok(Json::Null);
        }

        let system = native_pty_system();
        let pair = system.openpty(PtySize {
            rows: self.launch.rows.max(1),
            cols: self.launch.cols.max(1),
            pixel_width: 0,
            pixel_height: 0,
        }).map_err(|e| {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).started = false;
            IpcError::new("Error", format!("Could not create terminal: {e}"))
        })?;

        let mut command = CommandBuilder::new(&self.launch.executable);
        command.args(self.launch.injected.as_ref().unwrap_or(&self.launch.args));
        command.cwd(&self.launch.cwd);
        command.env_clear();
        for (key, value) in &self.launch.env {
            command.env(key, value);
        }
        let reader = pair.master.try_clone_reader().map_err(|e| {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).started = false;
            IpcError::new("Error", format!("Could not read terminal output: {e}"))
        })?;
        let writer = pair.master.take_writer().map_err(|e| {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).started = false;
            IpcError::new("Error", format!("Could not write to terminal: {e}"))
        })?;
        let mut child = pair.slave.spawn_command(command).map_err(|e| {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).started = false;
            IpcError::new("Error", format!("Could not launch terminal: {e}"))
        })?;
        let pid = child.process_id().unwrap_or(0);
        let master = pair.master;
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.master = Some(master);
            state.killer = Some(child.clone_killer());
            state.pid = pid;
        }
        *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(writer);

        let title = Path::new(&self.launch.executable).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.emit_ready_and_properties(pid, &title);

        // ConPTY no cierra la lectura cuando muere el programa: hay que esperar al proceso y soltar el pty.
        let terminal = Arc::clone(self);
        thread::Builder::new().name(format!("terminal-wait-{}", self.id)).spawn(move || {
            let code = child.wait().map(|status| status.exit_code() as i32).unwrap_or(1);
            let master = {
                let mut state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
                state.exited = true;
                state.exit_code = Some(code);
                state.master.take()
            };
            terminal.flow.notify_all();
            terminal.writer.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(master);
        }).map_err(|e| self.abort_start(format!("Could not wait for terminal: {e}")))?;

        let terminal = Arc::clone(self);
        thread::Builder::new().name(format!("terminal-reader-{}", self.id)).spawn(move || {
            terminal.read_output(reader);
        }).map_err(|e| self.abort_start(format!("Could not start terminal reader: {e}")))?;
        Ok(self.launch.injected.as_ref().map_or(Json::Null, |args| json!({ "injectedArgs": args })))
    }

    fn read_output(&self, mut reader: Box<dyn Read + Send>) {
        let mut buf = vec![0u8; 64 * 1024];
        let mut carry = Vec::new();
        loop {
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                while state.paused && !state.exited {
                    state = self.flow.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    carry.extend_from_slice(&buf[..n]);
                    let text = decode_utf8(&mut carry, false);
                    if !text.is_empty() {
                        // Junta en un mensaje lo que llega a goteo. Con el pipe lleno hay mas esperando: parar
                        // ahi dejaria la salida en menos de 1 MB por segundo.
                        if n < PIPE_SIZE {
                            thread::sleep(DATA_WINDOW);
                        }
                        self.emit_data(text);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let tail = decode_utf8(&mut carry, true);
        if !tail.is_empty() {
            self.emit_data(tail);
        }
        let code = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            while state.exit_code.is_none() {
                state = self.flow.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            state.exit_code
        };
        if let Some(processes) = self.processes.upgrade() {
            processes.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
        }
        self.emit("$onProcessExitEvent", json!({ "id": self.id, "event": code }));
    }

    /// El programa ya corre pero nadie lo va a atender: no debe quedar vivo ni en la lista.
    fn abort_start(&self, message: String) -> IpcError {
        self.kill();
        let master = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.exited = true;
            state.master.take()
        };
        self.writer.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(master);
        if let Some(processes) = self.processes.upgrade() {
            processes.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
        }
        IpcError::new("Error", message)
    }

    /// Termina el programa y todo lo que lanzo.
    pub(super) fn kill(&self) {
        let (pid, killer) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.exited || state.pid == 0 {
                return;
            }
            (state.pid, state.killer.take())
        };
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("taskkill.exe");
            command.args(["/PID", &pid.to_string(), "/T", "/F"]);
            exthost::hide_console(&mut command);
            command
        };
        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new("kill");
            command.args(["-KILL", "--", &format!("-{pid}")]);
            command
        };
        run_bounded(&mut command, KILL_TIMEOUT);
        if let Some(mut killer) = killer {
            let _ = killer.kill();
        }
    }

    pub(super) fn write(&self, bytes: &[u8]) -> Result<(), IpcError> {
        // Escribir en un terminal que acaba de cerrarse no es un error, como en ptyService.
        match self.writer.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(writer) => writer.write_all(bytes).and_then(|_| writer.flush())
                .map_err(|e| IpcError::new("Error", format!("Terminal input failed: {e}"))),
            None => Ok(()),
        }
    }

    pub(super) fn resize(&self, cols: i32, rows: i32) -> Result<(), IpcError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cols = cols.clamp(1, u16::MAX as i32) as u16;
        state.rows = rows.clamp(1, u16::MAX as i32) as u16;
        if let Some(master) = state.master.as_ref() {
            master.resize(PtySize {
                rows: state.rows,
                cols: state.cols,
                pixel_width: 0,
                pixel_height: 0,
            }).map_err(|e| IpcError::new("Error", format!("Terminal resize failed: {e}")))?;
        }
        Ok(())
    }

    /// Solo lo usan las pruebas; el servidor emite el replay desde `$start`/`$attachToProcess`.
    #[cfg(test)]
    pub(super) fn replay(&self) -> Json {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "id": self.id,
            "event": {
                "events": [{ "cols": state.cols, "rows": state.rows, "data": state.replay }],
                "commands": { "isWindowsPty": cfg!(windows), "hasRichCommandDetection": false, "commands": [], "promptInputModel": null }
            }
        })
    }

    pub(super) fn details(&self) -> Json {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "id": self.id,
            "pid": state.pid,
            "title": state.title,
            "titleSource": state.title_source,
            "cwd": self.launch.cwd.to_string_lossy(),
            "workspaceId": self.launch.workspace_id,
            "workspaceName": self.launch.workspace_name,
            "isOrphan": state.orphan,
            "icon": state.icon,
            "color": state.color,
            "fixedDimensions": state.fixed_dimensions,
            "environmentVariableCollections": null,
            "hasChildProcesses": false,
            "shellIntegrationNonce": self.launch.nonce
        })
    }
}

pub(super) fn decode_utf8(carry: &mut Vec<u8>, flush: bool) -> String {
    let mut output = String::new();
    let mut offset = 0;
    while offset < carry.len() {
        match std::str::from_utf8(&carry[offset..]) {
            Ok(text) => {
                output.push_str(text);
                offset = carry.len();
            }
            Err(error) => {
                let valid = error.valid_up_to();
                output.push_str(std::str::from_utf8(&carry[offset..offset + valid]).unwrap_or(""));
                offset += valid;
                if let Some(invalid) = error.error_len() {
                    output.push('\u{FFFD}');
                    offset += invalid;
                } else if flush {
                    output.push('\u{FFFD}');
                    offset = carry.len();
                } else {
                    break;
                }
            }
        }
    }
    carry.drain(..offset);
    output
}

#[cfg(windows)]
fn windows_build_number() -> u32 {
    static BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut command = Command::new("reg.exe");
        command.args(["query", r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "/v", "CurrentBuildNumber"]);
        exthost::hide_console(&mut command);
        let output = command.output();
        output.ok().and_then(|output| {
            String::from_utf8_lossy(&output.stdout).lines().find_map(|line| {
                line.split_whitespace().last().and_then(|value| value.parse::<u32>().ok())
            })
        }).unwrap_or(0)
    })
}

#[cfg(not(windows))]
fn windows_build_number() -> u32 {
    0
}
