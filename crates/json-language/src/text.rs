//! Texto de un documento y la traduccion entre bytes y las posiciones del protocolo,
//! que cuentan lineas y unidades de UTF-16.

use crate::value::Val;
use std::cell::OnceCell;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

impl Position {
    pub fn json(self) -> Val {
        Val::from([
            ("line", Val::from(self.line)),
            ("character", Val::from(self.character)),
        ])
    }

    /// Lo que no sea una posicion cuenta como el principio.
    pub fn read(value: &Val) -> Position {
        let number = |key: &str| {
            value
                .as_obj()
                .and_then(|position| position.num(key))
                .unwrap_or(0.0) as usize
        };
        Position {
            line: number("line"),
            character: number("character"),
        }
    }
}

impl Range {
    pub fn json(self) -> Val {
        Val::from([("start", self.start.json()), ("end", self.end.json())])
    }

    pub fn read(value: &Val) -> Range {
        let position = |key: &str| {
            value
                .get(key)
                .map(|position| Position::read(&position))
                .unwrap_or_default()
        };
        Range {
            start: position("start"),
            end: position("end"),
        }
    }
}

/// Cada cuantos bytes se apunta cuantas unidades de UTF-16 van.
const STEP: usize = 1024;

struct Index {
    lines: Vec<u32>,
    /// Vacio si el texto es ASCII: ahi bytes y unidades son lo mismo.
    units: Vec<u32>,
}

pub struct Text {
    text: String,
    index: OnceCell<Index>,
}

fn is_eol(byte: u8) -> bool {
    byte == b'\n' || byte == b'\r'
}

/// Unidades de UTF-16 que ocupan esos bytes: una por caracter, dos si pasa de U+FFFF.
fn count_units(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .map(|&byte| usize::from(byte & 0xC0 != 0x80) + usize::from(byte >= 0xF0))
        .sum()
}

pub fn line_starts(text: &str) -> Vec<u32> {
    let bytes = text.as_bytes();
    let mut lines = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        i += 1;
        if is_eol(byte) {
            if byte == b'\r' && bytes.get(i) == Some(&b'\n') {
                i += 1;
            }
            lines.push(i as u32);
        }
    }
    lines
}

impl Text {
    pub fn new(text: String) -> Self {
        Text {
            text,
            index: OnceCell::new(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            let mut units = Vec::new();
            if !self.text.is_ascii() {
                let mut total = 0;
                units.push(0);
                for chunk in self.text.as_bytes().chunks(STEP) {
                    total += count_units(chunk);
                    units.push(total as u32);
                }
            }
            Index {
                lines: line_starts(&self.text),
                units,
            }
        })
    }

    pub fn line_count(&self) -> usize {
        self.index().lines.len()
    }

    /// Unidades de UTF-16 desde el principio del texto hasta ese byte.
    pub fn units_at(&self, offset: usize) -> usize {
        let units = &self.index().units;
        if units.is_empty() {
            return offset;
        }
        let step = offset / STEP;
        units[step] as usize + count_units(&self.text.as_bytes()[step * STEP..offset])
    }

    fn byte_at_units(&self, target: usize) -> usize {
        let units = &self.index().units;
        if units.is_empty() {
            return target;
        }
        let step = units
            .partition_point(|&count| count as usize <= target)
            .saturating_sub(1);
        let mut count = units[step] as usize;
        let bytes = self.text.as_bytes();
        let mut offset = step * STEP;
        // El trozo puede empezar a mitad de un caracter ya contado.
        while offset < bytes.len() && !self.text.is_char_boundary(offset) {
            offset += 1;
        }
        while offset < bytes.len() && count < target {
            let width = self.text[offset..].chars().next().map_or(1, char::len_utf8);
            count += if width == 4 { 2 } else { 1 };
            offset += width;
        }
        offset
    }

    fn before_eol(&self, mut offset: usize, line_start: usize) -> usize {
        let bytes = self.text.as_bytes();
        while offset > line_start && is_eol(bytes[offset - 1]) {
            offset -= 1;
        }
        offset
    }

    pub fn position_at(&self, offset: usize) -> Position {
        let offset = offset.min(self.text.len());
        let lines = &self.index().lines;
        let line = lines.partition_point(|&start| start as usize <= offset) - 1;
        let start = lines[line] as usize;
        let offset = self.before_eol(offset, start);
        Position {
            line,
            character: self.units_at(offset) - self.units_at(start),
        }
    }

    pub fn offset_at(&self, position: Position) -> usize {
        let lines = &self.index().lines;
        let Some(&start) = lines.get(position.line) else {
            return self.text.len();
        };
        let start = start as usize;
        if position.character == 0 {
            return start;
        }
        let next = lines
            .get(position.line + 1)
            .map_or(self.text.len(), |&next| next as usize);
        let offset = self
            .byte_at_units(self.units_at(start).saturating_add(position.character))
            .min(next);
        self.before_eol(offset, start)
    }

    pub fn range(&self, start: usize, end: usize) -> Range {
        Range {
            start: self.position_at(start),
            end: self.position_at(end),
        }
    }

    pub fn full_range(&self) -> Range {
        Range {
            start: Position::default(),
            end: self.position_at(self.text.len()),
        }
    }

    /// El texto con un trozo cambiado.
    pub fn replaced(&self, range: Range, text: &str) -> String {
        let (start, end) = (self.offset_at(range.start), self.offset_at(range.end));
        let (start, end) = (start.min(end), start.max(end));
        let mut result = String::with_capacity(self.text.len() + text.len());
        result.push_str(&self.text[..start]);
        result.push_str(text);
        result.push_str(&self.text[end..]);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posiciones_ida_y_vuelta() {
        let line = "ñandú \u{1F600} fin";
        let text = Text::new(format!("{}\r\n{line}\n", format!("{line}\n").repeat(200)));
        for (offset, _) in text.as_str().char_indices() {
            let position = text.position_at(offset);
            let back = text.offset_at(position);
            assert_eq!(text.position_at(back), position);
            assert!(back == offset || is_eol(text.as_str().as_bytes()[back]));
        }
        assert_eq!(
            text.position_at(line.len()),
            Position {
                line: 0,
                character: 12
            }
        );
        assert_eq!(
            text.offset_at(Position {
                line: 9999,
                character: 0
            }),
            text.as_str().len()
        );
        assert_eq!(
            text.offset_at(Position {
                line: 0,
                character: 9999
            }),
            line.len()
        );
    }
}
