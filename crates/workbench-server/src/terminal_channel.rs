//! `remoteterminal`: terminales sobre `portable-pty`, segun `ptyService.ts` y `terminalProcess.ts`.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::environment::remote_uri;
use crate::value::Value;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::{Map, Value as Json, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

const HIGH_WATERMARK: usize = 100_000;
const LOW_WATERMARK: usize = 5_000;
const REPLAY_LIMIT: usize = 512 * 1024;
const DATA_WINDOW: Duration = Duration::from_millis(5);
/// Lo que cabe en el pipe de la terminal en Windows.
const PIPE_SIZE: usize = 4096;
/// Margen para la salida pendiente al cerrar (`ShutdownConstants.DataFlushTimeout`).
const FLUSH: Duration = Duration::from_millis(250);
/// Limite para `taskkill`/`kill`: cerrar una ventana nunca debe bloquearse.
const KILL_TIMEOUT: Duration = Duration::from_secs(3);
/// Una ventana viva contesta enseguida si el terminal es suyo.
const ORPHAN_REPLY: Duration = Duration::from_millis(500);

type Processes = Arc<Mutex<HashMap<i32, Arc<Terminal>>>>;
type Listeners = Arc<Mutex<HashMap<String, HashMap<u64, EventSink>>>>;

struct EventSubscription {
    event: String,
    id: u64,
    listeners: Weak<Mutex<HashMap<String, HashMap<u64, EventSink>>>>,
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        if let Some(listeners) = self.listeners.upgrade() {
            if let Ok(mut listeners) = listeners.lock() {
                if let Some(sinks) = listeners.get_mut(&self.event) {
                    sinks.remove(&self.id);
                    if sinks.is_empty() {
                        listeners.remove(&self.event);
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
struct Launch {
    executable: String,
    args: Vec<String>,
    cwd: PathBuf,
    env: HashMap<String, String>,
    cols: u16,
    rows: u16,
    persistent: bool,
    workspace_id: String,
    workspace_name: String,
}

struct ProcessState {
    master: Option<Box<dyn MasterPty + Send>>,
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    pid: u32,
    started: bool,
    exited: bool,
    exit_code: Option<i32>,
    orphan: bool,
    answered: bool,
    paused: bool,
    unacknowledged: usize,
    replay: String,
    cols: u16,
    rows: u16,
    title: String,
    title_source: i32,
    icon: Json,
    color: Json,
    fixed_dimensions: Json,
}

struct Terminal {
    id: i32,
    launch: Launch,
    state: Mutex<ProcessState>,
    /// Aparte de `state`: escribir puede bloquear hasta que el programa lea.
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    flow: Condvar,
    listeners: Listeners,
    processes: Weak<Mutex<HashMap<i32, Arc<Terminal>>>>,
}

impl Terminal {
    fn emit(&self, event: &str, value: Json) {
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
        self.emit("$onDidChangeProperty", json!({ "id": self.id, "property": { "type": "title", "value": title } }));
        if let Some(shell_type) = shell_type_for(&self.launch.executable) {
            self.emit("$onDidChangeProperty", json!({ "id": self.id, "property": { "type": "shellType", "value": shell_type } }));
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

    fn start(self: &Arc<Self>) -> Result<Json, IpcError> {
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
        command.args(&self.launch.args);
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
        Ok(Json::Null)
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
    fn kill(&self) {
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

    fn write(&self, bytes: &[u8]) -> Result<(), IpcError> {
        // Escribir en un terminal que acaba de cerrarse no es un error, como en ptyService.
        match self.writer.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(writer) => writer.write_all(bytes).and_then(|_| writer.flush())
                .map_err(|e| IpcError::new("Error", format!("Terminal input failed: {e}"))),
            None => Ok(()),
        }
    }

    fn resize(&self, cols: i32, rows: i32) -> Result<(), IpcError> {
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
    fn replay(&self) -> Json {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "id": self.id,
            "event": {
                "events": [{ "cols": state.cols, "rows": state.rows, "data": state.replay }],
                "commands": { "isWindowsPty": cfg!(windows), "hasRichCommandDetection": false, "commands": [], "promptInputModel": null }
            }
        })
    }

    fn details(&self) -> Json {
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
            "shellIntegrationNonce": ""
        })
    }
}

fn decode_utf8(carry: &mut Vec<u8>, flush: bool) -> String {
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

pub struct TerminalChannel {
    authority: String,
    processes: Processes,
    listeners: Listeners,
    next_id: AtomicI32,
    next_listener: AtomicU64,
    layouts: Mutex<HashMap<String, Json>>,
}

impl TerminalChannel {
    pub fn new(authority: &str) -> Self {
        Self {
            authority: authority.to_owned(),
            processes: Processes::default(),
            listeners: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicI32::new(1),
            next_listener: AtomicU64::new(1),
            layouts: Mutex::new(HashMap::new()),
        }
    }

    fn process(&self, id: i32) -> Result<Arc<Terminal>, IpcError> {
        self.processes.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
            .ok_or_else(|| IpcError::new("Error", format!("Could not find terminal process with id \"{id}\"")))
    }

    /// Pregunta a las ventanas abiertas; los terminales sin respuesta quedaron huerfanos al recargar.
    fn ask_orphans(&self, terminals: &[Arc<Terminal>]) {
        for terminal in terminals {
            terminal.state.lock().unwrap_or_else(|e| e.into_inner()).answered = false;
            terminal.emit("$onProcessOrphanQuestion", json!({ "id": terminal.id }));
        }
        let deadline = Instant::now() + ORPHAN_REPLY;
        for terminal in terminals {
            let mut state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
            while !state.answered {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                state = terminal.flow.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            state.orphan = !state.answered;
        }
    }

    /// Cambia los ids guardados por los datos de cada proceso; omite los que ya no existen.
    fn expand_layout(&self, layout: &Json) -> Json {
        let items = |value: &Json| value.as_array().cloned().unwrap_or_default();
        let id_of = |item: &Json| item.as_i64().or_else(|| item["terminal"].as_i64()).and_then(|id| i32::try_from(id).ok());
        let find = |item: &Json| id_of(item).and_then(|id| self.process(id).ok());
        let (tabs, background) = (items(&layout["tabs"]), items(&layout["background"]));
        let mut all: Vec<_> = tabs.iter().flat_map(|tab| items(&tab["terminals"])).filter_map(|item| find(&item)).collect();
        all.extend(background.iter().filter_map(find));
        if !all.is_empty() {
            self.ask_orphans(&all);
        }
        let tabs: Vec<Json> = tabs.iter().filter_map(|tab| {
            let terminals: Vec<Json> = items(&tab["terminals"]).iter()
                .filter_map(|item| Some(json!({ "relativeSize": item["relativeSize"], "terminal": find(item)?.details() })))
                .collect();
            (!terminals.is_empty()).then(|| json!({ "isActive": tab["isActive"], "activePersistentProcessId": tab["activePersistentProcessId"], "terminals": terminals }))
        }).collect();
        let background: Vec<Json> = background.iter().filter_map(|item| Some(find(item)?.details())).collect();
        json!({ "tabs": tabs, "background": background })
    }

    fn create_process(&self, args: &[Value]) -> Result<Value, IpcError> {
        let request_value = json_arg(args, 0)?;
        let request = request_value.as_object().ok_or_else(|| bad_args("Expected terminal launch object"))?;
        let slc = request.get("shellLaunchConfig").and_then(Json::as_object).ok_or_else(|| bad_args("Missing shellLaunchConfig"))?;
        let config = request.get("configuration").and_then(Json::as_object);
        let mut env = std::env::vars().collect::<HashMap<_, _>>();
        if let Some(resolver) = request.get("resolverEnv").and_then(Json::as_object) {
            apply_env(&mut env, resolver);
        }
        let platform = if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "osx" } else { "linux" };
        if let Some(settings) = config.and_then(|c| c.get(&format!("terminal.integrated.env.{platform}"))).and_then(Json::as_object) {
            apply_env(&mut env, settings);
        }
        if let Some(overrides) = slc.get("env").and_then(Json::as_object) {
            apply_env(&mut env, overrides);
        }
        env.retain(|key, _| !key.to_ascii_uppercase().starts_with("VSCODE_") && !key.to_ascii_uppercase().starts_with("ELECTRON_"));
        let executable = slc.get("executable").and_then(Json::as_str).map(str::to_owned)
            .unwrap_or_else(default_shell);
        let executable = resolve_executable(&executable, &env);
        let args = match slc.get("args") {
            Some(Json::Array(items)) => items.iter().filter_map(Json::as_str).map(str::to_owned).collect(),
            Some(Json::String(value)) => vec![value.clone()],
            _ => Vec::new(),
        };
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let cwd_value = slc.get("cwd").or_else(|| config.and_then(|m| m.get("terminal.integrated.cwd")));
        let cwd = cwd_value.and_then(|value| cwd_path(value, &self.authority))
            .filter(|path| path.is_dir())
            .or_else(|| request.get("activeWorkspaceFolder").and_then(|v| cwd_path(v.get("uri")?, &self.authority)).filter(|p| p.is_dir()))
            .unwrap_or(home);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let launch = Launch {
            executable: executable.clone(),
            args: args.clone(),
            cwd: cwd.clone(),
            env,
            cols: json_i32(request, "cols").unwrap_or(80).clamp(1, u16::MAX as i32) as u16,
            rows: json_i32(request, "rows").unwrap_or(24).clamp(1, u16::MAX as i32) as u16,
            persistent: request.get("shouldPersistTerminal").and_then(Json::as_bool).unwrap_or(false),
            workspace_id: request.get("workspaceId").and_then(Json::as_str).unwrap_or("").to_owned(),
            workspace_name: request.get("workspaceName").and_then(Json::as_str).unwrap_or("").to_owned(),
        };
        let terminal = Arc::new(Terminal {
            id,
            launch,
            state: Mutex::new(ProcessState {
                master: None, killer: None, pid: 0, started: false, exited: false, exit_code: None,
                orphan: false, answered: false, paused: false, unacknowledged: 0, replay: String::new(),
                cols: json_i32(request, "cols").unwrap_or(80).clamp(1, u16::MAX as i32) as u16,
                rows: json_i32(request, "rows").unwrap_or(24).clamp(1, u16::MAX as i32) as u16,
                title: slc.get("name").and_then(Json::as_str).map_or_else(|| Path::new(&executable).file_name().unwrap_or_default().to_string_lossy().into_owned(), str::to_owned),
                title_source: 0, icon: Json::Null, color: Json::Null, fixed_dimensions: Json::Null,
            }),
            writer: Mutex::new(None),
            flow: Condvar::new(),
            listeners: Arc::clone(&self.listeners),
            processes: Arc::downgrade(&self.processes),
        });
        self.processes.lock().unwrap_or_else(|e| e.into_inner()).insert(id, terminal);
        let mut resolved = slc.clone();
        resolved.insert("executable".into(), json!(executable));
        resolved.insert("args".into(), json!(args));
        resolved.insert("cwd".into(), Json::Object(remote_uri(&self.authority, &cwd).as_object().cloned().unwrap_or_default()));
        Ok(Value::Json(json!({
            "persistentTerminalId": id,
            "resolvedShellLaunchConfig": resolved
        })))
    }
}

impl Drop for TerminalChannel {
    fn drop(&mut self) {
        let processes: Vec<_> = self.processes.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        processes.iter().for_each(|terminal| terminal.kill());
    }
}

impl Channel for TerminalChannel {
    fn lane(&self, command: &str, arg: &Value) -> Option<i64> {
        // Lo que se teclea o pega debe llegar al programa en el mismo orden.
        match (command, arg) {
            ("$input" | "$processBinary" | "$resize", Value::Array(args)) => args.first().and_then(Value::as_i64),
            _ => None,
        }
    }

    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        let args = match arg {
            Value::Array(values) => values,
            Value::Undefined => Vec::new(),
            value => vec![value],
        };
        let number = |index: usize| -> Result<i32, IpcError> {
            args.get(index).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).ok_or_else(|| bad_args("Expected integer argument"))
        };
        let id_at = |index: usize| number(index);
        let return_json = |value: Json| Ok(Value::Json(value));
        match command {
            "$createProcess" => self.create_process(&args),
            "$start" => match self.process(id_at(0)?)?.start() {
                Ok(Json::Null) => Ok(Value::Undefined),
                Ok(result) => return_json(result),
                // El workbench muestra `message` en el propio terminal.
                Err(error) => return_json(json!({ "message": error.message })),
            },
            "$input" => {
                self.process(id_at(0)?)?.write(string_arg(&args, 1)?.as_bytes())?;
                Ok(Value::Undefined)
            }
            "$processBinary" => {
                let text = string_arg(&args, 1)?;
                let bytes = text.chars().map(|ch| ch as u32 as u8).collect::<Vec<_>>();
                self.process(id_at(0)?)?.write(&bytes)?;
                Ok(Value::Undefined)
            }
            "$resize" => {
                let terminal = self.process(id_at(0)?)?;
                terminal.resize(number(1)?, number(2)?)?;
                Ok(Value::Undefined)
            }
            "$shutdown" => {
                let immediate = args.get(1).and_then(Value::as_json).and_then(Json::as_bool).unwrap_or(false);
                // No es un error cerrar un terminal que ya termino.
                if let Ok(terminal) = self.process(id_at(0)?) {
                    thread::spawn(move || {
                        if !immediate {
                            thread::sleep(FLUSH);
                        }
                        terminal.kill();
                    });
                }
                Ok(Value::Undefined)
            }
            "$sendSignal" => {
                self.process(id_at(0)?)?.kill();
                Ok(Value::Undefined)
            }
            "$clearBuffer" => {
                self.process(id_at(0)?)?.state.lock().unwrap_or_else(|e| e.into_inner()).replay.clear();
                Ok(Value::Undefined)
            }
            // Sin efecto aqui: afinan el pty host de Node o restauran texto tras cerrar la app.
            "$restartPtyHost" | "$acceptPtyHostResolvedVariables" | "$sendCommandResult" | "$installAutoReply" | "$uninstallAllAutoReplies"
            | "$setUnicodeVersion" | "$setNextCommandId" | "$reduceConnectionGraceTime" | "$reviveTerminalProcesses" | "$getRevivedPtyNewId" => Ok(Value::Undefined),
            "$serializeTerminalState" => Ok(Value::String(json!({ "version": 1, "state": [] }).to_string())),
            "$acknowledgeDataEvent" => {
                let terminal = self.process(id_at(0)?)?;
                let count = number(1)?.max(0) as usize;
                let mut state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
                state.unacknowledged = state.unacknowledged.saturating_sub(count);
                if state.paused && state.unacknowledged < LOW_WATERMARK {
                    state.paused = false;
                    terminal.flow.notify_all();
                }
                Ok(Value::Undefined)
            }
            "$getInitialCwd" | "$getCwd" => {
                let terminal = self.process(id_at(0)?)?;
                Ok(Value::String(terminal.launch.cwd.to_string_lossy().into_owned()))
            }
            "$getDefaultSystemShell" => Ok(Value::String(default_shell())),
            "$getProfiles" => return_json(Json::Array(get_profiles(&args))),
            "$getEnvironment" => return_json(Json::Object(std::env::vars().map(|(k, v)| (k, json!(v))).collect())),
            "$getLatency" | "$getPerformanceMarks" => return_json(json!([])),
            "$listProcesses" => {
                let all: Vec<_> = self.processes.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|p| p.launch.persistent).cloned().collect();
                self.ask_orphans(&all);
                let list: Vec<_> = all.iter().map(|p| p.details()).filter(|details| details["isOrphan"] == true).collect();
                return_json(json!(list))
            }
            "$attachToProcess" => {
                let terminal = self.process(id_at(0)?)?;
                let mut state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(expected_pid) = args.get(1).and_then(Value::as_i64) {
                    if state.pid as i64 != expected_pid {
                        return Err(IpcError::new(
                            "Error",
                            format!("Pty {} has pid {}, expected {expected_pid}", terminal.id, state.pid),
                        ));
                    }
                }
                // El replay llega en `$start`, cuando el cliente ya registro el pty.
                state.orphan = false;
                Ok(Value::Undefined)
            }
            "$orphanQuestionReply" => {
                let terminal = self.process(id_at(0)?)?;
                terminal.state.lock().unwrap_or_else(|e| e.into_inner()).answered = true;
                terminal.flow.notify_all();
                Ok(Value::Undefined)
            }
            "$detachFromProcess" => {
                let terminal = self.process(id_at(0)?)?;
                terminal.state.lock().unwrap_or_else(|e| e.into_inner()).orphan = true;
                Ok(Value::Undefined)
            }
            "$getTerminalLayoutInfo" => {
                let workspace = string_field(json_arg(&args, 0)?, "workspaceId")?;
                let layout = self.layouts.lock().unwrap_or_else(|e| e.into_inner()).get(&workspace).cloned();
                match layout { Some(value) => return_json(self.expand_layout(&value)), None => Ok(Value::Undefined) }
            }
            "$setTerminalLayoutInfo" => {
                let layout = json_arg(&args, 0)?.clone();
                let workspace = string_field(&layout, "workspaceId")?;
                self.layouts.lock().unwrap_or_else(|e| e.into_inner()).insert(workspace, layout);
                Ok(Value::Undefined)
            }
            "$updateTitle" => {
                let terminal = self.process(id_at(0)?)?;
                let title = string_arg(&args, 1)?;
                let source = number(2)?;
                let mut state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
                state.title = title.clone();
                state.title_source = source;
                drop(state);
                terminal.emit("$onDidChangeProperty", json!({ "id": terminal.id, "property": { "type": "title", "value": title } }));
                Ok(Value::String(title))
            }
            "$updateIcon" => {
                let terminal = self.process(id_at(0)?)?;
                let mut state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
                state.icon = json_arg(&args, 2)?.clone();
                state.color = args.get(3).map(Value::clone).map(Value::into_json).unwrap_or(Json::Null);
                Ok(Value::Undefined)
            }
            "$updateProperty" => {
                let terminal = self.process(id_at(0)?)?;
                let property = string_arg(&args, 1)?;
                let value = json_arg(&args, 2)?.clone();
                if property == "fixedDimensions" {
                    terminal.state.lock().unwrap_or_else(|e| e.into_inner()).fixed_dimensions = value;
                }
                Ok(Value::Undefined)
            }
            "$refreshProperty" => {
                let terminal = self.process(id_at(0)?)?;
                let property = string_arg(&args, 1)?;
                let state = terminal.state.lock().unwrap_or_else(|e| e.into_inner());
                match property.as_str() {
                    "cwd" | "initialCwd" => Ok(Value::String(terminal.launch.cwd.to_string_lossy().into_owned())),
                    "title" => Ok(Value::String(state.title.clone())),
                    "fixedDimensions" => return_json(state.fixed_dimensions.clone()),
                    "shellType" => match shell_type_for(&terminal.launch.executable) {
                        Some(kind) => Ok(Value::String(kind.to_owned())),
                        None => Ok(Value::Undefined),
                    },
                    _ => Err(IpcError::new("Error", format!("Unsupported terminal property: {property}"))),
                }
            }
            _ => Err(IpcError::new("Error", format!("Terminal command not available: {command}"))),
        }
    }

    fn listen(&self, event: &str, _arg: Value, sink: EventSink) -> Result<Subscription, IpcError> {
        const EVENTS: &[&str] = &[
            "$onPtyHostExitEvent", "$onPtyHostStartEvent", "$onPtyHostUnresponsiveEvent",
            "$onPtyHostResponsiveEvent", "$onPtyHostRequestResolveVariablesEvent",
            "$onProcessDataEvent", "$onProcessReadyEvent", "$onProcessExitEvent",
            "$onProcessReplayEvent", "$onProcessOrphanQuestion", "$onExecuteCommand",
            "$onDidRequestDetach", "$onDidChangeProperty",
        ];
        if !EVENTS.contains(&event) {
            return Err(IpcError::new("Error", format!("Terminal event not available: {event}")));
        }
        let id = self.next_listener.fetch_add(1, Ordering::SeqCst);
        self.listeners.lock().unwrap_or_else(|e| e.into_inner())
            .entry(event.to_owned()).or_default().insert(id, sink);
        Ok(Box::new(EventSubscription {
            event: event.to_owned(),
            id,
            listeners: Arc::downgrade(&self.listeners),
        }))
    }
}

fn bad_args(message: &str) -> IpcError {
    IpcError::new("Error", message)
}

fn json_arg(args: &[Value], index: usize) -> Result<&Json, IpcError> {
    static NULL: Json = Json::Null;
    match args.get(index) {
        Some(Value::Json(value)) => Ok(value),
        Some(_) => Ok(&NULL),
        None => Err(bad_args("Missing command argument")),
    }
}

fn string_arg(args: &[Value], index: usize) -> Result<String, IpcError> {
    args.get(index).and_then(Value::as_str).map(str::to_owned)
        .ok_or_else(|| bad_args("Expected string argument"))
}

fn string_field(value: &Json, key: &str) -> Result<String, IpcError> {
    value.get(key).and_then(Json::as_str).map(str::to_owned)
        .ok_or_else(|| bad_args("Expected string field"))
}

fn json_i32(value: &Map<String, Json>, key: &str) -> Option<i32> {
    value.get(key)?.as_i64().and_then(|n| i32::try_from(n).ok())
}

fn apply_env(env: &mut HashMap<String, String>, overrides: &Map<String, Json>) {
    for (key, value) in overrides {
        match value {
            Json::String(value) => { env.insert(key.clone(), value.clone()); }
            Json::Null => { env.remove(key); }
            _ => {}
        }
    }
}

fn cwd_path(value: &Json, authority: &str) -> Option<PathBuf> {
    if let Some(path) = value.as_str() {
        return Some(PathBuf::from(path));
    }
    let scheme = value.get("scheme")?.as_str()?;
    let raw = value.get("path")?.as_str()?;
    if scheme == "vscode-remote" && value.get("authority").and_then(Json::as_str).unwrap_or("") != authority {
        return None;
    }
    if scheme != "file" && scheme != "vscode-remote" {
        return None;
    }
    #[cfg(windows)]
    {
        let path = raw.strip_prefix('/').unwrap_or(raw).replace('/', "\\");
        Some(PathBuf::from(path))
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from(raw))
    }
}

fn resolve_executable(executable: &str, env: &HashMap<String, String>) -> String {
    let path = Path::new(executable);
    if path.components().count() > 1 || path.is_absolute() {
        return path.to_string_lossy().into_owned();
    }
    let search = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.as_str()).unwrap_or("");
    std::env::split_paths(search).map(|dir| dir.join(executable)).find(|candidate| candidate.is_file())
        .map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|| executable.to_owned())
}

/// Tipo de shell segun `windowsShellHelper.ts` y `terminal.ts`.
pub(crate) fn shell_type_for(executable: &str) -> Option<&'static str> {
    let name = Path::new(executable).file_name()?.to_string_lossy().to_ascii_lowercase();
    match name.as_str() {
        "cmd.exe" => Some("cmd"),
        "powershell.exe" | "pwsh.exe" | "pwsh" => Some("pwsh"),
        "bash.exe" | "git-cmd.exe" => Some("gitbash"),
        "bash" => Some("bash"),
        "zsh" => Some("zsh"),
        "fish" => Some("fish"),
        "sh" => Some("sh"),
        "csh" => Some("csh"),
        "ksh" => Some("ksh"),
        "wsl.exe" | "ubuntu.exe" | "ubuntu1804.exe" | "kali.exe" | "debian.exe" | "opensuse-42.exe" | "sles-12.exe" => Some("wsl"),
        "node" | "node.exe" => Some("node"),
        "nu" | "nu.exe" => Some("nu"),
        "julia" | "julia.exe" => Some("julia"),
        "xonsh" | "xonsh.exe" => Some("xonsh"),
        other if other.starts_with("python") => Some("python"),
        _ => None,
    }
}

