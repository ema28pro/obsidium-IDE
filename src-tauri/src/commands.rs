use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};

use crate::state::AppState;
use vault::Index;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenVaultOut {
    pub root: String,
    pub index: Index,
}

pub(crate) fn vault_root(state: &State<AppState>) -> Result<PathBuf, String> {
    state
        .vault
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "no hay vault abierto".to_string())
}

/// Une la ruta relativa (con seguridad anti-traversal) con la raíz del vault.
pub(crate) fn resolve_vault_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.trim().is_empty() {
        return Err("ruta vacía".into());
    }
    let rel_path = PathBuf::from(rel.replace('\\', "/"));
    if rel_path.is_absolute() {
        return Err("no se permiten rutas absolutas".into());
    }
    let canon_root = root.canonicalize().map_err(|e| e.to_string())?;
    let full = canon_root.join(&rel_path);
    let parent = full.parent().ok_or_else(|| "ruta inválida".to_string())?;
    if !parent.exists() {
        return Err(format!("el directorio padre no existe: {}", parent.display()));
    }
    let canon_parent = parent.canonicalize().map_err(|e| e.to_string())?;
    let file_name = full.file_name().ok_or_else(|| "ruta inválida".to_string())?;
    let full = canon_parent.join(file_name);
    if !full.starts_with(&canon_root) {
        return Err("la ruta escapa del vault".into());
    }
    Ok(full)
}

// ---------------------------------------------------------------------------
// Vault
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn pick_file() -> Result<Option<String>, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Seleccionar extensión (.vsix)")
        .add_filter("Extensión de VSCode", &["vsix"])
        .add_filter("Todos los archivos", &["*"])
        .pick_file()
        .await;
    Ok(picked.map(|h| h.path().to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn pick_vault() -> Result<Option<String>, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Abrir vault (carpeta de notas)")
        .pick_folder()
        .await;
    Ok(picked.map(|h| h.path().to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn open_vault(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<OpenVaultOut, String> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("no es una carpeta válida: {path}"));
    }
    *state.vault.lock().unwrap() = Some(root.clone());

    // Reemplaza el watcher anterior (el hilo muere al soltar el debouncer).
    let mut guard = state.watcher.lock().unwrap();
    *guard = Some(crate::watcher::start(app, root.clone()));
    drop(guard);

    let index = vault::build_index(&root).map_err(|e| e.to_string())?;
    Ok(OpenVaultOut { root: path, index })
}

#[tauri::command]
pub fn get_index(state: State<AppState>) -> Result<Index, String> {
    let root = vault_root(&state)?;
    vault::build_index(&root).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Archivos
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn read_file(state: State<AppState>, path: String) -> Result<String, String> {
    let root = vault_root(&state)?;
    let full = resolve_vault_path(&root, &path)?;
    let bytes = std::fs::read(&full).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

#[tauri::command]
pub fn save_file(state: State<AppState>, path: String, content: String) -> Result<(), String> {
    let root = vault_root(&state)?;
    let full = resolve_vault_path(&root, &path)?;
    if let Some(dir) = full.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Escritura atómica (patrón de Rustidian): se escribe a un archivo temporal
    // y se renombra sobre el destino, para no corromper la nota si el proceso
    // muere a mitad de la escritura.
    let file_name = full
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let tmp = full
        .parent()
        .unwrap_or(&root)
        .join(format!(".{file_name}.obsidium-tmp"));
    std::fs::write(&tmp, &content).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &full).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(())
}

#[tauri::command]
pub fn create_file(state: State<AppState>, path: String, content: Option<String>) -> Result<(), String> {
    let root = vault_root(&state)?;
    let full = resolve_vault_path(&root, &path)?;
    if full.exists() {
        return Err(format!("el archivo ya existe: {path}"));
    }
    if let Some(dir) = full.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&full, content.unwrap_or_default()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_file(state: State<AppState>, path: String) -> Result<(), String> {
    let root = vault_root(&state)?;
    let full = resolve_vault_path(&root, &path)?;
    std::fs::remove_file(&full).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_file(state: State<AppState>, from: String, to: String) -> Result<(), String> {
    let root = vault_root(&state)?;
    let src = resolve_vault_path(&root, &from)?;
    let dst = resolve_vault_path(&root, &to)?;
    if dst.exists() {
        return Err(format!("el destino ya existe: {to}"));
    }
    if let Some(dir) = dst.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&src, &dst).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Vista previa Markdown y resolución de enlaces
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn render_markdown(state: State<AppState>, path: String) -> Result<String, String> {
    let root = vault_root(&state)?;
    let full = resolve_vault_path(&root, &path)?;
    let bytes = std::fs::read(&full).map_err(|e| e.to_string())?;
    let content = String::from_utf8_lossy(&bytes).to_string();

    let index = vault::build_index(&root).map_err(|e| e.to_string())?;
    let processed = vault::preprocess_links(
        &content,
        &path,
        &|target: &str| index.resolve_wiki(target),
        &|from: &str, target: &str| index.resolve_md(from, target),
    );

    let mut options = pulldown_cmark::Options::empty();
    options.insert(pulldown_cmark::Options::ENABLE_TABLES);
    options.insert(pulldown_cmark::Options::ENABLE_TASKLISTS);
    options.insert(pulldown_cmark::Options::ENABLE_STRIKETHROUGH);
    options.insert(pulldown_cmark::Options::ENABLE_HEADING_ATTRIBUTES);

    let parser = pulldown_cmark::Parser::new_ext(&processed, options);
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, parser);
    Ok(html)
}

#[tauri::command]
pub fn resolve_link(
    state: State<AppState>,
    target: String,
    from: Option<String>,
) -> Result<Option<String>, String> {
    let root = vault_root(&state)?;
    let index = vault::build_index(&root).map_err(|e| e.to_string())?;
    Ok(index
        .resolve_wiki(&target)
        .or_else(|| from.as_deref().and_then(|f| index.resolve_md(f, &target))))
}

// ---------------------------------------------------------------------------
// Búsqueda
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn search_vault(
    state: State<AppState>,
    query: String,
    case_sensitive: Option<bool>,
    max: Option<usize>,
) -> Result<Vec<search::SearchMatch>, String> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root = vault_root(&state)?;
    let cs = case_sensitive.unwrap_or(false);
    let max = max.unwrap_or(200).min(500);
    search::search_vault(&root, &query, cs, max)
}
