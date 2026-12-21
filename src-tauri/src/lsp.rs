//! Puente entre los clientes LSP de `lsp-core` y el frontend (Monaco).
//!
//! Servidores soportados (deben estar instalados en el PATH del sistema):
//! - rust-analyzer (Rust)
//! - marksman (Markdown)
//! - pyright-langserver (Python)
//! - typescript-language-server (TS/JS)

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use lsp_core::{lsp_types, is_available, LspClient, LspNotification, ServerDescriptor};
use serde_json::json;
use tauri::{AppHandle, Emitter, State};

use crate::commands::{resolve_vault_path, vault_root};
use crate::state::AppState;

struct ServerConfig {
    id: &'static str,
    languages: &'static [&'static str],
    command: &'static str,
    args: &'static [&'static str],
}

const SERVERS: &[ServerConfig] = &[
    ServerConfig {
        id: "rust-analyzer",
        languages: &["rust"],
        command: "rust-analyzer",
        args: &[],
    },
    ServerConfig {
        id: "marksman",
        languages: &["markdown"],
        command: "marksman",
        args: &["server"],
    },
    ServerConfig {
        id: "pyright",
        languages: &["python"],
        command: "pyright-langserver",
        args: &["--stdio"],
    },
    ServerConfig {
        id: "typescript-language-server",
        languages: &["typescript", "javascript"],
        command: "typescript-language-server",
        args: &["--stdio"],
    },
];

/// Id de lenguaje LSP según la extensión del archivo.
pub fn language_for_ext(ext: &str) -> Option<&'static str> {
    Some(match ext.to_lowercase().as_str() {
        "rs" => "rust",
        "md" | "markdown" => "markdown",
        "py" | "pyw" => "python",
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        _ => return None,
    })
}

fn server_for_language(lang: &str) -> Option<&'static ServerConfig> {
    SERVERS.iter().find(|s| s.languages.contains(&lang))
}

// Cache global de diagnósticos: el callback del LspClient no tiene acceso a
// `State`, así que usamos un static compartido.
static DIAGNOSTICS: OnceLock<Mutex<HashMap<String, Vec<lsp_types::Diagnostic>>>> = OnceLock::new();

fn diagnostics_cache() -> &'static Mutex<HashMap<String, Vec<lsp_types::Diagnostic>>> {
    DIAGNOSTICS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Obtiene el cliente LSP activo para un lenguaje, auto-arrancando el servidor
/// si es posible. `None` = no hay servidor para ese lenguaje o no está
/// instalado (la app sigue funcionando sin IntelliSense).
async fn ensure_client(
    app: AppHandle,
    state: &State<'_, AppState>,
    language: &str,
) -> Result<Option<Arc<LspClient>>, String> {
    if let Some(client) = state.lsp.lock().unwrap().get(language_id_key(language)) {
        return Ok(Some(client.clone()));
    }
    let Some(cfg) = server_for_language(language) else {
        return Ok(None);
    };
    if !is_available(cfg.command) {
        // Silencioso: sin el binario, la app funciona sin LSP.
        return Ok(None);
    }

    let root = vault_root(state)?;
    let app2 = app.clone();
    let id = cfg.id.to_string();
    let lang = language.to_string();
    let client = tauri::async_runtime::spawn_blocking(move || {
        spawn_server(app2, root, cfg, lang)
    })
    .await
    .map_err(|e| e.to_string())??;

    let client = Arc::new(client);
    state
        .lsp
        .lock()
        .unwrap()
        .insert(id, client.clone());
    Ok(Some(client))
}

/// Clave usada en el mapa de clientes: el id del servidor.
fn language_id_key(language: &str) -> &str {
    server_for_language(language)
        .map(|s| s.id)
        .unwrap_or(language)
}

fn spawn_server(
    app: AppHandle,
    root: PathBuf,
    cfg: &ServerConfig,
    language: String,
) -> Result<LspClient, String> {
    let desc = ServerDescriptor {
        id: cfg.id.into(),
        languages: cfg.languages.iter().map(|s| s.to_string()).collect(),
        command: cfg.command.into(),
        args: cfg.args.iter().map(|s| s.to_string()).collect(),
    };
    let lang = language;
    let handler = Box::new(move |n: LspNotification| match n {
        LspNotification::Diagnostics { path, diagnostics } => {
            if let Ok(mut cache) = diagnostics_cache().lock() {
                cache.insert(path.clone(), diagnostics.clone());
            }
            let _ = app.emit(
                "lsp-diagnostics",
                json!({ "path": path, "diagnostics": diagnostics, "language": lang }),
            );
        }
        LspNotification::ServerLog(msg) => {
            let _ = app.emit("lsp-log", msg);
        }
    });

    let mut client = LspClient::spawn(&desc, &root, handler)?;
    client.initialize()?; // bloqueante: corre en spawn_blocking
    Ok(client)
}

