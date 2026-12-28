//! Compara las respuestas con las que dio el servidor de VS Code a las mismas peticiones, grabadas en
//! `original.json` (version 1.151). Con `JSON_GRABACIONES` se comparan ademas las de esa carpeta.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Client {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    schemas: Value,
}

impl Client {
    fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let body = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn read(&mut self) -> Option<Value> {
        let mut length = 0;
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line).ok()? == 0 {
                return None;
            }
            match line.trim_end().split_once(": ") {
                Some((_, value)) => length = value.parse().unwrap(),
                None => break,
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).ok()?;
        serde_json::from_slice(&body).ok()
    }

    /// Contesta a lo que pida el servidor hasta que llegue la respuesta.
    fn ask(&mut self, id: usize, method: &str, params: &Value) -> Option<Value> {
        self.send(json!({ "id": id, "method": method, "params": params }));
        loop {
            let message = self.read()?;
            match message["method"].as_str() {
                Some("vscode/content") => {
                    let url = message["params"][0].as_str().unwrap_or_default();
                    let answer = match self.schemas.get(url) {
                        Some(text) => json!({ "id": message["id"], "result": text }),
                        None => {
                            json!({ "id": message["id"], "error": { "code": 1, "message": "No existe" } })
                        }
                    };
                    self.send(answer);
                }
                Some(_) => self.send(json!({ "id": message["id"], "result": null })),
                None if message["id"] == json!(id) => {
                    return Some(message.get("result").cloned().unwrap_or(message))
                }
                None => {}
            }
        }
    }
}

/// Primer sitio en que dos valores no coinciden.
fn difference(ours: &Value, theirs: &Value, at: &str) -> Option<String> {
    match (ours, theirs) {
        (Value::Object(one), Value::Object(other)) => {
            let keys = one
                .keys()
                .chain(other.keys().filter(|key| !one.contains_key(*key)));
            keys.into_iter().find_map(|key| {
                let none = json!("(no esta)");
                difference(
                    one.get(key).unwrap_or(&none),
                    other.get(key).unwrap_or(&none),
                    &format!("{at}.{key}"),
                )
            })
        }
        (Value::Array(one), Value::Array(other)) if one.len() == other.len() => one
            .iter()
            .zip(other)
            .enumerate()
            .find_map(|(i, (one, other))| difference(one, other, &format!("{at}[{i}]"))),
        (Value::Number(one), Value::Number(other)) if one.as_f64() == other.as_f64() => None,
        _ if ours == theirs => None,
        _ => {
            let short = |value: &Value| value.to_string().chars().take(300).collect::<String>();
            Some(format!(
                "{at}\n      Rust: {}\n      Node: {}",
                short(ours),
                short(theirs)
            ))
        }
    }
}

/// Repite una grabacion. Devuelve cuantas peticiones se compararon y las que no coinciden.
fn replay(recording: &Value) -> (usize, Vec<String>) {
    let mut server = Command::new(env!("CARGO_BIN_EXE_json-language"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut client = Client {
        input: server.stdin.take().unwrap(),
        output: BufReader::new(server.stdout.take().unwrap()),
        schemas: recording["schemas"].clone(),
    };
    let name = recording["name"].as_str().unwrap_or_default();
    // Si tarda demasiado en contestar se cierra, y la prueba dice a que no contesto.
    let server = Arc::new(Mutex::new(server));
    let step_now = Arc::new(AtomicUsize::new(0));
    let (watched, step_seen) = (Arc::downgrade(&server), step_now.clone());
    std::thread::spawn(move || {
        let mut last = usize::MAX;
        loop {
            std::thread::sleep(Duration::from_secs(15));
            let Some(server) = watched.upgrade() else {
                return;
            };
            let now = step_seen.load(Ordering::Relaxed);
            if now == last {
                let _ = server.lock().unwrap().kill();
                return;
            }
            last = now;
        }
    });
    let mut failures = Vec::new();
    let mut compared = 0;
    for (id, step) in recording["steps"].as_array().unwrap().iter().enumerate() {
        step_now.store(id, Ordering::Relaxed);
        let method = step["method"].as_str().unwrap();
        let Some(expected) = step.get("result") else {
            client.send(json!({ "method": method, "params": step["params"] }));
            continue;
        };
        compared += 1;
        let request = || {
            format!(
                "{name}: {method} {}",
                step["params"]
                    .to_string()
                    .chars()
                    .take(400)
                    .collect::<String>()
            )
        };
        let start = std::time::Instant::now();
        let answer = client.ask(id, method, &step["params"]);
        if start.elapsed() > Duration::from_millis(500) {
            println!("lento {:?}: {}", start.elapsed(), request());
        }
        match answer {
            None => {
                failures.push(format!("{}\n    se cerro o no contesto", request()));
                break;
            }
            Some(result) => {
                if let Some(difference) = difference(&result, expected, "") {
                    failures.push(format!("{}\n    {difference}", request()));
                }
            }
        }
    }
    drop(client);
    let _ = server.lock().unwrap().wait();
    (compared, failures)
}

#[test]
fn contesta_como_el_de_vscode() {
    let mut files = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/original.json")];
    if let Ok(folder) = std::env::var("JSON_GRABACIONES") {
        files.extend(
            std::fs::read_dir(folder)
                .unwrap()
                .map(|entry| entry.unwrap().path()),
        );
    }
    let mut failures = Vec::new();
    for file in files {
        let recordings: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        for recording in recordings.as_array().unwrap() {
            let start = std::time::Instant::now();
            let (compared, failed) = replay(recording);
            println!(
                "{}: {} de {compared} distintas en {:?}",
                recording["name"],
                failed.len(),
                start.elapsed()
            );
            failures.extend(failed);
        }
    }
    for failure in failures.iter().take(60) {
        println!("- {failure}");
    }
    assert!(
        failures.is_empty(),
        "{} respuestas distintas",
        failures.len()
    );
}
