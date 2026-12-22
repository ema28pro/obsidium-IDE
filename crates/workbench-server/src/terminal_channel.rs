//! `remoteterminal`: terminales sobre `portable-pty`, segun `ptyService.ts` y `terminalProcess.ts`.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::environment::remote_uri;
use crate::value::Value;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::{Map, Value as Json, json};
use std::collections::{HashMap, HashSet};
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
/// Margen para la salida pendiente al cerrar (`ShutdownConstants.DataFlushTimeout`).
const FLUSH: Duration = Duration::from_millis(250);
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

    fn start(self: &Arc<Self>) -> Result<Json, IpcError> {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.started {
                return Ok(Json::Null);
            }
            if state.exited {
                return Ok(json!({ "message": "Terminal process has already exited" }));
            }
            state.started = true;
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

        let title = Path::new(&self.launch.executable).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.emit("$onDidChangeProperty", json!({ "id": self.id, "property": { "type": "title", "value": title } }));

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
        }).map_err(|e| IpcError::new("Error", format!("Could not wait for terminal: {e}")))?;

        let terminal = Arc::clone(self);
        thread::Builder::new().name(format!("terminal-reader-{}", self.id)).spawn(move || {
            terminal.read_output(reader);
        }).map_err(|e| IpcError::new("Error", format!("Could not start terminal reader: {e}")))?;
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
                        thread::sleep(DATA_WINDOW);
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
        let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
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
                terminal.state.lock().unwrap_or_else(|e| e.into_inner()).orphan = false;
                terminal.emit("$onProcessReplayEvent", terminal.replay());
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
                    "shellType" => Ok(Value::Undefined),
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

fn find_executable(name: &str) -> Option<String> {
    let search = std::env::var_os("PATH")?;
    std::env::split_paths(&search)
        .map(|path| path.join(name)).find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

fn get_profiles(args: &[Value]) -> Vec<Json> {
    let configured = args.get(1).and_then(Value::as_json).and_then(Json::as_object);
    let default = args.get(2).and_then(Value::as_str).unwrap_or("");
    let detected = args.get(3).and_then(Value::as_json).and_then(Json::as_bool).unwrap_or(true);
    let mut profiles = Vec::new();
    let mut candidates: Vec<(String, String, Vec<String>, bool)> = Vec::new();
    #[cfg(windows)]
    {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        let system_ps = PathBuf::from(&system).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        let cmd = std::env::var("COMSPEC").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(&system).join("System32\\cmd.exe"));
        if detected {
            let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_owned());
            let pwsh = PathBuf::from(program_files).join("PowerShell\\7\\pwsh.exe");
            if pwsh.is_file() { candidates.push(("PowerShell".into(), pwsh.to_string_lossy().into_owned(), vec![], true)); }
            if system_ps.is_file() { candidates.push(("Windows PowerShell".into(), system_ps.to_string_lossy().into_owned(), vec![], true)); }
            if cmd.is_file() { candidates.push(("Command Prompt".into(), cmd.to_string_lossy().into_owned(), vec![], true)); }
            if let Some(git) = find_executable("git.exe") {
                if let Some(root) = Path::new(&git).parent().and_then(Path::parent) {
                    let bash = root.join("bin\\bash.exe");
                    if bash.is_file() { candidates.push(("Git Bash".into(), bash.to_string_lossy().into_owned(), vec!["--login".into(), "-i".into()], true)); }
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        if detected {
            for path in ["/bin/bash", "/bin/zsh", "/bin/sh", "/usr/bin/fish"] {
                if Path::new(path).is_file() {
                    let name = Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path).to_owned();
                    candidates.push((name, path.to_owned(), vec![], true));
                }
            }
        }
    }
    if let Some(configured) = configured {
        for (name, value) in configured {
            if value.is_null() {
                candidates.retain(|(candidate, _, _, _)| candidate != name);
                continue;
            }
            if let Some(path) = value.get("path").and_then(Json::as_str) {
                let args = match value.get("args") {
                    Some(Json::Array(items)) => items.iter().filter_map(Json::as_str).map(str::to_owned).collect(),
                    Some(Json::String(value)) => vec![value.clone()],
                    _ => Vec::new(),
                };
                candidates.retain(|(candidate, _, _, _)| candidate != name);
                if Path::new(path).is_file() || find_executable(path).is_some() {
                    candidates.push((name.clone(), path.to_owned(), args, false));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    for (name, path, args, automatic) in candidates {
        if !seen.insert(name.clone()) { continue; }
        let mut profile = json!({
            "profileName": name,
            "path": path,
            "isDefault": name == default,
            "isAutoDetected": automatic
        });
        if !args.is_empty() { profile["args"] = json!(args); }
        profiles.push(profile);
    }
    profiles
}

#[cfg(windows)]
fn windows_build_number() -> u32 {
    let mut command = Command::new("reg.exe");
    command.args(["query", r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "/v", "CurrentBuildNumber"]);
    exthost::hide_console(&mut command);
    let output = command.output();
    output.ok().and_then(|output| {
        String::from_utf8_lossy(&output.stdout).lines().find_map(|line| {
            line.split_whitespace().last().and_then(|value| value.parse::<u32>().ok())
        })
    }).unwrap_or(0)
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
