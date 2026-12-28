//! Valores de JSON que se comparten y se modifican, como los objetos de JavaScript: resolver un esquema
//! consiste en cambiar objetos a los que otros ya apuntan.

use crate::scanner::{ScanError, Scanner, Token};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::rc::{Rc, Weak};

pub type Str = Rc<str>;

#[derive(Clone, Debug)]
pub enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(Str),
    Arr(Rc<Vec<Val>>),
    Obj(Rc<Obj>),
}

#[derive(Default)]
pub struct Obj {
    props: RefCell<Props>,
    pub hidden: RefCell<Option<Box<Hidden>>>,
}

impl std::fmt::Debug for Obj {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Los esquemas resueltos tienen ciclos: solo se ensenan las claves.
        f.debug_set().entries(self.keys()).finish()
    }
}

/// Lo que el resolutor apunta en un esquema sin que se vea como una clave mas.
#[derive(Default, Clone)]
pub struct Hidden {
    pub original_id: Option<Str>,
    pub dynamic_ref: Option<Rc<DynamicRef>>,
    pub anchors: Option<Rc<AnchorMaps>>,
}

#[derive(Default)]
pub struct DynamicRef {
    pub scope: RefCell<Option<Rc<Obj>>>,
    pub target: RefCell<Option<Rc<Obj>>>,
    pub name: RefCell<Option<Str>>,
}

#[derive(Default)]
pub struct AnchorMaps {
    pub dynamic: RefCell<HashMap<Str, Rc<Obj>>>,
    pub local: RefCell<HashMap<Str, Rc<Obj>>>,
}

/// Claves en el orden de JavaScript: primero las que son un numero entero, de menor a mayor, y luego
/// las demas segun se anadieron.
#[derive(Default)]
struct Props {
    entries: Vec<(Str, Val)>,
    index: Option<HashMap<Str, u32>>,
}

const INDEX_FROM: usize = 24;

pub fn array_index(key: &str) -> Option<u32> {
    let bytes = key.as_bytes();
    let digits = !bytes.is_empty() && bytes.len() <= 10 && bytes.iter().all(u8::is_ascii_digit);
    if !digits || (bytes[0] == b'0' && bytes.len() > 1) {
        return None;
    }
    key.parse().ok().filter(|&index| index != u32::MAX)
}

impl Props {
    fn position(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).map(|&at| at as usize),
            None => self.entries.iter().position(|(name, _)| &**name == key),
        }
    }

    fn reindex(&mut self) {
        self.index = (self.entries.len() > INDEX_FROM).then(|| {
            self.entries
                .iter()
                .enumerate()
                .map(|(at, (key, _))| (key.clone(), at as u32))
                .collect()
        });
    }

    fn set(&mut self, key: Str, value: Val) {
        if let Some(at) = self.position(&key) {
            self.entries[at].1 = value;
            return;
        }
        let at = match array_index(&key) {
            Some(number) => self
                .entries
                .partition_point(|(name, _)| array_index(name).is_some_and(|n| n < number)),
            None => self.entries.len(),
        };
        if at < self.entries.len() {
            self.entries.insert(at, (key, value));
            self.reindex();
            return;
        }
        self.entries.push((key.clone(), value));
        match &mut self.index {
            Some(index) => {
                index.insert(key, at as u32);
            }
            None if self.entries.len() > INDEX_FROM => self.reindex(),
            None => {}
        }
    }

    fn remove(&mut self, key: &str) -> Option<Val> {
        let at = self.position(key)?;
        let (_, value) = self.entries.remove(at);
        self.reindex();
        Some(value)
    }
}

thread_local! {
    /// Objetos que pueden acabar formando ciclos. Ver `collect`.
    static TRACKED: RefCell<Vec<Weak<Obj>>> = const { RefCell::new(Vec::new()) };
}

impl Obj {
    pub fn new() -> Rc<Obj> {
        Rc::default()
    }

