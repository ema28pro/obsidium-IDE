//! Backend en Rust del workbench web de VS Code (ver docs/PLAN.md).

pub mod channel;
pub mod commit_message;
pub mod environment;
#[cfg(windows)]
pub mod exthost_relay;
pub mod extension_management;
pub mod extensions_channel;
pub mod fs_channel;
pub mod git;
pub mod http;
pub mod importar;
pub mod mcp_discovery;
pub mod nls;
mod path_identity;
pub mod protocol;
pub mod search;
pub mod secret_key;
pub mod server;
pub mod terminal_channel;
mod trash;
pub mod value;
pub mod ws;

/// El Node o el Bun que ejecuta las extensiones, si hay alguno.
pub use exthost::engine;

use channel::Channel;
use environment::{Environment, Fixed};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Atiende como servidor de JSON si el programa se abrio para eso.
pub fn serve_json() -> bool {
    let asked = std::env::args_os().nth(1).is_some_and(|arg| arg == json_language::server::FLAG);
    if asked {
        json_language::server::run();
    }
    asked
}

/// Prepara el servidor completo con un token nuevo por arranque (workspace trust activo).
pub fn bind(workbench_dir: PathBuf, exthost_entry: PathBuf, data_dir: PathBuf, port: u16) -> std::io::Result<server::Server> {
    bind_with_trust(workbench_dir, exthost_entry, data_dir, port, true)
}

