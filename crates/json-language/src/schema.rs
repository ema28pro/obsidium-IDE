//! Que esquema toca a cada documento, de donde se saca y como se resuelven sus referencias.

use crate::ast::Document;
use crate::draft::{self, Draft, Vocabularies};
use crate::l10n::tf;
use crate::resolve;
use crate::tasks::{Slot, Tasks};
use crate::uri;
use crate::value::{collect, copy_schema, parse_schema, tracked_objects, Obj, Str, Val};
use regress::Regex;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub const RESOLVE_ERROR: i64 = 0x10000;
pub const UNSUPPORTED: i64 = 0x301;

#[derive(Clone, Debug)]
pub struct SchemaError {
    pub message: String,
    pub code: i64,
    pub url: Option<String>,
}

/// Contenido de un esquema tal como llego. Se guarda el texto, que ocupa mucho menos que sus objetos, y se
/// vuelve a leer cada vez que alguien lo usa: resolver las referencias lo modifica.
enum Content {
    Text(String),
    Value(Val),
}

pub struct Unresolved {
    content: Content,
    pub errors: Vec<SchemaError>,
}

impl Unresolved {
    fn from_value(value: Val) -> Self {
        Unresolved {
            content: Content::Value(value),
            errors: Vec::new(),
        }
    }

    fn failed(message: String, code: i64, url: &str) -> Self {
        Unresolved {
            content: Content::Text("{}".into()),
            errors: vec![SchemaError {
                message,
                code,
                url: Some(url.to_string()),
            }],
        }
    }

    /// Copia que se puede modificar. Lo que no es ni objeto ni `true` o `false` cuenta como `{}`.
    pub fn copy(&self) -> Val {
        let value = match &self.content {
            Content::Text(text) => parse_schema(text).value,
            Content::Value(value) => Some(copy_schema(value)),
        };
        value
            .filter(|value| matches!(value, Val::Obj(_) | Val::Bool(_)))
            .unwrap_or_else(|| Val::Obj(Obj::tracked()))
    }
}

pub struct Resolved {
    pub schema: Rc<Obj>,
    pub errors: Vec<SchemaError>,
    pub vocabularies: Option<Rc<Vocabularies>>,
}

#[derive(Default)]
pub struct Handle {
    pub uri: String,
    unresolved: RefCell<Option<Slot<Rc<Unresolved>>>>,
    resolved: RefCell<Option<Slot<Rc<Resolved>>>>,
    /// Esquemas de los que depende: si cambia uno, este hay que rehacerlo.
    pub dependencies: RefCell<HashSet<String>>,
}

impl Handle {
    pub fn set_content(&self, value: Val) {
        self.unresolved
            .replace(Some(Slot::filled(Rc::new(Unresolved::from_value(value)))));
        self.resolved.take();
    }

    fn clear(&self) -> bool {
        self.resolved.take();
        self.dependencies.borrow_mut().clear();
        self.unresolved.take().is_some()
    }
}

/// A que archivos se aplica un esquema.
struct Association {
    patterns: Vec<(Regex, bool)>,
    folder: Option<String>,
    uri: String,
}

impl Association {
    fn new(patterns: &[Val], folder: Option<&str>, uri: String) -> Self {
        let mut compiled = Vec::new();
        for pattern in patterns.iter().filter_map(Val::as_str) {
            let (pattern, include) = pattern
                .strip_prefix('!')
                .map_or((pattern, true), |rest| (rest, false));
            let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
            if pattern.is_empty() {
                continue;
            }
            match Regex::with_flags(&glob_regex(&format!("**/{pattern}")), "") {
                Ok(regex) => compiled.push((regex, include)),
                Err(_) => {
                    compiled.clear();
                    break;
                }
            }
        }
        let folder = folder.filter(|folder| !folder.is_empty()).map(|folder| {
            let folder = uri::normalize_resource(folder);
            if folder.ends_with('/') {
                folder
            } else {
                folder + "/"
            }
        });
        Association {
            patterns: compiled,
            folder,
            uri,
        }
    }

    /// Manda el ultimo patron que encaja, por si quita lo que otro habia puesto.
    fn matches(&self, file: &str) -> bool {
        if self
            .folder
            .as_ref()
            .is_some_and(|folder| !file.starts_with(folder.as_str()))
        {
            return false;
        }
        self.patterns
            .iter()
            .rev()
            .find(|(regex, _)| regex.find(file).is_some())
            .is_some_and(|(_, include)| *include)
    }
}