    /// Objeto de un esquema: puede quedar en un ciclo, que `Rc` no libera solo.
    pub fn tracked() -> Rc<Obj> {
        let object = Obj::new();
        TRACKED.with_borrow_mut(|all| all.push(Rc::downgrade(&object)));
        object
    }

    pub fn from<const N: usize>(entries: [(&str, Val); N]) -> Rc<Obj> {
        let object = Obj::new();
        for (key, value) in entries {
            object.set(key, value);
        }
        object
    }

    pub fn get(&self, key: &str) -> Option<Val> {
        let props = self.props.borrow();
        props.position(key).map(|at| props.entries[at].1.clone())
    }

    /// El valor, si JavaScript lo daria por cierto en un `if`.
    pub fn truthy(&self, key: &str) -> Option<Val> {
        self.get(key).filter(Val::is_truthy)
    }

    pub fn has(&self, key: &str) -> bool {
        self.props.borrow().position(key).is_some()
    }

    pub fn obj(&self, key: &str) -> Option<Rc<Obj>> {
        self.get(key)?.into_obj()
    }

    pub fn arr(&self, key: &str) -> Option<Rc<Vec<Val>>> {
        self.get(key)?.into_arr()
    }

    pub fn str(&self, key: &str) -> Option<Str> {
        self.get(key)?.into_str()
    }

    pub fn num(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Val::Num(number) => Some(number),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Val::Bool(value) => Some(value),
            _ => None,
        }
    }

    pub fn set(&self, key: impl Into<Str>, value: Val) {
        self.props.borrow_mut().set(key.into(), value);
    }

    /// Lo pone solo si hay valor: en el protocolo, lo que no se sabe no se manda.
    pub fn set_some(&self, key: &str, value: Option<Val>) {
        if let Some(value) = value {
            self.set(key, value);
        }
    }

    pub fn remove(&self, key: &str) -> Option<Val> {
        self.props.borrow_mut().remove(key)
    }

    pub fn len(&self) -> usize {
        self.props.borrow().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn keys(&self) -> Vec<Str> {
        self.props
            .borrow()
            .entries
            .iter()
            .map(|(key, _)| key.clone())
            .collect()
    }

    pub fn entries(&self) -> Vec<(Str, Val)> {
        self.props.borrow().entries.clone()
    }

    pub fn any_key(&self, test: impl Fn(&str) -> bool) -> bool {
        self.props.borrow().entries.iter().any(|(key, _)| test(key))
    }

    /// Otro objeto con las mismas claves y los mismos valores, sin lo oculto (`{ ...objeto }`).
    pub fn spread(&self) -> Rc<Obj> {
        let copy = Obj::tracked();
        {
            let mut props = copy.props.borrow_mut();
            props.entries = self.entries();
            props.reindex();
        }
        copy
    }

    pub fn hide(&self, change: impl FnOnce(&mut Hidden)) {
        change(self.hidden.borrow_mut().get_or_insert_with(Box::default));
    }

    pub fn anchors(&self) -> Option<Rc<AnchorMaps>> {
        self.hidden.borrow().as_ref()?.anchors.clone()
    }

    pub fn dynamic_ref(&self) -> Option<Rc<DynamicRef>> {
        self.hidden.borrow().as_ref()?.dynamic_ref.clone()
    }

    pub fn original_id(&self) -> Option<Str> {
        self.hidden.borrow().as_ref()?.original_id.clone()
    }
}