fn default_shell() -> String {
    #[cfg(windows)]
    {
        for shell in ["pwsh.exe", "powershell.exe", "cmd.exe"] {
            if let Some(found) = find_executable(shell) { return found; }
        }
        "cmd.exe".to_owned()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file()).unwrap_or_else(|| "/bin/sh".to_owned())
    }
}

pub(crate) fn run_bounded(command: &mut Command, timeout: Duration) {
    let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        return;
    };
    let deadline = Instant::now() + timeout;
    while matches!(child.try_wait(), Ok(None)) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        thread::sleep(left.min(Duration::from_millis(25)));
    }
}

fn find_executable(name: &str) -> Option<String> {
    let env: HashMap<String, String> = std::env::vars().collect();
    find_executable_in(name, &env, &|p| p.is_file())
}

fn find_executable_in(name: &str, env: &HashMap<String, String>, exists: &dyn Fn(&Path) -> bool) -> Option<String> {
    let search = env_get(env, "PATH")?;
    std::env::split_paths(search)
        .map(|dir| dir.join(name))
        .find(|path| exists(path))
        .map(|path| path.to_string_lossy().into_owned())
}

fn env_get<'a>(env: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    if cfg!(windows) {
        env.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    } else {
        env.get(key).map(String::as_str)
    }
}

