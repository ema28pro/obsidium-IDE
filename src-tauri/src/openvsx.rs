//! Instalación de extensiones desde Open VSX (open-vsx.org).
//!
//! `ext_install_from_openvsx(id)`:
//! 1. GET `https://open-vsx.org/api/{id}/latest` (ureq con feature "json").
//! 2. Descarga el `.vsix` (`files.download`) a un temporal.
//! 3. Llama a la MISMA lógica de extracción/instalación que `ext_install`
//!    (abajo) pasándole la ruta del archivo descargado.
//! 4. Devuelve un resumen del manifiesto instalado.
//!
//! `ext_install(vsix_path)`: extracción de un .vsix local (zip con carpeta
//! `extension/`) a la carpeta de extensiones — venía de `ext_host.rs` (shim
//! eliminado); la activación en el host real es `exthost_real_load`.
//!
//! `ext_extensions_dir()` expone la carpeta `app_data/extensions` para que la
//! vista de Extensiones construya la ruta de activación de cada extensión.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

const OPEN_VSX_API: &str = "https://open-vsx.org/api";

// ---------------------------------------------------------------------------
// Carpeta de extensiones + extracción de .vsix (movidos de ext_host.rs)
// ---------------------------------------------------------------------------

/// Carpeta donde viven las extensiones instaladas (`app_data/extensions`).
pub(crate) fn extensions_dir(app: &AppHandle) -> PathBuf {
    let dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("extensions");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Extrae un .vsix (zip con carpeta `extension/`) a la carpeta de extensiones
/// y devuelve el manifiesto de la extensión instalada.
#[tauri::command]
pub async fn ext_install(app: AppHandle, vsix_path: String) -> Result<Value, String> {
    let dest_root = extensions_dir(&app);
    let vsix = PathBuf::from(&vsix_path);
    let manifest = tauri::async_runtime::spawn_blocking(move || install_vsix(&vsix, &dest_root))
        .await
        .map_err(|e| e.to_string())??;
    Ok(manifest)
}

fn install_vsix(vsix: &Path, dest_root: &Path) -> Result<Value, String> {
    use zip::ZipArchive;
    let file = std::fs::File::open(vsix).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;

    let staging = dest_root.join(format!(".instalando-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        // Protección contra zip-slip: solo rutas contenidas en `staging`.
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = staging.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out_file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out_file).map_err(|e| e.to_string())?;
        }
    }

    // El contenido del .vsix vive en `extension/`.
    let ext_dir = if staging.join("package.json").exists() {
        staging.clone()
    } else if staging.join("extension").join("package.json").exists() {
        staging.join("extension")
    } else {
        return Err("el .vsix no contiene package.json".into());
    };

    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(ext_dir.join("package.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("extension");
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0.0.0");
    let final_dir = dest_root.join(format!("{name}-{version}"));
    let _ = std::fs::remove_dir_all(&final_dir);
    std::fs::rename(&ext_dir, &final_dir).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&staging);

    Ok(serde_json::json!({
        "installed": true,
        "path": final_dir,
        "name": name,
        "version": version,
        "manifest": manifest,
    }))
}

// ---------------------------------------------------------------------------
// Open VSX
// ---------------------------------------------------------------------------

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

    // 3. Misma extracción/instalación (ext_install, arriba).
    let installed = ext_install(app, vsix_path.to_string_lossy().into_owned()).await;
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
/// La vista de Extensiones la usa para construir la ruta de cada extensión.
#[tauri::command]
pub fn ext_extensions_dir(app: AppHandle) -> String {
    extensions_dir(&app).to_string_lossy().into_owned()
}
