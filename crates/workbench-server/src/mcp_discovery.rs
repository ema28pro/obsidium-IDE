//! Canal `NativeMcpDiscoveryHelper`: rutas nativas para descubrir servidores MCP.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::environment::remote_uri;
use crate::value::Value;
use serde_json::{Map, Value as Json, json};
use std::path::{Path, PathBuf};

/// Canal `NativeMcpDiscoveryHelper`, segun `nativeMcpDiscoveryHelperChannel.ts`.
pub struct NativeMcpDiscoveryHelper {
    authority: String,
}

impl NativeMcpDiscoveryHelper {
    pub fn new(authority: &str) -> Self {
        Self { authority: authority.to_owned() }
    }
}

impl Channel for NativeMcpDiscoveryHelper {
    fn call(&self, command: &str, _arg: Value) -> Result<Value, IpcError> {
        match command {
            "load" => Ok(Value::Json(load_from_env(&self.authority))),
            _ => Err(IpcError::new("Error", format!("Comando no disponible: {command}"))),
        }
    }

    fn listen(&self, event: &str, _arg: Value, _sink: EventSink) -> Result<Subscription, IpcError> {
        Err(IpcError::new("Error", format!("Evento no disponible: {event}")))
    }
}

/// Valores de `Platform` en `platform.ts`: Web=0, Mac=1, Linux=2, Windows=3.
const fn current_platform() -> u8 {
    if cfg!(target_os = "macos") {
        1
    } else if cfg!(windows) {
        3
    } else {
        2
    }
}

fn load_from_env(authority: &str) -> Json {
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let env_path = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    load_data(authority, current_platform(), &home, env_path)
}

/// Construye `INativeMcpDiscoveryData` con URIs remotas para la autoridad del cliente.
fn load_data(
    authority: &str,
    platform: u8,
    homedir: &Path,
    get_env: impl Fn(&str) -> Option<PathBuf>,
) -> Json {
    let non_empty = |name: &str| get_env(name).filter(|path| !path.as_os_str().is_empty());
    let copilot_home = non_empty("COPILOT_HOME").unwrap_or_else(|| homedir.join(".copilot"));

    let mut data = Map::new();
    data.insert("platform".into(), json!(platform));
    data.insert("homedir".into(), remote_uri(authority, homedir));
    data.insert("copilotHome".into(), remote_uri(authority, &copilot_home));
    if let Some(app_data) = non_empty("APPDATA") {
        data.insert("winAppData".into(), remote_uri(authority, &app_data));
    }
    if let Some(xdg_home) = non_empty("XDG_CONFIG_HOME") {
        data.insert("xdgHome".into(), remote_uri(authority, &xdg_home));
    }
    Json::Object(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn from_pairs<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<PathBuf> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| PathBuf::from(v))
    }

    #[test]
    fn forma_del_resultado_con_todas_las_variables() {
        let env = [
            ("COPILOT_HOME", r"C:\custom\copilot"),
            ("APPDATA", r"C:\custom\app-data"),
            ("XDG_CONFIG_HOME", r"C:\custom\config"),
        ];
        let got = load_data("127.0.0.1:4321", 3, Path::new(r"C:\Users\dev"), from_pairs(&env));
        assert_eq!(
            got,
            json!({
                "platform": 3,
                "homedir": { "$mid": 1, "scheme": "vscode-remote", "authority": "127.0.0.1:4321", "path": "/c:/Users/dev" },
                "copilotHome": { "$mid": 1, "scheme": "vscode-remote", "authority": "127.0.0.1:4321", "path": "/c:/custom/copilot" },
                "winAppData": { "$mid": 1, "scheme": "vscode-remote", "authority": "127.0.0.1:4321", "path": "/c:/custom/app-data" },
                "xdgHome": { "$mid": 1, "scheme": "vscode-remote", "authority": "127.0.0.1:4321", "path": "/c:/custom/config" },
            })
        );
    }

    #[test]
    fn variables_de_entorno_faltantes_y_vacias() {
        let expected = json!({
            "platform": 2,
            "homedir": { "$mid": 1, "scheme": "vscode-remote", "authority": "localhost:9000", "path": "/home/dev" },
            "copilotHome": { "$mid": 1, "scheme": "vscode-remote", "authority": "localhost:9000", "path": "/home/dev/.copilot" },
        });
        assert_eq!(load_data("localhost:9000", 2, Path::new("/home/dev"), from_pairs(&[])), expected);

        let empty = [("COPILOT_HOME", ""), ("APPDATA", ""), ("XDG_CONFIG_HOME", "")];
        assert_eq!(load_data("localhost:9000", 2, Path::new("/home/dev"), from_pairs(&empty)), expected);
    }

    #[test]
    fn rutas_windows_con_espacios_y_acentos() {
        let env = [
            ("COPILOT_HOME", r"D:\Configuración Copilot\Mi Carpeta"),
            ("APPDATA", r"C:\Users\José María\AppData\Roaming\Año Nuevo"),
            ("XDG_CONFIG_HOME", r"C:\Users\José María\Configuración XDG"),
        ];
        let got = load_data("127.0.0.1:8080", 3, Path::new(r"C:\Users\José María"), from_pairs(&env));
        assert_eq!(got["homedir"]["path"], "/c:/Users/José María");
        assert_eq!(got["copilotHome"]["path"], "/d:/Configuración Copilot/Mi Carpeta");
        assert_eq!(got["winAppData"]["path"], "/c:/Users/José María/AppData/Roaming/Año Nuevo");
        assert_eq!(got["xdgHome"]["path"], "/c:/Users/José María/Configuración XDG");

        // Sin COPILOT_HOME conserva espacios y acentos al unir .copilot.
        let fallback = load_data("127.0.0.1:8080", 3, Path::new(r"C:\Users\José María"), from_pairs(&[]));
        assert_eq!(fallback["copilotHome"]["path"], "/c:/Users/José María/.copilot");
    }

    #[test]
    fn comando_desconocido_y_evento_devuelven_error() {
        let channel = NativeMcpDiscoveryHelper::new("127.0.0.1:9999");
        assert!(channel.call("unknown", Value::Undefined).is_err());
        assert!(channel.call("", Value::Array(vec![])).is_err());
        let sink: EventSink = Arc::new(|_| true);
        assert!(channel.listen("onDidChange", Value::Undefined, sink).is_err());
    }

    #[test]
    fn canal_load_responde_con_autoridad() {
        let channel = NativeMcpDiscoveryHelper::new("127.0.0.1:9999");
        let result = channel.call("load", Value::Array(vec![])).unwrap().into_json();
        assert_eq!(result["platform"], json!(current_platform()));
        for key in ["homedir", "copilotHome"] {
            assert_eq!(result[key]["$mid"], 1);
            assert_eq!(result[key]["scheme"], "vscode-remote");
            assert_eq!(result[key]["authority"], "127.0.0.1:9999");
            assert!(!result[key]["path"].as_str().unwrap_or("").is_empty());
        }
    }
}
