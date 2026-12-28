//! Ordena por nombre las propiedades de un JSON, con sus comentarios. Tras darle formato, cada propiedad
//! ocupa lineas enteras: ordenar es mover lineas y arreglar las comas de los extremos.

use crate::format::{self, Options};
use crate::scanner::{Scanner, Token};
use crate::text::{line_starts, Text};
use std::cmp::Ordering;
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq)]
enum Container {
    Object,
    Array,
}

/// Una propiedad, o un elemento de una lista que tiene dentro algo que ordenar.
struct Entry {
    name: String,
    parent: Option<usize>,
    children: Vec<usize>,
    container: Option<Container>,
    first_line: usize,
    last_line: Option<usize>,
    /// La ultima de su objeto: linea y columna donde pondria la coma si dejara de serlo.
    comma_missing: Option<(usize, usize)>,
    /// Linea y columna de su coma.
    comma: Option<(usize, usize)>,
}

pub fn sort(text: &Text, mut options: Options) -> String {
    // Cada propiedad tiene que quedar en su linea.
    options.keep_lines = false;
    let formatted = format::apply(text.as_str(), &format::format(text, None, options));
    let Some(sorted) = Reader::read(&formatted).and_then(|entries| rearrange(&formatted, &entries))
    else {
        return formatted;
    };
    let sorted = Text::new(sorted);
    format::apply(sorted.as_str(), &format::format(&sorted, None, options))
}

struct Reader {
    entries: Vec<Entry>,
    /// Donde se anaden las propiedades, y la que se esta leyendo.
    tree: usize,
    current: usize,
    previous: usize,
    stack: Vec<Container>,
    /// Primera linea de la siguiente propiedad: justo detras de la anterior, con sus comentarios.
    first_line: usize,
}

impl Reader {
    fn add(&mut self, name: &str) {
        self.entries.push(Entry {
            name: name.to_string(),
            parent: Some(self.tree),
            children: Vec::new(),
            container: None,
            first_line: self.first_line,
            last_line: None,
            comma_missing: None,
            comma: None,
        });
        let new = self.entries.len() - 1;
        self.entries[self.tree].children.push(new);
        self.previous = self.current;
        self.current = new;
    }

    /// Se sale del objeto o lista que se acaba de cerrar.
    fn leave(&mut self) -> Option<()> {
        self.previous = self.current;
        self.current = self.entries[self.current].parent?;
        self.tree = self.current;
        Some(())
    }

    /// `None` si el texto esta tan roto que no se sabe que va con que.
    fn read(text: &str) -> Option<Vec<Entry>> {
        let lines = line_starts(text);
        let root = Entry {
            name: String::new(),
            parent: None,
            children: Vec::new(),
            container: None,
            first_line: 0,
            last_line: None,
            comma_missing: None,
            comma: None,
        };
        let mut this = Reader {
            entries: vec![root],
            tree: 0,
            current: 0,
            previous: 0,
            stack: Vec::new(),
            first_line: 0,
        };
        let mut root_started = false;
        let is_close =
            |token: Option<Token>| matches!(token, Some(Token::CloseBrace | Token::CloseBracket));
        // Las dos ultimas fichas que no son espacios ni comentarios, y donde acababa la ultima.
        let (mut last, mut second_last): (Option<Token>, Option<Token>) = (None, None);
        let mut last_at = (usize::MAX, 0);
        // Un comentario de varias lineas detras de una coma es de la propiedad de antes; detras de una
        // llave, de la llave.
        let (mut extend_previous, mut skip_comment) = (false, false);
        let mut scanner = Scanner::new(text, false);
        loop {
            let token = scanner.scan();
            if token == Token::Eof {
                return Some(this.entries);
            }
            let line = scanner.start_line();
            if !token.is_trivia() {
                if extend_previous && this.entries[this.current].last_line.is_none() {
                    let owner = if is_close(second_last) {
                        this.previous
                    } else {
                        this.current
                    };
                    this.entries[owner].last_line = Some(line.checked_sub(1)?);
                    this.first_line = line;
                    extend_previous = false;
                }
                if std::mem::take(&mut skip_comment) {
                    this.first_line = line;
                }
            }
            let line_start = *lines.get(line)? as usize;
            let inside = this.stack.last().copied();
            match token {
                Token::String
                    if matches!(last, None | Some(Token::OpenBrace))
                        || (last == Some(Token::Comma) && inside == Some(Container::Object)) =>
                {
                    this.add(scanner.value());
                }
                Token::OpenBrace | Token::OpenBracket => {
                    let container = if token == Token::OpenBrace {
                        Container::Object
                    } else {
                        Container::Array
                    };
                    if !std::mem::replace(&mut root_started, true) {
                        this.entries[0].first_line = line;
                    }
                    if inside == Some(Container::Array) {
                        this.add("");
                    }
                    this.tree = this.current;
                    this.stack.push(container);
                    this.entries[this.current].container = Some(container);
                    this.first_line = line + 1;
                }
                Token::CloseBracket => {
                    this.stack.pop();
                    if this.entries[this.current].last_line.is_none() && is_close(last) {
                        this.close_current(line, last_at)?;
                        this.leave()?;
                    }
                    this.first_line = line + 1;
                }
                Token::CloseBrace => {
                    this.stack.pop();
                    // Una coma de mas tras un objeto o una lista ya habia vuelto al de fuera.
                    let is_back = last == Some(Token::Comma) && this.current == this.tree;
                    if last != Some(Token::OpenBrace) && !is_back {
                        if this.entries[this.current].last_line.is_none() {
                            this.close_current(line, last_at)?;
                        }
                        this.leave()?;
                    }
                    this.first_line = line + 1;
                }
                Token::Comma => {
                    let ends_entry =
                        inside == Some(Container::Object) || (inside.is_some() && is_close(last));
                    let entry = &mut this.entries[this.current];
                    if entry.last_line.is_none() && ends_entry {
                        entry.last_line = Some(line);
                        entry.comma = Some((line, scanner.offset() - line_start));
                    }
                    if is_close(last) {
                        this.leave()?;
                    }
                    this.first_line = line + 1;
                }
                Token::BlockComment if last_at.0 == line => {
                    let ends_entry = inside == Some(Container::Object)
                        || (inside.is_some() && is_close(second_last));
                    if last == Some(Token::Comma) && ends_entry {
                        this.entries[this.current].last_line = None;
                        extend_previous = true;
                    }
                    if matches!(last, Some(Token::OpenBrace | Token::OpenBracket)) {
                        skip_comment = true;
                    }
                }
                _ => {}
            }
            if !token.is_trivia() {
                second_last = last.replace(token);
                last_at = (line, scanner.end().min(text.len()) - line_start);
            }
        }
    }

