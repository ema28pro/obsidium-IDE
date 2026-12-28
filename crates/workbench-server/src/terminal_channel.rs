//! `remoteterminal`: terminales sobre `portable-pty`, segun `ptyService.ts` y `terminalProcess.ts`.

mod process;
mod profiles;
mod shell_integration;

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

use process::*;
use profiles::*;
#[cfg(test)]
pub(crate) use profiles::{resolve_profiles, shell_type_for};

const LOW_WATERMARK: usize = 5_000;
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

pub struct TerminalChannel {
    authority: String,
    processes: Processes,
    listeners: Listeners,
    next_id: AtomicI32,
    next_listener: AtomicU64,
    layouts: Mutex<HashMap<String, Json>>,
    scripts: Option<PathBuf>,
}

impl TerminalChannel {
    pub fn new(authority: &str, data_dir: &Path) -> Self {
        Self {
            authority: authority.to_owned(),
            processes: Processes::default(),
            listeners: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicI32::new(1),
            next_listener: AtomicU64::new(1),
            layouts: Mutex::new(HashMap::new()),
            scripts: shell_integration::write_scripts(data_dir)
                .inspect_err(|e| eprintln!("[workbench] terminal sin integracion: {e}")).ok(),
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
        env.insert("TERM_PROGRAM".into(), "vscode".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        if slc.get("strictEnv").and_then(Json::as_bool) != Some(true) {
            shell_integration::apply_collections(&mut env, &request_value["envVariableCollections"], &request_value["activeWorkspaceFolder"]);
        }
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
        let options = &request_value["options"];
        let injected = shell_integration::inject(&executable, &args, slc, options, self.scripts.as_deref(), &mut env);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let launch = Launch {
            executable: executable.clone(),
            args: args.clone(),
            injected,
            nonce: options["shellIntegration"]["nonce"].as_str().unwrap_or_default().to_owned(),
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

#[cfg(test)]
mod tests;
