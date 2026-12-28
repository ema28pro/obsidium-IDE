//! Lo demas que se le puede pedir a un documento: ayuda al pasar el raton, indice, enlaces, colores,
//! plegado y seleccion por niveles.

use crate::ast::{Document, Kind, NodeId};
use crate::l10n::t;
use crate::scanner::{ScanError, Scanner, Token};
use crate::schema::Resolved;
use crate::text::{Position, Text};
use crate::uri::decode_fragment;
use crate::validate::matching;
use crate::value::{equals, quote, Obj, Str, Val};
use std::collections::HashSet;
use std::rc::Rc;

/// Nodo del que se pide ayuda y el que tiene la descripcion: en una clave, el de su valor.
pub fn hover_target(doc: &Document, offset: usize) -> Option<(NodeId, NodeId)> {
    let shown = doc.node_at(offset, false)?;
    let node = doc.node(shown);
    if !doc.is_scalar(shown)
        && !matches!(node.kind, Kind::Property { .. })
        && offset > node.start + 1
        && offset + 1 < node.end
    {
        return None;
    }
    let property = node
        .parent
        .and_then(|parent| doc.property(parent))
        .filter(|(key, _)| *key == shown);
    Some((shown, property.map_or(Some(shown), |(_, value)| value)?))
}

pub fn hover(
    text: &Text,
    doc: &Document,
    (shown, node): (NodeId, NodeId),
    schema: &Resolved,
) -> Val {
    let filled = |text: Option<Str>| text.filter(|text| !text.is_empty());
    let (mut title, mut description, mut of_value) = (None, None, None);
    for found in matching(doc, schema, Some(doc.node(node).start), None) {
        if found.node != node || found.inverted {
            continue;
        }
        let schema = found.schema;
        title = title.or_else(|| filled(schema.str("title")));
        description = description.or_else(|| {
            let plain = || filled(schema.str("description")).map(|text| to_markdown(&text));
            filled(schema.str("markdownDescription"))
                .map(|text| text.to_string())
                .or_else(plain)
        });
        let Some(values) = schema.arr("enum").filter(|_| doc.is_scalar(node)) else {
            continue;
        };
        let value = doc.value(node);
        let Some(at) = values.iter().position(|allowed| equals(allowed, &value)) else {
            continue;
        };
        let text = |key: &str| filled(schema.arr(key)?.get(at)?.clone().into_str());
        let described = match schema.arr("markdownEnumDescriptions") {
            Some(_) => text("markdownEnumDescriptions").map(|text| text.to_string()),
            None => text("enumDescriptions").map(|text| to_markdown(&text)),
        };
        if let Some(described) = described {
            of_value = Some(format!("{}: {described}", code_span(&value.display())));
        }
    }
    let parts: Vec<String> = [
        title.map(|title| to_markdown(&title)),
        description,
        of_value,
    ]
    .into_iter()
    .flatten()
    .collect();
    let range = text.range(doc.node(shown).start, doc.node(shown).end);
    Val::from([
        ("contents", Val::from(vec![Val::from(parts.join("\n\n"))])),
        ("range", range.json()),
    ])
}

/// Texto normal escrito de forma que Markdown lo ensene igual.
fn to_markdown(plain: &str) -> String {
    const NBSP: &str = "&nbsp;";
    let mut out = String::with_capacity(plain.len() + 16);
    let mut line_start = true;
    let mut chars = plain.trim().chars().peekable();
    while let Some(ch) = chars.next() {
        let mut run = 1;
        while matches!(ch, ' ' | '\t') && chars.peek() == Some(&ch) {
            chars.next();
            run += 1;
        }
        match ch {
            ' ' if line_start => out.push_str(&NBSP.repeat(run)),
            ' ' => {
                out.push(' ');
                out.push_str(&NBSP.repeat(run - 1));
            }
            '\t' => out.push_str(&NBSP.repeat(run * 4)),
            '\n' => out.push_str("\\\n"),
            '$' => out.push_str("&#36;"),
            _ => {
                if "\\`*_{}[]()<>#+-.!".contains(ch) {
                    out.push('\\');
                }
                out.push(ch);
            }
        }
        line_start = ch == '\n';
    }
    out
}

