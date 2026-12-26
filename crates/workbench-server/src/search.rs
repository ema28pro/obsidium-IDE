//! Buscador de la ventana. `search.ts` prepara los argumentos de ripgrep con el codigo de VS Code; aqui se lanza, se guarda
//! la lista de archivos de Ctrl+P y se agrupan los resultados, sin pasar por el extension host.

mod score;

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::value::Value;
use base64::Engine;
use exthost::hide_console;
use score::{Query, Rank};
use serde_json::{Value as Json, json};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Listas de archivos guardadas a la vez. Cada Ctrl+P usa una y la suelta al cerrarse.
const MAX_LISTS: usize = 4;
/// Con mas enlaces en bucle se busca otra vez sin seguirlos, como hace VS Code.
const MAX_LOOPS: usize = 1000;
const MAX_ERRORS: usize = 64 * 1024;
const BATCH_RESULTS: usize = 512;
const BATCH_TIME: Duration = Duration::from_millis(50);

fn failed(message: impl Into<String>) -> IpcError {
    IpcError::new("Search", message)
}

type List = Arc<OnceLock<Result<Vec<String>, String>>>;

/// Canal `obsidiumSearch`.
pub struct Search {
    rg: PathBuf,
    lists: Mutex<VecDeque<(String, List)>>,
}

impl Search {
    /// `app_root`: la carpeta que lleva el `node_modules` del extension host, con ripgrep dentro.
    pub fn new(app_root: &Path) -> Self {
        let system = if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
        let machine = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let rg = app_root.join(format!("node_modules/@vscode/ripgrep-universal/bin/{system}-{machine}/rg{}", std::env::consts::EXE_SUFFIX));
        Self { rg, lists: Mutex::default() }
    }

    fn list(&self, key: &str) -> List {
        let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, list)) = lists.iter().find(|(existing, _)| existing == key) {
            return list.clone();
        }
        let list = List::default();
        lists.push_back((key.to_owned(), list.clone()));
        if lists.len() > MAX_LISTS {
            lists.pop_front();
        }
        list
    }

    fn forget(&self, key: &str) {
        self.lists.lock().unwrap_or_else(|e| e.into_inner()).retain(|(existing, _)| existing != key);
    }

    /// Los mejores archivos: `[carpeta, ruta]`, con carpeta -1 para los de fuera.
    fn files(&self, request: &Json) -> Result<Json, IpcError> {
        let folders = Folder::all(request)?;
        let key = request["cacheKey"].as_str();
        let list = if request["prepared"] == true {
            // La filtra la ventana y la deja aqui con `keep`; si no esta, que la prepare.
            let Some(list) = key.map(|key| self.list(key)).filter(|list| list.get().is_some()) else { return Ok(Json::Null) };
            list
        } else {
            key.map(|key| self.list(key)).unwrap_or_default()
        };
        let found = list.get_or_init(|| read_lists(&self.rg, &folders)).as_ref().map_err(|error| {
            if let Some(key) = key {
                self.forget(key);
            }
            failed(error)
        })?;

        let query = Query::new(request["pattern"].as_str().unwrap_or_default());
        let limit = request["limit"].as_u64().map_or(usize::MAX, |limit| limit as usize);
        let mut ranks: Vec<(Rank, i64)> = Vec::new();
        for path in request["extra"].as_array().into_iter().flatten().filter_map(Json::as_str) {
            if query.matches(path) {
                ranks.push((query.rank(path), -1));
            }
        }
        for (index, (folder, files)) in folders.iter().zip(found).enumerate() {
            for path in files.lines() {
                // Con varias carpetas tambien cuenta el nombre de la suya.
                let matches = match folder.name {
                    Some(name) => query.matches(&format!("{name}{}{path}", std::path::MAIN_SEPARATOR)),
                    None => query.matches(path),
                };
                if matches {
                    ranks.push((query.rank(path), index as i64));
                }
            }
        }
        let limit_hit = ranks.len() > limit;
        if limit_hit {
            ranks.select_nth_unstable(limit);
            ranks.truncate(limit);
        }
        ranks.sort_unstable();
        let files: Vec<Json> = ranks.iter().map(|(rank, folder)| json!([folder, if *folder < 0 { rank.path.to_owned() } else { with_slashes(rank.path) }])).collect();
        Ok(json!({ "files": files, "limitHit": limit_hit }))
    }
}

