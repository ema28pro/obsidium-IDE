//! El protocolo: lee los mensajes del editor por la entrada estandar y contesta por la salida.

use crate::ast::{self, Document};
use crate::completion::{self, Support};
use crate::diagnostics::{self, Severities};
use crate::format::{self, Options};
use crate::l10n::{self, t, tf};
use crate::schema::{loaded, Schemas, Unresolved};
use crate::tasks::{Slot, Tasks};
use crate::text::{Position, Range, Text};
use crate::uri::Uri;
use crate::value::{parse, Obj, Str, Val};
use crate::{features, sort};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, ErrorKind, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Opcion con la que se arranca este servidor desde los programas de Obsidium.
pub const FLAG: &str = "--json-language-server";

/// Validar es recursivo y hay esquemas muy hondos. Solo se reserva: no ocupa hasta que se usa.
const STACK: usize = 256 << 20;

/// Arboles que se guardan, y cuanto tiempo sin usarlos.
const MAX_TREES: usize = 10;
const TREE_LIFE: Duration = Duration::from_secs(60);

const CANCELLED: f64 = -32800.0;
const UNKNOWN_METHOD: f64 = -32601.0;
const FAILED: f64 = -32603.0;

/// Atiende al editor hasta que cierre la conexion.
pub fn run() {
    let (sender, messages) = channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Some(message) = read_message(&mut input) {
            if sender.send(message).is_err() {
                break;
            }
        }
    });
    let server = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            if let Ok(location) = std::env::var("VSCODE_L10N_BUNDLE_LOCATION") {
                l10n::load(&location);
            }
            Server::new(Rc::new(Output::default())).serve(&messages);
        });
    if let Ok(server) = server {
        let _ = server.join();
    }
}

fn read_message(input: &mut impl BufRead) -> Option<String> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = vec![0; length?];
    input.read_exact(&mut body).ok()?;
    Some(
        String::from_utf8(body)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()),
    )
}

#[derive(Default)]
struct Output {
    next_id: Cell<usize>,
}

impl Output {
    fn send(&self, message: Rc<Obj>) {
        message.set("jsonrpc", Val::from("2.0"));
        let body = Val::Obj(message).json();
        let mut output = std::io::stdout().lock();
        let sent = write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())
            .and_then(|()| output.flush());
        if sent.is_err() {
            // El editor ya no esta.
            std::process::exit(0);
        }
    }

    fn request(&self, method: &str, params: Option<Val>) -> usize {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let message = Obj::from([("id", Val::from(id)), ("method", Val::from(method))]);
        message.set_some("params", params);
        self.send(message);
        id
    }
}

/// Respuesta que se debe. Si no se llega a dar, porque algo fallo, se contesta con el error.
struct Reply {
    output: Rc<Output>,
    id: Val,
    sent: bool,
}

impl Reply {
    fn send(mut self, result: Val) {
        self.finish("result", result);
    }

    fn fail(mut self, code: f64, message: &str) {
        self.finish(
            "error",
            Val::from([("code", Val::Num(code)), ("message", Val::from(message))]),
        );
    }

    fn finish(&mut self, key: &str, value: Val) {
        self.sent = true;
        self.output
            .send(Obj::from([("id", self.id.clone()), (key, value)]));
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if !self.sent {
            self.finish(
                "error",
                Val::from([
                    ("code", Val::Num(FAILED)),
                    ("message", Val::from("Internal error")),
                ]),
            );
        }
    }
}

struct Open {
    text: Rc<Text>,
    language: Str,
    tree: Option<(Rc<Document>, Instant)>,
}

/// Documento con su arbol, para usarlo aunque cambie mientras se espera un esquema.
#[derive(Clone)]
struct Snapshot {
    uri: String,
    language: Str,
    text: Rc<Text>,
    doc: Rc<Document>,
}

type Pending = Rc<RefCell<HashMap<usize, (String, Slot<Rc<Unresolved>>)>>>;