/// Libera los esquemas a los que ya no se llega desde `roots`, aunque se apunten entre ellos.
pub fn collect(roots: impl IntoIterator<Item = Val>) {
    let mut seen: HashSet<*const Obj> = HashSet::new();
    let mut pending: Vec<Val> = roots.into_iter().collect();
    while let Some(value) = pending.pop() {
        let object = match value {
            Val::Arr(items) => {
                pending.extend(
                    items
                        .iter()
                        .filter(|item| matches!(item, Val::Arr(_) | Val::Obj(_)))
                        .cloned(),
                );
                continue;
            }
            Val::Obj(object) => object,
            _ => continue,
        };
        if !seen.insert(Rc::as_ptr(&object)) {
            continue;
        }
        let props = object.props.borrow();
        pending.extend(
            props
                .entries
                .iter()
                .map(|(_, value)| value)
                .filter(|v| matches!(v, Val::Arr(_) | Val::Obj(_)))
                .cloned(),
        );
        let hidden = object.hidden.borrow();
        if let Some(hidden) = hidden.as_ref() {
            if let Some(info) = &hidden.dynamic_ref {
                pending.extend(
                    info.scope
                        .borrow()
                        .iter()
                        .chain(info.target.borrow().iter())
                        .cloned()
                        .map(Val::Obj),
                );
            }
            if let Some(maps) = &hidden.anchors {
                pending.extend(
                    maps.dynamic
                        .borrow()
                        .values()
                        .chain(maps.local.borrow().values())
                        .cloned()
                        .map(Val::Obj),
                );
            }
        }
    }
    let all = TRACKED.with_borrow_mut(std::mem::take);
    let mut alive = Vec::new();
    let mut unreachable = Vec::new();
    for weak in all {
        match weak.upgrade() {
            Some(object) if seen.contains(&Rc::as_ptr(&object)) => alive.push(weak),
            Some(object) => unreachable.push(object),
            None => {}
        }
    }
    for object in &unreachable {
        let props = std::mem::take(&mut *object.props.borrow_mut());
        let hidden = object.hidden.borrow_mut().take();
        drop((props, hidden));
    }
    alive.shrink_to_fit();
    TRACKED.with_borrow_mut(|all| all.append(&mut alive));
}

pub fn tracked_objects() -> usize {
    TRACKED.with_borrow(Vec::len)
}

impl From<&str> for Val {
    fn from(text: &str) -> Val {
        Val::Str(text.into())
    }
}

impl From<String> for Val {
    fn from(text: String) -> Val {
        Val::Str(text.into())
    }
}

impl From<usize> for Val {
    fn from(number: usize) -> Val {
        Val::Num(number as f64)
    }
}

impl From<bool> for Val {
    fn from(value: bool) -> Val {
        Val::Bool(value)
    }
}

impl From<Vec<Val>> for Val {
    fn from(items: Vec<Val>) -> Val {
        Val::Arr(Rc::new(items))
    }
}

impl<const N: usize> From<[(&str, Val); N]> for Val {
    fn from(entries: [(&str, Val); N]) -> Val {
        Val::Obj(Obj::from(entries))
    }
}

impl Val {
    pub fn as_obj(&self) -> Option<&Rc<Obj>> {
        match self {
            Val::Obj(object) => Some(object),
            _ => None,
        }
    }

    pub fn into_obj(self) -> Option<Rc<Obj>> {
        match self {
            Val::Obj(object) => Some(object),
            _ => None,
        }
    }

