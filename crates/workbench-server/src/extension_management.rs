//! Canal `extensions` de VS Code (`ExtensionManagementChannel`): instalar, desinstalar y listar.

mod download;
mod files;
mod gallery;
mod import;
mod install;
mod installed;
mod metadata;
mod uninstall;
mod versions;
mod vsix;

use crate::channel::{Cancellations, Channel, EventSink, IpcError, Subscription};
use crate::environment::remote_uri;
use crate::extensions_channel::{compare_versions, localize, read_object};
use crate::value::Value;
use serde_json::{Map, Value as Json, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use download::*;
use files::*;
use gallery::*;
use install::*;
use installed::*;
use versions::*;
use vsix::*;
pub(crate) use files::uri_json_to_path;

const EXT_TYPE_SYSTEM: i64 = 0;
const EXT_TYPE_USER: i64 = 1;

const MAX_ZIP_ENTRIES: usize = 100_000;
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

const EVENTS: &[&str] = &[
    "onInstallExtension",
    "onDidInstallExtensions",
    "onUninstallExtension",
    "onDidUninstallExtension",
    "onDidUpdateExtensionMetadata",
];

#[derive(Default)]
struct Listeners {
    next_id: u64,
    by_event: HashMap<String, Vec<(u64, EventSink)>>,
}

struct EventSub {
    listeners: Arc<Mutex<Listeners>>,
    event: String,
    id: u64,
}

impl Drop for EventSub {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.listeners.lock() {
            if let Some(list) = guard.by_event.get_mut(&self.event) {
                list.retain(|(id, _)| *id != self.id);
            }
        }
    }
}

/// Borra una carpeta temporal si no se renombra antes de salir del ambito.
struct TempDirGuard(Option<PathBuf>);

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap()
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

pub struct ExtensionManagement {
    user_dir: PathBuf,
    builtin_dir: PathBuf,
    authority: String,
    product_version: ProductVersion,
    gallery: Arc<dyn GalleryProvider>,
    op_lock: Mutex<()>,
    listeners: Arc<Mutex<Listeners>>,
    imports: Cancellations,
}

impl ExtensionManagement {
    pub fn new(user_dir: &Path, builtin_dir: &Path, authority: &str) -> Self {
        let (gallery_base_url, product_version) = load_product_config(builtin_dir);
        let gallery = Arc::new(OpenVsxGallery::new(&gallery_base_url));
        Self::with_dependencies(user_dir, builtin_dir, authority, gallery, product_version)
    }

    fn with_dependencies(
        user_dir: &Path,
        builtin_dir: &Path,
        authority: &str,
        gallery: Arc<dyn GalleryProvider>,
        product_version: ProductVersion,
    ) -> Self {
        let service = Self {
            user_dir: user_dir.to_path_buf(),
            builtin_dir: builtin_dir.to_path_buf(),
            authority: authority.to_owned(),
            product_version,
            gallery,
            op_lock: Mutex::new(()),
            listeners: Arc::new(Mutex::new(Listeners::default())),
            imports: Cancellations::default(),
        };
        let _ = service.clean_up();
        service
    }

    fn default_profile_uri(&self) -> Json {
        remote_uri(&self.authority, &self.user_dir.join("extensions.json"))
    }

    fn profile_uri(&self, incoming: Option<&Json>) -> Json {
        match incoming.and_then(|v| uri_json_to_path(v).ok()) {
            Some(path) => remote_uri(&self.authority, &path),
            None => self.default_profile_uri(),
        }
    }

    fn emit(&self, event: &str, payload: Json) {
        let sinks: Vec<(u64, EventSink)> = {
            let Ok(guard) = self.listeners.lock() else { return };
            guard.by_event.get(event).cloned().unwrap_or_default()
        };
        let mut dead = Vec::new();
        for (id, sink) in sinks {
            if !sink(Value::Json(payload.clone())) {
                dead.push(id);
            }
        }
        if !dead.is_empty() {
            if let Ok(mut guard) = self.listeners.lock() {
                if let Some(list) = guard.by_event.get_mut(event) {
                    list.retain(|(id, _)| !dead.contains(id));
                }
            }
        }
    }

    fn resolve_user_folder(&self, local: &Json) -> Result<String, IpcError> {
        if let Some(loc) = local.get("location") {
            if let Ok(path) = uri_json_to_path(loc) {
                if let Some(folder) = folder_inside_dir(&self.user_dir, &path) {
                    if self.user_dir.join(&folder).is_dir() {
                        return Ok(folder);
                    }
                }
            }
        }
        if let Some(id) = local
            .get("identifier")
            .and_then(|i| i.get("id"))
            .and_then(Json::as_str)
        {
            if let Some((_, folder)) = self.find_user_folders_by_id(id).into_iter().next() {
                return Ok(folder);
            }
        }
        Err(IpcError::new("NotFound", "Extension de usuario no encontrada"))
    }

    fn zip_extension(&self, local: &Json) -> Result<Json, IpcError> {
        let loc = local
            .get("location")
            .ok_or_else(|| IpcError::new("Invalid", "Falta location en extension"))?;
        let dir = uri_json_to_path(loc)?;
        if !dir.is_dir() {
            return Err(IpcError::new("NotFound", "Directorio de extension no encontrado"));
        }
        let downloads_dir = self.user_dir.join(".downloads");
        fs::create_dir_all(&downloads_dir).map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        let out_path = downloads_dir.join(format!("{}.vsix", random_hex(12)?));
        let file = File::create(&out_path).map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        write_dir_to_zip(&dir, &dir, &mut writer, opts)?;
        writer.finish().map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        Ok(remote_uri(&self.authority, &out_path))
    }
}