impl Channel for Search {
    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        let mut arg = arg.into_json();
        match command {
            "files" => self.files(&arg[0]).map(Value::Json),
            "keep" => {
                // Sin copiarlas: en un proyecto grande ocupan varios MB.
                let Some(Json::Array(lists)) = arg.get_mut(1).map(Json::take) else { return Err(failed("Faltan las listas")) };
                let files = lists.into_iter().map(|list| if let Json::String(text) = list { text } else { String::new() }).collect();
                let key = arg[0].as_str().unwrap_or_default();
                self.forget(key);
                let _ = self.list(key).set(Ok(files));
                Ok(Value::Undefined)
            }
            "clear" => {
                self.forget(arg[0].as_str().unwrap_or_default());
                Ok(Value::Undefined)
            }
            _ => Err(IpcError::new("Error", format!("Comando no disponible: {command}"))),
        }
    }

    /// `text`: un evento por grupo de archivos. `run`: la salida de ripgrep tal cual, para el `FileWalker` de la ventana.
    /// Al acabar, los dos envian otro con `end`. Soltar la suscripcion para la busqueda.
    fn listen(&self, event: &str, arg: Value, sink: EventSink) -> Result<Subscription, IpcError> {
        let work = match event {
            "text" => search_text,
            "run" => run_raw,
            _ => return Err(IpcError::new("Error", format!("Evento no disponible: {event}"))),
        };
        let (rg, request) = (self.rg.clone(), arg.into_json());
        let stop = Stop::default();
        let stopped = stop.0.clone();
        thread::spawn(move || {
            let end = work(&rg, &request, &stopped, &sink).unwrap_or_else(|error| json!({ "error": error.message, "failed": error.message }));
            sink(Value::Json(json!({ "end": end })));
        });
        Ok(Box::new(stop))
    }
}

#[derive(Default)]
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Folder<'a> {
    path: &'a str,
    /// Solo si hay varias.
    name: Option<&'a str>,
    args: Vec<&'a str>,
}

impl<'a> Folder<'a> {
    fn all(request: &'a Json) -> Result<Vec<Self>, IpcError> {
        let folders = request["folders"].as_array().ok_or_else(|| failed("Faltan las carpetas"))?;
        folders.iter().map(Self::new).collect()
    }

    fn new(folder: &'a Json) -> Result<Self, IpcError> {
        Ok(Self {
            path: folder["path"].as_str().ok_or_else(|| failed("Falta la ruta"))?,
            name: folder["name"].as_str().filter(|name| !name.is_empty()),
            args: folder["args"].as_array().into_iter().flatten().filter_map(Json::as_str).collect(),
        })
    }

    fn without_links(&self) -> Vec<&'a str> {
        self.args.iter().copied().filter(|arg| *arg != "--follow").collect()
    }
}

