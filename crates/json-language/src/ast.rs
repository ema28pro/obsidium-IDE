//! Arbol de un documento JSON con donde esta cada cosa, tambien cuando el texto tiene errores.

use crate::l10n::t;
use crate::scanner::{ScanError, Scanner, Token};
use crate::text::{Range, Text};
use crate::value::{Obj, Str, Val};
use std::collections::HashMap;

pub type NodeId = u32;

#[derive(Debug)]
pub enum Kind {
    Null,
    Bool(bool),
    Number {
        value: f64,
        integer: bool,
    },
    Str(Str),
    Array(Vec<NodeId>),
    Object(Vec<NodeId>),
    Property {
        key: NodeId,
        value: Option<NodeId>,
        colon: Option<usize>,
    },
}

#[derive(Debug)]
pub struct Node {
    pub start: usize,
    pub end: usize,
    pub parent: Option<NodeId>,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(i32)]
pub enum Code {
    Undefined = 0,
    EnumValueMismatch = 1,
    Deprecated = 2,
    UnexpectedEndOfComment = 0x101,
    UnexpectedEndOfString = 0x102,
    UnexpectedEndOfNumber = 0x103,
    InvalidUnicode = 0x104,
    InvalidEscapeCharacter = 0x105,
    InvalidCharacter = 0x106,
    PropertyExpected = 0x201,
    CommaExpected = 0x202,
    ColonExpected = 0x203,
    ValueExpected = 0x204,
    CommaOrCloseBracketExpected = 0x205,
    CommaOrCloseBraceExpected = 0x206,
    TrailingComma = 0x207,
    DuplicateKey = 0x208,
    CommentNotPermitted = 0x209,
    PropertyKeysMustBeDoublequoted = 0x210,
}

pub const ERROR: u8 = 1;
pub const WARNING: u8 = 2;

pub struct SyntaxError {
    pub range: Range,
    pub message: String,
    pub code: Code,
    pub severity: u8,
}

pub struct Document {
    pub nodes: Vec<Node>,
    pub root: Option<NodeId>,
    pub errors: Vec<SyntaxError>,
    pub comments: Vec<Range>,
}

impl Document {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    pub fn children(&self, id: NodeId) -> impl DoubleEndedIterator<Item = NodeId> + '_ {
        let (list, pair): (&[NodeId], [Option<NodeId>; 2]) = match &self.node(id).kind {
            Kind::Array(items) | Kind::Object(items) => (items, [None, None]),
            Kind::Property { key, value, .. } => (&[], [Some(*key), *value]),
            _ => (&[], [None, None]),
        };
        list.iter().copied().chain(pair.into_iter().flatten())
    }

    /// Texto de una cadena; vacio en lo demas.
    pub fn text(&self, id: NodeId) -> &str {
        match &self.node(id).kind {
            Kind::Str(text) => text,
            _ => "",
        }
    }

    pub fn is_string(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::Str(_))
    }

    /// Clave y valor de una propiedad.
    pub fn property(&self, id: NodeId) -> Option<(NodeId, Option<NodeId>)> {
        match self.node(id).kind {
            Kind::Property { key, value, .. } => Some((key, value)),
            _ => None,
        }
    }

    pub fn properties(
        &self,
        id: NodeId,
    ) -> impl Iterator<Item = (NodeId, NodeId, Option<NodeId>)> + '_ {
        let list: &[NodeId] = match &self.node(id).kind {
            Kind::Object(items) => items,
            _ => &[],
        };
        list.iter()
            .filter_map(|&id| self.property(id).map(|(key, value)| (id, key, value)))
    }

    pub fn is_scalar(&self, id: NodeId) -> bool {
        !matches!(
            self.node(id).kind,
            Kind::Array(_) | Kind::Object(_) | Kind::Property { .. }
        )
    }

    pub fn contains(&self, id: NodeId, offset: usize, include_right: bool) -> bool {
        let node = self.node(id);
        offset >= node.start && (offset < node.end || (include_right && offset == node.end))
    }

    /// El nodo mas pequeno en ese sitio.
    pub fn node_at(&self, offset: usize, include_right: bool) -> Option<NodeId> {
        let mut found = self
            .root
            .filter(|&root| self.contains(root, offset, include_right))?;
        loop {
            let inner = self
                .children(found)
                .take_while(|&child| self.node(child).start <= offset)
                .find(|&child| self.contains(child, offset, include_right));
            match inner {
                Some(child) => found = child,
                None => return Some(found),
            }
        }
    }

    /// De arriba abajo, cada nodo antes que sus hijos.
    pub fn walk(&self) -> Vec<NodeId> {
        self.walk_from(self.root)
    }

    pub fn walk_from(&self, root: Option<NodeId>) -> Vec<NodeId> {
        let mut pending: Vec<NodeId> = root.into_iter().collect();
        let mut all = Vec::new();
        while let Some(id) = pending.pop() {
            all.push(id);
            pending.extend(self.children(id).rev());
        }
        all
    }

    pub fn value(&self, id: NodeId) -> Val {
        match &self.node(id).kind {
            Kind::Null | Kind::Property { .. } => Val::Null,
            Kind::Bool(value) => Val::Bool(*value),
            Kind::Number { value, .. } => Val::Num(*value),
            Kind::Str(text) => Val::Str(text.clone()),
            Kind::Array(items) => Val::from(
                items
                    .iter()
                    .map(|&item| self.value(item))
                    .collect::<Vec<_>>(),
            ),
            Kind::Object(_) => {
                let object = Obj::new();
                for (_, key, value) in self.properties(id) {
                    if let Some(value) = value {
                        object.set(self.text(key), self.value(value));
                    }
                }
                Val::Obj(object)
            }
        }
    }
}