/// Expande `${env:VAR}` en rutas de perfiles (p. ej. `${env:windir}\System32\cmd.exe`).
fn expand_env_vars(text: &str, env: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${env:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = &after[..end];
        if let Some(value) = env_get(env, key) {
            out.push_str(value);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn validate_icon(icon: Option<&Json>) -> Option<Json> {
    match icon? {
        Json::String(id) if !id.is_empty() => Some(json!({ "id": id })),
        obj @ Json::Object(_) => Some(obj.clone()),
        _ => None,
    }
}

fn find_pwsh_in_dir(base: &Path, preview: bool) -> Option<String> {
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = if preview {
            name.strip_suffix("-preview").and_then(|n| n.parse::<u32>().ok())
        } else {
            name.parse::<u32>().ok()
        };
        let Some(version) = version else { continue };
        let exe = entry.path().join("pwsh.exe");
        if exe.is_file() && best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, exe));
        }
    }
    best.map(|(_, path)| path.to_string_lossy().into_owned())
}

fn find_pwsh_msix(env: &HashMap<String, String>, preview: bool) -> Option<String> {
    let local = env_get(env, "LOCALAPPDATA")?;
    let apps = Path::new(local).join("Microsoft\\WindowsApps");
    let prefix = if preview { "Microsoft.PowerShellPreview_" } else { "Microsoft.PowerShell_" };
    for entry in std::fs::read_dir(apps).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(prefix) {
            let exe = entry.path().join("pwsh.exe");
            if exe.is_file() {
                return Some(exe.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn windows_system32(env: &HashMap<String, String>) -> String {
    let root = env_get(env, "windir")
        .or_else(|| env_get(env, "SystemRoot"))
        .unwrap_or(r"C:\Windows");
    let sub = if env_get(env, "PROCESSOR_ARCHITEW6432").is_some() { "Sysnative" } else { "System32" };
    format!(r"{root}\{sub}")
}

fn powershell_source_paths(env: &HashMap<String, String>) -> Vec<String> {
    let mut paths = Vec::new();
    let alt = env_get(env, "ProgramFiles(x86)").or_else(|| env_get(env, "ProgramW6432"));
    if let Some(pf) = env_get(env, "ProgramFiles") {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), false) { paths.push(p); }
    }
    if let Some(pf) = alt {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), false) { paths.push(p); }
    }
    if let Some(p) = find_pwsh_msix(env, false) { paths.push(p); }
    if let Some(home) = env_get(env, "USERPROFILE") {
        paths.push(format!(r"{home}\.dotnet\tools\pwsh.exe"));
    }
    if let Some(pf) = env_get(env, "ProgramFiles") {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), true) { paths.push(p); }
    }
    if let Some(p) = find_pwsh_msix(env, true) { paths.push(p); }
    if let Some(pf) = alt {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), true) { paths.push(p); }
    }
    if let Some(home) = env_get(env, "USERPROFILE") {
        paths.push(format!(r"{home}\scoop\apps\pwsh\current\pwsh.exe"));
    }
    paths.push(format!(r"{}\WindowsPowerShell\v1.0\powershell.exe", windows_system32(env)));
    paths
}

