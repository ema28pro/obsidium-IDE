//! `vault` — corazón de las funciones estilo Obsidian.
//!
//! Escanea una carpeta (vault), extrae encabezados, wikilinks `[[...]]`,
//! enlaces Markdown, resuelve objetivos a rutas reales, construye el mapa
//! de backlinks y el grafo del vault.

use ignore::WalkBuilder;
use regex::{Captures, Regex};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Modelo de datos
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub line: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    /// Ruta relativa al vault, con `/` como separador.
    pub path: String,
    pub name: String,
    pub stem: String,
    pub is_md: bool,
    pub headings: Vec<Heading>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkEntry {
    pub from: String,
    /// Texto crudo del objetivo: `[[destino]]`, `[[destino#sección]]` o `(ruta.md)`.
    pub target: String,
    /// Ruta resuelta dentro del vault, si existe.
    pub resolved: Option<String>,
    pub anchor: Option<String>,
    /// `"wiki"`, `"embed"` o `"md"`.
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BacklinkEntry {
    pub source: String,
    pub context: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub degree: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

/// Índice completo del vault.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub files: Vec<FileInfo>,
    pub links: Vec<LinkEntry>,
    /// Ruta destino -> orígenes con contexto.
    pub backlinks: HashMap<String, Vec<BacklinkEntry>>,
    pub graph: Graph,
    /// Mapas de resolución (no se serializan al frontend).
    #[serde(skip)]
    pub stems: HashMap<String, String>,
    #[serde(skip)]
    pub names: HashMap<String, String>,
    #[serde(skip)]
    pub paths_lower: HashMap<String, String>,
}

// ---------------------------------------------------------------------------
// Regex (compiladas una sola vez)
// ---------------------------------------------------------------------------

fn heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(#{1,6})\s+(.+?)\s*#*\s*$").unwrap())
}

fn wiki_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?P<embed>!?)\[\[(?P<target>[^\[\]|#]+?)(?:#(?P<anchor>[^\[\]|]+?))?(?:\|(?P<label>[^\[\]]+?))?\]\]",
        )
        .unwrap()
    })
}

fn md_link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[(?P<label>[^\]\[]*)\]\((?P<target>[^)\s]+\.md)\)").unwrap())
}

fn md_image_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"!\[(?P<label>[^\]\[]*)\]\((?P<target>[^)\s]+)\)").unwrap())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn normalize_rel(p: &str) -> String {
    p.replace('\\', "/")
}

fn norm_key(p: &str) -> String {
    normalize_rel(p).to_lowercase()
}