/// Ejecuta `work` con todas las carpetas a la vez.
fn each<T: Send>(folders: &[Folder], work: impl Fn(usize, &Folder) -> T + Sync) -> Vec<T> {
    thread::scope(|scope| {
        let work = &work;
        let threads: Vec<_> = folders.iter().enumerate().map(|(index, folder)| scope.spawn(move || work(index, folder))).collect();
        threads.into_iter().map(|thread| thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
    })
}

/// Las rutas de cada carpeta, una por linea: tal como las escribe ripgrep ocupan lo minimo.
fn read_lists(rg: &Path, folders: &[Folder]) -> Result<Vec<String>, String> {
    each(folders, |_, folder| {
        let read = |args: &[&str]| -> io::Result<(String, Finished)> {
            let mut bytes = Vec::new();
            let finished = run(rg, args, folder.path, &AtomicBool::new(false), |output| {
                let _ = output.read_to_end(&mut bytes);
            })?;
            let mut text = String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
            text.shrink_to_fit();
            Ok((text, finished))
        };
        let result = read(&folder.args).and_then(|(text, finished)| if finished.loops { read(&folder.without_links()) } else { Ok((text, finished)) });
        match result {
            // Sin archivos tambien escribe avisos, como las carpetas sin permiso.
            Ok((text, finished)) if text.is_empty() && finished.errors.starts_with("error parsing glob") => Err(finished.errors),
            Ok((text, _)) => Ok(text),
            Err(error) => Err(format!("{}: {error}", rg.display())),
        }
    })
    .into_iter()
    .collect()
}

struct Finished {
    errors: String,
    /// Se paro por tener demasiados enlaces en bucle.
    loops: bool,
    /// Acabo sola y encontro algo.
    success: bool,
}

/// Lanza ripgrep y pasa su salida a `read` en otro hilo, para poder pararlo aunque no encuentre nada.
fn run(rg: &Path, args: &[&str], folder: &str, stop: &AtomicBool, read: impl FnOnce(&mut dyn BufRead) + Send) -> io::Result<Finished> {
    let mut command = Command::new(rg);
    command.args(args).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_console(&mut command);
    let mut child = command.spawn()?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else { return Err(io::Error::other("Sin salida")) };
    let loops = AtomicUsize::new(0);
    let too_many = || loops.load(Ordering::Relaxed) > MAX_LOOPS;
    let (errors, success) = thread::scope(|scope| {
        let errors = scope.spawn(|| {
            let mut text = String::new();
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                if line.contains("File system loop found") {
                    loops.fetch_add(1, Ordering::Relaxed);
                } else if text.len() < MAX_ERRORS {
                    text.push_str(&line);
                    text.push('\n');
                }
            }
            text
        });
        let waiting = thread::current();
        let reader = scope.spawn(move || {
            read(&mut BufReader::with_capacity(64 * 1024, stdout));
            waiting.unpark();
        });
        loop {
            // Primero se mira si ya no lee: asi lo que lo paro se ve en esta misma vuelta.
            let finished = reader.is_finished();
            if stop.load(Ordering::Relaxed) || too_many() {
                let _ = child.kill();
            }
            if finished {
                break;
            }
            thread::park_timeout(Duration::from_millis(20));
        }
        let success = child.wait().is_ok_and(|status| status.success());
        (errors.join().unwrap_or_default(), success)
    });
    Ok(Finished { errors, loops: too_many(), success })
}

/// Envia lineas enteras segun las escribe ripgrep, para poder parar en cuanto la ventana tenga bastantes.
fn send_lines(output: &mut dyn BufRead, mut send: impl FnMut(&str) -> bool) {
    let mut pending: Vec<u8> = Vec::new();
    while let Ok(block) = output.fill_buf() {
        let read = block.len();
        pending.extend_from_slice(block);
        output.consume(read);
        let end = if read == 0 { pending.len() } else { pending.iter().rposition(|byte| *byte == b'\n').map_or(0, |last| last + 1) };
        if end > 0 && !send(&String::from_utf8_lossy(&pending[..end])) || read == 0 {
            return;
        }
        pending.drain(..end);
    }
}

fn run_raw(rg: &Path, request: &Json, stop: &AtomicBool, sink: &EventSink) -> Result<Json, IpcError> {
    let folder = Folder::new(request)?;
    let finished = run(rg, &folder.args, folder.path, stop, |output| {
        send_lines(output, |lines| {
            let more = sink(Value::Json(json!({ "out": lines }))) && !stop.load(Ordering::Relaxed);
            if !more {
                stop.store(true, Ordering::Relaxed);
            }
            more
        });
    })
    .map_err(|error| failed(format!("{}: {error}", rg.display())))?;
    Ok(json!({ "code": i32::from(!finished.success), "errors": finished.errors, "loops": finished.loops }))
}

fn search_text(rg: &Path, request: &Json, stop: &AtomicBool, sink: &EventSink) -> Result<Json, IpcError> {
    let folders = Folder::all(request)?;
    let limit = Limit { left: Mutex::new(request["limit"].as_u64().unwrap_or(20_000) as usize), stop };
    let preview = Preview::new(&request["preview"]);
    let results = each(&folders, |index, folder| -> io::Result<Finished> {
        let mut files = Files { folder: index, sink, stop, batch: Vec::new(), size: 0, sent: None, seen: HashMap::new(), current: None };
        let mut search = |args: &[&str]| {
            run(rg, args, folder.path, stop, |output| {
                let mut line = Vec::new();
                while !stop.load(Ordering::Relaxed) && output.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
                    if let Ok(message) = serde_json::from_slice::<Json>(&line) {
                        files.read(&message, &limit, preview);
                    }
                    line.clear();
                }
                files.close();
                files.flush();
            })
        };
        let finished = search(&folder.args)?;
        if !finished.loops || stop.load(Ordering::Relaxed) {
            return Ok(finished);
        }
        search(&folder.without_links()).map(|again| Finished { loops: true, ..again })
    });
    let hit = *limit.left.lock().unwrap_or_else(|e| e.into_inner()) == 0;
    let (mut loops, mut errors) = (Vec::new(), String::new());
    for (folder, result) in folders.iter().zip(results) {
        let finished = result.map_err(|error| failed(format!("{}: {error}", rg.display())))?;
        if finished.loops {
            loops.push(folder.path);
        }
        errors += &finished.errors;
    }
    Ok(json!({ "limitHit": hit, "loops": loops, "error": errors }))
}

