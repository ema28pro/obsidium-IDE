//! Puntuacion de Ctrl+P: el mismo orden que `fuzzyScorer.ts` de VS Code, porque aqui se decide que archivos entran en el tope.

use std::cmp::Reverse;
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR};

const PATH_IDENTITY: i64 = 1 << 18;
const LABEL_PREFIX: i64 = 1 << 17;
const LABEL: i64 = 1 << 16;

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_separator(c: char) -> bool {
    matches!(c, '/' | '\\')
}

struct Piece {
    text: Vec<char>,
    lower: Vec<char>,
    /// Entre comillas: sin letras salteadas.
    contiguous: bool,
}

impl Piece {
    fn new(original: &str) -> Self {
        let mut text: Vec<char> = original.chars().filter(|c| !matches!(c, '*' | '\u{2026}' | '"') && !c.is_whitespace()).collect();
        if text.len() > 1 && text.last() == Some(&'#') {
            text.pop();
        }
        Self { lower: text.iter().copied().map(lower).collect(), text, contiguous: original.starts_with('"') && original.ends_with('"') }
    }
}

pub struct Query {
    path: String,
    whole: Vec<char>,
    pieces: Vec<Piece>,
}

/// Primera letra encontrada y final de la ultima.
type Span = (usize, usize);

#[derive(Default)]
struct Score {
    value: i64,
    label: Option<Span>,
    description: Option<Span>,
}

/// De mejor a peor. El orden de los campos es el de los desempates de VS Code.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank<'a> {
    value: Reverse<i64>,
    match_length: usize,
    label_length: usize,
    outside_label: bool,
    distance: usize,
    length: usize,
    name: String,
    pub path: &'a str,
}

impl Query {
    pub fn new(original: &str) -> Self {
        let path = original.replace(is_separator, MAIN_SEPARATOR_STR);
        let whole = Piece::new(&path);
        let mut pieces: Vec<Piece> = path.split(' ').map(Piece::new).filter(|piece| !piece.text.is_empty()).collect();
        let lower = whole.lower.clone();
        if pieces.len() < 2 {
            pieces = vec![whole];
        }
        Self { path, whole: lower, pieces }
    }

    /// Si contiene todas las letras en orden. Una busqueda vacia los admite todos.
    pub fn matches(&self, path: &str) -> bool {
        let mut letters = path.chars().map(lower);
        self.whole.iter().all(|wanted| letters.any(|letter| letter == *wanted))
    }

    pub fn rank<'a>(&self, path: &'a str) -> Rank<'a> {
        let (description, label) = path.rsplit_once(MAIN_SEPARATOR).unwrap_or((".", path));
        let label: Vec<char> = label.chars().collect();
        let description: Vec<char> = description.chars().collect();
        let score = self.score(path, &label, &description);
        let length = |span: Span| span.1 - span.0;
        let in_label = score.value > LABEL;
        let distance = match (score.label, score.description) {
            (Some(label), Some(found)) => label.1 + description.len() - found.0,
            (label, found) => label.or(found).map_or(0, length),
        };
        Rank {
            value: Reverse(score.value),
            match_length: if in_label && score.value < LABEL_PREFIX { score.label.map_or(usize::MAX, length) } else { 0 },
            label_length: if in_label { label.len() } else { 0 },
            outside_label: score.label.is_none(),
            distance,
            length: label.len() + description.len(),
            name: label.iter().copied().map(lower).collect(),
            path,
        }
    }

    fn score(&self, path: &str, label: &[char], description: &[char]) -> Score {
        if self.whole.is_empty() {
            return Score::default();
        }
        if path.chars().map(lower).eq(self.path.chars().map(lower)) {
            return Score { value: PATH_IDENTITY, label: Some((0, label.len())), description: Some((0, description.len())) };
        }
        let prefer_label = !self.path.contains(MAIN_SEPARATOR);
        let join = |a: Option<Span>, b: Option<Span>| match (a, b) {
            (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
            _ => a.or(b),
        };
        let mut total = Score::default();
        for piece in &self.pieces {
            let score = piece.score(label, description, prefer_label);
            if score.value == 0 {
                return Score::default();
            }
            total = Score {
                value: total.value + score.value,
                label: join(total.label, score.label),
                description: join(total.description, score.description),
            };
        }
        total
    }
}

