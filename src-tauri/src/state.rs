use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::watcher::WatcherHandle;

/// Estado global de la app compartido entre comandos.
#[derive(Default)]
pub struct AppState {
    /// Vault abierto (carpeta raíz). `None` = pantalla de bienvenida.
    pub vault: Mutex<Option<PathBuf>>,
    /// Vigilante de cambios de archivos del vault.
    pub watcher: Mutex<Option<WatcherHandle>>,
    /// Servidores LSP activos, por id de servidor.
    pub lsp: Mutex<HashMap<String, std::sync::Arc<lsp_core::LspClient>>>,
}
