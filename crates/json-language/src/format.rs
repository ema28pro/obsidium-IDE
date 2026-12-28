//! Da formato a JSON con comentarios. Solo toca los espacios entre fichas.

use crate::scanner::{ScanError, Scanner, Token};
use crate::text::{Range, Text};
use crate::value::Obj;

#[derive(Clone, Copy, Default)]
pub struct Options {
    /// Espacios por nivel; `None` para usar tabuladores.
    spaces: Option<usize>,
    tab_size: usize,
    final_newline: bool,
    pub keep_lines: bool,
}

impl Options {
    pub fn read(options: Option<&Obj>) -> Self {
        let is_on = |key: &str| options.and_then(|options| options.bool(key)) == Some(true);
        let size = options
            .and_then(|options| options.num("tabSize"))
            .filter(|&size| size >= 1.0);
        let tab_size = size.map_or(4, |size| size as usize);
        Options {
            spaces: is_on("insertSpaces").then_some(tab_size),
            tab_size,
            final_newline: is_on("insertFinalNewline"),
            keep_lines: false,
        }
    }
}

/// Cambio del texto entre dos bytes.
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Aplica unos cambios que vienen en orden y sin pisarse.
pub fn apply(text: &str, edits: &[Edit]) -> String {
    let mut out = String::with_capacity(text.len() + edits.len() * 4);
    let mut at = 0;
    for edit in edits {
        out.push_str(&text[at..edit.start]);
        out.push_str(&edit.text);
        at = edit.end;
    }
    out + &text[at..]
}

fn is_eol(byte: &u8) -> bool {
    matches!(byte, b'\n' | b'\r')
}

/// El primer salto de linea que haya, que sera el de todo el texto.
fn eol_of(text: &str) -> &'static str {
    let bytes = text.as_bytes();
    match bytes.iter().position(is_eol) {
        Some(at) if bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n') => "\r\n",
        Some(at) if bytes[at] == b'\r' => "\r",
        _ => "\n",
    }
}

struct Formatter<'t> {
    text: &'t str,
    scanner: Scanner<'t>,
    /// Donde empieza lo que se lee, y que parte se puede cambiar.
    base: usize,
    range: Option<(usize, usize)>,
    options: Options,
    eol: &'static str,
    indent: String,
    level: isize,
    breaks: usize,
    has_error: bool,
    edits: Vec<Edit>,
}

pub fn format(text: &Text, range: Option<Range>, options: Options) -> Vec<Edit> {
    let source = text.as_str();
    let bytes = source.as_bytes();
    let range = range.map(|range| (text.offset_at(range.start), text.offset_at(range.end)));
    let (mut start, mut end, mut level) = (0, source.len(), 0);
    if let Some((from, to)) = range {
        // Lineas enteras: el nivel de partida es el que ya tiene la primera.
        start = bytes[..from]
            .iter()
            .rposition(is_eol)
            .map_or(0, |at| at + 1);
        end = bytes[to..]
            .iter()
            .position(is_eol)
            .map_or(source.len(), |at| to + at);
        let columns = bytes[start..end.max(start)]
            .iter()
            .map_while(|byte| match byte {
                b' ' => Some(1),
                b'\t' => Some(options.tab_size),
                _ => None,
            });
        level = columns.sum::<usize>() / options.tab_size;
    }
    let mut formatter = Formatter {
        text: source,
        scanner: Scanner::new(&source[start..end.max(start)], false),
        base: start,
        range,
        options,
        eol: eol_of(source),
        indent: options
            .spaces
            .map_or_else(|| "\t".into(), |spaces| " ".repeat(spaces)),
        level: level as isize,
        breaks: 0,
        has_error: false,
        edits: Vec::new(),
    };
    formatter.run();
    formatter.edits
}

impl Formatter<'_> {
    fn indentation(&self) -> String {
        self.indent.repeat(self.level.max(0) as usize)
    }

    fn new_line(&self) -> String {
        self.eol.repeat(self.breaks.max(1)) + &self.indentation()
    }

    fn next(&mut self) -> Token {
        self.breaks = 0;
        let mut token = self.scanner.scan();
        while token.is_space() {
            if token == Token::LineBreak {
                self.breaks = if self.options.keep_lines {
                    self.breaks + 1
                } else {
                    1
                };
            }
            token = self.scanner.scan();
        }
        self.has_error = token == Token::Unknown || self.scanner.error() != ScanError::None;
        token
    }

    fn start(&self) -> usize {
        self.scanner.offset() + self.base
    }

    fn end(&self) -> usize {
        (self.scanner.end() + self.base).min(self.text.len())
    }

    fn edit(&mut self, text: String, start: usize, end: usize) {
        let is_inside = self.range.is_none_or(|(from, to)| start < to && end > from);
        if !self.has_error && is_inside && self.text[start..end] != text {
            self.edits.push(Edit { start, end, text });
        }
    }

    fn run(&mut self) {
        let keep = self.options.keep_lines;
        let mut first = self.next();
        if keep && self.breaks > 0 {
            self.edit(self.eol.repeat(self.breaks), 0, 0);
        }
        if first != Token::Eof {
            self.edit(self.indentation(), self.base, self.start());
        }
        while first != Token::Eof {
            let mut first_end = self.end();
            let mut second = self.next();
            let mut between = String::new();
            let mut after_line_comment = false;
            while self.breaks == 0 && second.is_comment() {
                self.edit(" ".into(), first_end, self.start());
                first_end = self.end();
                after_line_comment = second == Token::LineComment;
                between = if after_line_comment {
                    self.new_line()
                } else {
                    String::new()
                };
                second = self.next();
            }
            // Con las lineas de quien lo escribio, solo se salta donde ya saltaba.
            let breaks_here = !keep || self.breaks > 0;
            let new_line_or_space = |this: &Self| {
                if breaks_here {
                    this.new_line()
                } else {
                    " ".into()
                }
            };
            if let Token::CloseBrace | Token::CloseBracket = second {
                let open = if second == Token::CloseBrace {
                    Token::OpenBrace
                } else {
                    Token::OpenBracket
                };
                if first != open {
                    self.level -= 1;
                }
                if keep || first != open {
                    between = new_line_or_space(self);
                }
            } else {
                match first {
                    Token::OpenBracket | Token::OpenBrace => {
                        self.level += 1;
                        between = new_line_or_space(self);
                    }
                    Token::Comma => between = new_line_or_space(self),
                    Token::LineComment => between = self.new_line(),
                    Token::BlockComment if self.breaks > 0 => between = self.new_line(),
                    Token::BlockComment if !after_line_comment => between = " ".into(),
                    Token::BlockComment | Token::Unknown => {}
                    _ if keep && self.breaks > 0 => between = self.new_line(),
                    Token::Colon if !after_line_comment => between = " ".into(),
                    Token::String if second == Token::Colon && !after_line_comment => {
                        between = String::new()
                    }
                    Token::Colon | Token::String => {}
                    _ if second.is_comment() && !after_line_comment => between = " ".into(),
                    _ => self.has_error |= !matches!(second, Token::Comma | Token::Eof),
                }
                self.has_error |= first == Token::Unknown;
                if self.breaks > 0 && second.is_comment() {
                    between = self.new_line();
                }
            }
            if second == Token::Eof {
                between = if keep && self.breaks > 0 {
                    self.new_line()
                } else if self.options.final_newline {
                    self.eol.into()
                } else {
                    String::new()
                };
            }
            self.edit(between, first_end, self.start());
            first = second;
        }
    }
}