    fn close_current(&mut self, line: usize, last_at: (usize, usize)) -> Option<()> {
        let entry = &mut self.entries[self.current];
        entry.last_line = Some(line.checked_sub(1)?);
        entry.comma_missing = Some(last_at);
        Some(())
    }
}

/// Propiedades de un objeto, ya en orden, y la linea donde empiezan.
type Group = (usize, Vec<usize>);

fn rearrange(text: &str, entries: &[Entry]) -> Option<String> {
    let starts = line_starts(text);
    let ends = starts.iter().skip(1).copied().chain([text.len() as u32]);
    let source: Vec<&str> = starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| &text[start as usize..end as usize])
        .collect();
    let mut lines: Vec<String> = source.iter().map(|line| line.to_string()).collect();
    let mut pending: VecDeque<Group> = VecDeque::new();
    match entries[0].container {
        Some(Container::Object) => pending.extend(group(entries, 0, entries[0].first_line)),
        Some(Container::Array) => groups_in_array(entries, 0, entries[0].first_line, &mut pending),
        None => {}
    }
    while let Some((mut line, group_entries)) = pending.pop_front() {
        let last = group_entries.len() - 1;
        // Si entre dos propiedades sobra algo, el texto esta mal: moverlas perderia o repetiria lineas.
        let mut in_text = group_entries.clone();
        in_text.sort_by_key(|&id| entries[id].first_line);
        if in_text.windows(2).any(|pair| {
            entries[pair[0]].last_line.map(|line| line + 1) != Some(entries[pair[1]].first_line)
        }) {
            return None;
        }
        for (at, id) in group_entries.into_iter().enumerate() {
            let entry = &entries[id];
            let height = (entry.last_line? + 1).checked_sub(entry.first_line)?;
            for offset in 0..height {
                *lines.get_mut(line + offset)? = source.get(entry.first_line + offset)?.to_string();
            }
            let moved = |from: usize| Some(from.checked_sub(entry.first_line)? + line);
            if let (Some((from, column)), true) = (entry.comma_missing, at != last) {
                let target = lines.get_mut(moved(from)?)?;
                target
                    .is_char_boundary(column)
                    .then(|| target.insert(column, ','))?;
            } else if let (Some((from, column)), None, true) =
                (entry.comma, entry.comma_missing, at == last)
            {
                let target = lines.get_mut(moved(from)?)?;
                (target.as_bytes().get(column) == Some(&b',')).then(|| target.remove(column))?;
            }
            match entry.container {
                Some(Container::Object) => pending.extend(group(entries, id, line)),
                Some(Container::Array) => groups_in_array(entries, id, line, &mut pending),
                None => {}
            }
            line += height;
        }
    }
    Some(lines.concat())
}

/// `line` es donde ha quedado la primera linea del objeto.
fn group(entries: &[Entry], id: usize, line: usize) -> Option<Group> {
    let object = &entries[id];
    let first = object
        .children
        .iter()
        .map(|&child| entries[child].first_line)
        .min()?;
    let mut children = object.children.clone();
    children.sort_by(|&one, &other| compare(&entries[one].name, &entries[other].name));
    Some((line + first.saturating_sub(object.first_line), children))
}

