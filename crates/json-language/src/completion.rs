//! Sugerencias al escribir: propiedades y valores que admite el esquema o, si no hay, los que ya se usan
//! en el mismo documento.

use crate::ast::{Document, Kind, NodeId};
use crate::jsregex::schema_regex;
use crate::l10n::t;
use crate::scanner::{Scanner, Token};
use crate::schema::{Resolved, Schemas};
use crate::text::{Position, Range, Text};
use crate::validate::matching;
use crate::value::{quote, Obj, Str, Val};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Lo que sabe mostrar el editor.
#[derive(Clone, Copy, Default)]
pub struct Support {
    pub markdown: bool,
    pub label_details: bool,
}

const MODULE: usize = 9;
const PROPERTY: usize = 10;
const VALUE: usize = 12;

struct Proposals {
    range: Val,
    items: Vec<Rc<Obj>>,
    /// Donde quedo cada etiqueta; `None` si no debe proponerse.
    known: HashMap<String, Option<usize>>,
    /// Valores que ya estan en la lista y no se pueden repetir. Solo mientras se miran sus elementos.
    present: HashSet<String>,
    types: HashSet<String>,
    /// Esquemas que se estan mirando, para no dar vueltas en los que se contienen a si mismos.
    path: Vec<*const Obj>,
    support: Support,
    incomplete: bool,
}

/// Una propuesta: que se ve, que se escribe y de que tipo es.
fn item(kind: usize, label: &str, insert: String) -> Rc<Obj> {
    Obj::from([
        ("kind", Val::from(kind)),
        ("label", Val::from(label)),
        ("insertText", Val::from(insert)),
        ("insertTextFormat", Val::from(2)),
    ])
}

fn with(item: Rc<Obj>, key: &str, value: impl Into<Option<Val>>) -> Rc<Obj> {
    item.set_some(key, value.into());
    item
}

fn no_docs(item: Rc<Obj>) -> Rc<Obj> {
    with(item, "documentation", Val::from(""))
}

impl Proposals {
    fn add(&mut self, item: Rc<Obj>) {
        let Some(label) = item
            .str("label")
            .filter(|label| !self.present.contains(&**label))
        else {
            return;
        };
        match self.known.get(&*label) {
            Some(None) => {}
            Some(Some(at)) => {
                let existing = &self.items[*at];
                for key in ["documentation", "detail", "labelDetails"] {
                    if existing.truthy(key).is_none() {
                        existing.set_some(key, item.get(key));
                    }
                }
            }
            None => {
                let edit = [
                    ("range", self.range.clone()),
                    ("newText", item.get("insertText").unwrap_or(Val::Null)),
                ];
                item.set("textEdit", Val::from(edit));
                item.set("label", Val::from(label.replace('\n', "↵")));
                self.known.insert(label.to_string(), Some(self.items.len()));
                self.items.push(item);
            }
        }
    }

    fn markup(&self, text: Option<Val>) -> Option<Val> {
        let text = text.filter(|text| self.support.markdown && text.is_truthy())?;
        Some(Val::from([
            ("kind", Val::from("markdown")),
            ("value", text),
        ]))
    }

    fn docs(&self, schema: &Obj) -> Option<Val> {
        self.markup(schema.get("markdownDescription"))
            .or_else(|| schema.get("description"))
    }

    fn boolean(&mut self, value: bool, separator: &str) {
        let text = if value { "true" } else { "false" };
        self.add(no_docs(item(VALUE, text, format!("{text}{separator}"))));
    }
}

/// Elemento `at` de la lista `key`, si la hay y llega.
fn nth(schema: &Obj, key: &str, at: usize) -> Option<Val> {
    schema.arr(key)?.get(at).cloned()
}

fn kind_of(kind: Option<&Val>) -> usize {
    let first = match kind {
        Some(Val::Arr(kinds)) => kinds.first(),
        other => other,
    };
    match first.and_then(Val::as_str) {
        Some("object") => MODULE,
        Some("property") => PROPERTY,
        _ => VALUE,
    }
}

