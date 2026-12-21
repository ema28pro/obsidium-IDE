use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Última carpeta abierta (se restaura al arrancar, como un IDE).
    pub last_vault: Option<String>,
    /// Carpeta designada como "vault de notas": siempre se abre con un clic.
    pub notes_vault: Option<String>,
    /// Historial de carpetas recientes para la página de bienvenida.
    #[serde(default)]
    pub recent: Vec<String>,
    /// Estado de sesión: tabs abiertas, split, modos markdown, carpetas
    /// expandidas — para restaurar la vista exacta al reabrir (estilo VSCode).
    #[serde(default)]
    pub session: Option<serde_json::Value>,
}

fn settings_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("settings.json")
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> Settings {
    let p = settings_path(&app);
    std::fs::read(&p)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    let p = settings_path(&app);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
    std::fs::write(&p, data).map_err(|e| e.to_string())
}