impl Channel for ExtensionManagement {
    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        let args = arg.as_array().unwrap_or(&[]);
        match command {
            "getTargetPlatform" => Ok(Value::String(current_target_platform().to_owned())),
            "getExtensionsControlManifest" => Ok(Value::Json(json!({
                "malicious": [],
                "deprecated": {},
                "search": [],
                "autoUpdate": {}
            }))),
            "getInstalled" => {
                let filter_type = args.first().and_then(Value::as_i64);
                let language = args.get(3).and_then(Value::as_str).unwrap_or("en");
                Ok(Value::Json(Json::Array(self.get_installed(filter_type, language))))
            }
            "getManifest" => {
                let uri = args
                    .first()
                    .ok_or_else(|| IpcError::new("Invalid", "Falta URI de VSIX"))?;
                Ok(Value::Json(self.get_manifest(uri)?))
            }
            "install" => {
                let uri = args
                    .first()
                    .ok_or_else(|| IpcError::new("Invalid", "Falta URI de VSIX"))?;
                let options = args.get(1).and_then(Value::as_json);
                Ok(Value::Json(self.install_vsix(uri, options)?))
            }
            "installFromGallery" => {
                let gallery = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension de galeria"))?;
                let options = args.get(1).and_then(Value::as_json);
                Ok(Value::Json(self.install_from_gallery(gallery, options)?))
            }
            "installGalleryExtensions" => {
                // Por el protocolo las listas llegan como `Value::Array`, no como JSON.
                let list = args.first().cloned().map(Value::into_json);
                let list = list
                    .as_ref()
                    .and_then(Json::as_array)
                    .ok_or_else(|| IpcError::new("Invalid", "Se esperaba lista de extensiones"))?;
                Ok(Value::Json(self.install_gallery_extensions(list)?))
            }
            // De Obsidium: [id para cancelar, extensiones, opciones].
            "obsidiumImport" => {
                let args = arg.into_json();
                let ids: Vec<String> = args[1].as_array().into_iter().flatten().filter_map(Json::as_str).map(str::to_owned).collect();
                let running = self.imports.start(args[0].as_str().unwrap_or_default());
                Ok(Value::Json(self.import_extensions(&ids, &args[2], &running)))
            }
            "obsidiumCancelImport" => {
                self.imports.cancel(args.first().and_then(Value::as_str).unwrap_or_default());
                Ok(Value::Undefined)
            }
            "uninstall" => {
                let local = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension local"))?;
                let options = args.get(1).and_then(Value::as_json);
                self.uninstall_extensions(&[(local, options)])?;
                Ok(Value::Undefined)
            }
            "uninstallExtensions" => {
                // Por el protocolo las listas llegan como `Value::Array`, no como JSON.
                let list = args.first().cloned().map(Value::into_json);
                let list = list
                    .as_ref()
                    .and_then(Json::as_array)
                    .ok_or_else(|| IpcError::new("Invalid", "Se esperaba lista de extensiones"))?;
                let mut items = Vec::with_capacity(list.len());
                for item in list {
                    let local = item
                        .get("extension")
                        .ok_or_else(|| IpcError::new("Invalid", "Falta extension en uninstallExtensions"))?;
                    items.push((local, item.get("options")));
                }
                self.uninstall_extensions(&items)?;
                Ok(Value::Undefined)
            }
            "updateMetadata" => {
                let local = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension local"))?;
                let patch = args
                    .get(1)
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta metadata"))?;
                let profile = args.get(2).and_then(Value::as_json);
                Ok(Value::Json(self.update_metadata(local, patch, profile)?))
            }
            "resetPinnedStateForAllUserExtensions" => {
                let pinned = args
                    .first()
                    .and_then(Value::as_json)
                    .and_then(Json::as_bool)
                    .unwrap_or(false);
                self.reset_pinned_all(pinned)?;
                Ok(Value::Undefined)
            }
            "toggleApplicationScope" => {
                let local = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension local"))?;
                let profile = args.get(1).and_then(Value::as_json);
                Ok(Value::Json(self.toggle_application_scope(local, profile)?))
            }
            "download" => {
                let gallery = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension de galeria"))?;
                Ok(Value::Json(self.download_gallery(gallery)?))
            }
            "zip" => {
                let local = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension local"))?;
                Ok(Value::Json(self.zip_extension(local)?))
            }
            "cleanUp" => {
                self.clean_up()?;
                Ok(Value::Undefined)
            }
            _ => Err(IpcError::new("Error", format!("Comando no disponible: {command}"))),
        }
    }

    fn listen(&self, event: &str, _arg: Value, sink: EventSink) -> Result<Subscription, IpcError> {
        if !EVENTS.contains(&event) {
            return Err(IpcError::new("Error", format!("Evento no disponible: {event}")));
        }
        let mut guard = self
            .listeners
            .lock()
            .map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;
        guard.next_id += 1;
        let id = guard.next_id;
        guard.by_event.entry(event.to_owned()).or_default().push((id, sink));
        Ok(Box::new(EventSub {
            listeners: self.listeners.clone(),
            event: event.to_owned(),
            id,
        }))
    }
}

#[cfg(test)]
mod tests;
