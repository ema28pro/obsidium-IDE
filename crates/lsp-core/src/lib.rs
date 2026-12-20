//! `lsp-core` — esqueleto de la fase 2.
//!
//! Plan de esta crate:
//! 1. **Fase 2a (LSP):** cliente LSP en Rust (JSON-RPC sobre stdio/TCP) con
//!    `lsp-types`, lanzando servidores de lenguaje (rust-analyzer, marksman,
//!    pyright…) por tipo de archivo. Autocompletado, hover, go-to-definition,
//!    diagnostics → paneles de la UI.
//! 2. **Fase 2b (VSIX):** host de extensiones compatible con VSCode. Un
//!    `.vsix` es un ZIP con `extension/package.json` + JS. El host ejecuta
//!    el código de la extensión en un proceso Node.js separado (el mismo
//!    modelo que usa VSCode con su "extension host") y expone un puente con
//!    el subconjunto de la API `vscode.*` que soportemos.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Descriptor de un servidor de lenguaje asociado a un tipo de archivo.
#[derive(Debug, Clone)]
pub struct LanguageServerDescriptor {
    pub id: String,
    pub languages: Vec<String>,
    pub command: String,
    pub args: Vec<String>,
}

/// Contrato mínimo que cumplirá el host de extensiones.
pub trait ExtensionHost {
    fn name(&self) -> &str;
    fn start(&mut self) -> Result<(), String>;
    fn shutdown(&mut self) -> Result<(), String>;
}

/// Host no-op: evita que la app dependa de Node.js durante la fase 1.
pub struct NullHost;

impl ExtensionHost for NullHost {
    fn name(&self) -> &str {
        "null"
    }
    fn start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn shutdown(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }
}