struct Server {
    output: Rc<Output>,
    tasks: Rc<Tasks>,
    schemas: Rc<Schemas>,
    documents: HashMap<String, Open>,
    /// Esquemas pedidos al editor que aun no han llegado.
    pending: Pending,
    support: Support,
    settings: Option<Rc<Obj>>,
    associations: Option<Val>,
    fold_limit: usize,
    edit_limit: usize,
}

/// Lee un esquema del disco.
fn read_file(url: &str) -> Result<String, (String, Option<i64>)> {
    let path = Uri::parse(url).map(|uri| uri.fs_path()).unwrap_or_default();
    if std::path::Path::new(&path).is_dir() {
        return Err((tf("{0} is a directory, not a file", &[url]), None));
    }
    match std::fs::read(&path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Err((tf("Schema not found: {0}", &[url]), None))
        }
        Err(error) => Err((error.to_string(), None)),
    }
}

/// Valor en `ruta.con.puntos`.
fn lookup(value: Option<&Val>, path: &str) -> Option<Val> {
    path.split('.')
        .try_fold(value?.clone(), |value, key| value.get(key))
}

fn limit(value: Option<Val>) -> Option<usize> {
    match value {
        Some(Val::Num(number)) if number > 0.0 => Some(number as usize),
        _ => None,
    }
}

/// Los avisos con un solo dato pueden venir metidos en una lista.
fn single(params: Option<Val>) -> Option<Val> {
    match params {
        Some(Val::Arr(items)) => items.first().cloned(),
        other => other,
    }
}

fn document_uri(params: Option<&Val>) -> Option<Str> {
    lookup(params, "textDocument.uri")?.into_str()
}

impl Server {
    fn new(output: Rc<Output>) -> Self {
        let tasks = Rc::new(Tasks::default());
        let pending = Pending::default();
        let request = {
            let (output, tasks, pending) = (output.clone(), tasks.clone(), pending.clone());
            Box::new(move |url: &str, slot: Slot<Rc<Unresolved>>| {
                if url.starts_with("file:") {
                    tasks.fill(&slot, loaded(url, read_file(url)));
                } else {
                    let id =
                        output.request("vscode/content", Some(Val::from(vec![Val::from(url)])));
                    pending.borrow_mut().insert(id, (url.to_string(), slot));
                }
            })
        };
        Server {
            schemas: Rc::new(Schemas::new(tasks.clone(), request)),
            output,
            tasks,
            documents: HashMap::new(),
            pending,
            support: Support::default(),
            settings: None,
            associations: None,
            fold_limit: usize::MAX,
            edit_limit: usize::MAX,
        }
    }