/// Expresion regular de un patron de archivos: `*` no pasa de carpeta y `**` si; `{a,b}`, `?` y `[...]`.
fn glob_regex(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let mut out = String::from("^");
    let mut in_group = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '/' | '$' | '^' | '+' | '.' | '(' | ')' | '=' | '!' | '|' => out.extend(['\\', ch]),
            '?' => out.push('.'),
            '[' | ']' => out.push(ch),
            '{' => {
                in_group = true;
                out.push('(');
            }
            '}' => {
                in_group = false;
                out.push(')');
            }
            ',' if in_group => out.push('|'),
            ',' => out.push_str("\\,"),
            '*' => {
                let before = i.checked_sub(1).map(|at| chars[at]);
                let mut stars = 1;
                while chars.get(i + 1) == Some(&'*') {
                    stars += 1;
                    i += 1;
                }
                let after = chars.get(i + 1).copied();
                let whole_segment = stars > 1
                    && matches!(before, None | Some('/' | '{' | ','))
                    && matches!(after, None | Some('/' | ',' | '}'));
                if whole_segment {
                    if after == Some('/') {
                        i += 1;
                    } else if before == Some('/') && out.ends_with("\\/") {
                        out.truncate(out.len() - 2);
                    }
                    out.push_str("((?:[^/]*(?:/|$))*)");
                } else {
                    out.push_str("([^/]*)");
                }
            }
            _ => out.push(ch),
        }
        i += 1;
    }
    out.push('$');
    out
}

/// Pide el contenido de un esquema; quien llama rellena el resultado cuando llegue.
pub type Request = Box<dyn Fn(&str, Slot<Rc<Unresolved>>)>;

pub struct Schemas {
    pub tasks: Rc<Tasks>,
    request: Request,
    /// Los que trae el servidor: los de las propias versiones de JSON Schema.
    contributed: Vec<Rc<Handle>>,
    handles: RefCell<HashMap<String, Rc<Handle>>>,
    registered: RefCell<Vec<String>>,
    associations: RefCell<Vec<Association>>,
    /// Esquema del ultimo documento por el que se pregunto.
    last: RefCell<Option<(String, Option<Rc<Handle>>)>>,
    resolving: Cell<usize>,
    garbage: Cell<bool>,
}

fn describe(schema: Val, descriptions: &[(Str, Val)]) -> Val {
    if let Some(properties) = schema.get("properties").and_then(Val::into_obj) {
        for (name, description) in descriptions {
            if let Some(property) = properties.obj(name) {
                property.set("description", description.clone());
            }
        }
    }
    schema
}

/// Los esquemas de JSON Schema, con las descripciones en el idioma del editor.
fn contributed() -> Vec<Rc<Handle>> {
    let root = parse_schema(include_str!("schemas.json"))
        .value
        .unwrap_or(Val::Null);
    let entries = |key: &str| {
        root.get(key)
            .and_then(Val::into_obj)
            .map(|object| object.entries())
            .unwrap_or_default()
    };
    let descriptions: Vec<(Str, Val)> = entries("descriptions")
        .into_iter()
        .map(|(name, text)| (name, Val::from(crate::l10n::t(text.as_str().unwrap_or("")))))
        .collect();
    entries("schemas")
        .into_iter()
        .map(|(id, schema)| {
            let handle = Handle {
                uri: uri::normalize(&id),
                ..Handle::default()
            };
            handle.set_content(describe(schema, &descriptions));
            Rc::new(handle)
        })
        .collect()
}

impl Schemas {
    pub fn new(tasks: Rc<Tasks>, request: Request) -> Self {
        let schemas = Schemas {
            tasks,
            request,
            contributed: contributed(),
            handles: RefCell::default(),
            registered: RefCell::default(),
            associations: RefCell::default(),
            last: RefCell::default(),
            resolving: Cell::new(0),
            garbage: Cell::new(false),
        };
        schemas.reset();
        // Como en el original, hasta que llegan los ajustes no cuentan como registrados.
        schemas.registered.borrow_mut().clear();
        schemas
    }

    /// Olvida los esquemas que vienen de los ajustes y de las extensiones.
    pub fn reset(&self) {
        let contributed = self
            .contributed
            .iter()
            .map(|handle| (handle.uri.clone(), handle.clone()));
        self.handles.replace(contributed.collect());
        self.registered.replace(
            self.contributed
                .iter()
                .map(|handle| handle.uri.clone())
                .collect(),
        );
        self.associations.borrow_mut().clear();
        self.last.take();
        self.garbage.set(true);
    }

