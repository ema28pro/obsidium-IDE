//! `search` — búsqueda full-text sobre el vault usando los mismos motores
//! de ripgrep (`grep-regex` + `grep-searcher`) y respetando `.gitignore`
//! vía la crate `ignore`.

use grep_regex::RegexMatcherBuilder;
use grep_searcher::{Searcher, SearcherBuilder, Sink, SinkMatch};
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub path: String,
    pub line: u64,
    pub text: String,
}

struct Collector {
    path: String,
    limit: usize,
    matches: Vec<SearchMatch>,
}

impl Sink for Collector {
    type Error = std::io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        if self.matches.len() >= self.limit {
            return Ok(false);
        }
        let line = mat.line_number().unwrap_or(0);
        let raw = String::from_utf8_lossy(mat.bytes());
        let text = raw.trim_end_matches(['\r', '\n']);
        let text: String = text.chars().take(240).collect();
        self.matches.push(SearchMatch {
            path: self.path.clone(),
            line,
            text,
        });
        Ok(true)
    }
}

fn normalize_rel(p: &str) -> String {
    p.replace('\\', "/")
}

/// Busca `query` en los archivos de texto del vault.
/// Si la consulta no es una regex válida, se busca como texto literal.
pub fn search_vault(
    root: &Path,
    query: &str,
    case_sensitive: bool,
    max_results: usize,
) -> Result<Vec<SearchMatch>, String> {
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!case_sensitive)
        .build(query)
        .or_else(|_| {
            RegexMatcherBuilder::new()
                .case_insensitive(!case_sensitive)
                .build(&regex::escape(query))
        })
        .map_err(|e| e.to_string())?;

    let mut searcher = SearcherBuilder::new().line_number(true).build();
    let total = Arc::new(AtomicUsize::new(0));
    let mut results: Vec<SearchMatch> = Vec::new();

    let walker = ignore::WalkBuilder::new(root).build();
    for entry in walker.filter_map(|e| e.ok()) {
        if total.load(Ordering::Relaxed) >= max_results {
            break;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "md" | "markdown" | "txt") {
            continue;
        }
        let rel_full = match path.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let rel = normalize_rel(&rel_full.to_string_lossy());
        let remaining = max_results - total.load(Ordering::Relaxed);
        let mut collector = Collector {
            path: rel,
            limit: remaining,
            matches: Vec::new(),
        };
        let _ = searcher.search_path(&matcher, path, &mut collector);
        let found = collector.matches.len();
        total.fetch_add(found, Ordering::Relaxed);
        results.extend(collector.matches);
    }

    Ok(results)
}