    pub fn into_arr(self) -> Option<Rc<Vec<Val>>> {
        match self {
            Val::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn into_str(self) -> Option<Str> {
        match self {
            Val::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Val::Null => false,
            Val::Bool(value) => *value,
            Val::Num(number) => *number != 0.0 && !number.is_nan(),
            Val::Str(text) => !text.is_empty(),
            Val::Arr(_) | Val::Obj(_) => true,
        }
    }

    pub fn get(&self, key: &str) -> Option<Val> {
        self.as_obj()?.get(key)
    }

    /// `String(valor)`.
    pub fn display(&self) -> String {
        match self {
            Val::Null => "null".into(),
            Val::Bool(value) => value.to_string(),
            Val::Num(number) => number_text(*number),
            Val::Str(text) => text.to_string(),
            Val::Arr(items) => join(items, ","),
            Val::Obj(_) => "[object Object]".into(),
        }
    }

    /// `JSON.stringify(valor)`.
    pub fn json(&self) -> String {
        let mut out = String::new();
        write_json(&mut out, self, None, 0);
        out
    }

    /// `JSON.stringify(valor, null, '\t')`.
    pub fn json_pretty(&self) -> String {
        let mut out = String::new();
        write_json(&mut out, self, Some("\t"), 0);
        out
    }
}

/// `lista.join(separador)`.
pub fn join(items: &[Val], separator: &str) -> String {
    let texts: Vec<String> = items
        .iter()
        .map(|item| {
            if matches!(item, Val::Null) {
                String::new()
            } else {
                item.display()
            }
        })
        .collect();
    texts.join(separator)
}

/// Como escribe JavaScript un numero.
pub fn number_text(number: f64) -> String {
    if number.is_nan() {
        return "NaN".into();
    }
    if number.is_infinite() {
        return if number > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if number == 0.0 {
        return "0".into();
    }
    let scientific = format!("{:e}", number.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    let count = digits.len() as i32;
    let sign = if number < 0.0 { "-" } else { "" };
    if (count..=21).contains(&point) {
        format!("{sign}{digits}{}", "0".repeat((point - count) as usize))
    } else if (1..=21).contains(&point) {
        format!(
            "{sign}{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    } else if (-5..=0).contains(&point) {
        format!("{sign}0.{}{digits}", "0".repeat(-point as usize))
    } else {
        let rest = if count > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        format!("{sign}{}{rest}e{:+}", &digits[..1], point - 1)
    }
}

pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    write_quoted(&mut out, text);
    out
}

fn write_quoted(out: &mut String, text: &str) {
    out.push('"');
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        if byte >= 0x20 && byte != b'"' && byte != b'\\' {
            continue;
        }
        out.push_str(&text[start..at]);
        start = at + 1;
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ => {
                let _ = write!(out, "\\u{byte:04x}");
            }
        }
    }
    out.push_str(&text[start..]);
    out.push('"');
}

fn write_json(out: &mut String, value: &Val, indent: Option<&str>, depth: usize) {
    let new_line = |out: &mut String, depth: usize| {
        if let Some(indent) = indent {
            out.push('\n');
            for _ in 0..depth {
                out.push_str(indent);
            }
        }
    };
    match value {
        Val::Num(number) if !number.is_finite() => out.push_str("null"),
        Val::Str(text) => write_quoted(out, text),
        Val::Arr(items) if items.is_empty() => out.push_str("[]"),
        Val::Arr(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                new_line(out, depth + 1);
                write_json(out, item, indent, depth + 1);
            }
            new_line(out, depth);
            out.push(']');
        }
        Val::Obj(object) if object.is_empty() => out.push_str("{}"),
        Val::Obj(object) => {
            out.push('{');
            for (at, (key, item)) in object.props.borrow().entries.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                new_line(out, depth + 1);
                write_quoted(out, key);
                out.push_str(if indent.is_some() { ": " } else { ":" });
                write_json(out, item, indent, depth + 1);
            }
            new_line(out, depth);
            out.push('}');
        }
        other => out.push_str(&other.display()),
    }
}

/// Mismo contenido, sin mirar el orden de las claves.
pub fn equals(one: &Val, other: &Val) -> bool {
    match (one, other) {
        (Val::Null, Val::Null) => true,
        (Val::Bool(a), Val::Bool(b)) => a == b,
        (Val::Num(a), Val::Num(b)) => a == b,
        (Val::Str(a), Val::Str(b)) => a == b,
        (Val::Arr(a), Val::Arr(b)) => {
            Rc::ptr_eq(a, b)
                || (a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| equals(a, b)))
        }
        (Val::Obj(a), Val::Obj(b)) => {
            Rc::ptr_eq(a, b)
                || (a.len() == b.len()
                    && a.entries()
                        .iter()
                        .all(|(key, value)| b.get(key).is_some_and(|other| equals(value, &other))))
        }
        _ => false,
    }
}

