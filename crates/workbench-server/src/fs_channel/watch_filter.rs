//! Que cambios interesan a cada peticion.

use super::*;

const FILE_CHANGE_FILTER_UPDATED: u32 = 1 << 1;
pub(super) const FILE_CHANGE_FILTER_ADDED: u32 = 1 << 2;
const FILE_CHANGE_FILTER_DELETED: u32 = 1 << 3;

pub(super) fn accepts_change_type(event_filter: Option<u32>, change_type: i32) -> bool {
    let Some(mask) = event_filter else {
        return true;
    };
    let bit = match change_type {
        FILE_CHANGE_UPDATED => FILE_CHANGE_FILTER_UPDATED,
        FILE_CHANGE_ADDED => FILE_CHANGE_FILTER_ADDED,
        FILE_CHANGE_DELETED => FILE_CHANGE_FILTER_DELETED,
        _ => return true,
    };
    (mask & bit) != 0
}

#[derive(Clone)]
pub(super) struct WatchFilterConfig {
    pub(super) watched_norm: String,
    pub(super) watched_is_dir: bool,
    pub(super) recursive: bool,
    pub(super) excludes: Excludes,
    pub(super) correlation_id: Option<i64>,
    pub(super) event_filter: Option<u32>,
}

impl WatchFilterConfig {
    pub(super) fn matches_and_rel(&self, event_path: &Path) -> Option<String> {
        let ev_norm = normalize_path_for_comparison(event_path);
        let rel = strip_watched_prefix(&self.watched_norm, &ev_norm)?;

        if !self.recursive {
            if self.watched_is_dir {
                // Solo el directorio mismo o hijos directos.
                if rel.contains('/') {
                    return None;
                }
            } else {
                // Archivo individual: solo el propio archivo.
                if !rel.is_empty() {
                    return None;
                }
            }
        }

        if !rel.is_empty() && self.excludes.matches(&rel, &ev_norm) {
            return None;
        }

        Some(rel)
    }

    pub(super) fn excludes_direct_child(&self, child_name: &str) -> bool {
        let ev_norm = if self.watched_norm == "/" || self.watched_norm.ends_with('/') {
            format!("{}{child_name}", self.watched_norm)
        } else {
            format!("{}/{child_name}", self.watched_norm)
        };
        self.excludes.matches(child_name, &ev_norm)
    }

    pub(super) fn accepts_change_type(&self, change_type: i32) -> bool {
        accepts_change_type(self.event_filter, change_type)
    }
}

fn strip_watched_prefix(watched_norm: &str, event_norm: &str) -> Option<String> {
    #[cfg(windows)]
    let (w_cmp, e_cmp) = (watched_norm.to_lowercase(), event_norm.to_lowercase());
    #[cfg(not(windows))]
    let (w_cmp, e_cmp) = (watched_norm.to_string(), event_norm.to_string());

    if e_cmp == w_cmp {
        return Some(String::new());
    }

    if w_cmp == "/" {
        return e_cmp
            .strip_prefix('/')
            .map(|_| event_norm[1..].to_string());
    }

    if w_cmp.ends_with('/') {
        if e_cmp.starts_with(&w_cmp) {
            return Some(event_norm[watched_norm.len()..].to_string());
        }
        return None;
    }

    if e_cmp.starts_with(&w_cmp) && e_cmp.as_bytes().get(w_cmp.len()) == Some(&b'/') {
        return Some(event_norm[watched_norm.len() + 1..].to_string());
    }

    None
}

/// Patrones ya troceados: se comparan con cada cambio del disco, y un `npm install` son miles.
#[derive(Clone)]
pub(super) struct Excludes(Arc<[Exclude]>);

enum Exclude {
    /// Ruta completa, con todo lo que haya debajo.
    Absolute(String, Vec<Segment>),
    /// Sin '/': cualquier carpeta o archivo con ese nombre (p. ej. "node_modules", "*.log").
    Name(Vec<char>),
    /// Con '/' (p. ej. "**/node_modules/**", "build/**", "**/a/b").
    Relative(Vec<Segment>),
}

enum Segment {
    /// `**`
    Any,
    Glob(Vec<char>),
}

fn same_case(text: &str) -> String {
    if cfg!(windows) { text.to_lowercase() } else { text.to_owned() }
}

fn segments(path: &str) -> impl Iterator<Item = Vec<char>> {
    path.split('/').filter(|segment| !segment.is_empty()).map(|segment| segment.chars().collect())
}

impl Excludes {
    pub(super) fn new<'a>(patterns: impl IntoIterator<Item = &'a str>) -> Self {
        Self(patterns.into_iter().filter_map(Exclude::new).collect())
    }

    pub(super) fn matches(&self, rel_path: &str, full_norm: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let full = same_case(full_norm);
        let rel: Vec<Vec<char>> = segments(&same_case(rel_path)).collect();
        self.0.iter().any(|exclude| match exclude {
            Exclude::Absolute(path, pattern) => {
                full.strip_prefix(path.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    || glob_match_segments(pattern, &segments(&full).collect::<Vec<_>>(), false)
            }
            Exclude::Name(pattern) => rel.iter().any(|segment| glob_match_segment(pattern, segment)),
            // "**/ignored" tambien excluye "ignored/file.txt".
            Exclude::Relative(pattern) => glob_match_segments(pattern, &rel, true),
        })
    }
}

impl Exclude {
    fn new(raw: &str) -> Option<Self> {
        let mut pattern = same_case(&raw.replace('\\', "/"));
        while pattern.len() > 1 && pattern.ends_with('/') {
            pattern.pop();
        }
        if pattern.is_empty() {
            return None;
        }
        let pieces = || segments(&pattern).map(|segment| if segment == ['*', '*'] { Segment::Any } else { Segment::Glob(segment) }).collect();
        let drive = matches!(pattern.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        Some(if pattern.starts_with('/') || drive {
            Self::Absolute(pattern.clone(), pieces())
        } else if pattern.contains('/') {
            Self::Relative(pieces())
        } else {
            Self::Name(pattern.chars().collect())
        })
    }
}

fn glob_match_segment(pat: &[char], txt: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_p: Option<usize> = None;
    let mut star_t: usize = 0;

    while t < txt.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == txt[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star_p = Some(p);
            p += 1;
            star_t = t;
        } else if let Some(sp) = star_p {
            p = sp + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }

    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }

    p == pat.len()
}

/// Con `below` basta con que el patron coincida con una carpeta de las de arriba.
fn glob_match_segments(pattern: &[Segment], path: &[Vec<char>], below: bool) -> bool {
    // `row[n]`: lo que va de patron coincide con los `n` primeros trozos de la ruta.
    let mut row = vec![false; path.len() + 1];
    row[0] = true;
    for segment in pattern {
        match segment {
            Segment::Any => {
                for n in 1..row.len() {
                    row[n] = row[n] || row[n - 1];
                }
            }
            Segment::Glob(glob) => {
                for n in (1..row.len()).rev() {
                    row[n] = row[n - 1] && glob_match_segment(glob, &path[n - 1]);
                }
                row[0] = false;
            }
        }
    }
    row[path.len()] || below && row[1..].contains(&true)
}