fn extract_headings(content: &str) -> Vec<Heading> {
    let re = heading_re();
    content
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let caps = re.captures(line)?;
            Some(Heading {
                level: caps[1].len() as u8,
                text: caps[2].trim().to_string(),
                line: (i + 1) as u32,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Construcción del índice
// ---------------------------------------------------------------------------

/// Escanea el vault y construye el índice completo (archivos, enlaces,
/// backlinks, grafo). Diseñado para vaults de cientos/miles de notas.
pub fn build_index(root: &Path) -> std::io::Result<Index> {
    let mut files: Vec<FileInfo> = Vec::new();
    let mut contents: HashMap<String, String> = HashMap::new();

    let walker = WalkBuilder::new(root).build();
    for entry in walker.filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let rel_full = match path.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };
        // Saltamos carpetas/archivos ocultos (.obsidian, .git, ...)
        if rel_full
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        {
            continue;
        }

        let rel = normalize_rel(&rel_full.to_string_lossy());
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let is_md = ext == "md" || ext == "markdown";
        let stem = name
            .rsplit_once('.')
            .map(|(s, _)| s.to_string())
            .unwrap_or_else(|| name.clone());

        if is_md {
            let data = std::fs::read(path)?;
            let content = String::from_utf8_lossy(&data).to_string();
            files.push(FileInfo {
                path: rel.clone(),
                name: name.clone(),
                stem: stem.clone(),
                is_md,
                headings: extract_headings(&content),
            });
            contents.insert(rel.clone(), content);
        } else {
            files.push(FileInfo {
                path: rel.clone(),
                name,
                stem,
                is_md,
                headings: Vec::new(),
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    // Mapas de resolución
    let mut stems: HashMap<String, String> = HashMap::new();
    let mut names: HashMap<String, String> = HashMap::new();
    let mut paths_lower: HashMap<String, String> = HashMap::new();
    for f in &files {
        if f.is_md {
            stems.entry(f.stem.to_lowercase()).or_insert_with(|| f.path.clone());
        }
        names
            .entry(f.name.to_lowercase())
            .or_insert_with(|| f.path.clone());
        paths_lower
            .entry(norm_key(&f.path))
            .or_insert_with(|| f.path.clone());
    }

    // Enlaces
    let mut links: Vec<LinkEntry> = Vec::new();
    for (from, content) in &contents {
        for caps in wiki_re().captures_iter(content) {
            let embed = caps.name("embed").is_some_and(|m| m.as_str() == "!");
            let target = caps["target"].trim().to_string();
            if target.is_empty() {
                continue;
            }
            let anchor = caps.name("anchor").map(|m| m.as_str().to_string());
            let resolved = resolve_wiki(&stems, &names, &paths_lower, &target);
            links.push(LinkEntry {
                from: from.clone(),
                target,
                resolved,
                anchor,
                kind: if embed { "embed" } else { "wiki" }.into(),
            });
        }
        for caps in md_link_re().captures_iter(content) {
            let target = caps["target"].to_string();
            let resolved = resolve_md(&paths_lower, from, &target);
            links.push(LinkEntry {
                from: from.clone(),
                target,
                resolved,
                anchor: None,
                kind: "md".into(),
            });
        }
    }

    // Backlinks: desactivados por decisión de alcance (el grafo se alimenta
    // del mapa de links; el mapa de orígenes ya no se calcula).
    let backlinks: HashMap<String, Vec<BacklinkEntry>> = HashMap::new();

    // Grafo (solo notas .md)
    let mut edge_set: HashSet<(String, String)> = HashSet::new();
    for link in &links {
        if let Some(to) = &link.resolved {
            if contents.contains_key(to) && to != &link.from {
                edge_set.insert((link.from.clone(), to.clone()));
            }
        }
    }
    let mut degrees: HashMap<&str, u32> = HashMap::new();
    for (a, b) in &edge_set {
        *degrees.entry(a.as_str()).or_default() += 1;
        *degrees.entry(b.as_str()).or_default() += 1;
    }
    let nodes = files
        .iter()
        .filter(|f| contents.contains_key(&f.path))
        .map(|f| GraphNode {
            id: f.path.clone(),
            label: f.stem.clone(),
            degree: degrees.get(f.path.as_str()).copied().unwrap_or(0),
        })
        .collect();
    let edges = edge_set
        .into_iter()
        .map(|(source, target)| GraphEdge { source, target })
        .collect();

    Ok(Index {
        files,
        links,
        backlinks,
        graph: Graph { nodes, edges },
        stems,
        names,
        paths_lower,
    })
}

// ---------------------------------------------------------------------------
// Resolución de enlaces
// ---------------------------------------------------------------------------

impl Index {
    /// Resuelve un wikilink: por nombre de nota, por nombre de archivo, por
    /// ruta o por sufijo de ruta.
    pub fn resolve_wiki(&self, target: &str) -> Option<String> {
        resolve_wiki(&self.stems, &self.names, &self.paths_lower, target)
    }

    /// Resuelve un enlace Markdown relativo a la nota origen.
    pub fn resolve_md(&self, from: &str, target: &str) -> Option<String> {
        resolve_md(&self.paths_lower, from, target)
    }
}

pub fn resolve_wiki(
    stems: &HashMap<String, String>,
    names: &HashMap<String, String>,
    paths: &HashMap<String, String>,
    target: &str,
) -> Option<String> {
    let t = target.trim().replace('\\', "/");
    if t.is_empty() {
        return None;
    }
    // 1) Por nombre de nota (con o sin .md)
    let base = t.strip_suffix(".md").unwrap_or(&t).to_lowercase();
    if let Some(p) = stems.get(&base) {
        return Some(p.clone());
    }
    // 2) Por nombre de archivo completo (imágenes, PDFs, ...)
    let tl = t.to_lowercase();
    if let Some(p) = names.get(&tl) {
        return Some(p.clone());
    }
    // 3) Por ruta relativa al vault
    let t2 = t.trim_start_matches("./").trim_start_matches('/').to_lowercase();
    if let Some(p) = paths.get(&t2) {
        return Some(p.clone());
    }
    // 4) Por sufijo de ruta (estilo Obsidian: "sub/nota")
    if t2.contains('/') {
        let suffix = format!("/{t2}");
        // La ruta mas corta y, a igualdad, la primera por orden: un HashMap no tiene orden fijo.
        return paths
            .iter()
            .filter(|(k, _)| k.ends_with(&suffix))
            .min_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
            .map(|(_, v)| v.clone());
    }
    None
}

pub fn resolve_md(
    paths: &HashMap<String, String>,
    from: &str,
    target: &str,
) -> Option<String> {
    let t = target.replace('\\', "/");
    let combined = if t.starts_with('/') {
        t.trim_start_matches('/').to_string()
    } else {
        let dir = from.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let joined = if dir.is_empty() {
            t.clone()
        } else {
            format!("{dir}/{t}")
        };
        let mut parts: Vec<&str> = Vec::new();
        for seg in joined.split('/') {
            match seg {
                "." => {}
                ".." => {
                    parts.pop();
                }
                s => parts.push(s),
            }
        }
        parts.join("/")
    };
    paths.get(&combined.to_lowercase()).cloned()
}

// ---------------------------------------------------------------------------
// Preprocesado para la vista previa Markdown
// ---------------------------------------------------------------------------

fn html_attribute(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn is_image(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp", ".avif"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Prepara el contenido para la vista previa:
///
/// 1. Imágenes Markdown `![alt](ruta.png)`: si la imagen resuelve dentro del
///    vault (relativa a la nota), se emite `<img data-embed>`; si no, se deja
///    intacta.
/// 2. Enlaces Markdown a notas `[texto](ruta.md)`: se convierten a
///    `rusteditor://open?target=…` para navegar con un clic.
/// 3. Incrustaciones de imágenes `![[foto.png]]`: se emiten como `<img data-embed>`
///    (los wikilinks de nota `[[X]]` NO se convierten: quedan como texto).
pub fn preprocess_links(
    content: &str,
    from: &str,
    resolve_wiki: &dyn Fn(&str) -> Option<String>,
    resolve_md: &dyn Fn(&str, &str) -> Option<String>,
) -> String {
    // 1) Imágenes Markdown
    let after_md_img = md_image_re()
        .replace_all(content, |caps: &Captures| {
            let label = &caps["label"];
            let target = &caps["target"];
            if let Some(r) = resolve_md(from, target).filter(|r| is_image(r)) {
                let enc = urlencoding::encode(&r);
                let alt = html_attribute(label);
                return format!(r#"<img data-embed="{enc}" alt="{alt}" />"#);
            }
            caps[0].to_string() // fuera del vault: se deja como está
        })
        .to_string();

    // 2) Enlaces Markdown a notas
    let after_md_link = md_link_re()
        .replace_all(&after_md_img, |caps: &Captures| {
            let label = &caps["label"];
            let target = &caps["target"];
            let resolved = resolve_md(from, target);
            let enc = urlencoding::encode(resolved.as_deref().unwrap_or(target));
            let missing = if resolved.is_some() { "" } else { "&missing=1" };
            format!("[{label}](rusteditor://open?target={enc}{missing})")
        })
        .to_string();

    // 3) Solo incrustaciones de imagen `![[foto.png]]`; los wikilinks de nota
    //    se dejan como texto plano (decisión de alcance).
    wiki_re()
        .replace_all(&after_md_link, |caps: &Captures| {
            let embed = caps.name("embed").is_some_and(|m| m.as_str() == "!");
            if !embed {
                return caps[0].to_string();
            }
            let target = caps["target"].trim();
            let label = caps
                .name("label")
                .map(|m| m.as_str().trim())
                .filter(|s| !s.is_empty());
            let display = label
                .map(|s| s.to_string())
                .unwrap_or_else(|| target.trim_end_matches(".md").to_string());
            let resolved = resolve_wiki(target);
            match resolved.as_deref().filter(|r| is_image(r)) {
                Some(r) => {
                    let enc = urlencoding::encode(r);
                    let alt = html_attribute(&display);
                    format!(r#"<img data-embed="{enc}" alt="{alt}" />"#)
                }
                None => caps[0].to_string(),
            }
        })
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sufijo_repetido_elige_siempre_la_misma_nota() {
        let paths: HashMap<String, String> = ["z/sub/nota.md", "b/sub/nota.md", "a/larga/sub/nota.md"]
            .iter()
            .map(|p| (p.to_string(), p.to_string()))
            .collect();
        let empty = HashMap::new();
        assert_eq!(resolve_wiki(&empty, &empty, &paths, "sub/nota.md").as_deref(), Some("b/sub/nota.md"));
        assert_eq!(resolve_wiki(&empty, &empty, &paths, "otra/nota.md"), None);
    }

    #[test]
    fn el_texto_alternativo_no_puede_anadir_html() {
        let html = preprocess_links(
            r#"![a" onerror="x](foto.png) ![[foto.png|Mi foto <1>]]"#,
            "nota.md",
            &|t| Some(t.to_string()),
            &|_, t| Some(t.to_string()),
        );
        assert!(html.contains(r#"alt="a&quot; onerror=&quot;x""#), "{html}");
        assert!(html.contains(r#"alt="Mi foto &lt;1&gt;""#), "{html}");
    }
}
