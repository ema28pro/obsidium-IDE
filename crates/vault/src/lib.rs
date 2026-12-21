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

/// Busca la línea que contiene el enlace para mostrar contexto en backlinks.
fn link_context(content: Option<&str>, target: &str) -> String {
    let Some(content) = content else {
        return String::new();
    };
    for line in content.lines() {
        if line.contains(target) {
            let trimmed = line.trim();
            let mut out: String = trimmed.chars().take(180).collect();
            if trimmed.chars().count() > 180 {
                out.push('…');
            }
            return out;
        }
    }
    String::new()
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

    // Backlinks
    let mut backlinks: HashMap<String, Vec<BacklinkEntry>> = HashMap::new();
    for link in &links {
        if let Some(to) = &link.resolved {
            let context = link_context(contents.get(&link.from).map(|s| s.as_str()), &link.target);
            backlinks
                .entry(to.clone())
                .or_default()
                .push(BacklinkEntry {
                    source: link.from.clone(),
                    context,
                });
        }
    }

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
        for (k, v) in paths {
            if k.ends_with(&suffix) {
                return Some(v.clone());
            }
        }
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

fn is_image(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp", ".avif"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Convierte los enlaces del contenido para la vista previa:
///
/// 1. Imágenes Markdown `![alt](ruta.png)`: si la imagen resuelve dentro del
///    vault (relativa a la nota), se emite `<img data-embed>`; si no, se deja
///    intacta.
/// 2. Enlaces Markdown a notas `[texto](ruta.md)`: se convierten a
///    `rusteditor://open?target=…` para navegar con un clic.
/// 3. Wikilinks `[[nota]]`, `[[nota|alias]]`, `[[nota#sección]]`: igual que (2).
///    Las incrustaciones de imágenes `![[foto.png]]` se emiten como
///    `<img data-embed>`: el frontend las conecta al asset protocol de Tauri.
///
/// El orden importa: Markdown primero, wikilinks después, para que los
/// enlaces ya convertidos no vuelvan a procesarse.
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
                return format!(r#"<img data-embed="{enc}" alt="{label}" />"#);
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

    // 3) Wikilinks
    wiki_re()
        .replace_all(&after_md_link, |caps: &Captures| {
            let embed = caps.name("embed").is_some_and(|m| m.as_str() == "!");
            let target = caps["target"].trim();
            let label = caps
                .name("label")
                .map(|m| m.as_str().trim())
                .filter(|s| !s.is_empty());
            let display = label
                .map(|s| s.to_string())
                .unwrap_or_else(|| target.trim_end_matches(".md").to_string());
            let resolved = resolve_wiki(target);
            let missing = if resolved.is_some() { "" } else { "&missing=1" };

            // Incrustación de imagen real: <img data-embed="ruta-resuelta">
            if embed {
                if let Some(r) = resolved.as_deref().filter(|r| is_image(r)) {
                    let enc = urlencoding::encode(r);
                    let alt = urlencoding::encode(&display);
                    return format!(r#"<img data-embed="{enc}" alt="{alt}" />"#);
                }
            }

            let enc = urlencoding::encode(resolved.as_deref().unwrap_or(target));
            let text = if embed {
                format!("📎 {display}")
            } else {
                display
            };
            format!("[{text}](rusteditor://open?target={enc}{missing})")
        })
        .to_string()
}