/// Copia todo lo que se puede modificar, conservando lo que era compartido.
pub fn copy_schema(value: &Val) -> Val {
    fn copy(value: &Val, copies: &mut HashMap<*const Obj, Rc<Obj>>) -> Val {
        match value {
            Val::Arr(items) => Val::Arr(Rc::new(
                items.iter().map(|item| copy(item, copies)).collect(),
            )),
            Val::Obj(object) => {
                if let Some(done) = copies.get(&Rc::as_ptr(object)) {
                    return Val::Obj(done.clone());
                }
                let result = object.spread();
                copies.insert(Rc::as_ptr(object), result.clone());
                for (key, item) in object.entries() {
                    if matches!(item, Val::Arr(_) | Val::Obj(_)) {
                        result.set(key, copy(&item, copies));
                    }
                }
                Val::Obj(result)
            }
            other => other.clone(),
        }
    }
    copy(value, &mut HashMap::new())
}

/// Lo que se pudo leer de un texto y donde estaba el primer error, si lo hubo.
pub struct Parsed {
    pub value: Option<Val>,
    pub error: Option<usize>,
}

/// Mensajes del protocolo y ajustes.
pub fn parse(text: &str) -> Parsed {
    Reader::new(text, false).run()
}

/// Contenido de un esquema: sus objetos se liberan con `collect`.
pub fn parse_schema(text: &str) -> Parsed {
    Reader::new(text, true).run()
}

const MAX_DEPTH: usize = 10_000;

struct Reader<'t> {
    scanner: Scanner<'t>,
    tracked: bool,
    error: Option<usize>,
    keys: HashSet<Str>,
    depth: Cell<usize>,
}

impl<'t> Reader<'t> {
    fn new(text: &'t str, tracked: bool) -> Self {
        Reader {
            scanner: Scanner::new(text, false),
            tracked,
            error: None,
            keys: HashSet::new(),
            depth: Cell::new(0),
        }
    }

    fn fail(&mut self) {
        let offset = self.scanner.offset();
        self.error.get_or_insert(offset);
    }

    fn next(&mut self) -> Token {
        loop {
            let token = self.scanner.scan();
            if self.scanner.error() != ScanError::None || token == Token::Unknown {
                self.fail();
            }
            if token != Token::Unknown && !token.is_trivia() {
                return token;
            }
        }
    }

    fn skip_until(&mut self, stop: &[Token]) {
        while self.scanner.token() != Token::Eof && !stop.contains(&self.scanner.token()) {
            self.next();
        }
    }

    fn run(mut self) -> Parsed {
        let value = if self.next() == Token::Eof {
            None
        } else {
            self.value()
        };
        if value.is_none() || self.scanner.token() != Token::Eof {
            self.fail();
        }
        Parsed {
            value,
            error: self.error,
        }
    }

    fn key(&mut self) -> Str {
        let text = self.scanner.value();
        if let Some(known) = self.keys.get(text) {
            return known.clone();
        }
        let key: Str = text.into();
        self.keys.insert(key.clone());
        key
    }

    fn value(&mut self) -> Option<Val> {
        let value = match self.scanner.token() {
            Token::OpenBracket | Token::OpenBrace => {
                if self.depth.get() >= MAX_DEPTH {
                    return None;
                }
                self.depth.set(self.depth.get() + 1);
                let value = if self.scanner.token() == Token::OpenBracket {
                    self.array()
                } else {
                    self.object()
                };
                self.depth.set(self.depth.get() - 1);
                return Some(value);
            }
            Token::String => Val::Str(self.scanner.value().into()),
            Token::Number => Val::Num(self.scanner.value().parse().unwrap_or_else(|_| {
                // "1." y "1e" ya se avisaron al leer la ficha.
                self.scanner
                    .value()
                    .trim_end_matches(['e', 'E', '+', '-', '.'])
                    .parse()
                    .unwrap_or(0.0)
            })),
            Token::Null => Val::Null,
            Token::True => Val::Bool(true),
            Token::False => Val::Bool(false),
            _ => return None,
        };
        self.next();
        Some(value)
    }