/// Tope de anidamiento: mas adentro no se sigue leyendo, para no agotar la pila.
const MAX_DEPTH: usize = 10_000;

struct Parser<'t> {
    text: &'t Text,
    scanner: Scanner<'t>,
    out: Document,
    last_error: Option<usize>,
    depth: usize,
}

pub fn parse(text: &Text) -> Document {
    let out = Document {
        nodes: Vec::new(),
        root: None,
        errors: Vec::new(),
        comments: Vec::new(),
    };
    let mut parser = Parser {
        text,
        scanner: Scanner::new(text.as_str(), false),
        out,
        last_error: None,
        depth: 0,
    };
    if parser.next() != Token::Eof {
        parser.out.root = parser.value(None);
        if parser.out.root.is_none() {
            parser.error("Expected a JSON object, array or literal.", Code::Undefined);
        } else if parser.scanner.token() != Token::Eof {
            parser.error("End of file expected.", Code::Undefined);
        }
    }
    parser.out.nodes.shrink_to_fit();
    parser.out
}

impl Parser<'_> {
    fn next(&mut self) -> Token {
        loop {
            let token = self.scanner.scan();
            let problem = match self.scanner.error() {
                ScanError::None => None,
                ScanError::InvalidUnicode => {
                    Some(("Invalid unicode sequence in string.", Code::InvalidUnicode))
                }
                ScanError::InvalidEscapeCharacter => Some((
                    "Invalid escape character in string.",
                    Code::InvalidEscapeCharacter,
                )),
                ScanError::UnexpectedEndOfNumber => {
                    Some(("Unexpected end of number.", Code::UnexpectedEndOfNumber))
                }
                ScanError::UnexpectedEndOfComment => {
                    Some(("Unexpected end of comment.", Code::UnexpectedEndOfComment))
                }
                ScanError::UnexpectedEndOfString => {
                    Some(("Unexpected end of string.", Code::UnexpectedEndOfString))
                }
                ScanError::InvalidCharacter => Some((
                    "Invalid characters in string. Control characters must be escaped.",
                    Code::InvalidCharacter,
                )),
            };
            if let Some((message, code)) = problem {
                self.error(message, code);
            }
            if token.is_comment() {
                let range = self.text.range(self.scanner.offset(), self.scanner.end());
                self.out.comments.push(range);
            } else if !token.is_trivia() {
                return token;
            }
        }
    }

    fn error_at(&mut self, message: &str, code: Code, start: usize, end: usize, severity: u8) {
        if self.out.errors.is_empty() || self.last_error != Some(start) {
            let range = self.text.range(start, end);
            self.out.errors.push(SyntaxError {
                range,
                message: t(message),
                code,
                severity,
            });
            self.last_error = Some(start);
        }
    }

    /// Error en la ficha actual o, si ya no queda texto, en lo ultimo que se escribio.
    fn error(&mut self, message: &str, code: Code) {
        let (mut start, mut end) = (self.scanner.offset(), self.scanner.end());
        if start == end && start > 0 {
            for (at, ch) in self.text.as_str()[..start].char_indices().rev() {
                (start, end) = (at, at + ch.len_utf8());
                if !ch.is_whitespace() && ch != '\u{FEFF}' {
                    break;
                }
            }
        }
        self.error_at(message, code, start, end, ERROR);
    }

    fn skip_until(&mut self, stop: [Token; 2]) {
        while self.scanner.token() != Token::Eof && !stop.contains(&self.scanner.token()) {
            self.next();
        }
    }

    fn add(&mut self, parent: Option<NodeId>, kind: Kind) -> NodeId {
        let start = self.scanner.offset();
        self.out.nodes.push(Node {
            start,
            end: start,
            parent,
            kind,
        });
        (self.out.nodes.len() - 1) as NodeId
    }

    fn finish(&mut self, id: NodeId) {
        self.out.nodes[id as usize].end = self.scanner.end().min(self.text.as_str().len());
    }

    fn string(&mut self, parent: NodeId) -> Option<NodeId> {
        if self.scanner.token() != Token::String {
            return None;
        }
        self.scalar(Some(parent))
    }

    fn scalar(&mut self, parent: Option<NodeId>) -> Option<NodeId> {
        let kind = match self.scanner.token() {
            Token::String => Kind::Str(self.scanner.value().into()),
            Token::Number if self.scanner.error() == ScanError::None => {
                let text = self.scanner.value();
                let value: f64 = text.parse().unwrap_or(f64::NAN);
                Kind::Number {
                    value,
                    integer: !text.contains('.') && (value.fract() == 0.0 || !value.is_finite()),
                }
            }
            Token::Number => Kind::Number {
                value: f64::NAN,
                integer: true,
            },
            Token::Null => Kind::Null,
            Token::True => Kind::Bool(true),
            Token::False => Kind::Bool(false),
            _ => return None,
        };
        let id = self.add(parent, kind);
        self.finish(id);
        self.next();
        Some(id)
    }

    fn value(&mut self, parent: Option<NodeId>) -> Option<NodeId> {
        let token = self.scanner.token();
        if !matches!(token, Token::OpenBracket | Token::OpenBrace) {
            return self.scalar(parent);
        }
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let id = if token == Token::OpenBracket {
            self.array(parent)
        } else {
            self.object(parent)
        };
        self.depth -= 1;
        Some(id)
    }

    /// Lo que va entre dos elementos. `false` si detras de la coma se cierra.
    fn separator(&mut self, needs_comma: bool, close: Token, missing: (&str, Code)) -> bool {
        if self.scanner.token() == Token::Comma {
            if !needs_comma {
                self.error(missing.0, missing.1);
            }
            let comma = self.scanner.offset();
            self.next();
            if self.scanner.token() == close {
                if needs_comma {
                    self.error_at(
                        "Trailing comma",
                        Code::TrailingComma,
                        comma,
                        comma + 1,
                        ERROR,
                    );
                }
                return false;
            }
        } else if needs_comma {
            self.error("Expected comma", Code::CommaExpected);
        }
        true
    }

    fn close(&mut self, id: NodeId, token: Token, message: &str, code: Code) {
        if self.scanner.token() == token {
            self.finish(id);
            self.next();
        } else {
            self.error(message, code);
            self.finish(id);
        }
    }

    fn array(&mut self, parent: Option<NodeId>) -> NodeId {
        let id = self.add(parent, Kind::Array(Vec::new()));
        self.next();
        let mut items = Vec::new();
        let mut needs_comma = false;
        let missing = ("Value expected", Code::ValueExpected);
        while !matches!(self.scanner.token(), Token::CloseBracket | Token::Eof) {
            if !self.separator(needs_comma, Token::CloseBracket, missing) {
                continue;
            }
            match self.value(Some(id)) {
                Some(item) => items.push(item),
                None => {
                    self.error(missing.0, missing.1);
                    self.skip_until([Token::CloseBracket, Token::Comma]);
                }
            }
            needs_comma = true;
        }
        items.shrink_to_fit();
        self.out.nodes[id as usize].kind = Kind::Array(items);
        self.close(
            id,
            Token::CloseBracket,
            "Expected comma or closing bracket",
            Code::CommaOrCloseBracketExpected,
        );
        id
    }

    fn object(&mut self, parent: Option<NodeId>) -> NodeId {
        let id = self.add(parent, Kind::Object(Vec::new()));
        self.next();
        let mut items = Vec::new();
        // La primera vez que sale cada clave, hasta que se avisa de que se repite.
        let mut seen: HashMap<Str, Option<NodeId>> = HashMap::new();
        let mut needs_comma = false;
        let missing = ("Property expected", Code::PropertyExpected);
        while !matches!(self.scanner.token(), Token::CloseBrace | Token::Eof) {
            if !self.separator(needs_comma, Token::CloseBrace, missing) {
                continue;
            }
            match self.property(id, &mut seen) {
                Some(property) => items.push(property),
                None => {
                    self.error(missing.0, missing.1);
                    self.skip_until([Token::CloseBrace, Token::Comma]);
                }
            }
            needs_comma = true;
        }
        items.shrink_to_fit();
        self.out.nodes[id as usize].kind = Kind::Object(items);
        self.close(
            id,
            Token::CloseBrace,
            "Expected comma or closing brace",
            Code::CommaOrCloseBraceExpected,
        );
        id
    }

    fn property(
        &mut self,
        parent: NodeId,
        seen: &mut HashMap<Str, Option<NodeId>>,
    ) -> Option<NodeId> {
        if !matches!(self.scanner.token(), Token::String | Token::Unknown) {
            return None;
        }
        let id = self.add(
            Some(parent),
            Kind::Property {
                key: 0,
                value: None,
                colon: None,
            },
        );
        let key = match self.string(id) {
            Some(key) => key,
            None => {
                self.error(
                    "Property keys must be doublequoted",
                    Code::PropertyKeysMustBeDoublequoted,
                );
                let name = self.scanner.value().into();
                let key = self.add(Some(id), Kind::Str(name));
                self.finish(key);
                self.next();
                key
            }
        };
        self.out.nodes[id as usize].kind = Kind::Property {
            key,
            value: None,
            colon: None,
        };
        self.check_duplicate(key, seen);

        let mut colon = None;
        if self.scanner.token() == Token::Colon {
            colon = Some(self.scanner.offset());
            self.next();
        } else {
            self.error("Colon expected", Code::ColonExpected);
            let key_end = self.out.node(key).end;
            let next_line = self.text.position_at(self.scanner.offset()).line;
            if self.scanner.token() == Token::String
                && self.text.position_at(key_end).line < next_line
            {
                self.out.nodes[id as usize].end = key_end;
                return Some(id);
            }
        }
        let value = self.value(Some(id));
        self.out.nodes[id as usize].kind = Kind::Property { key, value, colon };
        match value {
            Some(value) => self.out.nodes[id as usize].end = self.out.node(value).end,
            None => {
                self.error("Value expected", Code::ValueExpected);
                self.finish(id);
                self.skip_until([Token::CloseBrace, Token::Comma]);
            }
        }
        Some(id)
    }

    fn check_duplicate(&mut self, key: NodeId, seen: &mut HashMap<Str, Option<NodeId>>) {
        let Kind::Str(name) = &self.out.node(key).kind else {
            return;
        };
        // `"//"` se usa para poner comentarios donde no se admiten: puede repetirse.
        if &**name == "//" {
            return;
        }
        let Some(first) = seen.insert(name.clone(), Some(key)) else {
            return;
        };
        seen.insert(name.clone(), None);
        for key in [Some(key), first].into_iter().flatten() {
            let (start, end) = (self.out.node(key).start, self.out.node(key).end);
            self.error_at(
                "Duplicate object key",
                Code::DuplicateKey,
                start,
                end,
                WARNING,
            );
        }
    }
}