/// Lo que en un fragmento tendria otro significado, con barra delante.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '$' | '}') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn insert_value(value: &Val, separator: &str) -> String {
    match value.json_pretty().as_str() {
        "{}" => format!("{{$1}}{separator}"),
        "[]" => format!("[$1]{separator}"),
        text => escape(&format!("{text}{separator}")),
    }
}

fn insert_text(text: &str, separator: &str) -> String {
    escape(&(quote(text) + separator))
}

/// Valor de un fragmento: las cadenas que empiezan por `^` van tal cual, sin comillas.
fn insert_snippet(value: &Val, indent: &str, out: &mut String) {
    let inner = format!("{indent}\t");
    let last = |at: usize, len: usize| if at + 1 < len { ",\n" } else { "\n" };
    match value {
        Val::Arr(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (at, item) in items.iter().enumerate() {
                out.push_str(&inner);
                insert_snippet(item, &inner, out);
                out.push_str(last(at, items.len()));
            }
            out.push_str(indent);
            out.push(']');
        }
        Val::Obj(object) if !object.is_empty() => {
            out.push_str("{\n");
            let entries = object.entries();
            for (at, (key, item)) in entries.iter().enumerate() {
                out.push_str(&format!("{inner}{}: ", quote(key)));
                insert_snippet(item, &inner, out);
                out.push_str(last(at, entries.len()));
            }
            out.push_str(indent);
            out.push('}');
        }
        Val::Str(text) if text.starts_with('^') => out.push_str(&text[1..]),
        other => out.push_str(&other.json()),
    }
}

fn snippet_text(value: &Val, separator: &str) -> String {
    let mut out = String::new();
    insert_snippet(value, "", &mut out);
    out + separator
}

/// El fragmento como se leeria: `${1:nombre}` queda en `nombre` y `$1`, en nada.
fn snippet_label(value: &Val) -> String {
    let text = value.json();
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        let named = after.strip_prefix('{').and_then(|inner| {
            let name = inner[digits(inner)..]
                .strip_prefix(':')
                .filter(|_| digits(inner) > 0)?;
            let (name, after) = name.split_once('}')?;
            (!name.is_empty()).then_some((name, after))
        });
        if let Some((name, after)) = named {
            out.push_str(name);
            rest = after;
        } else if digits(after) > 0 {
            rest = &after[digits(after)..];
        } else {
            out.push('$');
            rest = after;
        }
    }
    out + rest
}

/// Valor que se propone ya escrito y seleccionado, para cambiarlo encima.
fn insert_guess(value: &Val) -> String {
    match value {
        Val::Null => "${1:null}".into(),
        Val::Str(text) => {
            let quoted = quote(text);
            format!("\"${{1:{}}}\"", escape(&quoted[1..quoted.len() - 1]))
        }
        Val::Num(_) | Val::Bool(_) => format!("${{1:{}}}", value.json()),
        _ => insert_value(value, ""),
    }
}

