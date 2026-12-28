//! Lector de fichas de JSON con comentarios. Tolera errores: cada ficha dice si venia mal.
//! Las posiciones son bytes de UTF-8; al protocolo se traducen en `text.rs`.

use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Token {
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Comma,
    Colon,
    Null,
    True,
    False,
    String,
    Number,
    LineComment,
    BlockComment,
    LineBreak,
    Trivia,
    Unknown,
    Eof,
}

impl Token {
    pub fn is_comment(self) -> bool {
        matches!(self, Token::LineComment | Token::BlockComment)
    }

    pub fn is_trivia(self) -> bool {
        self.is_comment() || self.is_space()
    }

    pub fn is_space(self) -> bool {
        matches!(self, Token::LineBreak | Token::Trivia)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanError {
    None,
    UnexpectedEndOfComment,
    UnexpectedEndOfString,
    UnexpectedEndOfNumber,
    InvalidUnicode,
    InvalidEscapeCharacter,
    InvalidCharacter,
}

pub struct Scanner<'t> {
    text: &'t str,
    bytes: &'t [u8],
    ignore_trivia: bool,
    pos: usize,
    token: Token,
    offset: usize,
    error: ScanError,
    /// Valor de una cadena: trozo del texto, o copia si llevaba escapes.
    value: Cow<'t, str>,
    line: usize,
    start_line: usize,
}

fn is_space(ch: u8) -> bool {
    ch == b' ' || ch == b'\t'
}

fn is_line_break(ch: u8) -> bool {
    ch == b'\n' || ch == b'\r'
}

fn is_word(ch: u8) -> bool {
    !is_space(ch)
        && !is_line_break(ch)
        && !matches!(ch, b'}' | b']' | b'{' | b'[' | b'"' | b':' | b',' | b'/')
}

impl<'t> Scanner<'t> {
    pub fn new(text: &'t str, ignore_trivia: bool) -> Self {
        Scanner {
            text,
            bytes: text.as_bytes(),
            ignore_trivia,
            pos: 0,
            token: Token::Unknown,
            offset: 0,
            error: ScanError::None,
            value: Cow::Borrowed(""),
            line: 0,
            start_line: 0,
        }
    }

    pub fn set_position(&mut self, pos: usize) {
        self.pos = pos;
        self.value = Cow::Borrowed("");
        self.offset = 0;
        self.token = Token::Unknown;
        self.error = ScanError::None;
    }

    pub fn token(&self) -> Token {
        self.token
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Final de la ficha. En un comentario sin cerrar puede pasar del final del texto.
    pub fn end(&self) -> usize {
        self.pos
    }

    pub fn error(&self) -> ScanError {
        self.error
    }

    /// Linea en la que empieza la ficha.
    pub fn start_line(&self) -> usize {
        self.start_line
    }

    /// Cadena ya sin comillas ni escapes; en las demas fichas, su texto.
    pub fn value(&self) -> &str {
        match self.token {
            Token::String => &self.value,
            _ => self.raw(),
        }
    }

    pub fn raw(&self) -> &'t str {
        self.text
            .get(self.offset..self.pos.min(self.text.len()))
            .unwrap_or("")
    }

    pub fn scan(&mut self) -> Token {
        loop {
            self.token = self.next();
            if !self.ignore_trivia || !self.token.is_trivia() {
                return self.token;
            }
        }
    }

    fn at(&self, pos: usize) -> u8 {
        self.bytes.get(pos).copied().unwrap_or(0)
    }

    fn next(&mut self) -> Token {
        self.value = Cow::Borrowed("");
        self.error = ScanError::None;
        self.offset = self.pos;
        self.start_line = self.line;
        let len = self.bytes.len();
        if self.pos >= len {
            self.offset = len;
            self.pos = self.pos.max(len);
            return Token::Eof;
        }
        let code = self.at(self.pos);
        if is_space(code) {
            while is_space(self.at(self.pos)) {
                self.pos += 1;
            }
            return Token::Trivia;
        }
        if is_line_break(code) {
            self.pos += 1;
            if code == b'\r' && self.at(self.pos) == b'\n' {
                self.pos += 1;
            }
            self.line += 1;
            return Token::LineBreak;
        }
        let single = match code {
            b'{' => Token::OpenBrace,
            b'}' => Token::CloseBrace,
            b'[' => Token::OpenBracket,
            b']' => Token::CloseBracket,
            b':' => Token::Colon,
            b',' => Token::Comma,
            b'"' => {
                self.pos += 1;
                self.string();
                return Token::String;
            }
            b'/' => return self.slash(),
            b'-' if !self.at(self.pos + 1).is_ascii_digit() => Token::Unknown,
            b'-' => {
                self.pos += 1;
                self.number();
                return Token::Number;
            }
            b'0'..=b'9' => {
                self.number();
                return Token::Number;
            }
            _ => {
                while self.pos < len && is_word(self.at(self.pos)) {
                    self.pos += 1;
                }
                return match self.raw() {
                    "true" => Token::True,
                    "false" => Token::False,
                    "null" => Token::Null,
                    _ => Token::Unknown,
                };
            }
        };
        self.pos += 1;
        single
    }

