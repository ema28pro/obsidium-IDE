//! Dialogos nativos de Windows para Abrir Carpeta, Abrir Archivo y Guardar Como.
//! Reutiliza `rfd` (ya usado en `commands.rs`) con el patron de SideX/Veyra Studio.

use crate::workbench::{WorkbenchRuntime, ensure_workbench_window};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use tauri::WebviewWindow;

const MAX_TITLE_LEN: usize = 256;
const MAX_NAME_LEN: usize = 255;
const MAX_FILTERS: usize = 64;
const MAX_EXTS_PER_FILTER: usize = 32;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogFilter {
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDialogArgs {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub directory: bool,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub default_dir: Option<String>,
    /// Abrir donde se eligio la ultima vez, tambien tras cerrar el programa.
    #[serde(default)]
    pub remember: bool,
    #[serde(default)]
    pub filters: Vec<DialogFilter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveDialogArgs {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub default_dir: Option<String>,
    #[serde(default)]
    pub default_name: Option<String>,
    #[serde(default)]
    pub filters: Vec<DialogFilter>,
}

/// Convierte una ruta nativa (`C:\a b\f.txt`, `\\?\D:\x`) a ruta de URI VS Code (`/c:/a b/f.txt`).
pub fn native_path_to_uri_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    match text.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => {
            format!("/{}{}", (*drive as char).to_ascii_lowercase(), &text[1..])
        }
        _ => text.to_owned(),
    }
}

/// Convierte una ruta de URI (`/c:/dev/app`) a ruta nativa para inicializar el directorio del dialogo.
pub fn uri_path_to_native_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let candidate = match trimmed.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => {
            let rest = &trimmed[3..];
            let sep = if rest.is_empty() { "/" } else { "" };
            format!("{}:{}{}", (*drive as char).to_ascii_uppercase(), rest, sep)
        }
        [drive, b':', ..] if drive.is_ascii_alphabetic() => trimmed.to_owned(),
        [b'/', ..] => trimmed.to_owned(),
        _ => return None,
    };
    let path = PathBuf::from(candidate.replace('/', std::path::MAIN_SEPARATOR_STR));
    path.is_absolute().then_some(path)
}

fn existing_directory(raw: Option<&str>) -> Option<PathBuf> {
    let path = uri_path_to_native_path(raw?)?;
    if path.is_dir() {
        return Some(path);
    }
    path.parent().filter(|p| p.is_dir()).map(Path::to_path_buf)
}

pub fn sanitize_title(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() || text.contains('\0') {
        return None;
    }
    Some(text.chars().take(MAX_TITLE_LEN).collect())
}

pub fn sanitize_file_name(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() || text.contains('\0') {
        return None;
    }
    let base = text.rsplit(['/', '\\']).next()?.trim();
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    Some(base.chars().take(MAX_NAME_LEN).collect())
}

pub fn sanitize_filters(filters: &[DialogFilter]) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for filter in filters.iter().take(MAX_FILTERS) {
        let name: String = filter.name.trim().chars().take(128).collect();
        if name.is_empty() || name.contains('\0') {
            continue;
        }
        let exts: Vec<String> = filter
            .extensions
            .iter()
            .take(MAX_EXTS_PER_FILTER)
            .filter_map(|ext| {
                let clean = ext.trim().trim_start_matches('.');
                if clean.is_empty() || clean.len() > 32 {
                    return None;
                }
                let ok = clean == "*"
                    || clean
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '.'));
                ok.then(|| clean.to_owned())
            })
            .collect();
        if !exts.is_empty() {
            out.push((name, exts));
        }
    }
    out
}