/// Una propiedad con su valor de partida, segun lo que admita.
fn insert_property(key: &str, schema: Option<&Obj>, add_value: bool, separator: &str) -> String {
    let name = insert_text(key, "");
    if !add_value {
        return name;
    }
    let mut value: Option<String> = None;
    let mut proposals = 0;
    if let Some(schema) = schema {
        let mut guess = |guessed: Option<Val>, count: usize| {
            if value.as_ref().is_none_or(String::is_empty) {
                value = guessed.map(|guessed| insert_guess(&guessed));
            }
            proposals += count;
        };
        if let Some(values) = schema.arr("enum") {
            guess(
                values.first().filter(|_| values.len() == 1).cloned(),
                values.len(),
            );
        }
        for key in ["const", "default"] {
            if let Some(fixed) = schema.get(key) {
                guess(Some(fixed), 1);
            }
        }
        if let Some(examples) = schema
            .arr("examples")
            .filter(|examples| !examples.is_empty())
        {
            guess(examples.first().cloned(), examples.len());
        }
        if let Some(snippets) = schema.arr("defaultSnippets") {
            proposals += snippets.len();
            if let [only] = snippets.as_slice() {
                // Un fragmento manda sobre los demas.
                value = only
                    .get("body")
                    .map(|body| snippet_text(&body, ""))
                    .filter(|text| !text.is_empty())
                    .or(value);
            }
        }
        if proposals == 0 {
            let kind = match schema.truthy("type") {
                Some(Val::Arr(kinds)) => kinds.first().cloned(),
                other => other,
            };
            let kind = kind.and_then(Val::into_str).or_else(|| {
                let guessed = if schema.truthy("properties").is_some() {
                    "object"
                } else {
                    "array"
                };
                (guessed == "object" || schema.truthy("items").is_some()).then(|| guessed.into())
            });
            value = Some(match kind.as_deref() {
                Some("boolean") => "$1".into(),
                Some("string") => "\"$1\"".into(),
                Some("object") => "{$1}".into(),
                Some("array") => "[$1]".into(),
                Some("number" | "integer") => "${1:0}".into(),
                Some("null") => "${1:null}".into(),
                _ if schema
                    .arr("oneOf")
                    .is_some_and(|options| !options.is_empty()) =>
                {
                    "$1".into()
                }
                _ => return name,
            });
        }
    }
    let value = value
        .filter(|value| !value.is_empty() && proposals <= 1)
        .unwrap_or_else(|| "$1".into());
    format!("{name}: {value}{separator}")
}

struct Request<'a> {
    text: &'a Text,
    doc: &'a Document,
    offset: usize,
    schema: Option<Rc<Resolved>>,
    out: Proposals,
}

fn word_before(text: &str, offset: usize) -> &str {
    let is_end = |byte: &u8| b" \t\n\r\x0B\":{[,]}".contains(byte);
    let start = text.as_bytes()[..offset]
        .iter()
        .rposition(is_end)
        .map_or(0, |at| at + 1);
    &text[start..offset]
}

fn is_in_comment(text: &str, start: usize, offset: usize) -> bool {
    let mut scanner = Scanner::new(text, false);
    scanner.set_position(start);
    let mut token = scanner.scan();
    while token != Token::Eof && scanner.end() < offset {
        token = scanner.scan();
    }
    token.is_comment() && scanner.offset() <= offset
}

pub async fn complete(
    schemas: &Rc<Schemas>,
    uri: &str,
    text: &Text,
    doc: &Document,
    position: Position,
    support: Support,
) -> Val {
    let offset = text.offset_at(position);
    let source = text.as_str();
    let mut node = doc.node_at(offset, true);
    let mut out = Proposals {
        range: Val::Null,
        items: Vec::new(),
        known: HashMap::new(),
        present: HashSet::new(),
        types: HashSet::new(),
        path: Vec::new(),
        support,
        incomplete: false,
    };
    if !is_in_comment(source, node.map_or(0, |node| doc.node(node).start), offset) {
        if let Some(inside) = node.filter(|&node| offset > 0 && doc.node(node).end == offset) {
            // Detras de `}` o `]` ya se esta fuera.
            let closed = match doc.node(inside).kind {
                Kind::Object(_) => source[..offset].ends_with('}'),
                Kind::Array(_) => source[..offset].ends_with(']'),
                _ => false,
            };
            if closed {
                node = doc.node(inside).parent;
            }
        }
        let word = word_before(source, offset);
        let range = match node.filter(|&node| doc.is_scalar(node)) {
            Some(node) => text.range(doc.node(node).start, doc.node(node).end),
            None => {
                let start = offset - word.len();
                let quoted = source[..start].ends_with('"');
                Range {
                    start: text.position_at(start - usize::from(quoted)),
                    end: position,
                }
            }
        };
        out.range = range.json();
        let schema = schemas.for_document(uri, doc).await;
        let mut request = Request {
            text,
            doc,
            offset,
            schema,
            out,
        };
        request.run(node, word, range, schemas);
        out = request.out;
    }
    let items: Vec<Val> = out.items.into_iter().map(Val::Obj).collect();
    Val::from([
        ("items", Val::from(items)),
        ("isIncomplete", Val::from(out.incomplete)),
    ])
}

