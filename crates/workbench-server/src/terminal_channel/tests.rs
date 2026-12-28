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
    let channel = TerminalChannel::new("test", &std::env::temp_dir().join("obsidium-pruebas"));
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
        let channel = TerminalChannel::new("test", &std::env::temp_dir().join("obsidium-pruebas"));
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

#[test]
fn powershell_y_bash_cargan_la_integracion() {
    let folder = Path::new("/guiones");
    let on = json!({ "shellIntegration": { "enabled": true, "nonce": "n" } });
    let inject = |shell: &str, args: &[&str], launch: Json, options: &Json| {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let mut env = HashMap::new();
        let injected = shell_integration::inject(shell, &args, launch.as_object().unwrap(), options, Some(folder), &mut env);
        (injected, env)
    };
    let (args, env) = inject("pwsh.exe", &["-NoLogo"], json!({}), &on);
    assert_eq!(args.unwrap()[..2], ["-noexit", "-command"]);
    assert_eq!((env["VSCODE_INJECTION"].as_str(), env["VSCODE_NONCE"].as_str()), ("1", "n"));
    let (args, env) = inject("bash.exe", &["--login", "-i"], json!({}), &on);
    assert_eq!(args.unwrap()[0], "--init-file");
    assert_eq!(env["VSCODE_SHELL_LOGIN"], "1");
    assert_eq!(inject("pwsh.exe", &["-File", "a.ps1"], json!({}), &on).0, Err("unsupportedArgs"));
    assert_eq!(inject("bash.exe", &["-c", "ls"], json!({}), &on).0, Err("unsupportedArgs"));
    assert_eq!(inject("cmd.exe", &[], json!({}), &on).0, Err("unsupportedShell"));
    assert_eq!(inject("pwsh.exe", &[], json!({ "isFeatureTerminal": true }), &on).0, Err("featureTerminal"));
    assert_eq!(inject("pwsh.exe", &[], json!({}), &json!({})).0, Err("injectionSettingDisabled"));
}

#[test]
fn las_extensiones_cambian_las_variables() {
    let mut env = HashMap::from([("PATH".to_owned(), "base".to_owned())]);
    let collections = json!([
        ["una.ext", [["PATH", { "value": "a;", "type": 3 }], ["NUEVA", { "value": "1", "type": 1 }]]],
        ["otra.ext", [["PATH", { "value": "b;", "type": 3 }],
            ["X", { "value": "c:d", "type": 1, "options": { "applyAtProcessCreation": false, "applyAtShellIntegration": true } }],
            ["Y", { "value": "2", "type": 1, "scope": { "workspaceFolder": { "index": 1 } } }]]]
    ]);
    shell_integration::apply_collections(&mut env, &collections, &json!({ "index": 0 }));
    assert_eq!(env["PATH"], "a;b;base");
    assert_eq!(env["NUEVA"], "1");
    assert_eq!(env["VSCODE_ENV_REPLACE"], "X=c\\x3ad");
    assert!(!env.contains_key("X") && !env.contains_key("Y"));
}