/// Los objetos que hay dentro de una lista, a cualquier profundidad. La lista no cambia de orden.
fn groups_in_array(entries: &[Entry], id: usize, line: usize, pending: &mut VecDeque<Group>) {
    for &child in &entries[id].children {
        let line = line
            + entries[child]
                .first_line
                .saturating_sub(entries[id].first_line);
        match entries[child].container {
            Some(Container::Object) => pending.extend(group(entries, child, line)),
            Some(Container::Array) => groups_in_array(entries, child, line, pending),
            None => {}
        }
    }
}

/// Letra sin acento y acento, para las latinas mas usadas.
fn split_accent(ch: char) -> (char, u8) {
    const PLAIN: &[(&str, char)] = &[
        ("àáâãäåāăą", 'a'),
        ("çćĉċč", 'c'),
        ("ďđ", 'd'),
        ("èéêëēĕėęě", 'e'),
        ("ĝğġģ", 'g'),
        ("ìíîïĩīĭį", 'i'),
        ("ñńņň", 'n'),
        ("òóôõöøōŏő", 'o'),
        ("ŕŗř", 'r'),
        ("śŝşš", 's'),
        ("ţťŧ", 't'),
        ("ùúûüũūŭůűų", 'u'),
        ("ýÿŷ", 'y'),
        ("źżž", 'z'),
    ];
    if ch.is_ascii() {
        return (ch, 0);
    }
    let found = PLAIN.iter().find_map(|(accented, plain)| {
        Some((*plain, accented.chars().position(|other| other == ch)?))
    });
    found.map_or((ch, 0), |(plain, at)| (plain, at as u8 + 1))
}

/// Orden de un caracter como lo pondria un diccionario: signos, numeros y letras.
fn weight(ch: char) -> u32 {
    const SIGNS: &str = "\t\n\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    match SIGNS.find(ch) {
        Some(at) => at as u32,
        None if ch.is_ascii_digit() => 0x100 + ch as u32,
        None => 0x200 + ch as u32,
    }
}

/// Como `localeCompare`: primero las letras, luego los acentos y al final las mayusculas.
fn compare(one: &str, other: &str) -> Ordering {
    let letters = |text: &str| -> Vec<(char, u8)> {
        text.chars()
            .flat_map(char::to_lowercase)
            .map(split_accent)
            .collect()
    };
    let (first, second) = (letters(one), letters(other));
    let weights = |letters: &[(char, u8)]| {
        letters
            .iter()
            .map(|(ch, _)| weight(*ch))
            .collect::<Vec<_>>()
    };
    let accents = |letters: &[(char, u8)]| {
        letters
            .iter()
            .map(|(_, accent)| *accent)
            .collect::<Vec<_>>()
    };
    let capitals = |text: &str| text.chars().map(char::is_uppercase).collect::<Vec<_>>();
    weights(&first)
        .cmp(&weights(&second))
        .then_with(|| accents(&first).cmp(&accents(&second)))
        .then_with(|| capitals(one).cmp(&capitals(other)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(text: &str) -> String {
        sort(&Text::new(text.into()), Options::read(None))
    }

    #[test]
    fn ordena_con_comentarios_y_comas() {
        let text =
            "{\n\t// de b\n\t\"b\": 1, // tras b\n\t\"a\": {\n\t\t\"z\": 1,\n\t\t\"y\": [{\"d\": 1, \"c\": 2}]\n\t}\n}";
        let expected = "{\n\t\"a\": {\n\t\t\"y\": [\n\t\t\t{\n\t\t\t\t\"c\": 2,\n\t\t\t\t\"d\": 1\n\t\t\t}\n\t\t],\n\t\t\"z\": 1\n\t},\n\t// de b\n\t\"b\": 1 // tras b\n}";
        assert_eq!(sorted(text), expected);
    }

    #[test]
    fn orden_de_los_nombres() {
        let mut names = vec![
            "b", "B", "a10", "_x", "Ábaco", "abaco", "$id", "-c", "ñu", "nz", "10",
        ];
        names.sort_by(|one, other| compare(one, other));
        assert_eq!(
            names,
            ["_x", "-c", "$id", "10", "a10", "abaco", "Ábaco", "b", "B", "ñu", "nz"]
        );
    }

    #[test]
    fn un_texto_roto_no_se_pierde() {
        for text in ["", "]", "{\"a\": }", "}{", "[1, 2", "{\"b\":1,,\"a\":2}"] {
            let squeeze = |text: &str| -> Vec<char> {
                let mut chars: Vec<char> = text
                    .chars()
                    .filter(|ch| !ch.is_whitespace() && *ch != ',')
                    .collect();
                chars.sort_unstable();
                chars
            };
            assert_eq!(squeeze(&sorted(text)), squeeze(text), "{text}");
        }
    }
}