/// Igual que `bind`, permitiendo desactivar workspace trust solo para pruebas automatizadas.
pub fn bind_with_trust(workbench_dir: PathBuf, exthost_entry: PathBuf, data_dir: PathBuf, port: u16, enable_workspace_trust: bool) -> std::io::Result<server::Server> {
    let mut secret = [0u8; 24];
    getrandom::fill(&mut secret).map_err(std::io::Error::other)?;
    let token: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    for dir in ["User", "Machine", "logs", "extensions"] {
        std::fs::create_dir_all(data_dir.join(dir))?;
    }
    let workbench_root = workbench_dir.clone();
    let app_root = app_root_for(&exthost_entry, &workbench_dir);
    let env_token = token.clone();
    let relay_data_dir = data_dir.clone();
    server::Server::bind(server::Options {
        workbench_dir,
        exthost_entry,
        data_dir: relay_data_dir,
        token,
        port,
        enable_workspace_trust,
        channels: Box::new(move |authority| {
            let mut channels: HashMap<String, Arc<dyn Channel>> = HashMap::new();
            let environment = Environment::new(authority, &app_root, &data_dir, &env_token);
            channels.insert("remoteextensionsenvironment".into(), Arc::new(environment));
            channels.insert("remoteFilesystem".into(), Arc::new(fs_channel::FsChannel::with_authority(authority)));
            channels.insert("remoteterminal".into(), Arc::new(terminal_channel::TerminalChannel::new(authority, &data_dir)));
            let scanner = extensions_channel::ExtensionsScanner { builtin_dir: workbench_root.join("extensions"), user_dir: data_dir.join("extensions"), authority: authority.to_owned() };
            channels.insert("remoteExtensionsScanner".into(), Arc::new(scanner));
            let management = extension_management::ExtensionManagement::new(&data_dir.join("extensions"), &workbench_root.join("extensions"), authority);
            channels.insert("extensions".into(), Arc::new(management));
            channels.insert("NativeMcpDiscoveryHelper".into(), Arc::new(mcp_discovery::NativeMcpDiscoveryHelper::new(authority)));
            channels.insert("obsidiumCommitMessage".into(), Arc::new(commit_message::CommitMessage::default()));
            channels.insert("obsidiumGit".into(), Arc::new(git::Git::default()));
            channels.insert("obsidiumSearch".into(), Arc::new(search::Search::new(&app_root)));
            let mut fixed = |name: &str, answers: &[(&'static str, Json)]| {
                channels.insert(name.into(), Arc::new(Fixed(answers.iter().cloned().collect())));
            };
            let none = || Json::Null;
            fixed("logger", &[("consoleLog", none()), ("registerLogger", none()), ("deregisterLogger", none()), ("setLogLevel", none()), ("createLogger", none()), ("log", none()), ("getRegisteredLoggers", json!([]))]);
            fixed("telemetry", &[("eventLog", none()), ("ping", none()), ("updateTelemetryLevel", none()), ("logTelemetry", none()), ("flushTelemetry", none())]);
            fixed("extensionGalleryManifest", &[("setExtensionGalleryManifest", none())]);
            fixed("mcpGalleryManifest", &[("setMcpGalleryManifest", none())]);
            fixed("userDataProfiles", &[]);
            fixed("extensionhostdebugservice", &[]);
            fixed("mcpManagement", &[("getInstalled", json!([]))]);
            channels
        }),
    })
}

/// `appRoot` es la carpeta del extension host (donde vive `node_modules`).
fn app_root_for(exthost_entry: &std::path::Path, fallback: &std::path::Path) -> PathBuf {
    exthost_entry.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(fallback).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[test]
    fn terminal_profiles_resuelve_source_y_array_sin_detectar() {
        let mut env = HashMap::new();
        env.insert("windir".into(), r"C:\Windows".into());
        let configured = json!({
            "PowerShell": { "source": "PowerShell", "icon": "terminal-powershell" },
            "Command Prompt": {
                "path": [r"${env:windir}\Sysnative\cmd.exe", r"${env:windir}\System32\cmd.exe"],
                "args": [],
                "icon": "terminal-cmd"
            },
            "Git Bash": { "source": "Git Bash", "icon": "terminal-git-bash" },
            "Oculto": null
        });
        let pwsh = vec![r"C:\Program Files\PowerShell\7\pwsh.exe".to_owned()];
        let git_bash = vec![r"C:\Program Files\Git\bin\bash.exe".to_owned()];
        let existing = [
            r"C:\Program Files\PowerShell\7\pwsh.exe",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Program Files\Git\bin\bash.exe",
        ];
        let profiles = terminal_channel::resolve_profiles(
            configured.as_object(),
            "PowerShell",
            false,
            true,
            &env,
            Some((&pwsh, &git_bash)),
            &|p: &Path| existing.iter().any(|e| p == Path::new(e)),
        );
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[0]["profileName"], "PowerShell");
        assert_eq!(profiles[0]["path"], r"C:\Program Files\PowerShell\7\pwsh.exe");
        assert_eq!(profiles[0]["isDefault"], true);
        assert_eq!(profiles[0]["isAutoDetected"], false);
        assert_eq!(profiles[0]["icon"], json!({ "id": "terminal-powershell" }));

        assert_eq!(profiles[1]["profileName"], "Command Prompt");
        assert_eq!(profiles[1]["path"], r"C:\Windows\System32\cmd.exe");
        assert_eq!(profiles[1]["icon"], json!({ "id": "terminal-cmd" }));

        assert_eq!(profiles[2]["profileName"], "Git Bash");
        assert_eq!(profiles[2]["path"], r"C:\Program Files\Git\bin\bash.exe");
        assert_eq!(profiles[2]["args"], json!(["--login", "-i"]));
    }

    #[test]
    fn terminal_profiles_respeta_nulos_sobre_detectados() {
        let mut env = HashMap::new();
        env.insert("windir".into(), r"C:\Windows".into());
        let configured = json!({ "Command Prompt": null });
        let pwsh = vec![r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".to_owned()];
        let existing = [
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            r"C:\Windows\System32\cmd.exe",
        ];
        let profiles = terminal_channel::resolve_profiles(
            configured.as_object(),
            "",
            true,
            true,
            &env,
            Some((&pwsh, &[])),
            &|p: &Path| existing.iter().any(|e| p == Path::new(e)),
        );
        let names: Vec<_> = profiles.iter().filter_map(|p| p["profileName"].as_str()).collect();
        assert_eq!(names, ["PowerShell", "Windows PowerShell"]);
    }

    #[test]
    fn app_root_apunta_a_out_exthost() {
        let dir = tempfile::tempdir().unwrap();
        let exthost_dir = dir.path().join("out-exthost");
        std::fs::create_dir_all(exthost_dir.join("node_modules")).unwrap();
        let entry = exthost_dir.join("bootstrap-exthost.js");
        let wb = dir.path().join("out-workbench");
        assert_eq!(app_root_for(&entry, &wb), exthost_dir);
        #[cfg(windows)]
        assert!(exthost_relay::needs_file_root_preload(&entry));
        #[cfg(windows)]
        assert!(!exthost_relay::needs_file_root_preload(&exthost_dir.join("out/bootstrap-exthost.js")));
    }

    #[cfg(windows)]
    #[test]
    fn el_host_arranca_en_la_carpeta_de_datos_y_no_en_la_del_proceso() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("nueva").join("datos");
        let cwd = exthost_relay::host_cwd(&data).unwrap();
        assert!(cwd.is_absolute());
        assert!(cwd.is_dir());
        assert_eq!(cwd.canonicalize().unwrap(), data.canonicalize().unwrap());
        assert_ne!(cwd.canonicalize().unwrap(), std::env::current_dir().unwrap().canonicalize().unwrap());
    }

    #[test]
    fn terminal_shell_type_identifica_shells() {
        assert_eq!(terminal_channel::shell_type_for(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"), Some("pwsh"));
        assert_eq!(terminal_channel::shell_type_for(r"C:\Program Files\PowerShell\7\pwsh.exe"), Some("pwsh"));
        assert_eq!(terminal_channel::shell_type_for(r"C:\Windows\System32\cmd.exe"), Some("cmd"));
        assert_eq!(terminal_channel::shell_type_for(r"C:\Program Files\Git\bin\bash.exe"), Some("gitbash"));
        assert_eq!(terminal_channel::shell_type_for("/bin/zsh"), Some("zsh"));
        assert_eq!(terminal_channel::shell_type_for("unknown-tool.exe"), None);
    }

    #[test]
    fn terminal_run_bounded_no_bloquea_si_falla_spawn() {
        let start = Instant::now();
        let mut cmd = std::process::Command::new("comando-inexistente-obsidium-test");
        terminal_channel::run_bounded(&mut cmd, Duration::from_millis(200));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