fn code_span(content: &str) -> String {
    let longest = content
        .split(|ch| ch != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    if longest == 0 {
        return format!("`{content}`");
    }
    let fence = "`".repeat(3.max(longest + 1));
    format!("{fence} {content} {fence}")
}

struct Symbol {
    fields: Rc<Obj>,
    children: Vec<usize>,
}

fn node_range(text: &Text, doc: &Document, id: NodeId) -> Val {
    text.range(doc.node(id).start, doc.node(id).end).json()
}

/// Indice del documento, por niveles: si hay demasiado, falta lo de mas adentro.
pub fn symbols(uri: &str, text: &Text, doc: &Document, limit: usize) -> Val {
    let Some(root) = doc.root else {
        return Val::from(Vec::new());
    };
    let is_keybindings = uri == "vscode://defaultsettings/keybindings.json"
        || uri.to_lowercase().ends_with("/user/keybindings.json");
    if let Kind::Array(items) = &doc.node(root).kind {
        if is_keybindings {
            return keybindings(text, doc, items, limit);
        }
    }
    let mut all: Vec<Symbol> = Vec::new();
    let mut top: Vec<usize> = Vec::new();
    let mut pending = std::collections::VecDeque::from([(root, None)]);
    while let Some((node, parent)) = pending.pop_front() {
        // Nombre, nodo entero, lo que se marca al elegirlo y el valor.
        let entries: Vec<(String, NodeId, NodeId, NodeId)> = match &doc.node(node).kind {
            Kind::Array(items) => items
                .iter()
                .enumerate()
                .map(|(at, &item)| (at.to_string(), item, item, item))
                .collect(),
            Kind::Object(_) => doc
                .properties(node)
                .filter_map(|(property, key, value)| {
                    Some((key_label(doc.text(key)), property, key, value?))
                })
                .collect(),
            _ => continue,
        };
        let in_object = matches!(doc.node(node).kind, Kind::Object(_));
        for (name, whole, selection, value) in entries {
            if all.len() >= limit {
                break;
            }
            let fields = Obj::from([
                ("name", Val::from(name)),
                ("kind", Val::from(symbol_kind(&doc.node(value).kind))),
                ("range", node_range(text, doc, whole)),
                ("selectionRange", node_range(text, doc, selection)),
            ]);
            if in_object {
                fields.set_some("detail", detail(text, doc, value).map(Val::from));
            }
            let at = all.len();
            match parent {
                Some(parent) => {
                    let parent: &mut Symbol = &mut all[parent];
                    parent.children.push(at);
                }
                None => top.push(at),
            }
            all.push(Symbol {
                fields,
                children: Vec::new(),
            });
            pending.push_back((value, Some(at)));
        }
    }
    let list = |children: &[usize]| {
        Val::from(
            children
                .iter()
                .map(|&at| Val::Obj(all[at].fields.clone()))
                .collect::<Vec<_>>(),
        )
    };
    for symbol in &all {
        symbol.fields.set("children", list(&symbol.children));
    }
    list(&top)
}

fn keybindings(text: &Text, doc: &Document, items: &[NodeId], limit: usize) -> Val {
    let keys = items
        .iter()
        .flat_map(|&item| doc.properties(item).map(move |property| (item, property)));
    let symbols = keys
        .filter(|(_, (_, key, _))| doc.text(*key) == "key")
        .filter_map(|(item, (_, key, value))| {
            let name = Some(doc.text(value?))
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            Some(Val::from([
                ("name", Val::from(name.unwrap_or_else(|| t("<empty>")))),
                ("kind", Val::from(12)),
                ("range", node_range(text, doc, item)),
                ("selectionRange", node_range(text, doc, key)),
            ]))
        });
    Val::from(symbols.take(limit).collect::<Vec<_>>())
}

fn key_label(name: &str) -> String {
    let name = name.replace('\n', "↵");
    if name.trim().is_empty() {
        format!("\"{name}\"")
    } else {
        name
    }
}

fn symbol_kind(kind: &Kind) -> usize {
    match kind {
        Kind::Object(_) => 2,
        Kind::Str(_) => 15,
        Kind::Number { .. } => 16,
        Kind::Bool(_) => 17,
        Kind::Array(_) => 18,
        Kind::Null | Kind::Property { .. } => 13,
    }
}

fn detail(text: &Text, doc: &Document, value: NodeId) -> Option<String> {
    let node = doc.node(value);
    match &node.kind {
        Kind::Array(items) => items.is_empty().then(|| "[]".into()),
        Kind::Object(items) => items.is_empty().then(|| "{}".into()),
        Kind::Str(value) => Some(value.to_string()),
        // Lo escrito: un numero grande no cabe entero en un decimal.
        _ => Some(text.as_str()[node.start..node.end].into()),
    }
}

/// Enlaces de cada `$ref` a lo que senala, si esta en el mismo documento.
pub fn links(uri: &str, text: &Text, doc: &Document) -> Val {
    let mut links = Vec::new();
    for id in doc.walk() {
        let Some((key, Some(value))) = doc.property(id) else {
            continue;
        };
        if doc.text(key) != "$ref" || !doc.is_string(value) {
            continue;
        }
        if let Some(target) = find_target(doc, doc.text(value)) {
            let position = text.position_at(doc.node(target).start);
            let node = doc.node(value);
            links.push(Val::from([
                (
                    "target",
                    Val::from(format!(
                        "{uri}#{},{}",
                        position.line + 1,
                        position.character + 1
                    )),
                ),
                (
                    "range",
                    text.range(node.start + 1, (node.end - 1).max(node.start + 1))
                        .json(),
                ),
            ]));
        }
    }
    Val::from(links)
}

fn find_target(doc: &Document, reference: &str) -> Option<NodeId> {
    let (uri, fragment) = reference.split_once('#').unwrap_or((reference, ""));
    let fragment = decode_fragment(fragment);
    let base = if uri.is_empty() {
        if !reference.starts_with('#') {
            return None;
        }
        doc.root?
    } else {
        find_object(doc, doc.root, |id, key, value| {
            Some(id) != doc.root && matches!(key, "$id" | "id") && value == uri
        })?
    };
    if fragment.is_empty() {
        return Some(base);
    }
    match fragment.strip_prefix('/') {
        Some(path) => find_path(doc, base, path),
        None => find_object(doc, Some(base), |_, key, value| match key {
            "$anchor" => value == fragment,
            "$id" => value.strip_prefix('#') == Some(fragment.as_str()),
            _ => false,
        }),
    }
}

/// El primer objeto con una propiedad de texto que cumpla lo que se pide.
fn find_object(
    doc: &Document,
    from: Option<NodeId>,
    test: impl Fn(NodeId, &str, &str) -> bool,
) -> Option<NodeId> {
    doc.walk_from(from).into_iter().find(|&id| {
        let mut texts = doc.properties(id).filter_map(|(_, key, value)| {
            Some((key, value.filter(|&value| doc.is_string(value))?))
        });
        texts.any(|(key, value)| test(id, doc.text(key), doc.text(value)))
    })
}

fn find_path(doc: &Document, from: NodeId, path: &str) -> Option<NodeId> {
    path.split('/').try_fold(from, |node, part| {
        let part = part.replace("~1", "/").replace("~0", "~");
        match &doc.node(node).kind {
            Kind::Object(_) => {
                doc.properties(node)
                    .find(|(_, key, _)| doc.text(*key) == part)?
                    .2
            }
            Kind::Array(items) => {
                let is_index = part == "0"
                    || (!part.starts_with('0') && part.bytes().all(|byte| byte.is_ascii_digit()));
                items
                    .get(part.parse::<usize>().ok().filter(|_| is_index)?)
                    .copied()
            }
            _ => None,
        }
    })
}

pub fn colors(text: &Text, doc: &Document, schema: &Resolved, limit: usize) -> Val {
    let mut seen = HashSet::new();
    let mut colors = Vec::new();
    for found in matching(doc, schema, None, None) {
        let is_color = || {
            matches!(
                found.schema.str("format").as_deref(),
                Some("color" | "color-hex")
            )
        };
        if found.inverted || !doc.is_string(found.node) || !is_color() || !seen.insert(found.node) {
            continue;
        }
        if let Some(color) = color(doc.text(found.node)) {
            colors.push(Val::from([
                ("color", color),
                ("range", node_range(text, doc, found.node)),
            ]));
        }
        if seen.len() >= limit {
            break;
        }
    }
    Val::from(colors)
}

/// `#rgb`, `#rgba`, `#rrggbb` o `#rrggbbaa`.
fn color(text: &str) -> Option<Val> {
    let digits: Vec<u32> = text
        .strip_prefix('#')?
        .chars()
        .map(|ch| ch.to_digit(16))
        .collect::<Option<_>>()?;
    let channels: Vec<u32> = match digits.len() {
        3 | 4 => digits.iter().map(|digit| digit * 0x11).collect(),
        6 | 8 => digits
            .chunks(2)
            .map(|pair| pair[0] * 0x10 + pair[1])
            .collect(),
        _ => return None,
    };
    let channel = |at: usize| {
        Val::Num(
            channels
                .get(at)
                .map_or(1.0, |&value| f64::from(value) / 255.0),
        )
    };
    Some(Val::from([
        ("red", channel(0)),
        ("green", channel(1)),
        ("blue", channel(2)),
        ("alpha", channel(3)),
    ]))
}

/// Como se escribe un color elegido en el selector.
pub fn color_presentations(color: &Obj, range: Val) -> Val {
    let mut label = String::from("#");
    for key in ["red", "green", "blue", "alpha"] {
        let value = color.num(key).unwrap_or(1.0);
        if key != "alpha" || value != 1.0 {
            label.push_str(&format!("{:02x}", (value * 255.0).round() as u8));
        }
    }
    let edit = Val::from([("range", range), ("newText", Val::from(quote(&label)))]);
    Val::from(vec![Val::from([
        ("label", Val::from(label)),
        ("textEdit", edit),
    ])])
}

#[derive(Clone, Copy, PartialEq)]
enum Fold {
    Object,
    Array,
    Comment,
    Region,
}

/// `Some(true)` en `// #region` y `Some(false)` en `// #endregion`.
fn region_mark(comment: &str) -> Option<bool> {
    let mark = comment.strip_prefix("//")?.trim_start().strip_prefix('#')?;
    let ends = |rest: &str| !rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_');
    let is = |word: &str| mark.strip_prefix(word).is_some_and(ends);
    if is("region") {
        Some(true)
    } else if is("endregion") {
        Some(false)
    } else {
        None
    }
}

pub fn folding(text: &Text, limit: usize) -> Val {
    // Primera y ultima linea, tipo y cuantos niveles tiene por encima.
    let mut ranges: Vec<(usize, usize, Fold, usize)> = Vec::new();
    let mut open: Vec<(usize, Fold)> = Vec::new();
    let mut previous = None;
    let mut scanner = Scanner::new(text.as_str(), false);
    loop {
        let token = scanner.scan();
        let line = text.position_at(scanner.offset()).line;
        match token {
            Token::Eof => break,
            Token::OpenBrace => open.push((line, Fold::Object)),
            Token::OpenBracket => open.push((line, Fold::Array)),
            Token::CloseBrace | Token::CloseBracket => {
                let kind = if token == Token::CloseBrace {
                    Fold::Object
                } else {
                    Fold::Array
                };
                if let Some(&(start, _)) = open.last().filter(|(_, opened)| *opened == kind) {
                    open.pop();
                    if line > start + 1 && previous != Some(start) {
                        ranges.push((start, line - 1, kind, open.len()));
                        previous = Some(start);
                    }
                }
            }
            Token::BlockComment => {
                let end = text.position_at(scanner.end()).line;
                if scanner.error() == ScanError::UnexpectedEndOfComment
                    && line + 1 < text.line_count()
                {
                    scanner.set_position(text.offset_at(Position {
                        line: line + 1,
                        character: 0,
                    }));
                } else if line < end {
                    ranges.push((line, end, Fold::Comment, open.len()));
                    previous = Some(line);
                }
            }
            Token::LineComment => match region_mark(scanner.raw()) {
                Some(true) => open.push((line, Fold::Region)),
                Some(false) => {
                    if let Some(at) = open.iter().rposition(|(_, kind)| *kind == Fold::Region) {
                        let start = open[at].0;
                        open.truncate(at);
                        if line > start && previous != Some(start) {
                            ranges.push((start, line, Fold::Region, open.len()));
                            previous = Some(start);
                        }
                    }
                }
                None => {}
            },
            _ => {}
        }
    }
    if ranges.len() > limit {
        keep_outer(&mut ranges, limit);
    }
    let folds = ranges.into_iter().map(|(start, end, kind, _)| {
        let kind = match kind {
            Fold::Object => "object",
            Fold::Array => "array",
            Fold::Comment => "comment",
            Fold::Region => "region",
        };
        Val::from([
            ("startLine", Val::from(start)),
            ("endLine", Val::from(end)),
            ("kind", Val::from(kind)),
        ])
    });
    Val::from(folds.collect::<Vec<_>>())
}

/// Se queda con los de menos niveles, hasta el tope.
fn keep_outer(ranges: &mut Vec<(usize, usize, Fold, usize)>, limit: usize) {
    let mut counts = [0; 30];
    for (.., level) in ranges.iter() {
        if let Some(count) = counts.get_mut(*level) {
            *count += 1;
        }
    }
    let (mut kept, mut deepest) = (0, 0);
    for (level, count) in counts.into_iter().enumerate() {
        if kept + count > limit {
            deepest = level;
            break;
        }
        kept += count;
    }
    ranges.retain(|(.., level)| {
        *level < deepest
            || (*level == deepest && {
                kept += 1;
                kept <= limit
            })
    });
}

/// De dentro afuera, lo que se va seleccionando al ampliar la seleccion desde un sitio.
pub fn selection(text: &Text, doc: &Document, position: Position) -> Val {
    let offset = text.offset_at(position);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut scanner = Scanner::new(text.as_str(), true);
    let mut current = doc.node_at(offset, true);
    while let Some(id) = current {
        let node = doc.node(id);
        let has_marks = matches!(node.kind, Kind::Str(_) | Kind::Object(_) | Kind::Array(_));
        // Primero lo de dentro, sin comillas ni llaves.
        let inside = &text.as_str()[node.start..node.end];
        let size = |ch: Option<char>| ch.map_or(1, char::len_utf8);
        let start = node.start + size(inside.chars().next());
        let end = node.end.saturating_sub(size(inside.chars().next_back()));
        if has_marks && start < end && (start..=end).contains(&offset) {
            ranges.push((start, end));
        }
        ranges.push((node.start, node.end));
        let in_array = node
            .parent
            .is_some_and(|parent| matches!(doc.node(parent).kind, Kind::Array(_)));
        if in_array || matches!(node.kind, Kind::Property { .. }) {
            scanner.set_position(node.end);
            if scanner.scan() == Token::Comma {
                ranges.push((node.start, scanner.end()));
            }
        }
        current = node.parent;
    }
    let outer = ranges
        .into_iter()
        .rev()
        .fold(None, |parent: Option<Val>, (start, end)| {
            let range = Obj::from([("range", text.range(start, end).json())]);
            range.set_some("parent", parent);
            Some(Val::Obj(range))
        });
    let here = || {
        Val::from([(
            "range",
            Val::from([("start", position.json()), ("end", position.json())]),
        )])
    };
    outer.unwrap_or_else(here)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_a_markdown() {
        assert_eq!(
            to_markdown(" a  b*\n  c\t$ "),
            "a &nbsp;b\\*\\\n&nbsp;&nbsp;c&nbsp;&nbsp;&nbsp;&nbsp;&#36;"
        );
        assert_eq!(code_span("a`b"), "``` a`b ```");
    }

    #[test]
    fn marcas_de_region() {
        assert_eq!(region_mark("// #region uno"), Some(true));
        assert_eq!(region_mark("//#endregion"), Some(false));
        assert_eq!(region_mark("// #regiones"), None);
    }
}