impl Request<'_> {
    fn run(&mut self, mut node: Option<NodeId>, word: &str, range: Range, schemas: &Schemas) {
        let doc = self.doc;
        // Dentro de la clave de una propiedad se propone como si se estuviera en su objeto.
        let mut add_value = true;
        let mut current = None;
        if let Some(string) = node.filter(|&node| doc.is_string(node)) {
            let property = doc
                .node(string)
                .parent
                .and_then(|parent| Some((parent, doc.property(parent)?)));
            if let Some((property, (_, value))) = property.filter(|(_, (key, _))| *key == string) {
                add_value = value.is_none();
                current = Some(property);
                node = doc.node(property).parent;
            }
        }
        if let Some(object) = node.filter(|&node| matches!(doc.node(node).kind, Kind::Object(_))) {
            if doc.node(object).start == self.offset {
                return;
            }
            for (property, key, _) in doc.properties(object) {
                if current != Some(property) {
                    self.out.known.insert(doc.text(key).to_string(), None);
                }
            }
            let separator = if add_value {
                self.separator(self.text.offset_at(range.end))
            } else {
                ""
            };
            match self.schema.clone() {
                Some(schema) => self.properties(&schema, object, add_value, separator),
                None => {
                    self.similar_properties(object);
                    let before = &self.text.as_str()[..self.offset - word.len()];
                    if !word.is_empty() && !before.ends_with('"') {
                        let insert = insert_property(word, None, false, separator);
                        self.out.add(no_docs(item(PROPERTY, &quote(word), insert)));
                        self.out.incomplete = true;
                    }
                }
            }
        }
        match self.schema.clone() {
            Some(schema) => self.values(&schema, node, schemas),
            None => self.similar_values(node, schemas),
        }
        if self.out.items.is_empty() {
            let at = node
                .filter(|&node| doc.is_scalar(node))
                .map_or(self.offset, |node| doc.node(node).end);
            let separator = self.separator(at);
            for (kind, label, detail) in
                [("object", "{}", "New object"), ("array", "[]", "New array")]
            {
                if self.out.types.contains(kind) {
                    let insert = format!("{}$1{}{separator}", &label[..1], &label[1..]);
                    let proposal = item(kind_of(Some(&Val::from(kind))), label, insert);
                    self.out
                        .add(no_docs(with(proposal, "detail", Val::from(t(detail)))));
                }
            }
        }
    }

    /// Coma, si detras viene otra cosa.
    fn separator(&self, offset: usize) -> &'static str {
        let mut scanner = Scanner::new(self.text.as_str(), true);
        scanner.set_position(offset);
        match scanner.scan() {
            Token::Comma | Token::CloseBrace | Token::CloseBracket | Token::Eof => "",
            _ => ",",
        }
    }

    fn property(
        &mut self,
        name: &str,
        insert: String,
        separator: &str,
        documentation: Option<Val>,
        extra: [Option<Val>; 2],
    ) {
        let [detail, sort] = extra;
        let suggest_again = insert.ends_with(&format!("$1{separator}"));
        let proposal = item(PROPERTY, name, insert);
        proposal.set("filterText", Val::from(quote(name)));
        proposal.set(
            "documentation",
            documentation
                .filter(Val::is_truthy)
                .unwrap_or_else(|| Val::from("")),
        );
        proposal.set_some("detail", detail);
        proposal.set_some("sortText", sort);
        if suggest_again {
            let command = [
                ("title", Val::from("Suggest")),
                ("command", Val::from("editor.action.triggerSuggest")),
            ];
            proposal.set("command", Val::from(command));
        }
        self.out.add(proposal);
    }

    fn properties(&mut self, schema: &Resolved, object: NodeId, add_value: bool, separator: &str) {
        let is_hidden = |schema: &Obj| {
            schema.truthy("deprecationMessage").is_some() || schema.truthy("doNotSuggest").is_some()
        };
        for found in matching(self.doc, schema, Some(self.doc.node(object).start), None) {
            if found.node != object || found.inverted {
                continue;
            }
            for (key, property) in found
                .schema
                .obj("properties")
                .map(|all| all.entries())
                .unwrap_or_default()
            {
                let Some(property) = property.into_obj().filter(|property| !is_hidden(property))
                else {
                    continue;
                };
                let insert = insert_property(&key, Some(&property), add_value, separator);
                let extra = [
                    property.get("completionDetail"),
                    property.get("suggestSortText"),
                ];
                let documentation = self.out.docs(&property);
                self.property(&key, insert, separator, documentation, extra);
            }
            let Some(names) = found
                .schema
                .obj("propertyNames")
                .filter(|names| !is_hidden(names))
            else {
                continue;
            };
            let mut propose = |name: &Val, documentation: Option<Val>, extra: [Option<Val>; 2]| {
                let Some(name) = name.as_str() else { return };
                let insert = insert_property(name, None, add_value, separator);
                let documentation = documentation
                    .filter(Val::is_truthy)
                    .or_else(|| self.out.docs(&names));
                self.property(name, insert, separator, documentation, extra);
            };
            for (at, name) in names
                .arr("enum")
                .iter()
                .flat_map(|names| names.iter())
                .enumerate()
            {
                let documentation = match nth(&names, "markdownEnumDescriptions", at) {
                    Some(text) => Some(Val::from([
                        ("kind", Val::from("markdown")),
                        ("value", text),
                    ])),
                    None => nth(&names, "enumDescriptions", at),
                };
                propose(
                    name,
                    documentation,
                    [
                        nth(&names, "enumDetails", at),
                        nth(&names, "enumSortTexts", at),
                    ],
                );
            }
            for name in names.arr("examples").iter().flat_map(|names| names.iter()) {
                propose(name, None, [None, None]);
            }
            if let Some(name) = names.truthy("const") {
                propose(
                    &name,
                    None,
                    [names.get("completionDetail"), names.get("suggestSortText")],
                );
            }
        }
    }

    /// Sin esquema: las propiedades de los objetos que estan en un sitio parecido.
    fn similar_properties(&mut self, object: NodeId) {
        let doc = self.doc;
        let Some(parent) = doc.node(object).parent else {
            let insert = insert_property("$schema", None, true, "");
            let proposal = no_docs(item(PROPERTY, "$schema", insert));
            self.out
                .add(with(proposal, "filterText", Val::from(quote("$schema"))));
            return;
        };
        let similar: Vec<NodeId> = match &doc.node(parent).kind {
            Kind::Property { key, .. } => self
                .values_of(doc.text(*key))
                .into_iter()
                .filter(|&value| value != object && matches!(doc.node(value).kind, Kind::Object(_)))
                .collect(),
            Kind::Array(items) => items
                .iter()
                .copied()
                .filter(|&item| item != object)
                .collect(),
            _ => Vec::new(),
        };
        for (_, key, _) in similar
            .into_iter()
            .flat_map(|object| doc.properties(object))
        {
            let name = doc.text(key);
            let proposal = no_docs(item(PROPERTY, name, insert_text(name, "")));
            self.out
                .add(with(proposal, "filterText", Val::from(quote(name))));
        }
    }

    /// Valores de todas las propiedades que se llaman asi.
    fn values_of(&self, name: &str) -> Vec<NodeId> {
        let doc = self.doc;
        let property = |id| doc.property(id).filter(|(key, _)| doc.text(*key) == name);
        doc.walk()
            .into_iter()
            .filter_map(|id| property(id)?.1)
            .collect()
    }

    fn is_past_colon(&self, property: NodeId) -> bool {
        match self.doc.node(property).kind {
            Kind::Property { colon, .. } => colon.is_none_or(|colon| self.offset > colon),
            _ => false,
        }
    }

    /// Un valor que ya se usa en otra parte del documento.
    fn used_value(&mut self, value: NodeId, separator: &str) {
        let doc = self.doc;
        let node = doc.node(value);
        if node
            .parent
            .is_some_and(|parent| !doc.contains(parent, self.offset, true))
        {
            let (kind, label, insert) = match node.kind {
                Kind::Array(_) => (VALUE, "[]", format!("[$1]{separator}")),
                Kind::Object(_) => (MODULE, "{}", format!("{{$1}}{separator}")),
                _ => {
                    let text = &self.text.as_str()[node.start..node.end];
                    (VALUE, text, escape(&format!("{text}{separator}")))
                }
            };
            self.out.add(no_docs(item(kind, label, insert)));
        }
        if let Kind::Bool(value) = node.kind {
            self.out.boolean(!value, separator);
        }
    }

    fn similar_values(&mut self, node: Option<NodeId>, schemas: &Schemas) {
        let doc = self.doc;
        let scalar = node.filter(|&node| doc.is_scalar(node));
        let at = scalar.map_or(self.offset, |node| doc.node(node).end);
        let Some(node) = scalar.map_or(node, |node| doc.node(node).parent) else {
            self.out
                .add(no_docs(item(MODULE, "Empty object", "{$1}".into())));
            self.out
                .add(no_docs(item(VALUE, "Empty array", "[$1]".into())));
            return;
        };
        let separator = self.separator(at);
        let parent = doc.node(node).parent;
        match &doc.node(node).kind {
            Kind::Property { key, value, .. } if self.is_past_colon(node) => {
                if value
                    .is_some_and(|value| self.offset > doc.node(value).end || !doc.is_scalar(value))
                {
                    return;
                }
                let name = doc.text(*key);
                for value in self.values_of(name) {
                    self.used_value(value, separator);
                }
                if name == "$schema"
                    && parent.is_some_and(|object| doc.node(object).parent.is_none())
                {
                    self.schema_ids(separator, schemas);
                }
            }
            Kind::Array(items) => {
                let items = match parent.and_then(|parent| doc.property(parent)) {
                    Some((key, _)) => {
                        let arrays = self.values_of(doc.text(key)).into_iter();
                        arrays
                            .flat_map(|array| match &doc.node(array).kind {
                                Kind::Array(items) => items.clone(),
                                _ => Vec::new(),
                            })
                            .collect()
                    }
                    None => items.clone(),
                };
                for item in items {
                    self.used_value(item, separator);
                }
            }
            _ => {}
        }
    }

    fn values(&mut self, schema: &Resolved, node: Option<NodeId>, schemas: &Schemas) {
        let doc = self.doc;
        let scalar = node.filter(|&node| doc.is_scalar(node));
        let at = scalar.map_or(self.offset, |node| doc.node(node).end);
        let Some(mut node) = scalar.map_or(node, |node| doc.node(node).parent) else {
            self.schema_values(&Val::Obj(schema.schema.clone()), "");
            return;
        };
        let mut parent_key = None;
        if let Some((key, value)) = doc.property(node).filter(|_| self.is_past_colon(node)) {
            if value.is_some_and(|value| self.offset > doc.node(value).end) {
                return;
            }
            let Some(object) = doc.node(node).parent else {
                return;
            };
            parent_key = Some(doc.text(key));
            node = object;
        }
        let is_array = matches!(doc.node(node).kind, Kind::Array(_));
        if parent_key.is_none() && !is_array {
            return;
        }
        let separator = self.separator(at);
        for found in matching(doc, schema, Some(doc.node(node).start), scalar) {
            if found.node != node || found.inverted {
                continue;
            }
            if let Some(items) = found.schema.truthy("items").filter(|_| is_array) {
                self.item_values(node, &found.schema, &items, separator);
            }
            if let Some(key) = parent_key {
                self.property_values(key, &found.schema, separator);
            }
        }
        if parent_key == Some("$schema") && doc.node(node).parent.is_none() {
            self.schema_ids(separator, schemas);
        }
        if self.out.types.contains("boolean") {
            self.out.boolean(true, separator);
            self.out.boolean(false, separator);
        }
        if self.out.types.contains("null") {
            self.out
                .add(no_docs(item(VALUE, "null", format!("null{separator}"))));
        }
    }

    fn item_values(&mut self, array: NodeId, schema: &Obj, items: &Val, separator: &str) {
        let doc = self.doc;
        if schema.truthy("uniqueItems").is_some() {
            let scalars = doc.children(array).filter(|&item| doc.is_scalar(item));
            self.out.present = scalars.map(|item| doc.value(item).json()).collect();
        }
        match items {
            Val::Arr(list) => {
                if let Some(item) = list.get(self.item_at_offset(array)) {
                    self.schema_values(item, separator);
                }
            }
            item => self.schema_values(item, separator),
        }
        self.out.present.clear();
    }

    fn property_values(&mut self, key: &str, schema: &Obj, separator: &str) {
        let mut matched = false;
        if let Some(property) = schema.obj("properties").and_then(|all| all.truthy(key)) {
            matched = true;
            self.schema_values(&property, separator);
        }
        if let Some(patterns) = schema.obj("patternProperties").filter(|_| !matched) {
            for (pattern, property) in patterns.entries() {
                if schema_regex(&pattern).is_some_and(|regex| regex.find(key).is_some()) {
                    matched = true;
                    self.schema_values(&property, separator);
                }
            }
        }
        if let Some(rest) = schema.truthy("additionalProperties").filter(|_| !matched) {
            self.schema_values(&rest, separator);
        }
    }

    /// En que elemento de la lista se esta escribiendo.
    fn item_at_offset(&self, array: NodeId) -> usize {
        let items: Vec<NodeId> = self.doc.children(array).collect();
        for (at, &item) in items.iter().enumerate().rev() {
            let node = self.doc.node(item);
            if self.offset > node.end {
                let mut scanner = Scanner::new(self.text.as_str(), true);
                scanner.set_position(node.end);
                let past_comma = scanner.scan() == Token::Comma && self.offset >= scanner.end();
                return at + usize::from(past_comma);
            }
            if self.offset >= node.start {
                return at;
            }
        }
        0
    }

    /// Lo que un esquema dice que puede ir ahi.
    fn schema_values(&mut self, schema: &Val, separator: &str) {
        let Some(schema) = schema
            .as_obj()
            .filter(|schema| !self.out.path.contains(&Rc::as_ptr(schema)))
        else {
            return;
        };
        self.out.path.push(Rc::as_ptr(schema));
        self.fixed_values(schema, separator);
        self.default_values(schema, separator, 0);
        if schema.arr("enum").is_none() && !schema.has("const") {
            match schema.truthy("type") {
                Some(Val::Arr(kinds)) => self.out.types.extend(kinds.iter().map(Val::display)),
                Some(kind) => {
                    self.out.types.insert(kind.display());
                }
                None => {}
            }
        }
        for keyword in ["allOf", "anyOf", "oneOf"] {
            for part in schema.arr(keyword).iter().flat_map(|parts| parts.iter()) {
                self.schema_values(part, separator);
            }
        }
        self.out.path.pop();
    }

    fn fixed_values(&mut self, schema: &Obj, separator: &str) {
        let kind = kind_of(schema.get("type").as_ref());
        if let Some(value) = schema.get("const") {
            let proposal = item(kind, &value.json(), insert_value(&value, separator));
            self.out
                .add(with(proposal, "documentation", self.out.docs(schema)));
        }
        for (at, value) in schema
            .arr("enum")
            .iter()
            .flat_map(|values| values.iter())
            .enumerate()
        {
            let markdown =
                nth(schema, "markdownEnumDescriptions", at).filter(|_| self.out.support.markdown);
            let documentation = match (markdown, nth(schema, "enumDescriptions", at)) {
                (Some(text), _) => self.out.markup(Some(text)),
                (None, Some(text)) => Some(text),
                (None, None) => self.out.docs(schema),
            };
            let proposal = item(kind, &value.json(), insert_value(value, separator));
            proposal.set_some("sortText", nth(schema, "enumSortTexts", at));
            proposal.set_some("detail", nth(schema, "enumDetails", at));
            self.out.add(with(proposal, "documentation", documentation));
        }
    }

    /// Valor por defecto, ejemplos y fragmentos. Si es una lista y no trae nada, los de sus elementos,
    /// metidos en tantas listas como diga `nesting`.
    fn default_values(&mut self, schema: &Obj, separator: &str, nesting: usize) {
        let wrap = |value: Val| (0..nesting).fold(value, |value, _| Val::from(vec![value]));
        let kind = if nesting > 0 {
            VALUE
        } else {
            kind_of(schema.get("type").as_ref())
        };
        let mut found = false;
        if let Some(value) = schema.get("default").map(wrap) {
            let proposal = item(kind, &value.json(), insert_value(&value, separator));
            let text = Val::from(t("Default value"));
            self.out.add(if self.out.support.label_details {
                with(proposal, "labelDetails", Val::from([("description", text)]))
            } else {
                with(proposal, "detail", text)
            });
            found = true;
        }
        for value in schema
            .arr("examples")
            .iter()
            .flat_map(|examples| examples.iter())
        {
            let value = wrap(value.clone());
            self.out
                .add(item(kind, &value.json(), insert_value(&value, separator)));
            found = true;
        }
        for snippet in schema
            .arr("defaultSnippets")
            .iter()
            .flat_map(|snippets| snippets.iter())
        {
            let Some(snippet) = snippet.as_obj() else {
                continue;
            };
            let label = snippet.str("label").filter(|label| !label.is_empty());
            let (label, insert, filter): (Str, String, String) =
                if let Some(body) = snippet.get("body") {
                    let body = wrap(body);
                    let shown = snippet_label(&body);
                    (
                        label.unwrap_or_else(|| shown.as_str().into()),
                        snippet_text(&body, separator),
                        shown,
                    )
                } else if let Some(body) = snippet.str("bodyText") {
                    let (mut before, mut after, mut indent) =
                        (String::new(), String::new(), String::new());
                    for _ in 0..nesting {
                        before = format!("{before}{indent}[\n");
                        after = format!("{after}\n{indent}]");
                        indent.push('\t');
                    }
                    let body = body.replace('\n', &format!("\n{indent}"));
                    let insert = format!("{before}{indent}{body}{after}{separator}");
                    (
                        label.unwrap_or_else(|| insert.as_str().into()),
                        insert.clone(),
                        insert.replace('\n', ""),
                    )
                } else {
                    continue;
                };
            let proposal = item(kind, &label, insert);
            proposal.set("filterText", Val::from(filter));
            self.out
                .add(with(proposal, "documentation", self.out.docs(snippet)));
            found = true;
        }
        if let Some(items) = schema.obj("items").filter(|_| !found && nesting < 5) {
            self.default_values(&items, separator, nesting + 1);
        }
    }

    /// Las direcciones de esquemas que se conocen, para `$schema`.
    fn schema_ids(&mut self, separator: &str, schemas: &Schemas) {
        for mut id in schemas.registered_web_ids() {
            if id.starts_with("https://json-schema.org/draft-") {
                id.push('#');
            }
            let proposal = no_docs(item(MODULE, &quote(&id), insert_text(&id, separator)));
            self.out
                .add(with(proposal, "filterText", Val::from(quote(&id))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::parse;

    #[test]
    fn fragmentos() {
        let value = parse(r#"{"a": "${1:uno} y $2", "b": ["^$3"], "c": "5$"}"#)
            .value
            .unwrap();
        assert_eq!(
            snippet_label(&value),
            r#"{"a":"uno y ","b":["^"],"c":"5$"}"#
        );
        assert_eq!(
            snippet_text(&value, ","),
            "{\n\t\"a\": \"${1:uno} y $2\",\n\t\"b\": [\n\t\t$3\n\t],\n\t\"c\": \"5$\"\n},"
        );
    }
}