fn rel_to_abs(state: &State<AppState>, path: &str) -> Result<PathBuf, String> {
    let root = vault_root(state)?;
    resolve_vault_path(&root, path)
}

// ---------------------------------------------------------------------------
// Comandos
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn lsp_did_open(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    language: String,
    content: String,
) -> Result<(), String> {
    let Some(client) = ensure_client(app, &state, &language).await? else {
        return Ok(());
    };
    let full = rel_to_abs(&state, &path)?;
    let lang = language.clone();
    tauri::async_runtime::spawn_blocking(move || {
        client.did_open(&full, &lang, &content)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(())
}

#[tauri::command]
pub async fn lsp_did_change(
    state: State<'_, AppState>,
    path: String,
    language: String,
    content: String,
) -> Result<(), String> {
    let Some(client) = state.lsp.lock().unwrap().get(language_id_key(&language)).cloned()
    else {
        return Ok(());
    };
    let full = rel_to_abs(&state, &path)?;
    tauri::async_runtime::spawn_blocking(move || client.did_change(&full, &content, 1))
        .await
        .map_err(|e| e.to_string())??;
    Ok(())
}

#[tauri::command]
pub async fn lsp_did_save(
    state: State<'_, AppState>,
    path: String,
    language: String,
) -> Result<(), String> {
    let Some(client) = state.lsp.lock().unwrap().get(language_id_key(&language)).cloned()
    else {
        return Ok(());
    };
    let full = rel_to_abs(&state, &path)?;
    tauri::async_runtime::spawn_blocking(move || client.did_save(&full))
        .await
        .map_err(|e| e.to_string())??;
    Ok(())
}

#[tauri::command]
pub async fn lsp_did_close(
    state: State<'_, AppState>,
    path: String,
    language: String,
) -> Result<(), String> {
    let Some(client) = state.lsp.lock().unwrap().get(language_id_key(&language)).cloned()
    else {
        return Ok(());
    };
    let full = rel_to_abs(&state, &path)?;
    tauri::async_runtime::spawn_blocking(move || client.did_close(&full))
        .await
        .map_err(|e| e.to_string())??;
    Ok(())
}

#[tauri::command]
pub async fn lsp_completion(
    state: State<'_, AppState>,
    path: String,
    language: String,
    line: u32,
    character: u32,
) -> Result<Vec<lsp_types::CompletionItem>, String> {
    let Some(client) = state.lsp.lock().unwrap().get(language_id_key(&language)).cloned()
    else {
        return Ok(Vec::new());
    };
    let full = rel_to_abs(&state, &path)?;
    tauri::async_runtime::spawn_blocking(move || client.completion(&full, line, character))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn lsp_hover(
    state: State<'_, AppState>,
    path: String,
    language: String,
    line: u32,
    character: u32,
) -> Result<Option<String>, String> {
    let Some(client) = state.lsp.lock().unwrap().get(language_id_key(&language)).cloned()
    else {
        return Ok(None);
    };
    let full = rel_to_abs(&state, &path)?;
    let hover = tauri::async_runtime::spawn_blocking(move || client.hover(&full, line, character))
        .await
        .map_err(|e| e.to_string())??;
    Ok(hover.map(hover_to_markdown))
}

/// Aplana el contenido de un Hover (MarkedString | MarkupContent | Vec<…>)
/// a una única cadena Markdown para Monaco.
fn hover_to_markdown(hover: lsp_types::Hover) -> String {
    match hover.contents {
        lsp_types::HoverContents::Scalar(marked) => marked_string_to_md(marked),
        lsp_types::HoverContents::Array(items) => items
            .into_iter()
            .map(marked_string_to_md)
            .collect::<Vec<_>>()
            .join("\n\n"),
        lsp_types::HoverContents::Markup(markup) => markup.value,
    }
}

fn marked_string_to_md(marked: lsp_types::MarkedString) -> String {
    match marked {
        lsp_types::MarkedString::String(s) => s,
        lsp_types::MarkedString::LanguageString(lang_str) => {
            format!("```{}\n{}\n```", lang_str.language, lang_str.value)
        }
    }
}

/// Diagnósticos cacheados (por si el frontend llega tarde al evento).
#[tauri::command]
pub fn lsp_diagnostics(path: String) -> Vec<lsp_types::Diagnostic> {
    diagnostics_cache()
        .lock()
        .unwrap()
        .get(&path)
        .cloned()
        .unwrap_or_default()
}

/// Estado de los servidores: [{ id, running }] para mostrar en la UI.
#[tauri::command]
pub fn lsp_status(state: State<AppState>) -> Vec<serde_json::Value> {
    let running = state.lsp.lock().unwrap();
    SERVERS
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "languages": s.languages,
                "installed": is_available(s.command),
                "running": running.contains_key(s.id),
            })
        })
        .collect()
}
