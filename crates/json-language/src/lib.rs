//! Servidor de lenguaje de JSON. Hace lo mismo que el de VS Code, del que se tradujo, sin necesitar un
//! proceso de Node: `server::run` habla el protocolo por la entrada y la salida estandar.

mod ast;
mod completion;
mod diagnostics;
mod draft;
mod features;
mod format;
mod jsregex;
mod l10n;
mod resolve;
mod scanner;
mod schema;
pub mod server;
mod sort;
mod tasks;
mod text;
mod uri;
mod validate;
pub mod value;