    /// Un esquema de los ajustes: direccion, archivos a los que se aplica y, a veces, el contenido.
    pub fn register(
        &self,
        uri: &str,
        files: Option<&[Val]>,
        folder: Option<&str>,
        schema: Option<Val>,
    ) {
        let id = uri::normalize(uri);
        if !self.registered.borrow().contains(&id) {
            self.registered.borrow_mut().push(id.clone());
        }
        self.last.take();
        if let Some(files) = files.filter(|files| !files.is_empty()) {
            self.associations
                .borrow_mut()
                .push(Association::new(files, folder, id.clone()));
        }
        match schema.filter(Val::is_truthy) {
            Some(schema) => {
                self.add(&id, schema);
            }
            None => {
                self.handle(&id);
            }
        }
    }

    pub fn registered_web_ids(&self) -> Vec<String> {
        let is_web = |id: &&String| {
            uri::Uri::parse(id).is_some_and(|uri| matches!(uri.scheme.as_str(), "http" | "https"))
        };
        self.registered
            .borrow()
            .iter()
            .filter(is_web)
            .cloned()
            .collect()
    }

    pub fn known(&self, id: &str) -> Option<Rc<Handle>> {
        self.handles.borrow().get(id).cloned()
    }

    pub fn handle(&self, id: &str) -> Rc<Handle> {
        let mut handles = self.handles.borrow_mut();
        if let Some(handle) = handles.get(id) {
            return handle.clone();
        }
        let handle = Rc::new(Handle {
            uri: id.to_string(),
            ..Handle::default()
        });
        handles.insert(id.to_string(), handle.clone());
        handle
    }

    pub fn add(&self, id: &str, schema: Val) -> Rc<Handle> {
        let handle = Rc::new(Handle {
            uri: id.to_string(),
            ..Handle::default()
        });
        handle.set_content(schema);
        self.handles
            .borrow_mut()
            .insert(id.to_string(), handle.clone());
        handle
    }

    /// Un esquema cambio: se olvida, y con el los que lo usan. `true` si alguno estaba cargado.
    pub fn changed(&self, uri: &str) -> bool {
        self.last.take();
        let mut pending = vec![uri::normalize(uri)];
        let mut all: Vec<Rc<Handle>> = self.handles.borrow().values().cloned().collect();
        let mut had_content = false;
        while let Some(current) = pending.pop() {
            all.retain(|handle| {
                let affected =
                    handle.uri == current || handle.dependencies.borrow().contains(&current);
                if affected {
                    if handle.uri != current {
                        pending.push(handle.uri.clone());
                    }
                    had_content |= handle.clear();
                }
                !affected
            });
        }
        self.garbage.set(true);
        had_content
    }

    pub fn load(&self, handle: &Handle) -> Slot<Rc<Unresolved>> {
        if let Some(slot) = &*handle.unresolved.borrow() {
            return slot.clone();
        }
        let slot = Slot::empty();
        handle.unresolved.replace(Some(slot.clone()));
        (self.request)(&handle.uri, slot.clone());
        slot
    }

    pub fn resolved(self: &Rc<Self>, handle: &Rc<Handle>) -> Slot<Rc<Resolved>> {
        if let Some(slot) = &*handle.resolved.borrow() {
            return slot.clone();
        }
        let slot = Slot::empty();
        handle.resolved.replace(Some(slot.clone()));
        let (schemas, handle, result) = (self.clone(), handle.clone(), slot.clone());
        self.resolving.set(self.resolving.get() + 1);
        self.tasks.spawn(async move {
            let unresolved = schemas.load(&handle).wait().await;
            let resolved = resolve::resolve(&schemas, &unresolved, &handle).await;
            schemas.tasks.fill(&result, Rc::new(resolved));
            schemas.resolving.set(schemas.resolving.get() - 1);
            schemas.garbage.set(true);
        });
        slot
    }

    /// `$schema` del documento, vista desde donde esta el.
    fn declared_in(&self, resource: &str, doc: &Document) -> Option<String> {
        let (_, _, value) = doc.properties(doc.root?).find(|(_, key, value)| {
            doc.text(*key) == "$schema" && value.is_some_and(|value| doc.is_string(value))
        })?;
        let id = doc.text(value?);
        let id = if uri::has_scheme(id) {
            id.to_string()
        } else {
            uri::resolve_relative(id, resource)
        };
        (!id.is_empty()).then_some(id)
    }

    fn associated(&self, resource: &str) -> Vec<String> {
        let file = uri::normalize_resource(resource);
        let mut found: Vec<String> = Vec::new();
        for association in self.associations.borrow().iter() {
            if !found.contains(&association.uri) && association.matches(&file) {
                found.push(association.uri.clone());
            }
        }
        found
    }

    pub fn uris_for(&self, resource: &str, doc: &Document) -> Vec<String> {
        self.declared_in(resource, doc)
            .map_or_else(|| self.associated(resource), |id| vec![id])
    }

