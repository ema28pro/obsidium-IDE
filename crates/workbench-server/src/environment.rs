//! Canales pequenos: entorno, y respuestas fijas de los que aun no tienen backend.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::value::Value;
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `C:\a b` -> `/c:/a b`, la forma de `URI.file(..).path`.
pub fn uri_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    match text.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => {
            format!("/{}{}", (*drive as char).to_ascii_lowercase(), &text[1..])
        }
        _ => text.to_owned(),
    }
}

pub fn remote_uri(authority: &str, path: &Path) -> Json {
    json!({ "$mid": 1, "scheme": "vscode-remote", "authority": authority, "path": uri_path(path) })
}

/// `remoteextensionsenvironment`
pub struct Environment {
    data: Json,
}

impl Environment {
    pub fn new(authority: &str, app_root: &Path, data_dir: &Path, token: &str) -> Self {
        let uri = |path: PathBuf| remote_uri(authority, &path);
        let user = data_dir.join("User");
        let home = std::env::home_dir().unwrap_or_else(|| data_dir.to_path_buf());
        let os = if cfg!(windows) { 1 } else if cfg!(target_os = "macos") { 2 } else { 3 };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => other,
        };
        // `toUserDataProfile` con la carpeta User como perfil por defecto.
        let default_profile = json!({
            "id": "__default__profile__",
            "name": "Default",
            "isDefault": true,
            "location": uri(user.clone()),
            "globalStorageHome": uri(user.join("globalStorage")),
            "settingsResource": uri(user.join("settings.json")),
            "keybindingsResource": uri(user.join("keybindings.json")),
            "tasksResource": uri(user.join("tasks.json")),
            "snippetsHome": uri(user.join("snippets")),
            "promptsHome": uri(user.join("prompts")),
            "extensionsResource": uri(data_dir.join("extensions/extensions.json")),
            "mcpResource": uri(user.join("mcp.json")),
            "languageModelsResource": uri(user.join("chatLanguageModels.json")),
            "agentPluginsHome": uri(user.join("agent-plugins")),
            "cacheHome": uri(data_dir.join("CachedProfilesData/__default__profile__")),
        });
        let data = json!({
            "pid": std::process::id(),
            "connectionToken": token,
            "appRoot": uri(app_root.to_path_buf()),
            "execPath": std::env::current_exe().unwrap_or_default().to_string_lossy(),
            "tmpDir": uri(std::env::temp_dir()),
            "settingsPath": uri(data_dir.join("Machine/settings.json")),
            "mcpResource": uri(user.join("mcp.json")),
            "logsPath": uri(data_dir.join("logs")),
            "extensionHostLogsPath": uri(data_dir.join("logs/exthost")),
            "globalStorageHome": uri(user.join("globalStorage")),
            "workspaceStorageHome": uri(user.join("workspaceStorage")),
            "localHistoryHome": uri(user.join("History")),
            "userHome": uri(home),
            "os": os,
            "arch": arch,
            "marks": [],
            "useHostProxy": false,
            "profiles": { "all": [default_profile], "home": uri(user.join("profiles")) },
            "isUnsupportedGlibc": false,
        });
        Self { data }
    }
}

impl Channel for Environment {
    fn call(&self, command: &str, _arg: Value) -> Result<Value, IpcError> {
        match command {
            "getEnvironmentData" => Ok(Value::Json(self.data.clone())),
            "getExtensionHostExitInfo" => Ok(Value::Json(Json::Null)),
            "ping" | "updateTelemetryLevel" | "logTelemetry" | "flushTelemetry" => Ok(Value::Undefined),
            _ => Err(IpcError::new("Error", format!("Comando no disponible: {command}"))),
        }
    }

    fn listen(&self, event: &str, _arg: Value, _sink: EventSink) -> Result<Subscription, IpcError> {
        Err(IpcError::new("Error", format!("Evento no disponible: {event}")))
    }
}

/// Canal sin backend propio: contesta valores fijos y no emite eventos.
#[derive(Default)]
pub struct Fixed(pub HashMap<&'static str, Json>);

impl Channel for Fixed {
    fn call(&self, command: &str, _arg: Value) -> Result<Value, IpcError> {
        match self.0.get(command) {
            Some(Json::Null) => Ok(Value::Undefined),
            Some(value) => Ok(Value::Json(value.clone())),
            None => Err(IpcError::new("Error", format!("Comando no disponible: {command}"))),
        }
    }

    fn listen(&self, _event: &str, _arg: Value, _sink: EventSink) -> Result<Subscription, IpcError> {
        Ok(Box::new(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rutas_de_uri() {
        assert_eq!(uri_path(Path::new("C:\\Mi Carpeta\\a.txt")), "/c:/Mi Carpeta/a.txt");
        assert_eq!(uri_path(Path::new("\\\\?\\D:\\x")), "/d:/x");
        assert_eq!(uri_path(Path::new("/home/x")), "/home/x");
    }
}