    /// Coma entre elementos. `true` si con ella se acaba la lista.
    fn comma(&mut self, needs_comma: bool) {
        if self.scanner.token() == Token::Comma {
            if !needs_comma {
                self.fail();
            }
            self.next();
        } else if needs_comma {
            self.fail();
        }
    }

    fn array(&mut self) -> Val {
        let mut items = Vec::new();
        self.next();
        let mut needs_comma = false;
        while !matches!(self.scanner.token(), Token::CloseBracket | Token::Eof) {
            self.comma(needs_comma);
            match self.value() {
                Some(item) => items.push(item),
                None => {
                    self.fail();
                    self.skip_until(&[Token::CloseBracket, Token::Comma]);
                }
            }
            needs_comma = true;
        }
        self.close(Token::CloseBracket);
        items.shrink_to_fit();
        Val::from(items)
    }

    fn close(&mut self, token: Token) {
        if self.scanner.token() == token {
            self.next();
        } else {
            self.fail();
        }
    }

    fn object(&mut self) -> Val {
        let object = if self.tracked {
            Obj::tracked()
        } else {
            Obj::new()
        };
        self.next();
        let mut needs_comma = false;
        while !matches!(self.scanner.token(), Token::CloseBrace | Token::Eof) {
            self.comma(needs_comma);
            if self.scanner.token() == Token::String {
                let key = self.key();
                self.next();
                let value = if self.scanner.token() == Token::Colon {
                    self.next();
                    self.value()
                } else {
                    None
                };
                match value {
                    Some(value) => object.set(key, value),
                    None => {
                        self.fail();
                        self.skip_until(&[Token::CloseBrace, Token::Comma]);
                    }
                }
            } else {
                self.fail();
                self.skip_until(&[Token::CloseBrace, Token::Comma]);
            }
            needs_comma = true;
        }
        self.close(Token::CloseBrace);
        object.props.borrow_mut().entries.shrink_to_fit();
        Val::Obj(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeros_como_en_javascript() {
        let cases = [
            (0.1, "0.1"),
            (-0.0, "0"),
            (100.0, "100"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (-12.25, "-12.25"),
            (1e300, "1e+300"),
        ];
        for (number, text) in cases {
            assert_eq!(number_text(number), text);
        }
    }

    #[test]
    fn claves_numericas_primero() {
        let value = parse(r#"{"b":1,"10":2,"2":3,"a":4,"02":5}"#).value.unwrap();
        assert_eq!(value.json(), r#"{"2":3,"10":2,"b":1,"a":4,"02":5}"#);
    }

    #[test]
    fn se_liberan_los_ciclos() {
        collect([]);
        let kept = parse_schema(r#"{"a":{}}"#).value.unwrap();
        let lost = parse_schema(r#"{"a":{}}"#).value.unwrap();
        lost.get("a")
            .unwrap()
            .into_obj()
            .unwrap()
            .set("vuelta", lost.clone());
        drop(lost);
        assert_eq!(tracked_objects(), 4);
        collect([kept.clone()]);
        assert_eq!(tracked_objects(), 2);
        assert_eq!(kept.json(), r#"{"a":{}}"#);
    }

    #[test]
    fn se_lee_lo_que_se_puede() {
        let parsed = parse("{\"a\": [1, 2,, 3], // nota\n \"b\" 4, \"c\": tru}");
        assert_eq!(parsed.value.unwrap().json(), r#"{"a":[1,2,3]}"#);
        assert_eq!(parsed.error, Some(12));
    }
}