fn git_bash_source_paths(env: &HashMap<String, String>, exists: &dyn Fn(&Path) -> bool) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut add_dir = |dir: String| {
        if !dir.is_empty() && !dirs.iter().any(|d: &String| d.eq_ignore_ascii_case(&dir)) {
            dirs.push(dir);
        }
    };
    let mut paths = Vec::new();
    if let Some(git_exe) = find_executable_in("git.exe", env, exists) {
        if let Some(git_root) = Path::new(&git_exe).parent().and_then(Path::parent) {
            paths.push(git_root.join(r"bin\bash.exe").to_string_lossy().into_owned());
            if let Some(parent) = git_root.parent() {
                add_dir(parent.to_string_lossy().into_owned());
            }
        }
    }
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = env_get(env, key) { add_dir(dir.to_owned()); }
    }
    if let Some(local) = env_get(env, "LocalAppData") {
        add_dir(format!(r"{local}\Program"));
    }
    for dir in dirs {
        paths.push(format!(r"{dir}\Git\bin\bash.exe"));
        paths.push(format!(r"{dir}\Git\usr\bin\bash.exe"));
        paths.push(format!(r"{dir}\usr\bin\bash.exe"));
    }
    if let Some(home) = env_get(env, "UserProfile") {
        paths.push(format!(r"{home}\scoop\apps\git\current\bin\bash.exe"));
        paths.push(format!(r"{home}\scoop\apps\git-with-openssh\current\bin\bash.exe"));
    }
    paths
}