impl Piece {
    fn score(&self, label: &[char], description: &[char], prefer_label: bool) -> Score {
        let span = |positions: &[usize]| Some((*positions.first()?, positions.last()? + 1));
        if prefer_label && let Some((score, positions)) = self.fuzzy(label) {
            let prefix = label.len() >= self.lower.len() && label.iter().zip(&self.lower).all(|(a, b)| lower(*a) == *b);
            let boost = (self.text.len() as f64 / label.len() as f64 * 100.0).round() as i64;
            return Score {
                value: score + if prefix { LABEL_PREFIX + boost } else { LABEL },
                label: if prefix { Some((0, self.text.len())) } else { span(&positions) },
                description: None,
            };
        }
        let start = description.len() + 1;
        let path: Vec<char> = description.iter().copied().chain([MAIN_SEPARATOR]).chain(label.iter().copied()).collect();
        let Some((value, positions)) = self.fuzzy(&path) else { return Score::default() };
        let (outside, inside) = positions.split_at(positions.partition_point(|position| *position < start));
        Score { value, label: span(inside).map(|(from, to)| (from - start, to - start)), description: span(outside) }
    }

    /// Matriz letra buscada por letra del texto: puntos acumulados y largo de la racha.
    fn fuzzy(&self, target: &[char]) -> Option<(i64, Vec<usize>)> {
        let width = target.len();
        if width < self.text.len() {
            return None;
        }
        let target_lower: Vec<char> = target.iter().copied().map(lower).collect();
        let equal = |a: char, b: char| a == b || is_separator(a) && is_separator(b);
        let mut scores = vec![0i64; self.text.len() * width];
        let mut runs = vec![0usize; scores.len()];
        for (row, (&letter, &letter_lower)) in self.text.iter().zip(&self.lower).enumerate() {
            for column in 0..width {
                let at = row * width + column;
                let left = if column > 0 { scores[at - 1] } else { 0 };
                scores[at] = left;
                if !equal(letter_lower, target_lower[column]) {
                    continue;
                }
                let (diagonal, run) = if row > 0 && column > 0 { (scores[at - width - 1], runs[at - width - 1]) } else { (0, 0) };
                if row > 0 && diagonal == 0 {
                    continue;
                }
                let score = diagonal + letter_score(letter, target, column, run);
                if score >= left && (!self.contiguous || row > 0 || target_lower[column..].starts_with(&self.lower)) {
                    scores[at] = score;
                    runs[at] = run + 1;
                }
            }
        }
        let value = *scores.last()?;
        let mut positions = Vec::with_capacity(self.text.len());
        let (mut row, mut column) = (self.text.len(), width);
        while row > 0 && column > 0 {
            column -= 1;
            if runs[(row - 1) * width + column] > 0 {
                positions.push(column);
                row -= 1;
            }
        }
        positions.reverse();
        (value > 0).then_some((value, positions))
    }
}

fn letter_score(letter: char, target: &[char], at: usize, run: usize) -> i64 {
    let run_bonus = run.min(3) * 6 + run.saturating_sub(3) * 3;
    let same_case = usize::from(letter == target[at]);
    let place = match at.checked_sub(1).map(|before| target[before]) {
        None => 8,
        Some('/' | '\\') => 5,
        Some('_' | '-' | '.' | ' ' | '\'' | '"' | ':') => 4,
        Some(_) if target[at].is_ascii_uppercase() && run == 0 => 2,
        Some(_) => 0,
    };
    (1 + run_bonus + same_case + place) as i64
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// El orden esperado lo da `fuzzyScorer.ts` de VS Code 1.151 con estos mismos archivos.
    #[test]
    fn ordena_como_vs_code() {
        let expected: Vec<(String, Vec<String>)> = serde_json::from_str(include_str!("score_tests.json")).unwrap();
        assert!(expected.len() > 10);
        let files = &expected[0].1;
        // La primera es la lista de archivos.
        for (pattern, order) in &expected[1..] {
            let query = Query::new(pattern);
            let mut found: Vec<Rank> = files.iter().filter(|path| query.matches(path)).map(|path| query.rank(path)).collect();
            found.sort();
            assert_eq!(&found.iter().map(|rank| rank.path).collect::<Vec<_>>(), order, "{pattern}");
        }
    }
}
