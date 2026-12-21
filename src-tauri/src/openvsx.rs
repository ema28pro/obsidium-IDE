//! Instalación de extensiones desde Open VSX (open-vsx.org).
//!
//! `ext_install_from_openvsx(id)`:
//! 1. GET `https://open-vsx.org/api/{id}/latest` (ureq con feature "json").
//! 2. Descarga el `.vsix` (`files.download`) a un temporal.
//! 3. Llama a la MISMA lógica de extracción/instalación que `ext_install`
//!    (ext_host.rs) pasándole la ruta del archivo descargado.
//! 4. Devuelve un resumen del manifiesto instalado.
//!
//! `ext_extensions_dir()` expone la carpeta `app_data/extensions` para que la
//! vista de Extensiones construya la ruta de activación de cada extensión.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use tauri::AppHandle;

const OPEN_VSX_API: &str = "https://open-vsx.org/api";

/// Instala la última versión de una extensión de Open VSX por su id
/// (`publicador.nombre`), p. ej. `esbenp.prettier-vscode`.
#[tauri::command]
pub async fn ext_install_from_openvsx(app: AppHandle, id: String) -> Result<Value, String> {
    let id = id.trim().to_string();
    // Validación laxa pero suficiente para no meter el id en una URL libre.
    let ok_id = !id.is_empty()
        && id.contains('.')
        && id
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    if !ok_id {
        return Err(format!(
            "id de extensión inválido: \"{id}\" (esperado: publicador.nombre, p. ej. esbenp.prettier-vscode)"
        ));
    }

    // 1. Metadatos de la última versión publicada.
    let (download_url, meta) = tauri::async_runtime::spawn_blocking({
        let id = id.clone();
        move || -> Result<(String, Value), String> {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(15))
                .timeout(Duration::from_secs(60))
                .build();
            let url = format!("{OPEN_VSX_API}/{id}/latest");
            let resp = agent.get(&url).call().map_err(|e| match e {
                ureq::Error::Status(code, _) => format!(
                    "Open VSX devolvió HTTP {code} para \"{id}\" (¿existe esa extensión?)"
                ),
                other => format!("no se pudo contactar a Open VSX: {other}"),
            })?;
            let meta: Value = resp
                .into_json()
                .map_err(|e| format!("respuesta inválida de Open VSX: {e}"))?;
            let download = meta["files"]["download"]
                .as_str()
                .ok_or_else(|| "Open VSX no publicó un .vsix descargable (files.download)".to_string())?
                .to_string();
            Ok((download, meta))
        }
    })
    .await
    .map_err(|e| format!("tarea de metadatos falló: {e}"))??;

    // 2. Descarga del .vsix a un temporal.
    let vsix_path = tauri::async_runtime::spawn_blocking(move || -> Result<PathBuf, String> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .build();
        let resp = agent
            .get(&download_url)
            .call()
            .map_err(|e| format!("no se pudo descargar el .vsix: {e}"))?;
        // Nombre seguro para el temporal a partir de la URL.
        let raw = download_url.rsplit('/').next().unwrap_or("extension.vsix");
        let safe: String = raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        let file = std::env::temp_dir().join(format!("obsidium-{}", if safe.is_empty() { "extension.vsix".into() } else { safe }));
        let mut reader = resp.into_reader();
        let mut out = std::fs::File::create(&file)
            .map_err(|e| format!("no se pudo crear {file:?}: {e}"))?;
        std::io::copy(&mut reader, &mut out)
            .map_err(|e| format!("descarga interrumpida: {e}"))?;
        Ok(file)
    })
    .await
    .map_err(|e| format!("tarea de descarga falló: {e}"))??;

    // 3. Misma extracción/instalación que ext_install (reusa ext_host.rs).
    let installed = crate::ext_host::ext_install(app, vsix_path.to_string_lossy().into_owned()).await;
    // El temporal ya no hace falta (ext_install lo ha extraído o falló).
    let _ = std::fs::remove_file(&vsix_path);
    let installed = installed?;

    // 4. Resumen del manifiesto para la UI.
    let manifest = &installed["manifest"];
    Ok(json!({
        "installed": true,
        "id": id,
        "path": installed["path"],
        "name": installed["name"],
        "version": installed["version"],
        "displayName": manifest["displayName"].as_str(),
        "description": manifest["description"].as_str(),
        "publisher": manifest["publisher"].as_str(),
        "openvsxVersion": meta["version"].as_str(),
    }))
}

/// Carpeta donde viven las extensiones instaladas (`app_data/extensions`).
/// La vista de Extensiones la usa para construir la ruta de cada extensión
/// (extLoad espera la ruta absoluta de la carpeta con package.json).
#[tauri::command]
pub fn ext_extensions_dir(app: AppHandle) -> String {
    crate::ext_host::extensions_dir(&app).to_string_lossy().into_owned()
}