struct ProfileSources {
    powershell: Vec<String>,
    git_bash: Vec<String>,
}

/// Resuelve perfiles segun `terminalProfiles.ts` (fuentes, arrays de rutas y variables `${env:...}`).
pub(crate) fn resolve_profiles(
    configured: Option<&Map<String, Json>>,
    default_name: &str,
    include_detected: bool,
    is_windows: bool,
    env: &HashMap<String, String>,
    sources: Option<(&[String], &[String])>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Json> {
    let mut order: Vec<String> = Vec::new();
    let mut entries: HashMap<String, (Json, bool)> = HashMap::new();
    let insert_entry = |order: &mut Vec<String>, entries: &mut HashMap<String, (Json, bool)>, name: String, entry: Json, auto: bool| {
        if !entries.contains_key(&name) {
            order.push(name.clone());
        }
        entries.insert(name, (entry, auto));
    };

    if include_detected {
        if is_windows {
            let sys32 = windows_system32(env);
            insert_entry(&mut order, &mut entries, "PowerShell".into(), json!({ "source": "PowerShell", "icon": "terminal-powershell" }), true);
            insert_entry(&mut order, &mut entries, "Windows PowerShell".into(), json!({ "path": format!(r"{sys32}\WindowsPowerShell\v1.0\powershell.exe"), "icon": "terminal-powershell" }), true);
            insert_entry(&mut order, &mut entries, "Git Bash".into(), json!({ "source": "Git Bash", "icon": "terminal-git-bash" }), true);
            insert_entry(&mut order, &mut entries, "Command Prompt".into(), json!({ "path": format!(r"{sys32}\cmd.exe"), "icon": "terminal-cmd" }), true);
        } else {
            for path in ["/bin/bash", "/bin/zsh", "/bin/sh", "/usr/bin/fish"] {
                let name = Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path).to_owned();
                insert_entry(&mut order, &mut entries, name, json!({ "path": path }), true);
            }
        }
    }

    if let Some(configured) = configured {
        for (name, value) in configured {
            let Some(obj) = value.as_object() else {
                entries.remove(name);
                continue;
            };
            if !obj.contains_key("path") && !obj.contains_key("source") {
                entries.remove(name);
                continue;
            }
            let mut merged = obj.clone();
            if !merged.contains_key("icon") {
                if let Some(icon) = entries.get(name).and_then(|(old, _)| old.get("icon")).cloned() {
                    merged.insert("icon".into(), icon);
                }
            }
            insert_entry(&mut order, &mut entries, name.clone(), Json::Object(merged), false);
        }
    }

    let computed_sources = if sources.is_none() && is_windows {
        Some(ProfileSources {
            powershell: powershell_source_paths(env),
            git_bash: git_bash_source_paths(env, exists),
        })
    } else {
        None
    };
    let (pwsh_paths, git_bash_paths): (&[String], &[String]) = match (sources, &computed_sources) {
        (Some((p, g)), _) => (p, g),
        (None, Some(s)) => (&s.powershell, &s.git_bash),
        (None, None) => (&[], &[]),
    };

    let mut profiles = Vec::new();
    for name in order {
        let Some((entry, auto)) = entries.get(&name) else { continue };
        let Some(obj) = entry.as_object() else { continue };

        let (raw_paths, default_args, default_icon): (Vec<String>, Option<Json>, Option<Json>) =
            if let Some(source) = obj.get("source").and_then(Json::as_str) {
                match source {
                    "PowerShell" => (pwsh_paths.to_vec(), None, Some(json!({ "id": "terminal-powershell" }))),
                    "Git Bash" => (git_bash_paths.to_vec(), Some(json!(["--login", "-i"])), None),
                    _ => continue,
                }
            } else {
                let paths = match obj.get("path") {
                    Some(Json::String(s)) => vec![s.clone()],
                    Some(Json::Array(items)) => items.iter().filter_map(|item| {
                        item.as_str().or_else(|| item.get("path").and_then(Json::as_str)).map(str::to_owned)
                    }).collect(),
                    _ => Vec::new(),
                };
                (paths, None, None)
            };

        let mut resolved: Option<(String, bool)> = None;
        for raw in raw_paths {
            let expanded = expand_env_vars(&raw, env);
            if expanded.is_empty() {
                continue;
            }
            let is_bare = !expanded.contains('/') && !expanded.contains('\\');
            if is_bare {
                if let Some(found) = find_executable_in(&expanded, env, exists) {
                    resolved = Some((found, true));
                    break;
                }
            } else if exists(Path::new(&expanded)) {
                resolved = Some((expanded, false));
                break;
            }
        }
        let Some((path, is_from_path)) = resolved else { continue };

        let args = match obj.get("args") {
            Some(Json::Array(items)) => {
                let list: Vec<String> = items.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                if list.is_empty() { None } else { Some(json!(list)) }
            }
            Some(Json::String(s)) if is_windows => Some(json!(s)),
            _ => default_args,
        };
        let icon = validate_icon(obj.get("icon")).or(default_icon);

        let mut profile = json!({
            "profileName": name,
            "path": path,
            "isDefault": name == default_name,
            "isAutoDetected": *auto,
        });
        if let Some(args) = args { profile["args"] = args; }
        if let Some(icon) = icon { profile["icon"] = icon; }
        if let Some(color) = obj.get("color").and_then(Json::as_str) { profile["color"] = json!(color); }
        if let Some(env_obj) = obj.get("env").and_then(Json::as_object) { profile["env"] = Json::Object(env_obj.clone()); }
        if let Some(override_name) = obj.get("overrideName").and_then(Json::as_bool) { profile["overrideName"] = json!(override_name); }
        if is_from_path { profile["isFromPath"] = json!(true); }
        profiles.push(profile);
    }
    profiles
}