#[tauri::command]
pub async fn pick_open(
    window: WebviewWindow,
    runtime: tauri::State<'_, WorkbenchRuntime>,
    args: OpenDialogArgs,
) -> Result<Option<Vec<String>>, String> {
    ensure_workbench_window(&window)?;
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    if let Some(title) = sanitize_title(args.title.as_deref()) {
        dialog = dialog.set_title(title);
    }
    let last = args.remember.then(|| runtime.state.last_dir()).flatten();
    if let Some(dir) = existing_directory(last.as_deref()).or_else(|| existing_directory(args.default_dir.as_deref())) {
        dialog = dialog.set_directory(dir);
    }
    if !args.directory {
        for (name, exts) in sanitize_filters(&args.filters) {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(&name, &refs);
        }
    }
    let picked = match (args.directory, args.multiple) {
        (true, true) => dialog.pick_folders().await,
        (true, false) => dialog.pick_folder().await.map(|h| vec![h]),
        (false, true) => dialog.pick_files().await,
        (false, false) => dialog.pick_file().await.map(|h| vec![h]),
    };
    if args.remember {
        if let Some(parent) = picked.iter().flatten().next().and_then(|h| h.path().parent()) {
            runtime.state.set_last_dir(native_path_to_uri_path(parent));
        }
    }
    Ok(picked.map(|handles| {
        handles
            .into_iter()
            .map(|h| native_path_to_uri_path(h.path()))
            .collect()
    }))
}

#[tauri::command]
pub async fn pick_save(
    window: WebviewWindow,
    args: SaveDialogArgs,
) -> Result<Option<String>, String> {
    ensure_workbench_window(&window)?;
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    if let Some(title) = sanitize_title(args.title.as_deref()) {
        dialog = dialog.set_title(title);
    }
    if let Some(dir) = existing_directory(args.default_dir.as_deref()) {
        dialog = dialog.set_directory(dir);
    }
    if let Some(name) = sanitize_file_name(args.default_name.as_deref()) {
        dialog = dialog.set_file_name(name);
    }
    for (name, exts) in sanitize_filters(&args.filters) {
        let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(&name, &refs);
    }
    let picked = dialog.save_file().await;
    Ok(picked.map(|h| native_path_to_uri_path(h.path())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruta_nativa_a_uri_path() {
        assert_eq!(native_path_to_uri_path(Path::new(r"C:\Mi Carpeta\hola.md")), "/c:/Mi Carpeta/hola.md");
        assert_eq!(native_path_to_uri_path(Path::new(r"\\?\D:\Repo\src\main.rs")), "/d:/Repo/src/main.rs");
        assert_eq!(native_path_to_uri_path(Path::new("/tmp/prueba")), "/tmp/prueba");
    }

    #[test]
    fn uri_path_a_ruta_nativa() {
        assert_eq!(
            uri_path_to_native_path("/c:/dev/obsidium"),
            Some(PathBuf::from(r"C:\dev\obsidium"))
        );
        assert_eq!(uri_path_to_native_path("/c:"), Some(PathBuf::from(r"C:\")));
        assert_eq!(uri_path_to_native_path("relativo/sin/raiz"), None);
        assert_eq!(uri_path_to_native_path("/c:/bad\0path"), None);
        assert_eq!(uri_path_to_native_path(""), None);
    }

    #[test]
    fn sanitiza_nombre_y_filtros() {
        assert_eq!(sanitize_file_name(Some(r"..\..\secreto.txt")), Some("secreto.txt".into()));
        assert_eq!(sanitize_file_name(Some("..")), None);
        assert_eq!(sanitize_file_name(Some("a\0b")), None);

        let filters = sanitize_filters(&[
            DialogFilter {
                name: "TypeScript".into(),
                extensions: vec![".ts".into(), "tsx".into(), "bad/ext".into()],
            },
            DialogFilter {
                name: "Todos".into(),
                extensions: vec!["*".into()],
            },
            DialogFilter {
                name: "Vacio".into(),
                extensions: vec!["".into()],
            },
        ]);
        assert_eq!(filters.len(), 2);
        assert_eq!(filters[0], ("TypeScript".into(), vec!["ts".into(), "tsx".into()]));
        assert_eq!(filters[1], ("Todos".into(), vec!["*".into()]));
    }
}