    fn serve(mut self, messages: &Receiver<String>) {
        let mut queue: VecDeque<Val> = VecDeque::new();
        let read = |text: String| parse(&text).value;
        loop {
            if queue.is_empty() {
                match messages.recv_timeout(TREE_LIFE) {
                    Ok(text) => queue.extend(read(text)),
                    Err(RecvTimeoutError::Timeout) => self.drop_trees(),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            // Todo lo que haya llegado, para no trabajar en lo que ya se cancelo.
            queue.extend(messages.try_iter().filter_map(read));
            let Some(message) = queue.pop_front() else {
                continue;
            };
            if message.get("method").as_ref().and_then(Val::as_str) == Some("exit") {
                return;
            }
            if let Some(id) = message.get("id").filter(|_| is_cancelled(&message, &queue)) {
                self.reply(id).fail(CANCELLED, "Request cancelled");
                continue;
            }
            let _ = catch_unwind(AssertUnwindSafe(|| self.handle(&message)));
            self.tasks.run();
            if queue.is_empty() {
                self.schemas.clean();
            }
        }
    }

    fn reply(&self, id: Val) -> Reply {
        Reply {
            output: self.output.clone(),
            id,
            sent: false,
        }
    }

    fn handle(&mut self, message: &Val) {
        let (id, params) = (message.get("id"), message.get("params"));
        match (message.get("method").and_then(Val::into_str), id) {
            (Some(method), Some(id)) => self.request(&method, params, self.reply(id)),
            (Some(method), None) => self.notification(&method, params),
            (None, Some(Val::Num(id))) => self.answer(id as usize, message),
            _ => {}
        }
    }

    /// El editor contesta a algo que se le pidio.
    fn answer(&self, id: usize, message: &Val) {
        let Some((url, slot)) = self.pending.borrow_mut().remove(&id) else {
            return;
        };
        let answer = match message.get("error") {
            Some(error) => {
                let code = error.get("code").and_then(|code| {
                    if let Val::Num(code) = code {
                        Some(code as i64)
                    } else {
                        None
                    }
                });
                Err((
                    error
                        .get("message")
                        .map(|text| text.display())
                        .unwrap_or_default(),
                    code,
                ))
            }
            None => Ok(message
                .get("result")
                .and_then(Val::into_str)
                .map(|text| text.to_string())
                .unwrap_or_default()),
        };
        self.tasks.fill(&slot, loaded(&url, answer));
    }

    fn setting(&self, path: &str) -> Option<Val> {
        self.settings
            .as_ref()?
            .obj("json")
            .and_then(|json| lookup(Some(&Val::Obj(json)), path))
    }

    fn notification(&mut self, method: &str, params: Option<Val>) {
        let params = params.as_ref();
        match method {
            "textDocument/didOpen" => {
                let text = |key: &str| {
                    lookup(params, &format!("textDocument.{key}")).and_then(Val::into_str)
                };
                if let (Some(uri), Some(language), Some(content)) =
                    (text("uri"), text("languageId"), text("text"))
                {
                    let text = Rc::new(Text::new(content.to_string()));
                    self.documents.insert(
                        uri.to_string(),
                        Open {
                            text,
                            language,
                            tree: None,
                        },
                    );
                }
            }
            "textDocument/didChange" => self.change(params),
            "textDocument/didClose" => {
                if let Some(uri) = document_uri(params) {
                    self.documents.remove(&*uri);
                }
            }
            "workspace/didChangeConfiguration" => {
                self.settings = lookup(params, "settings").and_then(Val::into_obj);
                self.configure(None);
            }
            "json/schemaAssociations" => {
                self.associations = single(params.cloned());
                self.configure(None);
            }
            "json/schemaContent" => {
                // Una direccion o varias.
                let changed = match single(params.cloned()) {
                    Some(Val::Arr(uris)) => uris.to_vec(),
                    Some(uri) => vec![uri],
                    None => Vec::new(),
                };
                self.schemas_changed(&changed);
            }
            "workspace/didChangeWatchedFiles" => {
                let changes = lookup(params, "changes")
                    .and_then(Val::into_arr)
                    .unwrap_or_default();
                let uris: Vec<Val> = changes
                    .iter()
                    .filter_map(|change| change.get("uri"))
                    .collect();
                self.schemas_changed(&uris);
            }
            _ => {}
        }
    }

    fn change(&mut self, params: Option<&Val>) {
        let Some(document) = document_uri(params).and_then(|uri| self.documents.get_mut(&*uri))
        else {
            return;
        };
        let changes = lookup(params, "contentChanges")
            .and_then(Val::into_arr)
            .unwrap_or_default();
        for change in changes.iter() {
            let Some(text) = change.get("text").and_then(Val::into_str) else {
                continue;
            };
            let new = match change.get("range") {
                Some(range) => document.text.replaced(Range::read(&range), &text),
                None => text.to_string(),
            };
            document.text = Rc::new(Text::new(new));
        }
        document.tree = None;
    }

    fn schemas_changed(&self, uris: &[Val]) {
        let mut any = false;
        for uri in uris.iter().filter_map(Val::as_str) {
            any |= self.schemas.changed(uri);
        }
        if any {
            self.refresh();
        }
    }

    /// Pide al editor que vuelva a preguntar por los problemas.
    fn refresh(&self) {
        self.output.request("workspace/diagnostic/refresh", None);
    }

    /// Vuelve a apuntar que esquema va con cada archivo. `extra`: uno mas, solo para esta vez.
    fn configure(&self, extra: Option<(&str, &str)>) {
        self.schemas.reset();
        let register = |uri: &str, entry: &Val| {
            let files = entry.get("fileMatch").and_then(Val::into_arr);
            let folder = entry.get("folderUri").and_then(Val::into_str);
            self.schemas.register(
                uri,
                files.as_ref().map(|files| files.as_slice()),
                folder.as_deref(),
                entry.get("schema"),
            );
        };
        let associations = self
            .associations
            .clone()
            .and_then(Val::into_arr)
            .unwrap_or_default();
        for entry in associations.iter() {
            if let Some(uri) = entry.get("uri").and_then(Val::into_str) {
                register(&uri, entry);
            }
        }
        let own = self
            .setting("schemas")
            .and_then(Val::into_arr)
            .unwrap_or_default();
        for (at, entry) in own.iter().enumerate() {
            let filled =
                |text: Option<Val>| text.and_then(Val::into_str).filter(|text| !text.is_empty());
            let uri = filled(entry.get("url")).or_else(|| {
                let schema = entry.get("schema").filter(Val::is_truthy)?;
                Some(
                    filled(schema.get("id"))
                        .unwrap_or_else(|| format!("vscode://schemas/custom/{at}").into()),
                )
            });
            if let Some(uri) = uri {
                register(&uri, entry);
            }
        }
        if let Some((schema, file)) = extra {
            self.schemas
                .register(schema, Some(&[Val::from(file)]), None, None);
        }
        self.refresh();
    }

    /// Suelta los arboles que hace rato que no se usan.
    fn drop_trees(&mut self) {
        for document in self.documents.values_mut() {
            if document
                .tree
                .as_ref()
                .is_some_and(|(_, used)| used.elapsed() >= TREE_LIFE)
            {
                document.tree = None;
            }
        }
    }

    fn snapshot(&mut self, uri: Option<&str>) -> Option<Snapshot> {
        let uri = uri?;
        let document = self.documents.get_mut(uri)?;
        let doc = match &document.tree {
            Some((doc, _)) => doc.clone(),
            None => Rc::new(ast::parse(&document.text)),
        };
        document.tree = Some((doc.clone(), Instant::now()));
        let snapshot = Snapshot {
            uri: uri.to_string(),
            language: document.language.clone(),
            text: document.text.clone(),
            doc,
        };
        let trees = self
            .documents
            .values()
            .filter_map(|document| Some(document.tree.as_ref()?.1));
        if trees.clone().count() > MAX_TREES {
            let oldest = trees.min();
            let is_oldest =
                |document: &&mut Open| document.tree.as_ref().map(|(_, used)| *used) == oldest;
            if let Some(document) = self.documents.values_mut().find(is_oldest) {
                document.tree = None;
            }
        }
        Some(snapshot)
    }

    fn severities(&self, language: &str) -> Severities {
        let is_jsonc = language == "jsonc";
        let severity =
            |key: &str, default: Option<u8>| match self.setting(&format!("validate.{key}")) {
                Some(value) => match value.as_str() {
                    Some("error") => Some(ast::ERROR),
                    Some("warning") => Some(ast::WARNING),
                    Some(_) => None,
                    None => default,
                },
                None => default,
            };
        Severities {
            comments: severity("comments", (!is_jsonc).then_some(ast::ERROR)),
            trailing_commas: severity(
                "trailingCommas",
                Some(if is_jsonc { ast::WARNING } else { ast::ERROR }),
            ),
            validation: severity("schemaValidation", Some(ast::WARNING)),
            request: severity("schemaRequest", Some(ast::WARNING)),
        }
    }

    /// Busca los problemas de un documento y contesta con ellos cuando esten.
    fn diagnose(&self, document: Option<Snapshot>, reply: Reply, wrap: fn(Val) -> Val) {
        let is_enabled = self
            .setting("validate.enable")
            .is_some_and(|enabled| enabled.is_truthy());
        let Some(document) =
            document.filter(|document| is_enabled && !document.text.as_str().is_empty())
        else {
            return reply.send(wrap(Val::from(Vec::new())));
        };
        let severities = self.severities(&document.language);
        let schemas = self.schemas.clone();
        self.tasks.spawn(async move {
            let schema = schemas.for_document(&document.uri, &document.doc).await;
            let Snapshot {
                language,
                text,
                doc,
                ..
            } = document;
            reply.send(wrap(diagnostics::diagnose(
                &text,
                &language,
                &doc,
                schema.as_deref(),
                severities,
            )));
        });
    }

    fn request(&mut self, method: &str, params: Option<Val>, reply: Reply) {
        let nothing = || Val::from(Vec::new());
        let params = params.as_ref();
        let uri = document_uri(params);
        let uri = uri.as_deref();
        match method {
            "initialize" => reply.send(self.initialize(params)),
            "shutdown" => reply.send(Val::Null),
            "textDocument/completion" => {
                let Some(document) = self.snapshot(uri) else {
                    return reply.send(Val::Null);
                };
                let position = lookup(params, "position")
                    .map(|position| Position::read(&position))
                    .unwrap_or_default();
                let (schemas, support) = (self.schemas.clone(), self.support);
                self.tasks.spawn(async move {
                    let Snapshot { uri, text, doc, .. } = document;
                    reply.send(
                        completion::complete(&schemas, &uri, &text, &doc, position, support).await,
                    );
                });
            }
            "textDocument/hover" => {
                let Some(document) = self.snapshot(uri) else {
                    return reply.send(Val::Null);
                };
                let position = lookup(params, "position")
                    .map(|position| Position::read(&position))
                    .unwrap_or_default();
                let offset = document.text.offset_at(position);
                let Some(target) = features::hover_target(&document.doc, offset) else {
                    return reply.send(Val::Null);
                };
                let schemas = self.schemas.clone();
                self.tasks.spawn(async move {
                    let schema = schemas.for_document(&document.uri, &document.doc).await;
                    let hover = schema.map(|schema| {
                        features::hover(&document.text, &document.doc, target, &schema)
                    });
                    reply.send(hover.unwrap_or(Val::Null));
                });
            }
            "textDocument/documentColor" => {
                let Some(document) = self.snapshot(uri) else {
                    return reply.send(nothing());
                };
                let limit =
                    limit(self.setting(&format!("{}ColorDecoratorLimit", document.language)))
                        .unwrap_or(usize::MAX);
                let schemas = self.schemas.clone();
                self.tasks.spawn(async move {
                    let schema = schemas.for_document(&document.uri, &document.doc).await;
                    let colors = schema.map(|schema| {
                        features::colors(&document.text, &document.doc, &schema, limit)
                    });
                    reply.send(colors.unwrap_or_else(|| Val::from(Vec::new())));
                });
            }
            "textDocument/diagnostic" => {
                let document = self.snapshot(uri);
                self.diagnose(document, reply, |items| {
                    Val::from([("kind", Val::from("full")), ("items", items)])
                });
            }
            "json/validate" => {
                let uri = single(params.cloned()).and_then(Val::into_str);
                let document = self.snapshot(uri.as_deref());
                if document.is_some() {
                    self.configure(None);
                }
                self.diagnose(document, reply, |items| items);
            }
            "json/validateContent" => {
                let text = |key: &str| {
                    lookup(params, key)
                        .and_then(Val::into_str)
                        .unwrap_or_else(|| "".into())
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                let uri = format!("vscode://schemas/temp/{}", now.as_millis());
                self.configure(Some((&text("schemaUri"), &uri)));
                let content = Rc::new(Text::new(text("content").to_string()));
                let doc = Rc::new(ast::parse(&content));
                self.diagnose(
                    Some(Snapshot {
                        uri,
                        language: "json".into(),
                        text: content,
                        doc,
                    }),
                    reply,
                    |items| items,
                );
            }
            "json/validateAll" => {
                self.refresh();
                reply.send(Val::Null);
            }
            "json/languageStatus" => {
                let uri = single(params.cloned()).and_then(Val::into_str);
                let uris = self
                    .snapshot(uri.as_deref())
                    .map(|document| self.schemas.uris_for(&document.uri, &document.doc));
                let uris: Vec<Val> = uris
                    .unwrap_or_default()
                    .into_iter()
                    .map(Val::from)
                    .collect();
                reply.send(Val::from([("schemas", Val::from(uris))]));
            }
            "json/sort" => {
                let uri = lookup(params, "uri").and_then(Val::into_str);
                let Some(document) = uri.and_then(|uri| self.documents.get(&*uri)) else {
                    return reply.send(nothing());
                };
                let options = Options::read(
                    lookup(params, "options")
                        .as_ref()
                        .and_then(|options| options.as_obj().map(|options| &**options)),
                );
                let edit = [
                    ("range", document.text.full_range().json()),
                    ("newText", Val::from(sort::sort(&document.text, options))),
                ];
                reply.send(Val::from(vec![Val::from(edit)]));
            }
            "textDocument/formatting" | "textDocument/rangeFormatting" => {
                let Some(document) = uri.and_then(|uri| self.documents.get(uri)) else {
                    return reply.send(nothing());
                };
                let range = lookup(params, "range").map(|range| Range::read(&range));
                let options = lookup(params, "options").and_then(Val::into_obj);
                reply.send(self.format(&document.text, range, options.as_deref()));
            }
            "textDocument/documentSymbol" => {
                let limit = limit(self.setting("resultLimit")).unwrap_or(usize::MAX);
                let symbols = self
                    .snapshot(uri)
                    .map(|open| features::symbols(&open.uri, &open.text, &open.doc, limit));
                reply.send(symbols.unwrap_or_else(nothing));
            }
            "textDocument/documentLink" => {
                let links = self
                    .snapshot(uri)
                    .map(|open| features::links(&open.uri, &open.text, &open.doc));
                reply.send(links.unwrap_or_else(nothing));
            }
            "textDocument/colorPresentation" => {
                let color = lookup(params, "color").and_then(Val::into_obj);
                let range = lookup(params, "range").unwrap_or(Val::Null);
                reply.send(
                    color
                        .map(|color| features::color_presentations(&color, range))
                        .unwrap_or_else(nothing),
                );
            }
            "textDocument/foldingRange" => {
                let Some(document) = uri.and_then(|uri| self.documents.get(uri)) else {
                    return reply.send(Val::Null);
                };
                let limit = limit(self.setting(&format!("{}FoldingLimit", document.language)))
                    .unwrap_or(self.fold_limit);
                reply.send(features::folding(&document.text, limit));
            }
            "textDocument/selectionRange" => {
                let positions = lookup(params, "positions")
                    .and_then(Val::into_arr)
                    .unwrap_or_default();
                let selections = self.snapshot(uri).map(|open| {
                    let select = |position| {
                        features::selection(&open.text, &open.doc, Position::read(position))
                    };
                    Val::from(positions.iter().map(select).collect::<Vec<_>>())
                });
                reply.send(selections.unwrap_or_else(nothing));
            }
            "textDocument/codeAction" => {
                let known = uri.is_some_and(|uri| self.documents.contains_key(uri));
                let command = [
                    ("title", Val::from(t("Sort JSON"))),
                    ("command", Val::from("json.sort")),
                ];
                let action = Val::from([
                    ("title", Val::from("Sort JSON")),
                    ("kind", Val::from("source.sort.json")),
                    ("command", Val::from(command)),
                ]);
                reply.send(Val::from(if known { vec![action] } else { Vec::new() }));
            }
            _ => reply.fail(UNKNOWN_METHOD, &format!("Unhandled method {method}")),
        }
    }

    fn format(&self, text: &Text, range: Option<Range>, options: Option<&Obj>) -> Val {
        let mut options = Options::read(options);
        options.keep_lines = self
            .setting("keepLines.enable")
            .is_some_and(|keep| keep.is_truthy());
        let edits = format::format(
            text,
            Some(range.unwrap_or_else(|| text.full_range())),
            options,
        );
        let edit = |range: Range, new: &str| {
            Val::from([("range", range.json()), ("newText", Val::from(new))])
        };
        // Con demasiados cambios, al editor le cuesta menos cambiarlo todo de una vez.
        if edits.len() > self.edit_limit {
            return Val::from(vec![edit(
                text.full_range(),
                &format::apply(text.as_str(), &edits),
            )]);
        }
        Val::from(
            edits
                .iter()
                .map(|change| edit(text.range(change.start, change.end), &change.text))
                .collect::<Vec<_>>(),
        )
    }

    fn initialize(&mut self, params: Option<&Val>) -> Val {
        let capability = |path: &str| lookup(params, &format!("capabilities.textDocument.{path}"));
        let is_on = |path: &str| capability(path).is_some_and(|value| value.is_truthy());
        let formats = capability("completion.completionItem.documentationFormat")
            .and_then(Val::into_arr)
            .unwrap_or_default();
        self.support = Support {
            markdown: formats
                .iter()
                .any(|format| format.as_str() == Some("markdown")),
            label_details: is_on("completion.completionItem.labelDetailsSupport"),
        };
        self.fold_limit = limit(capability("foldingRange.rangeLimit")).unwrap_or(usize::MAX);
        let edit_limit = lookup(
            params,
            "initializationOptions.customCapabilities.rangeFormatting.editLimit",
        );
        self.edit_limit = limit(edit_limit).unwrap_or(usize::MAX);

        let empty = || Val::Obj(Obj::new());
        let no = || Val::from(false);
        let triggers = Val::from(vec![Val::from("\""), Val::from(":")]);
        let kinds = Val::from(vec![Val::from("source.sort.json")]);
        let capabilities = Val::from([
            ("textDocumentSync", Val::from(2)),
            (
                "completionProvider",
                Val::from([("resolveProvider", no()), ("triggerCharacters", triggers)]),
            ),
            ("hoverProvider", Val::from(true)),
            ("documentSymbolProvider", Val::from(true)),
            // El formato lo registra la extension, segun los ajustes.
            ("documentRangeFormattingProvider", no()),
            ("documentFormattingProvider", no()),
            ("colorProvider", empty()),
            ("foldingRangeProvider", Val::from(true)),
            ("selectionRangeProvider", Val::from(true)),
            ("documentLinkProvider", empty()),
            (
                "diagnosticProvider",
                Val::from([
                    ("documentSelector", Val::Null),
                    ("interFileDependencies", no()),
                    ("workspaceDiagnostics", no()),
                ]),
            ),
            (
                "codeActionProvider",
                Val::from([("codeActionKinds", kinds)]),
            ),
        ]);
        Val::from([("capabilities", capabilities)])
    }
}

fn is_cancelled(message: &Val, queue: &VecDeque<Val>) -> bool {
    let (Some(id), Some(_)) = (message.get("id"), message.get("method")) else {
        return false;
    };
    queue.iter().any(|later| {
        later.get("method").as_ref().and_then(Val::as_str) == Some("$/cancelRequest")
            && lookup(Some(later), "params.id")
                .is_some_and(|cancelled| crate::value::equals(&cancelled, &id))
    })
}