/// El tope es de toda la busqueda, no de cada carpeta.
struct Limit<'a> {
    left: Mutex<usize>,
    stop: &'a AtomicBool,
}

impl Limit<'_> {
    fn take(&self) -> bool {
        let mut left = self.left.lock().unwrap_or_else(|e| e.into_inner());
        let available = *left > 0;
        *left = left.saturating_sub(1);
        if *left == 0 {
            self.stop.store(true, Ordering::Relaxed);
        }
        available
    }
}

/// Junta los resultados de cada archivo y los envia por grupos: el primero enseguida.
struct Files<'a> {
    folder: usize,
    sink: &'a EventSink,
    stop: &'a AtomicBool,
    batch: Vec<Json>,
    size: usize,
    sent: Option<Instant>,
    /// Resultados ya enviados de cada archivo, para no repetirlos si hay que buscar otra vez sin seguir enlaces.
    seen: HashMap<String, usize>,
    current: Option<(String, usize, Vec<Json>)>,
}

impl Files<'_> {
    fn read(&mut self, message: &Json, limit: &Limit, preview: Option<Preview>) {
        let data = &message["data"];
        match message["type"].as_str() {
            Some("begin") => {
                self.close();
                let path = with_slashes(&content(&data["path"]));
                let skip = self.seen.get(&path).copied().unwrap_or(0);
                self.current = Some((path, skip, Vec::new()));
            }
            Some(kind @ ("match" | "context")) => {
                let Some((_, skip, results)) = &mut self.current else { return };
                if *skip > 0 {
                    *skip -= 1;
                } else if kind == "match" {
                    results.extend(found(data, limit, preview));
                } else {
                    let first = data["line_number"].as_u64().unwrap_or(0);
                    let text = content(&data["lines"]);
                    let text = text.strip_suffix('\n').map_or(&*text, |text| text.strip_suffix('\r').unwrap_or(text));
                    results.extend(text.split('\n').zip(first..).map(|(line, number)| json!({ "text": line, "lineNumber": number })));
                }
            }
            Some("end") => self.close(),
            _ => {}
        }
    }

    fn close(&mut self) {
        let Some((path, _, results)) = self.current.take().filter(|(_, _, results)| !results.is_empty()) else { return };
        self.size += results.len();
        *self.seen.entry(path.clone()).or_default() += results.len();
        self.batch.push(json!({ "folder": self.folder, "path": path, "results": results }));
        if self.size >= BATCH_RESULTS || self.sent.is_none_or(|sent| sent.elapsed() > BATCH_TIME) {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !self.batch.is_empty() {
            // Sin ventana que los reciba, no sigue buscando.
            if !(self.sink)(Value::Json(json!({ "files": std::mem::take(&mut self.batch) }))) {
                self.stop.store(true, Ordering::Relaxed);
            }
            self.size = 0;
            self.sent = Some(Instant::now());
        }
    }
}

fn with_slashes(path: &str) -> String {
    let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() };
    path.strip_prefix("./").map(str::to_owned).unwrap_or(path)
}

/// Texto o, si no es UTF-8, sus bytes en base64.
fn content(value: &Json) -> Cow<'_, str> {
    match value["bytes"].as_str() {
        Some(bytes) => String::from_utf8_lossy(&base64::engine::general_purpose::STANDARD.decode(bytes).unwrap_or_default()).into_owned().into(),
        None => value["text"].as_str().unwrap_or_default().into(),
    }
}

/// Linea y columna, en UTF-16 como las cuenta el editor.
type Position = (usize, usize);

