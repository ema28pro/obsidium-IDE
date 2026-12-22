//! Backend en Rust del workbench web de VS Code (ver docs/PLAN.md).

pub mod channel;
pub mod environment;
#[cfg(windows)]
pub mod exthost_relay;
pub mod extension_management;
pub mod extensions_channel;
pub mod fs_channel;
pub mod http;
pub mod protocol;
pub mod server;
pub mod terminal_channel;
pub mod value;
pub mod ws;

use channel::Channel;
use environment::{Environment, Fixed};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Prepara el servidor completo con un token nuevo por arranque.
pub fn bind(workbench_dir: PathBuf, exthost_entry: PathBuf, data_dir: PathBuf, port: u16) -> std::io::Result<server::Server> {
    let mut secret = [0u8; 24];
    getrandom::fill(&mut secret).map_err(std::io::Error::other)?;
    let token: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    for dir in ["User", "Machine", "logs", "extensions"] {
        std::fs::create_dir_all(data_dir.join(dir))?;
    }
    let (root, env_token) = (workbench_dir.clone(), token.clone());
    server::Server::bind(server::Options {
        workbench_dir,
        exthost_entry,
        token,
        port,
        channels: Box::new(move |authority| {
            let mut channels: HashMap<String, Arc<dyn Channel>> = HashMap::new();
            let environment = Environment::new(authority, &root, &data_dir, &env_token);
            channels.insert("remoteextensionsenvironment".into(), Arc::new(environment));
            channels.insert("remoteFilesystem".into(), Arc::new(fs_channel::FsChannel::with_authority(authority)));
            channels.insert("remoteterminal".into(), Arc::new(terminal_channel::TerminalChannel::new(authority)));
            let scanner = extensions_channel::ExtensionsScanner { builtin_dir: root.join("extensions"), user_dir: data_dir.join("extensions"), authority: authority.to_owned() };
            channels.insert("remoteExtensionsScanner".into(), Arc::new(scanner));
            let management = extension_management::ExtensionManagement::new(&data_dir.join("extensions"), &root.join("extensions"), authority);
            channels.insert("extensions".into(), Arc::new(management));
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
