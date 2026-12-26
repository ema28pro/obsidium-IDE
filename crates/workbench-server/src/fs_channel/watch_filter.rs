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
    pub(super) excludes: Vec<String>,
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

        if !rel.is_empty() && is_excluded(&rel, &ev_norm, &self.excludes) {
            return None;
        }

        Some(rel)
    }

    pub(super) fn excludes_direct_child(&self, child_name: &str) -> bool {
        if self.excludes.is_empty() {
            return false;
        }
        let ev_norm = if self.watched_norm == "/" || self.watched_norm.ends_with('/') {
            format!("{}{child_name}", self.watched_norm)
        } else {
            format!("{}/{child_name}", self.watched_norm)
        };
        is_excluded(child_name, &ev_norm, &self.excludes)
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

pub(super) fn is_excluded(rel_path: &str, full_norm: &str, excludes: &[String]) -> bool {
    if excludes.is_empty() {
        return false;
    }

    #[cfg(windows)]
    let (rel, full) = (rel_path.to_lowercase(), full_norm.to_lowercase());
    #[cfg(not(windows))]
    let (rel, full) = (rel_path.to_string(), full_norm.to_string());

    let rel_segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();

    for raw_pat in excludes {
        let mut pat = raw_pat.replace('\\', "/");
        #[cfg(windows)]
        {
            pat = pat.to_lowercase();
        }
        while pat.len() > 1 && pat.ends_with('/') {
            pat.pop();
        }
        if pat.is_empty() {
            continue;
        }

        // Patrón absoluto (empieza por '/' o letra de unidad 'c:/')
        let is_abs = pat.starts_with('/')
            || (pat.len() >= 2 && pat.as_bytes()[0].is_ascii_alphabetic() && pat.as_bytes()[1] == b':');
        if is_abs {
            let full_segs: Vec<&str> = full.split('/').filter(|s| !s.is_empty()).collect();
            let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
            if glob_match_segments(&pat_segs, &full_segs)
                || full.starts_with(&format!("{pat}/"))
                || full == pat
            {
                return true;
            }
            continue;
        }

        // Sin '/': nombre simple o glob de segmento (p. ej. "node_modules", "*.log")
        if !pat.contains('/') {
            let pat_chars: Vec<char> = pat.chars().collect();
            if rel_segs
                .iter()
                .any(|seg| glob_match_segment(&pat_chars, &seg.chars().collect::<Vec<_>>()))
            {
                return true;
            }
            continue;
        }

        // Patrón relativo con '/' (p. ej. "**/node_modules/**", "build/**", "**/a/b")
        let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
        if glob_match_segments(&pat_segs, &rel_segs) {
            return true;
        }
        // También excluir descendientes si el patrón coincide con un directorio prefijo
        // (p. ej. "**/ignored" debe excluir "ignored/file.txt").
        for prefix_len in 1..rel_segs.len() {
            if glob_match_segments(&pat_segs, &rel_segs[..prefix_len]) {
                return true;
            }
        }
    }

    false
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

fn glob_match_segments(pat: &[&str], txt: &[&str]) -> bool {
    let m = pat.len();
    let n = txt.len();
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;

    for i in 1..=m {
        if pat[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }

    for i in 1..=m {
        let p_seg = pat[i - 1];
        if p_seg == "**" {
            for j in 1..=n {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            }
        } else {
            let p_chars: Vec<char> = p_seg.chars().collect();
            for j in 1..=n {
                if dp[i - 1][j - 1] {
                    let t_chars: Vec<char> = txt[j - 1].chars().collect();
                    if glob_match_segment(&p_chars, &t_chars) {
                        dp[i][j] = true;
                    }
                }
            }
        }
    }

    dp[m][n]
}