fn advance((line, column): Position, text: &str) -> Position {
    let length = |text: &str| text.encode_utf16().count();
    match text.rfind('\n') {
        Some(last) => (line + text.matches('\n').count(), length(&text[last + 1..])),
        None => (line, column + length(text)),
    }
}

/// Un resultado de `rg --json` con la forma de `ITextSearchMatch`.
fn found(data: &Json, limit: &Limit, preview: Option<Preview>) -> Option<Json> {
    let text = content(&data["lines"]);
    let first_line = data["line_number"].as_u64()?.saturating_sub(1) as usize;
    let mut matches: Vec<(usize, usize, Cow<str>)> = data["submatches"]
        .as_array()?
        .iter()
        .map(|found| (found["start"].as_u64().unwrap_or(0) as usize, found["end"].as_u64().unwrap_or(0) as usize, content(&found["match"])))
        .collect();
    if matches.is_empty() {
        // Algunas expresiones aciertan la linea sin decir donde.
        let first = text.chars().next().map(String::from).unwrap_or_default();
        matches.push((0, first.len(), first.into()));
    }
    let mut ranges = Vec::with_capacity(matches.len());
    let (mut end, mut position) = (0, (first_line, 0));
    for (from, to, matched) in matches {
        if !limit.take() {
            break;
        }
        let start = advance(position, &String::from_utf8_lossy(text.as_bytes().get(end..from).unwrap_or_default()));
        position = advance(start, &matched);
        end = to;
        ranges.push((start, position));
    }
    if ranges.is_empty() {
        return None;
    }
    let one_line = ranges.iter().all(|(start, end)| start.0 == first_line && end.0 == first_line);
    let (preview_text, previews) = match preview {
        Some(preview) if one_line && preview.lines == 1 => preview.shorten(&text, &ranges),
        _ => (text.into_owned(), ranges.iter().map(|(start, end)| ((start.0 - ranges[0].0.0, start.1), (end.0 - ranges[0].0.0, end.1))).collect()),
    };
    let range = |(start, end): (Position, Position)| json!({ "startLineNumber": start.0, "startColumn": start.1, "endLineNumber": end.0, "endColumn": end.1 });
    let locations: Vec<Json> = ranges.into_iter().zip(previews).map(|(source, preview)| json!({ "source": range(source), "preview": range(preview) })).collect();
    Some(json!({ "previewText": preview_text, "rangeLocations": locations }))
}

#[derive(Clone, Copy)]
struct Preview {
    lines: u64,
    chars: usize,
}

impl Preview {
    fn new(options: &Json) -> Option<Self> {
        Some(Self { lines: options["matchLines"].as_u64()?, chars: options["charsPerLine"].as_u64()? as usize })
    }

    /// `TextSearchMatch` de search.ts: de una linea muy larga solo se manda lo que rodea a cada resultado.
    fn shorten(self, text: &str, ranges: &[(Position, Position)]) -> (String, Vec<(Position, Position)>) {
        const MARK_LENGTH: usize = ("\u{27ea} ".len() - 2) + (" characters skipped \u{27eb}".len() - 2);
        const MIN_SKIPPED: usize = (MARK_LENGTH + 5) * 2;
        let line = text.split_once('\n').map_or(text, |(line, _)| line.strip_suffix('\r').unwrap_or(line));
        let line: Vec<u16> = line.encode_utf16().collect();
        let slice = |from: usize, to: usize| line.get(from.min(line.len())..to.min(line.len())).unwrap_or_default();
        let around = self.chars / 5;
        let (mut out, mut previews): (Vec<u16>, Vec<_>) = (Vec::new(), Vec::new());
        let (mut shift, mut last) = (0usize, 0usize);
        for ((_, from), (_, to)) in ranges.iter().copied() {
            let (start, end) = (from.saturating_sub(around), from + self.chars);
            if start > last + around + MIN_SKIPPED {
                let mark: Vec<u16> = format!("\u{27ea} {} characters skipped \u{27eb}", start - last).encode_utf16().collect();
                shift += start - (last + mark.len());
                out.extend(mark);
                out.extend(slice(start, end));
            } else {
                out.extend(slice(last, end));
            }
            last = end;
            previews.push(((0, from - shift), (0, to - shift)));
        }
        (String::from_utf16_lossy(&out), previews)
    }
}

#[cfg(test)]
mod tests;