    fn slash(&mut self) -> Token {
        let len = self.bytes.len();
        match self.at(self.pos + 1) {
            b'/' => {
                self.pos += 2;
                while self.pos < len && !is_line_break(self.at(self.pos)) {
                    self.pos += 1;
                }
                Token::LineComment
            }
            b'*' => {
                self.pos += 2;
                let mut closed = false;
                while self.pos + 1 < len {
                    let ch = self.at(self.pos);
                    if ch == b'*' && self.at(self.pos + 1) == b'/' {
                        self.pos += 2;
                        closed = true;
                        break;
                    }
                    self.pos += 1;
                    if is_line_break(ch) {
                        if ch == b'\r' && self.at(self.pos) == b'\n' {
                            self.pos += 1;
                        }
                        self.line += 1;
                    }
                }
                if !closed {
                    self.pos += 1;
                    self.error = ScanError::UnexpectedEndOfComment;
                }
                Token::BlockComment
            }
            _ => {
                self.pos += 1;
                Token::Unknown
            }
        }
    }

    fn digits(&mut self) {
        while self.at(self.pos).is_ascii_digit() {
            self.pos += 1;
        }
    }

    fn number(&mut self) {
        if self.at(self.pos) == b'0' {
            self.pos += 1;
        } else {
            self.digits();
        }
        if self.at(self.pos) == b'.' {
            self.pos += 1;
            if !self.at(self.pos).is_ascii_digit() {
                self.error = ScanError::UnexpectedEndOfNumber;
                return;
            }
            self.digits();
        }
        if matches!(self.at(self.pos), b'e' | b'E') {
            self.pos += 1;
            if matches!(self.at(self.pos), b'+' | b'-') {
                self.pos += 1;
            }
            if self.at(self.pos).is_ascii_digit() {
                self.digits();
            } else {
                self.error = ScanError::UnexpectedEndOfNumber;
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let (mut value, mut digits) = (0, 0);
        while digits < 4 {
            let Some(digit) = (self.at(self.pos) as char).to_digit(16) else {
                return None;
            };
            value = value * 16 + digit;
            self.pos += 1;
            digits += 1;
        }
        Some(value)
    }

    fn string(&mut self) {
        let len = self.bytes.len();
        let mut start = self.pos;
        let mut copy: Option<String> = None;
        // Primera mitad de un caracter escrito como dos \uXXXX.
        let mut high: Option<u32> = None;
        loop {
            if self.pos >= len {
                self.error = ScanError::UnexpectedEndOfString;
                break;
            }
            let ch = self.at(self.pos);
            if ch == b'"' || is_line_break(ch) {
                if ch != b'"' {
                    self.error = ScanError::UnexpectedEndOfString;
                }
                break;
            }
            if ch == b'\\' {
                let text = copy.get_or_insert_with(String::new);
                if start < self.pos && high.take().is_some() {
                    text.push(char::REPLACEMENT_CHARACTER);
                }
                text.push_str(&self.text[start..self.pos]);
                self.pos += 1;
                if self.pos >= len {
                    self.error = ScanError::UnexpectedEndOfString;
                    start = self.pos;
                    break;
                }
                let escape = self.text[self.pos..].chars().next().unwrap_or('\0');
                self.pos += escape.len_utf8();
                let plain = match escape {
                    '"' | '\\' | '/' => Some(escape),
                    'b' => Some('\u{8}'),
                    'f' => Some('\u{c}'),
                    'n' => Some('\n'),
                    'r' => Some('\r'),
                    't' => Some('\t'),
                    'u' => {
                        match self.hex4() {
                            None => self.error = ScanError::InvalidUnicode,
                            Some(unit) => {
                                let text = copy.get_or_insert_with(String::new);
                                match (high.take(), unit) {
                                    (Some(first), 0xDC00..=0xDFFF) => {
                                        let code =
                                            0x10000 + ((first - 0xD800) << 10) + (unit - 0xDC00);
                                        text.push(
                                            char::from_u32(code)
                                                .unwrap_or(char::REPLACEMENT_CHARACTER),
                                        );
                                    }
                                    (first, _) => {
                                        if first.is_some() {
                                            text.push(char::REPLACEMENT_CHARACTER);
                                        }
                                        if (0xD800..0xDC00).contains(&unit) {
                                            high = Some(unit);
                                        } else {
                                            text.push(
                                                char::from_u32(unit)
                                                    .unwrap_or(char::REPLACEMENT_CHARACTER),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        None
                    }
                    _ => {
                        self.error = ScanError::InvalidEscapeCharacter;
                        None
                    }
                };
                if let Some(plain) = plain {
                    let text = copy.get_or_insert_with(String::new);
                    if high.take().is_some() {
                        text.push(char::REPLACEMENT_CHARACTER);
                    }
                    text.push(plain);
                }
                start = self.pos;
                continue;
            }
            if ch < 0x20 {
                self.error = ScanError::InvalidCharacter;
            }
            self.pos += 1;
        }
        let end = self.pos.min(len);
        self.value = match copy {
            None => Cow::Borrowed(&self.text[start..end]),
            Some(mut text) => {
                if high.is_some() {
                    text.push(char::REPLACEMENT_CHARACTER);
                }
                text.push_str(&self.text[start..end]);
                Cow::Owned(text)
            }
        };
        if self.at(self.pos) == b'"' && self.pos < len {
            self.pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caracteres_partidos_en_dos_escapes() {
        let mut scanner = Scanner::new(r#""a\ud83d\ude00b""#, true);
        assert_eq!(scanner.scan(), Token::String);
        assert_eq!(scanner.value(), "a\u{1F600}b");
        assert_eq!(scanner.scan(), Token::Eof);
    }

    #[test]
    fn comentario_sin_cerrar() {
        let mut scanner = Scanner::new("/* ñ", false);
        assert_eq!(scanner.scan(), Token::BlockComment);
        assert_eq!(scanner.error(), ScanError::UnexpectedEndOfComment);
        assert_eq!(scanner.scan(), Token::Eof);
    }
}