    fn handle_for(&self, resource: &str, doc: &Document) -> Option<Rc<Handle>> {
        if let Some(id) = self.declared_in(resource, doc) {
            return Some(self.handle(&uri::normalize(&id)));
        }
        if let Some((last, handle)) = &*self.last.borrow() {
            if last == resource {
                return handle.clone();
            }
        }
        let uris = self.associated(resource);
        let handle = match uris.as_slice() {
            [] => None,
            [only] => Some(self.handle(only)),
            several => {
                let references = several
                    .iter()
                    .map(|uri| Val::from([("$ref", Val::from(uri.as_str()))]));
                let combined = Val::from([("allOf", Val::from(references.collect::<Vec<_>>()))]);
                let id = format!(
                    "schemaservice://combinedSchema/{}",
                    uri::encode_component(resource)
                );
                Some(self.add(&id, combined))
            }
        };
        self.last
            .replace(Some((resource.to_string(), handle.clone())));
        handle
    }

    pub async fn for_document(
        self: &Rc<Self>,
        resource: &str,
        doc: &Document,
    ) -> Option<Rc<Resolved>> {
        let handle = self.handle_for(resource, doc)?;
        Some(self.resolved(&handle).wait().await)
    }

    /// Suelta la memoria de los esquemas que ya no usa nadie. Solo cuando no hay nada a medias.
    pub fn clean(&self) {
        if !self.garbage.get()
            || self.resolving.get() > 0
            || !self.tasks.is_idle()
            || tracked_objects() == 0
        {
            return;
        }
        self.garbage.set(false);
        let handles = self.handles.borrow();
        let mut roots = Vec::new();
        for handle in self.contributed.iter().chain(handles.values()) {
            if let Some(unresolved) = handle.unresolved.borrow().as_ref().and_then(Slot::get) {
                if let Content::Value(value) = &unresolved.content {
                    roots.push(value.clone());
                }
            }
            if let Some(resolved) = handle.resolved.borrow().as_ref().and_then(Slot::get) {
                roots.push(Val::Obj(resolved.schema.clone()));
            }
        }
        collect(roots);
    }
}

/// Lo que contesto el editor, o el disco, al pedir un esquema.
pub fn loaded(url: &str, answer: Result<String, (String, Option<i64>)>) -> Rc<Unresolved> {
    let shown = uri::display(url);
    let text = match answer {
        Ok(text) => text,
        Err((message, code)) => {
            let code = RESOLVE_ERROR + code.filter(|&code| code < RESOLVE_ERROR).unwrap_or(0);
            let message = tf(
                "Unable to load schema from '{0}': {1}.",
                &[&shown, &message],
            );
            return Rc::new(Unresolved::failed(message, code, url));
        }
    };
    if text.is_empty() {
        let message = tf("Unable to load schema from '{0}': No content.", &[&shown]);
        return Rc::new(Unresolved::failed(message, RESOLVE_ERROR, url));
    }
    let mut errors = Vec::new();
    let mut fail = |message: String| {
        errors.push(SchemaError {
            message,
            code: RESOLVE_ERROR,
            url: Some(url.to_string()),
        });
    };
    let mut content = text.as_str();
    if let Some(rest) = content.strip_prefix('\u{FEFF}') {
        let message =
            "Problem reading content from '{0}': UTF-8 with BOM detected, only UTF 8 is allowed.";
        fail(tf(message, &[&shown]));
        content = rest.trim_start();
    }
    if let Some(offset) = parse_schema(content).error {
        let units = content[..offset].encode_utf16().count().to_string();
        fail(tf(
            "Unable to parse content from '{0}': Parse error at offset {1}.",
            &[&shown, &units],
        ));
    }
    // VS Code no hace caso de un esquema que sea solo `false`.
    if content.trim() == "false" {
        content = "{}";
    }
    Rc::new(Unresolved {
        content: Content::Text(content.to_string()),
        errors,
    })
}

pub fn draft_of(schema: &Obj) -> Option<Draft> {
    draft::from_id(&schema.str("$schema")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patrones_de_archivos() {
        let matches = |patterns: &[&str], file: &str| {
            let patterns: Vec<Val> = patterns.iter().map(|pattern| Val::from(*pattern)).collect();
            Association::new(&patterns, None, "x".into()).matches(file)
        };
        assert!(matches(&["package.json"], "file:///c:/x/package.json"));
        assert!(!matches(&["package.json"], "file:///c:/x/mipackage.json"));
        assert!(matches(&["/.vscode/*.json"], "file:///c:/x/.vscode/a.json"));
        assert!(!matches(&["*.json", "!b.json"], "file:///c:/x/b.json"));
        assert!(matches(&["{a,b}.json"], "file:///b.json"));
        assert!(matches(&["**/x/**/a.json"], "file:///c:/x/y/z/a.json"));
    }
}