fn get_profiles(args: &[Value]) -> Vec<Json> {
    let configured = args.get(1).and_then(Value::as_json).and_then(Json::as_object);
    let default = args.get(2).and_then(Value::as_str).unwrap_or("");
    let detected = args.get(3).and_then(Value::as_json).and_then(Json::as_bool).unwrap_or(false);
    let env: HashMap<String, String> = std::env::vars().collect();
    resolve_profiles(configured, default, detected, cfg!(windows), &env, None, &|p| p.is_file())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn split_utf8_is_preserved() {
        let mut carry = Vec::new();
        carry.extend_from_slice(&[0xE2, 0x82]);
        assert_eq!(decode_utf8(&mut carry, false), "");
        carry.push(0xAC);
        assert_eq!(decode_utf8(&mut carry, false), "€");
        assert!(carry.is_empty());
    }

    #[test]
    fn malformed_calls_return_errors() {
        let channel = TerminalChannel::new("test");
        assert!(channel.call("$start", Value::Array(vec![Value::Int(999)])).is_err());
        assert!(channel.call("$notACommand", Value::Undefined).is_err());
    }

    #[cfg(windows)]
    struct Session {
        channel: TerminalChannel,
        events: mpsc::Receiver<(&'static str, Json)>,
        _subscriptions: Vec<Subscription>,
    }

    #[cfg(windows)]
    impl Session {
        fn new() -> Self {
            let channel = TerminalChannel::new("test");
            let (tx, events) = mpsc::channel();
            let subscriptions = ["$onProcessDataEvent", "$onProcessExitEvent"].map(|name| {
                let tx = tx.clone();
                channel.listen(name, Value::Undefined, Arc::new(move |v| tx.send((name, v.into_json())).is_ok())).unwrap()
            });
            Self { channel, events, _subscriptions: subscriptions.into() }
        }

        fn call(&self, command: &str, args: Vec<Value>) -> Json {
            self.channel.call(command, Value::Array(args)).unwrap().into_json()
        }

        fn start(&self) -> i32 {
            let created = self.call("$createProcess", vec![Value::Json(json!({
                "shellLaunchConfig": { "executable": "cmd.exe", "args": ["/Q"], "env": { "OBSIDIUM_TEST": "si" } },
                "workspaceId": "w", "cols": 80, "rows": 24, "shouldPersistTerminal": true
            }))]);
            let id = created["persistentTerminalId"].as_i64().unwrap() as i32;
            self.call("$start", vec![Value::Int(id)]);
            // ConPTY pregunta la posicion del cursor y espera; en la app contesta xterm.js.
            self.wait("$onProcessDataEvent", |text| text.as_str().unwrap().contains("\u{1b}[6n"));
            self.call("$input", vec![Value::Int(id), Value::String("\u{1b}[1;1R".into())]);
            id
        }

        fn input(&self, id: i32, text: &str) {
            self.call("$input", vec![Value::Int(id), Value::String(format!("{text}\r"))]);
        }

        fn wait(&self, event: &str, matches: impl Fn(&Json) -> bool) -> Json {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut seen = String::new();
            while let Ok((name, value)) = self.events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                if name == "$onProcessDataEvent" {
                    seen.push_str(value["event"].as_str().unwrap());
                }
                let candidate = if event == "$onProcessDataEvent" { json!(seen) } else { value["event"].clone() };
                if name == event && matches(&candidate) {
                    return candidate;
                }
            }
            panic!("sin {event}; salida: {seen:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn escribe_lee_y_termina_con_su_codigo() {
        let session = Session::new();
        let id = session.start();
        session.input(id, "echo [%OBSIDIUM_TEST%]");
        session.wait("$onProcessDataEvent", |text| text.as_str().unwrap().contains("[si]"));
        session.call("$resize", vec![Value::Int(id), Value::Int(100), Value::Int(30)]);
        session.input(id, "exit 7");
        assert_eq!(session.wait("$onProcessExitEvent", |_| true), 7);
        assert!(session.channel.process(id).is_err());
        session.call("$shutdown", vec![Value::Int(id), Value::Json(json!(true))]);
    }

    #[cfg(windows)]
    #[test]
    fn cerrar_termina_el_arbol_de_procesos() {
        let session = Session::new();
        let id = session.start();
        session.input(id, "ping -n 60 127.0.0.1");
        session.wait("$onProcessDataEvent", |text| text.as_str().unwrap().contains("127.0.0.1"));
        let start = Instant::now();
        session.call("$shutdown", vec![Value::Int(id), Value::Json(json!(false))]);
        session.wait("$onProcessExitEvent", |_| true);
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[cfg(windows)]
    #[test]
    fn recargar_la_ventana_recupera_el_terminal() {
        let session = Session::new();
        let id = session.start();
        session.input(id, "echo marca");
        session.wait("$onProcessDataEvent", |text| text.as_str().unwrap().contains("marca"));
        let call = |command: &str, arg: Json| session.channel.call(command, Value::Json(arg)).unwrap().into_json();
        call("$setTerminalLayoutInfo", json!({ "workspaceId": "w", "tabs": [
            { "isActive": true, "activePersistentProcessId": id, "terminals": [{ "relativeSize": 1, "terminal": id }] },
            { "isActive": false, "terminals": [{ "relativeSize": 1, "terminal": 999 }] }
        ], "background": null }));
        let layout = call("$getTerminalLayoutInfo", json!({ "workspaceId": "w" }));
        assert_eq!(layout["tabs"].as_array().unwrap().len(), 1);
        assert_eq!(layout["tabs"][0]["terminals"][0]["terminal"]["isOrphan"], true);
        let replay = session.channel.process(id).unwrap().replay();
        assert!(replay["event"]["events"][0]["data"].as_str().unwrap().contains("marca"));
        session.call("$shutdown", vec![Value::Int(id), Value::Json(json!(true))]);
        session.wait("$onProcessExitEvent", |_| true);
    }
}
