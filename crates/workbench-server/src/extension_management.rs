//! Canal `extensions` de VS Code (`ExtensionManagementChannel`): instalar, desinstalar y listar.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::environment::remote_uri;
use crate::value::Value;
use serde_json::{Map, Value as Json, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const EXT_TYPE_SYSTEM: i64 = 0;
const EXT_TYPE_USER: i64 = 1;

const OP_INSTALL: i32 = 2;
const OP_UPDATE: i32 = 3;

const MAX_ZIP_ENTRIES: usize = 100_000;
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SHA256_BODY_BYTES: u64 = 4096;
const MAX_REDIRECTS: usize = 10;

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
    op_lock: Mutex<()>,
    listeners: Arc<Mutex<Listeners>>,
}

impl ExtensionManagement {
    pub fn new(user_dir: &Path, builtin_dir: &Path, authority: &str) -> Self {
        let service = Self {
            user_dir: user_dir.to_path_buf(),
            builtin_dir: builtin_dir.to_path_buf(),
            authority: authority.to_owned(),
            op_lock: Mutex::new(()),
            listeners: Arc::new(Mutex::new(Listeners::default())),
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

    fn get_installed(&self, filter_type: Option<i64>, language: &str) -> Vec<Json> {
        let mut out = Vec::new();
        if filter_type.is_none() || filter_type == Some(EXT_TYPE_SYSTEM) {
            out.extend(self.scan_dir(&self.builtin_dir, true, language).into_values());
        }
        if filter_type.is_none() || filter_type == Some(EXT_TYPE_USER) {
            out.extend(self.scan_dir(&self.user_dir, false, language).into_values());
        }
        out
    }

    fn scan_dir(&self, dir: &Path, builtin: bool, language: &str) -> BTreeMap<String, Json> {
        let obsolete = if builtin {
            Map::new()
        } else {
            read_json_object(&self.user_dir.join(".obsolete"))
        };
        let mut found: BTreeMap<String, Json> = BTreeMap::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let folder = entry.file_name().to_string_lossy().into_owned();
            if folder.starts_with('.')
                || folder.ends_with(".vsctmp")
                || !path.is_dir()
                || (!builtin && obsolete.get(&folder) == Some(&Json::Bool(true)))
            {
                continue;
            }
            let Some((id, local)) = self.read_local_extension(&path, builtin, language) else {
                continue;
            };
            let is_newer = found.get(&id).is_none_or(|old| {
                compare_versions(&local["manifest"]["version"], &old["manifest"]["version"]).is_ge()
            });
            if is_newer {
                found.insert(id, local);
            }
        }
        found
    }

    fn read_local_extension(&self, dir: &Path, builtin: bool, language: &str) -> Option<(String, Json)> {
        let mut manifest = read_json_object(&dir.join("package.json"));
        let text = |key: &str| manifest.get(key)?.as_str().filter(|s| !s.is_empty());
        let publisher = text("publisher")?.to_owned();
        let name = text("name")?.to_owned();
        text("version")?;

        let metadata = manifest
            .remove("__metadata")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();

        let mut messages = read_json_object(&dir.join("package.nls.json"));
        if !language.is_empty() && !language.eq_ignore_ascii_case("en") {
            messages.extend(read_json_object(
                &dir.join(format!("package.nls.{}.json", language.to_ascii_lowercase())),
            ));
        }
        if !messages.is_empty() {
            manifest.values_mut().for_each(|v| localize(v, &messages));
        }

        let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
        let uuid = metadata.get("id").and_then(Json::as_str).filter(|s| !s.is_empty());
        let mut identifier = Map::new();
        identifier.insert("id".into(), Json::String(id.clone()));
        if let Some(u) = uuid {
            identifier.insert("uuid".into(), Json::String(u.to_owned()));
        }

        let target_platform = metadata
            .get("targetPlatform")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("undefined");

        let source = metadata
            .get("source")
            .and_then(Json::as_str)
            .unwrap_or(if uuid.is_some() { "gallery" } else { "vsix" });

        let (readme_url, changelog_url) = self.find_doc_urls(dir);

        let mut local = json!({
            "identifier": Json::Object(identifier),
            "type": if builtin { EXT_TYPE_SYSTEM } else { EXT_TYPE_USER },
            "isBuiltin": builtin || meta_bool(&metadata, "isBuiltin"),
            "location": remote_uri(&self.authority, dir),
            "manifest": Json::Object(manifest),
            "targetPlatform": target_platform,
            "validations": [],
            "isValid": true,
            "publisherId": metadata.get("publisherId").and_then(Json::as_str).map(|s| Json::String(s.to_owned())).unwrap_or(Json::Null),
            "isApplicationScoped": meta_bool(&metadata, "isApplicationScoped"),
            "isMachineScoped": meta_bool(&metadata, "isMachineScoped"),
            "isPreReleaseVersion": meta_bool(&metadata, "isPreReleaseVersion"),
            "hasPreReleaseVersion": meta_bool(&metadata, "hasPreReleaseVersion"),
            "preRelease": meta_bool(&metadata, "preRelease"),
            "updated": meta_bool(&metadata, "updated"),
            "pinned": meta_bool(&metadata, "pinned"),
            "forceAutoUpdate": false,
            "private": meta_bool(&metadata, "private"),
            "isWorkspaceScoped": false,
            "source": source,
            "size": metadata.get("size").and_then(Json::as_u64).unwrap_or(0),
        });

        let obj = local.as_object_mut()?;
        if let Some(url) = readme_url {
            obj.insert("readmeUrl".into(), url);
        }
        if let Some(url) = changelog_url {
            obj.insert("changelogUrl".into(), url);
        }
        if let Some(pdn) = metadata.get("publisherDisplayName").and_then(Json::as_str) {
            obj.insert("publisherDisplayName".into(), Json::String(pdn.to_owned()));
        }
        if let Some(ts) = metadata.get("installedTimestamp").and_then(Json::as_u64) {
            obj.insert("installedTimestamp".into(), Json::from(ts));
        }

        Some((id, local))
    }

    fn find_doc_urls(&self, dir: &Path) -> (Option<Json>, Option<Json>) {
        let mut readme = None;
        let mut changelog = None;
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if readme.is_none() && matches!(lower.as_str(), "readme" | "readme.md" | "readme.txt") {
                readme = Some(remote_uri(&self.authority, &path));
            } else if changelog.is_none()
                && matches!(lower.as_str(), "changelog" | "changelog.md" | "changelog.txt")
            {
                changelog = Some(remote_uri(&self.authority, &path));
            }
        }
        (readme, changelog)
    }

    fn get_manifest(&self, vsix_uri: &Value) -> Result<Json, IpcError> {
        let path = uri_value_to_path(vsix_uri)?;
        read_vsix_manifest(&path)
    }

    fn install_vsix(&self, vsix_uri: &Value, options: Option<&Json>) -> Result<Json, IpcError> {
        let path = uri_value_to_path(vsix_uri)?;
        let manifest = read_vsix_manifest(&path)?;
        let (publisher, name, _version) = validate_manifest_identity(&manifest)?;
        let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
        let profile = self.profile_uri(options.and_then(|o| o.get("profileLocation")));
        let app_scoped = options
            .and_then(|o| o.get("isApplicationScoped"))
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let source = remote_uri(&self.authority, &path);

        self.emit(
            "onInstallExtension",
            json!({
                "identifier": { "id": id },
                "source": source,
                "profileLocation": profile,
                "applicationScoped": app_scoped,
            }),
        );

        match self.install_from_local_vsix(&path, None, "undefined", None, options) {
            Ok((local, operation)) => {
                let result = build_install_result(
                    local["identifier"].clone(),
                    operation,
                    source,
                    Some(local.clone()),
                    None,
                    profile,
                    options,
                );
                self.emit("onDidInstallExtensions", Json::Array(vec![result]));
                Ok(local)
            }
            Err(err) => {
                let result = build_install_result(
                    json!({ "id": id }),
                    OP_INSTALL,
                    source,
                    None,
                    Some(&err),
                    profile,
                    options,
                );
                self.emit("onDidInstallExtensions", Json::Array(vec![result]));
                Err(err)
            }
        }
    }

    fn install_from_gallery(&self, gallery: &Json, options: Option<&Json>) -> Result<Json, IpcError> {
        let result = self.install_gallery_one(gallery, options);
        self.emit("onDidInstallExtensions", Json::Array(vec![result.event.clone()]));
        result.outcome
    }

    fn install_gallery_extensions(&self, infos: &[Json]) -> Result<Json, IpcError> {
        let mut results = Vec::with_capacity(infos.len());
        for info in infos {
            let Some(gallery) = info.get("extension") else {
                return Err(IpcError::new("Invalid", "Falta extension en installGalleryExtensions"));
            };
            let options = info.get("options");
            let single = self.install_gallery_one(gallery, options);
            results.push(single.event);
        }
        self.emit("onDidInstallExtensions", Json::Array(results.clone()));
        Ok(Json::Array(results))
    }

    fn install_gallery_one(&self, gallery: &Json, options: Option<&Json>) -> SingleInstall {
        let profile = self.profile_uri(options.and_then(|o| o.get("profileLocation")));
        let identifier = gallery_identifier_json(gallery);
        let expected_id = gallery_extension_id(gallery);
        let app_scoped = options
            .and_then(|o| o.get("isApplicationScoped"))
            .and_then(Json::as_bool)
            .unwrap_or(false);

        self.emit(
            "onInstallExtension",
            json!({
                "identifier": identifier,
                "source": gallery,
                "profileLocation": profile,
                "applicationScoped": app_scoped,
            }),
        );

        let run = || -> Result<(Json, i32), IpcError> {
            let expected_id = expected_id
                .as_deref()
                .ok_or_else(|| IpcError::new("Invalid", "Falta identificador de extension"))?;
            let dl = select_gallery_download(gallery, current_target_platform())?;
            let (vsix_path, _cleanup_file) = self.download_verified_vsix(&dl)?;
            self.install_from_local_vsix(
                &vsix_path,
                Some(expected_id),
                &dl.target_platform,
                Some(gallery),
                options,
            )
        };

        match run() {
            Ok((local, operation)) => {
                let event = build_install_result(
                    local["identifier"].clone(),
                    operation,
                    gallery.clone(),
                    Some(local.clone()),
                    None,
                    profile,
                    options,
                );
                SingleInstall { outcome: Ok(local), event }
            }
            Err(err) => {
                let event = build_install_result(
                    identifier,
                    OP_INSTALL,
                    gallery.clone(),
                    None,
                    Some(&err),
                    profile,
                    options,
                );
                SingleInstall { outcome: Err(err), event }
            }
        }
    }

    fn download_gallery(&self, gallery: &Json) -> Result<Json, IpcError> {
        let expected_id = gallery_extension_id(gallery)
            .ok_or_else(|| IpcError::new("Invalid", "Falta identificador de extension"))?;
        let dl = select_gallery_download(gallery, current_target_platform())?;
        let (path, mut cleanup) = self.download_verified_vsix(&dl)?;
        let manifest = read_vsix_manifest(&path)?;
        let (publisher, name, _) = validate_manifest_identity(&manifest)?;
        let actual_id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
        if !actual_id.eq_ignore_ascii_case(&expected_id) {
            return Err(IpcError::new(
                "Invalid",
                format!("El VSIX contiene {actual_id}, pero se pidio {expected_id}"),
            ));
        }
        cleanup.disarm();
        Ok(remote_uri(&self.authority, &path))
    }

    fn download_verified_vsix(&self, dl: &GalleryDownload) -> Result<(PathBuf, TempFileGuard), IpcError> {
        let downloads_dir = self.user_dir.join(".downloads");
        fs::create_dir_all(&downloads_dir)
            .map_err(|e| IpcError::new("DownloadFailedWriting", e.to_string()))?;
        let dest = downloads_dir.join(format!("{}.vsix", random_hex(12)?));
        let guard = TempFileGuard(Some(dest.clone()));

        let expected_hex = match &dl.expected_sha256 {
            Some(ExpectedSha256::Hex(h)) => Some(h.clone()),
            Some(ExpectedSha256::Url(u)) => Some(fetch_sha256_text(u)?),
            None => None,
        };

        let header_hash = match download_https_to_file(&dl.uri, &dest) {
            Ok(h) => h,
            Err(first_err) => {
                let _ = fs::remove_file(&dest);
                match dl.fallback_uri.as_deref().filter(|f| *f != dl.uri) {
                    Some(fallback) => download_https_to_file(fallback, &dest).map_err(|_| first_err)?,
                    None => return Err(first_err),
                }
            }
        };

        let expected = expected_hex.or(header_hash);
        if let Some(expected) = expected {
            verify_file_sha256(&dest, &expected)?;
        }

        Ok((dest, guard))
    }

    fn install_from_local_vsix(
        &self,
        vsix_path: &Path,
        expected_id: Option<&str>,
        target_platform: &str,
        gallery: Option<&Json>,
        options: Option<&Json>,
    ) -> Result<(Json, i32), IpcError> {
        fs::create_dir_all(&self.user_dir)
            .map_err(|e| IpcError::new("Extract", e.to_string()))?;

        let temp_path = self.user_dir.join(format!(".tmp-{}", random_hex(12)?));
        fs::create_dir_all(&temp_path)
            .map_err(|e| IpcError::new("Extract", e.to_string()))?;
        let mut temp_guard = TempDirGuard::new(temp_path.clone());

        let extracted_size = extract_vsix_secure(
            vsix_path,
            temp_guard.path(),
            MAX_ZIP_ENTRIES,
            MAX_EXTRACTED_BYTES,
        )?;

        let pkg_path = temp_guard.path().join("package.json");
        let mut manifest = read_json_object_strict(&pkg_path)?;
        let (publisher, name, version) = validate_manifest_identity(&Json::Object(manifest.clone()))?;
        let actual_id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());

        if let Some(req) = expected_id {
            if !actual_id.eq_ignore_ascii_case(req) {
                return Err(IpcError::new(
                    "Invalid",
                    format!("El VSIX contiene {actual_id}, pero se pidio {req}"),
                ));
            }
        }

        let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;

        let existing_dirs = self.find_user_folders_by_id(&actual_id);
        let existing_local = existing_dirs
            .first()
            .and_then(|(p, _)| self.read_local_extension(p, false, "en"))
            .map(|(_, l)| l);
        let is_update = existing_local.is_some();
        let operation = options
            .and_then(|o| o.get("operation"))
            .and_then(Json::as_i64)
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or(if is_update { OP_UPDATE } else { OP_INSTALL });

        let metadata = build_install_metadata(
            extracted_size,
            target_platform,
            gallery,
            options,
            existing_local.as_ref(),
            is_update,
        );
        manifest.insert("__metadata".into(), Json::Object(metadata));
        write_json_pretty(&pkg_path, &Json::Object(manifest))?;

        let folder_name = extension_folder_name(&publisher, &name, &version, target_platform);
        let target_dir = self.user_dir.join(&folder_name);
        atomic_install_dir(temp_guard.path(), &target_dir, &self.user_dir)?;
        temp_guard.disarm();

        // Quita la nueva carpeta de .obsolete y marca versiones previas distintas como obsoletas.
        let mut obsolete = read_json_object(&self.user_dir.join(".obsolete"));
        obsolete.remove(&folder_name);
        for (_, old_folder) in &existing_dirs {
            if old_folder != &folder_name {
                obsolete.insert(old_folder.clone(), Json::Bool(true));
            }
        }
        write_obsolete(&self.user_dir, &obsolete)?;

        let (_, local) = self
            .read_local_extension(&target_dir, false, "en")
            .ok_or_else(|| IpcError::new("ScanningExtension", "No se pudo leer la extension instalada"))?;
        Ok((local, operation))
    }

    fn find_user_folders_by_id(&self, target_id: &str) -> Vec<(PathBuf, String)> {
        let obsolete = read_json_object(&self.user_dir.join(".obsolete"));
        let mut matches = Vec::new();
        for entry in fs::read_dir(&self.user_dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let folder = entry.file_name().to_string_lossy().into_owned();
            if folder.starts_with('.')
                || folder.ends_with(".vsctmp")
                || !path.is_dir()
                || obsolete.get(&folder) == Some(&Json::Bool(true))
            {
                continue;
            }
            let manifest = read_json_object(&path.join("package.json"));
            let (Some(pub_s), Some(name_s)) = (
                manifest.get("publisher").and_then(Json::as_str),
                manifest.get("name").and_then(Json::as_str),
            ) else {
                continue;
            };
            let id = format!("{}.{}", pub_s.to_ascii_lowercase(), name_s.to_ascii_lowercase());
            if id.eq_ignore_ascii_case(target_id) {
                matches.push((path, folder));
            }
        }
        matches
    }

    fn uninstall(&self, local: &Json, options: Option<&Json>) -> Result<(), IpcError> {
        let profile = self.profile_uri(options.and_then(|o| o.get("profileLocation")));
        let identifier = local
            .get("identifier")
            .cloned()
            .unwrap_or_else(|| json!({ "id": "" }));
        let app_scoped = local
            .get("isApplicationScoped")
            .and_then(Json::as_bool)
            .unwrap_or(false);

        self.emit(
            "onUninstallExtension",
            json!({
                "identifier": identifier,
                "profileLocation": profile,
                "applicationScoped": app_scoped,
            }),
        );

        let res = self.mark_extension_obsolete(local);
        match res {
            Ok(()) => {
                self.emit(
                    "onDidUninstallExtension",
                    json!({
                        "identifier": identifier,
                        "profileLocation": profile,
                        "applicationScoped": app_scoped,
                    }),
                );
                Ok(())
            }
            Err(err) => {
                self.emit(
                    "onDidUninstallExtension",
                    json!({
                        "identifier": identifier,
                        "error": err.message,
                        "profileLocation": profile,
                        "applicationScoped": app_scoped,
                    }),
                );
                Err(err)
            }
        }
    }

    fn mark_extension_obsolete(&self, local: &Json) -> Result<(), IpcError> {
        if local.get("type").and_then(Json::as_i64) == Some(EXT_TYPE_SYSTEM)
            || local.get("isBuiltin").and_then(Json::as_bool) == Some(true)
        {
            return Err(IpcError::new("Unsupported", "No se puede desinstalar una extension integrada"));
        }

        let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;

        let folder = self.resolve_user_folder(local)?;
        let mut obsolete = read_json_object(&self.user_dir.join(".obsolete"));
        obsolete.insert(folder, Json::Bool(true));
        write_obsolete(&self.user_dir, &obsolete)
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

    fn update_metadata(
        &self,
        local: &Json,
        patch: &Json,
        profile_arg: Option<&Json>,
    ) -> Result<Json, IpcError> {
        let Some(patch_map) = patch.as_object() else {
            return Err(IpcError::new("UpdateMetadata", "Se esperaba objeto metadata"));
        };
        let profile = self.profile_uri(profile_arg);
        let updated = {
            let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;
            let folder = self.resolve_user_folder(local)?;
            let dir = self.user_dir.join(&folder);
            self.apply_metadata_patch(&dir, patch_map)?
        };
        self.emit(
            "onDidUpdateExtensionMetadata",
            json!({ "local": updated, "profileLocation": profile }),
        );
        Ok(updated)
    }

    fn apply_metadata_patch(&self, dir: &Path, patch: &Map<String, Json>) -> Result<Json, IpcError> {
        let pkg_path = dir.join("package.json");
        let mut manifest = read_json_object_strict(&pkg_path)?;
        let mut meta = manifest
            .get("__metadata")
            .and_then(Json::as_object)
            .cloned()
            .unwrap_or_default();

        for (k, v) in patch {
            if v.is_null() {
                meta.remove(k);
            } else {
                meta.insert(k.clone(), v.clone());
            }
        }
        if patch.get("isPreReleaseVersion") == Some(&Json::Bool(true)) {
            meta.insert("preRelease".into(), Json::Bool(true));
            meta.insert("hasPreReleaseVersion".into(), Json::Bool(true));
        }
        for key in ["isMachineScoped", "isBuiltin", "pinned"] {
            if patch.get(key) == Some(&Json::Bool(false)) {
                meta.remove(key);
            }
        }

        manifest.insert("__metadata".into(), Json::Object(meta));
        write_json_pretty(&pkg_path, &Json::Object(manifest))?;
        self.read_local_extension(dir, false, "en")
            .map(|(_, l)| l)
            .ok_or_else(|| IpcError::new("ScanningExtension", "No se pudo releer la extension"))
    }

    fn reset_pinned_all(&self, pinned: bool) -> Result<(), IpcError> {
        let profile = self.default_profile_uri();
        let updated_list = {
            let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;
            let obsolete = read_json_object(&self.user_dir.join(".obsolete"));
            let mut patch = Map::new();
            patch.insert("pinned".into(), Json::Bool(pinned));
            let mut updated = Vec::new();
            for entry in fs::read_dir(&self.user_dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let folder = entry.file_name().to_string_lossy().into_owned();
                if folder.starts_with('.')
                    || folder.ends_with(".vsctmp")
                    || !path.is_dir()
                    || obsolete.get(&folder) == Some(&Json::Bool(true))
                {
                    continue;
                }
                if let Ok(local) = self.apply_metadata_patch(&path, &patch) {
                    updated.push(local);
                }
            }
            updated
        };
        for local in updated_list {
            self.emit(
                "onDidUpdateExtensionMetadata",
                json!({ "local": local, "profileLocation": profile }),
            );
        }
        Ok(())
    }

    fn toggle_application_scope(
        &self,
        local: &Json,
        profile_arg: Option<&Json>,
    ) -> Result<Json, IpcError> {
        let profile = self.profile_uri(profile_arg);
        let updated = {
            let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;
            let folder = self.resolve_user_folder(local)?;
            let dir = self.user_dir.join(&folder);
            let pkg = read_json_object_strict(&dir.join("package.json"))?;
            let current = pkg
                .get("__metadata")
                .and_then(|m| m.get("isApplicationScoped"))
                .and_then(Json::as_bool)
                .unwrap_or(false);
            let mut patch = Map::new();
            if current {
                patch.insert("isApplicationScoped".into(), Json::Null);
            } else {
                patch.insert("isApplicationScoped".into(), Json::Bool(true));
            }
            self.apply_metadata_patch(&dir, &patch)?
        };
        self.emit(
            "onDidUpdateExtensionMetadata",
            json!({ "local": updated, "profileLocation": profile }),
        );
        Ok(updated)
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

    fn clean_up(&self) -> Result<(), IpcError> {
        let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;
        if !self.user_dir.is_dir() {
            return Ok(());
        }

        // Borra carpetas temporales de instalaciones interrumpidas o borrados previos.
        for entry in fs::read_dir(&self.user_dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() && (name.starts_with(".tmp-") || name.ends_with(".vsctmp")) {
                let _ = fs::remove_dir_all(&path);
            }
        }

        let obsolete_path = self.user_dir.join(".obsolete");
        let mut obsolete = read_json_object(&obsolete_path);
        if obsolete.is_empty() {
            return Ok(());
        }
        let folders: Vec<String> = obsolete
            .iter()
            .filter_map(|(k, v)| (v == &Json::Bool(true)).then(|| k.clone()))
            .collect();
        for folder in folders {
            if !is_safe_single_folder_name(&folder) {
                obsolete.remove(&folder);
                continue;
            }
            let target = self.user_dir.join(&folder);
            if !target.exists() || fs::remove_dir_all(&target).is_ok() {
                obsolete.remove(&folder);
            }
        }
        write_obsolete(&self.user_dir, &obsolete)
    }
}

struct SingleInstall {
    outcome: Result<Json, IpcError>,
    event: Json,
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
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
            "uninstall" => {
                let local = args
                    .first()
                    .and_then(Value::as_json)
                    .ok_or_else(|| IpcError::new("Invalid", "Falta extension local"))?;
                let options = args.get(1).and_then(Value::as_json);
                self.uninstall(local, options)?;
                Ok(Value::Undefined)
            }
            "uninstallExtensions" => {
                // Por el protocolo las listas llegan como `Value::Array`, no como JSON.
                let list = args.first().cloned().map(Value::into_json);
                let list = list
                    .as_ref()
                    .and_then(Json::as_array)
                    .ok_or_else(|| IpcError::new("Invalid", "Se esperaba lista de extensiones"))?;
                for item in list {
                    let local = item
                        .get("extension")
                        .ok_or_else(|| IpcError::new("Invalid", "Falta extension en uninstallExtensions"))?;
                    self.uninstall(local, item.get("options"))?;
                }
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

fn current_target_platform() -> &'static str {
    if cfg!(windows) {
        match std::env::consts::ARCH {
            "x86_64" => "win32-x64",
            "aarch64" => "win32-arm64",
            _ => "unknown",
        }
    } else if cfg!(target_os = "macos") {
        match std::env::consts::ARCH {
            "x86_64" => "darwin-x64",
            "aarch64" => "darwin-arm64",
            _ => "unknown",
        }
    } else if cfg!(target_os = "linux") {
        match std::env::consts::ARCH {
            "x86_64" => "linux-x64",
            "aarch64" => "linux-arm64",
            "arm" => "linux-armhf",
            _ => "unknown",
        }
    } else {
        "unknown"
    }
}

fn extension_folder_name(publisher: &str, name: &str, version: &str, target_platform: &str) -> String {
    let base = format!(
        "{}.{}-{}",
        publisher.to_ascii_lowercase(),
        name.to_ascii_lowercase(),
        version.to_ascii_lowercase()
    );
    match target_platform {
        "" | "undefined" | "universal" | "unknown" => base,
        platform => format!("{base}-{}", platform.to_ascii_lowercase()),
    }
}

fn build_install_metadata(
    size: u64,
    target_platform: &str,
    gallery: Option<&Json>,
    options: Option<&Json>,
    existing: Option<&Json>,
    is_update: bool,
) -> Map<String, Json> {
    let mut meta = Map::new();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    meta.insert("installedTimestamp".into(), Json::from(now_ms));
    meta.insert("size".into(), Json::from(size));
    meta.insert("targetPlatform".into(), Json::String(target_platform.to_owned()));
    meta.insert(
        "source".into(),
        Json::String(if gallery.is_some() { "gallery" } else { "vsix" }.into()),
    );

    let opt_bool = |k: &str| options.and_then(|o| o.get(k)).and_then(Json::as_bool);
    let old_bool = |k: &str| existing.and_then(|e| e.get(k)).and_then(Json::as_bool).unwrap_or(false);

    if opt_bool("isApplicationScoped").unwrap_or(false) || old_bool("isApplicationScoped") {
        meta.insert("isApplicationScoped".into(), Json::Bool(true));
    }
    if opt_bool("isMachineScoped").unwrap_or(false) || old_bool("isMachineScoped") {
        meta.insert("isMachineScoped".into(), Json::Bool(true));
    }
    if opt_bool("isBuiltin").unwrap_or(false) || old_bool("isBuiltin") {
        meta.insert("isBuiltin".into(), Json::Bool(true));
    }
    let pinned = if opt_bool("installGivenVersion") == Some(true) {
        true
    } else {
        opt_bool("pinned").unwrap_or_else(|| old_bool("pinned"))
    };
    if pinned {
        meta.insert("pinned".into(), Json::Bool(true));
    }

    if let Some(g) = gallery {
        if let Some(uuid) = g
            .get("identifier")
            .and_then(|i| i.get("uuid"))
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
        {
            meta.insert("id".into(), Json::String(uuid.to_owned()));
        }
        if let Some(pid) = g.get("publisherId").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            meta.insert("publisherId".into(), Json::String(pid.to_owned()));
        }
        if let Some(pdn) = g
            .get("publisherDisplayName")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
        {
            meta.insert("publisherDisplayName".into(), Json::String(pdn.to_owned()));
        }
        let is_pre = g
            .get("properties")
            .and_then(|p| p.get("isPreReleaseVersion"))
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let has_pre = old_bool("hasPreReleaseVersion")
            || is_pre
            || g.get("hasPreReleaseVersion").and_then(Json::as_bool).unwrap_or(false);
        let pre = opt_bool("preRelease")
            .unwrap_or_else(|| opt_bool("installPreReleaseVersion").unwrap_or(false) || is_pre || old_bool("preRelease"));
        meta.insert("isPreReleaseVersion".into(), Json::Bool(is_pre));
        meta.insert("hasPreReleaseVersion".into(), Json::Bool(has_pre));
        meta.insert("preRelease".into(), Json::Bool(pre));
        meta.insert("updated".into(), Json::Bool(is_update));
        if g.get("private").and_then(Json::as_bool) == Some(true) {
            meta.insert("private".into(), Json::Bool(true));
        }
    } else if is_update {
        meta.insert("updated".into(), Json::Bool(true));
    }

    meta
}

fn build_install_result(
    identifier: Json,
    operation: i32,
    source: Json,
    local: Option<Json>,
    error: Option<&IpcError>,
    profile_location: Json,
    options: Option<&Json>,
) -> Json {
    let mut obj = Map::new();
    obj.insert("identifier".into(), identifier);
    obj.insert("operation".into(), Json::from(operation));
    obj.insert("source".into(), source);
    obj.insert("profileLocation".into(), profile_location);
    if let Some(local) = local {
        obj.insert("local".into(), local);
    }
    if let Some(err) = error {
        obj.insert("error".into(), json!({ "name": err.name, "message": err.message }));
    }
    if let Some(ctx) = options.and_then(|o| o.get("context")).filter(|v| v.is_object()) {
        obj.insert("context".into(), ctx.clone());
    }
    if let Some(app) = options.and_then(|o| o.get("isApplicationScoped")).and_then(Json::as_bool) {
        obj.insert("applicationScoped".into(), Json::Bool(app));
    }
    Json::Object(obj)
}

fn atomic_install_dir(temp_dir: &Path, target_dir: &Path, user_dir: &Path) -> Result<(), IpcError> {
    if target_dir.exists() {
        let backup_name = format!(
            "{}.{}.vsctmp",
            target_dir.file_name().unwrap_or_default().to_string_lossy(),
            random_hex(6)?
        );
        let backup = user_dir.join(backup_name);
        fs::rename(target_dir, &backup).map_err(|e| IpcError::new("Rename", e.to_string()))?;
        if let Err(err) = fs::rename(temp_dir, target_dir) {
            let _ = fs::rename(&backup, target_dir);
            return Err(IpcError::new("Rename", err.to_string()));
        }
        let _ = fs::remove_dir_all(&backup);
    } else {
        fs::rename(temp_dir, target_dir).map_err(|e| IpcError::new("Rename", e.to_string()))?;
    }
    Ok(())
}

// ---------- VSIX / ZIP seguro ----------

fn read_vsix_manifest(vsix_path: &Path) -> Result<Json, IpcError> {
    let file = File::open(vsix_path).map_err(|e| IpcError::new("Invalid", e.to_string()))?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(IpcError::new("Invalid", "Demasiadas entradas en el VSIX"));
    }

    let mut manifest_index = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
        let normalized = validate_zip_entry(&entry)?;
        if normalized == "extension/package.json" {
            manifest_index = Some(i);
        }
    }

    let idx = manifest_index
        .ok_or_else(|| IpcError::new("Invalid", "El VSIX no contiene extension/package.json"))?;
    let entry = archive
        .by_index(idx)
        .map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
    let mut raw = Vec::new();
    entry
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
    if raw.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(IpcError::new("Invalid", "package.json excede el tamano maximo"));
    }
    let text = String::from_utf8(raw).map_err(|e| IpcError::new("Invalid", e.to_string()))?;
    let manifest: Json = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| IpcError::new("Invalid", format!("package.json invalido: {e}")))?;
    validate_manifest_identity(&manifest)?;
    Ok(manifest)
}

fn extract_vsix_secure(
    vsix_path: &Path,
    dest_dir: &Path,
    max_entries: usize,
    max_bytes: u64,
) -> Result<u64, IpcError> {
    let file = File::open(vsix_path).map_err(|e| IpcError::new("Extract", e.to_string()))?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
    if archive.len() > max_entries {
        return Err(IpcError::new("Extract", "Demasiadas entradas en el VSIX"));
    }

    let mut total_bytes: u64 = 0;
    let mut declared_bytes: u64 = 0;
    let mut buf = [0u8; 64 * 1024];

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
        let normalized = validate_zip_entry(&entry)?;
        let Some(rel) = normalized.strip_prefix("extension/") else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }

        let target = dest_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| IpcError::new("Extract", e.to_string()))?;
            continue;
        }

        declared_bytes = declared_bytes.saturating_add(entry.size());
        if declared_bytes > max_bytes {
            return Err(IpcError::new("Extract", "Tamano extraido excede el limite"));
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| IpcError::new("Extract", e.to_string()))?;
        }
        let mut out = File::create(&target).map_err(|e| IpcError::new("Extract", e.to_string()))?;
        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| IpcError::new("CorruptZip", e.to_string()))?;
            if n == 0 {
                break;
            }
            total_bytes = total_bytes.saturating_add(n as u64);
            if total_bytes > max_bytes {
                return Err(IpcError::new("Extract", "Tamano extraido excede el limite"));
            }
            out.write_all(&buf[..n])
                .map_err(|e| IpcError::new("Extract", e.to_string()))?;
        }
    }

    Ok(total_bytes)
}

/// Valida que la entrada ZIP no sea symlink, absoluta, con unidad de disco ni `..`.
fn validate_zip_entry<R: Read>(entry: &zip::read::ZipFile<'_, R>) -> Result<String, IpcError> {
    if entry.is_symlink() {
        return Err(IpcError::new("Extract", "Entrada symlink rechazada en VSIX"));
    }
    if let Some(mode) = entry.unix_mode() {
        let file_type = mode & 0o170000;
        if file_type == 0o120000
            || (file_type != 0 && file_type != 0o100000 && file_type != 0o040000)
        {
            return Err(IpcError::new("Extract", "Tipo de entrada no permitido en VSIX"));
        }
    }

    let raw = entry.name();
    if raw.is_empty() || raw.contains('\0') {
        return Err(IpcError::new("Extract", "Nombre de entrada invalido en VSIX"));
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(IpcError::new("Extract", format!("Ruta absoluta rechazada: {raw}")));
    }

    let mut parts = Vec::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(IpcError::new("Extract", format!("Escape de ruta rechazado: {raw}")));
        }
        if segment.contains(':') {
            return Err(IpcError::new("Extract", format!("Unidad o stream rechazado: {raw}")));
        }
        parts.push(segment);
    }

    if parts.is_empty() {
        return Err(IpcError::new("Extract", "Entrada vacia en VSIX"));
    }
    let normalized = parts.join("/");
    for comp in Path::new(&normalized).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(IpcError::new("Extract", format!("Componente inseguro: {raw}")));
        }
    }
    Ok(normalized)
}

fn validate_manifest_identity(manifest: &Json) -> Result<(String, String, String), IpcError> {
    let field = |k: &str| {
        manifest
            .get(k)
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| IpcError::new("Invalid", format!("Falta {k} en package.json")))
    };
    let publisher = field("publisher")?;
    let name = field("name")?;
    let version = field("version")?;
    if !is_valid_id_part(publisher) || !is_valid_id_part(name) {
        return Err(IpcError::new("Invalid", "publisher o name invalido en package.json"));
    }
    if !is_valid_version(version) {
        return Err(IpcError::new("Invalid", "version invalida en package.json"));
    }
    Ok((publisher.to_owned(), name.to_owned(), version.to_owned()))
}

fn is_valid_id_part(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
}

fn is_valid_version(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
}

fn write_dir_to_zip(
    root: &Path,
    dir: &Path,
    writer: &mut ZipWriter<File>,
    opts: SimpleFileOptions,
) -> Result<(), IpcError> {
    for entry in fs::read_dir(dir).map_err(|e| IpcError::new("Unknown", e.to_string()))? {
        let entry = entry.map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            write_dir_to_zip(root, &path, writer, opts)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| IpcError::new("Unknown", e.to_string()))?;
            let zip_name = format!("extension/{}", rel.to_string_lossy().replace('\\', "/"));
            writer
                .start_file(zip_name, opts)
                .map_err(|e| IpcError::new("Unknown", e.to_string()))?;
            let mut f = File::open(&path).map_err(|e| IpcError::new("Unknown", e.to_string()))?;
            io::copy(&mut f, writer).map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        }
    }
    Ok(())
}

// ---------- Seleccion de galeria y descarga HTTPS segura ----------

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExpectedSha256 {
    Hex(String),
    Url(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GalleryDownload {
    uri: String,
    fallback_uri: Option<String>,
    target_platform: String,
    expected_sha256: Option<ExpectedSha256>,
}

fn gallery_extension_id(gallery: &Json) -> Option<String> {
    if let Some(id) = gallery
        .get("identifier")
        .and_then(|i| i.get("id"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(id.to_ascii_lowercase());
    }
    let pub_s = gallery.get("publisher").and_then(Json::as_str).filter(|s| !s.is_empty())?;
    let name_s = gallery.get("name").and_then(Json::as_str).filter(|s| !s.is_empty())?;
    Some(format!("{}.{}", pub_s.to_ascii_lowercase(), name_s.to_ascii_lowercase()))
}

fn gallery_identifier_json(gallery: &Json) -> Json {
    if let Some(id) = gallery.get("identifier").filter(|v| v.is_object()) {
        return id.clone();
    }
    json!({ "id": gallery_extension_id(gallery).unwrap_or_default() })
}

fn is_universal_platform(tp: &str) -> bool {
    tp.is_empty() || tp == "universal" || tp == "undefined"
}

fn is_compatible_platform(tp: &str, preferred: &str) -> bool {
    tp == preferred || is_universal_platform(tp)
}

fn select_gallery_download(gallery: &Json, preferred: &str) -> Result<GalleryDownload, IpcError> {
    // Si el objeto incluye una lista `versions` con plataformas, elegimos preferred y luego universal.
    if let Some(versions) = gallery.get("versions").and_then(Json::as_array) {
        if !versions.is_empty() {
            let chosen = versions
                .iter()
                .find(|v| version_target_platform(v) == preferred)
                .or_else(|| versions.iter().find(|v| is_universal_platform(version_target_platform(v))))
                .ok_or_else(|| {
                    IpcError::new(
                        "IncompatibleTargetPlatform",
                        format!("Sin asset compatible para {preferred}"),
                    )
                })?;
            let tp = version_target_platform(chosen).to_owned();
            let (uri, fallback_uri) = extract_download_urls(chosen)
                .or_else(|| extract_download_urls(gallery))
                .ok_or_else(|| IpcError::new("Download", "Falta URL de descarga en galeria"))?;
            let expected_sha256 = extract_expected_sha256(chosen).or_else(|| extract_expected_sha256(gallery));
            return Ok(GalleryDownload {
                uri,
                fallback_uri,
                target_platform: if tp.is_empty() { "universal".into() } else { tp },
                expected_sha256,
            });
        }
    }

    let declared_tp = gallery
        .get("properties")
        .and_then(|p| p.get("targetPlatform"))
        .and_then(Json::as_str)
        .or_else(|| gallery.get("targetPlatform").and_then(Json::as_str))
        .unwrap_or("undefined");

    let (mut uri, mut fallback_uri) = extract_download_urls(gallery)
        .ok_or_else(|| IpcError::new("Download", "Falta URL de descarga en galeria"))?;

    let target_platform = if is_compatible_platform(declared_tp, preferred) {
        declared_tp.to_owned()
    } else {
        let all = gallery
            .get("allTargetPlatforms")
            .and_then(Json::as_array)
            .map(|arr| arr.iter().filter_map(Json::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        let chosen = if all.contains(&preferred) {
            preferred
        } else if all.iter().any(|p| is_universal_platform(p)) {
            "universal"
        } else {
            return Err(IpcError::new(
                "IncompatibleTargetPlatform",
                format!("Plataforma incompatible: {declared_tp}"),
            ));
        };
        uri = rewrite_target_platform_param(&uri, declared_tp, chosen);
        fallback_uri = fallback_uri.map(|f| rewrite_target_platform_param(&f, declared_tp, chosen));
        chosen.to_owned()
    };

    let expected_sha256 = extract_expected_sha256(gallery);
    Ok(GalleryDownload { uri, fallback_uri, target_platform, expected_sha256 })
}

fn version_target_platform(v: &Json) -> &str {
    v.get("targetPlatform")
        .and_then(Json::as_str)
        .or_else(|| v.get("properties").and_then(|p| p.get("targetPlatform")).and_then(Json::as_str))
        .unwrap_or("universal")
}

fn extract_download_urls(obj: &Json) -> Option<(String, Option<String>)> {
    if let Some(dl) = obj.get("assets").and_then(|a| a.get("download")) {
        if let Some(uri) = dl.get("uri").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            let fallback = dl
                .get("fallbackUri")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return Some((uri.to_owned(), fallback));
        }
    }
    if let Some(files) = obj.get("files") {
        if let Some(dl) = files.get("download").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            return Some((dl.to_owned(), None));
        }
        if let Some(arr) = files.as_array() {
            for f in arr {
                if f.get("assetType").and_then(Json::as_str)
                    == Some("Microsoft.VisualStudio.Services.VSIXPackage")
                {
                    if let Some(src) = f.get("source").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                        return Some((src.to_owned(), None));
                    }
                }
            }
        }
    }
    None
}

fn rewrite_target_platform_param(url: &str, old_tp: &str, new_tp: &str) -> String {
    let needle = format!("targetPlatform={old_tp}");
    if url.contains(&needle) {
        url.replacen(&needle, &format!("targetPlatform={new_tp}"), 1)
    } else {
        url.to_owned()
    }
}

fn extract_expected_sha256(obj: &Json) -> Option<ExpectedSha256> {
    let candidates = [
        obj.get("sha256"),
        obj.get("properties").and_then(|p| p.get("sha256")),
        obj.get("assets").and_then(|a| a.get("download")).and_then(|d| d.get("sha256")),
        obj.get("assets").and_then(|a| a.get("sha256")),
        obj.get("files").and_then(|f| f.get("sha256")),
    ];
    for cand in candidates.into_iter().flatten() {
        if let Some(s) = cand.as_str() {
            let trimmed = s.trim();
            if is_sha256_hex(trimmed) {
                return Some(ExpectedSha256::Hex(trimmed.to_ascii_lowercase()));
            }
            if trimmed.starts_with("https://") || trimmed.starts_with("HTTPS://") {
                return Some(ExpectedSha256::Url(trimmed.to_owned()));
            }
        } else if let Some(u) = cand.get("uri").and_then(Json::as_str) {
            return Some(ExpectedSha256::Url(u.trim().to_owned()));
        }
    }
    None
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_https_authority(url: &str) -> Result<(&str, &str), IpcError> {
    if url.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\') {
        return Err(IpcError::new("Download", "URL con caracteres no permitidos"));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(IpcError::new("Download", "URL sin esquema"));
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(IpcError::new("Download", format!("Solo se permite https: {url}")));
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let path_and_query = &rest[end..];
    if authority.is_empty() || authority.contains('@') {
        return Err(IpcError::new("Download", "Autoridad de URL invalida"));
    }
    Ok((authority, path_and_query))
}

fn validate_initial_gallery_url(url: &str) -> Result<(), IpcError> {
    let (authority, _) = parse_https_authority(url)?;
    if authority.starts_with('[') {
        return Err(IpcError::new("Download", "Host no permitido para descarga"));
    }
    let host = authority.split(':').next().unwrap_or("");
    let lower = host.to_ascii_lowercase();
    let allowed = lower == "open-vsx.org"
        || (lower.ends_with(".open-vsx.org") && !lower.starts_with('.') && !lower.contains(".."));
    if !allowed {
        return Err(IpcError::new(
            "Download",
            format!("Solo se permite descargar desde open-vsx.org: {host}"),
        ));
    }
    Ok(())
}

fn resolve_https_redirect(current: &str, location: &str) -> Result<String, IpcError> {
    let loc = location.trim();
    let next = if loc.starts_with("//") {
        format!("https:{loc}")
    } else if loc.starts_with('/') {
        let (authority, _) = parse_https_authority(current)?;
        format!("https://{authority}{loc}")
    } else if loc.contains("://") || loc.split(['/', '?', '#']).next().unwrap_or("").contains(':') {
        loc.to_owned()
    } else {
        let (authority, path_q) = parse_https_authority(current)?;
        let path = path_q.split(['?', '#']).next().unwrap_or("/");
        let base_dir = match path.rfind('/') {
            Some(pos) => &path[..=pos],
            None => "/",
        };
        format!("https://{authority}{base_dir}{loc}")
    };
    parse_https_authority(&next)?;
    Ok(next)
}

fn open_https_stream(initial_url: &str) -> Result<ureq::Response, IpcError> {
    validate_initial_gallery_url(initial_url)?;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(120))
        .build();
    let mut url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        let resp = agent
            .get(&url)
            .call()
            .map_err(|e| IpcError::new("Download", format!("Error descargando {url}: {e}")))?;
        let status = resp.status();
        if (300..400).contains(&status) {
            let loc = resp
                .header("location")
                .ok_or_else(|| IpcError::new("Download", "Redireccion sin cabecera Location"))?;
            url = resolve_https_redirect(&url, loc)?;
            continue;
        }
        if status != 200 {
            return Err(IpcError::new("Download", format!("HTTP {status} al descargar")));
        }
        return Ok(resp);
    }
    Err(IpcError::new("Download", "Demasiadas redirecciones al descargar"))
}

fn download_https_to_file(initial_url: &str, dest: &Path) -> Result<Option<String>, IpcError> {
    let resp = open_https_stream(initial_url)?;
    let header_sha = resp
        .header("x-checksum-sha256")
        .map(str::trim)
        .filter(|s| is_sha256_hex(s))
        .map(str::to_ascii_lowercase);

    let mut reader = resp.into_reader();
    let mut out =
        File::create(dest).map_err(|e| IpcError::new("DownloadFailedWriting", e.to_string()))?;
    let mut total: u64 = 0;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| IpcError::new("Download", e.to_string()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_EXTRACTED_BYTES {
            return Err(IpcError::new("Download", "Archivo VSIX excede el limite de tamano"));
        }
        out.write_all(&buf[..n])
            .map_err(|e| IpcError::new("DownloadFailedWriting", e.to_string()))?;
    }
    Ok(header_sha)
}

fn fetch_sha256_text(url: &str) -> Result<String, IpcError> {
    let resp = open_https_stream(url)?;
    let mut raw = Vec::new();
    resp.into_reader()
        .take(MAX_SHA256_BODY_BYTES)
        .read_to_end(&mut raw)
        .map_err(|e| IpcError::new("Download", e.to_string()))?;
    let text = String::from_utf8_lossy(&raw);
    let token = text
        .split_whitespace()
        .find(|t| is_sha256_hex(t))
        .ok_or_else(|| IpcError::new("Invalid", "Respuesta sha256 invalida"))?;
    Ok(token.to_ascii_lowercase())
}

fn hex(hasher: Sha256) -> String {
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), IpcError> {
    let mut file = File::open(path).map_err(|e| IpcError::new("Download", e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| IpcError::new("Download", e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex(hasher);
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        return Err(IpcError::new(
            "Invalid",
            format!("SHA-256 no coincide: esperado {expected_hex}, obtenido {actual}"),
        ));
    }
    Ok(())
}

// ---------- Utilidades URI, JSON y archivos ----------

fn uri_value_to_path(val: &Value) -> Result<PathBuf, IpcError> {
    match val {
        Value::Json(j) => uri_json_to_path(j),
        _ => Err(IpcError::new("Invalid", "Se esperaba objeto URI")),
    }
}

pub(crate) fn uri_json_to_path(val: &Json) -> Result<PathBuf, IpcError> {
    let obj = val
        .as_object()
        .ok_or_else(|| IpcError::new("Invalid", "Se esperaba objeto URI"))?;
    let scheme = obj
        .get("scheme")
        .and_then(Json::as_str)
        .ok_or_else(|| IpcError::new("Invalid", "URI sin scheme"))?;
    if scheme != "vscode-remote" && scheme != "file" {
        return Err(IpcError::new("Invalid", format!("Esquema URI no permitido: {scheme}")));
    }
    let authority = obj.get("authority").and_then(Json::as_str).unwrap_or("");
    let raw_path = obj.get("path").and_then(Json::as_str).unwrap_or("");
    if raw_path.is_empty() || raw_path.contains('\0') || authority.contains('\0') {
        return Err(IpcError::new("Invalid", "Ruta URI invalida"));
    }

    if scheme == "file" && !authority.is_empty() && raw_path.len() > 1 {
        if authority.contains('/') || authority.contains('\\') {
            return Err(IpcError::new("Invalid", "Autoridad UNC invalida"));
        }
        #[cfg(windows)]
        return Ok(PathBuf::from(format!("\\\\{authority}{}", raw_path.replace('/', "\\"))));
        #[cfg(not(windows))]
        return Ok(PathBuf::from(format!("//{authority}{raw_path}")));
    }

    #[cfg(windows)]
    {
        let b = raw_path.as_bytes();
        let trimmed = if b.len() >= 3
            && b[0] == b'/'
            && b[1].is_ascii_alphabetic()
            && b[2] == b':'
            && (b.len() == 3 || b[3] == b'/')
        {
            &raw_path[1..]
        } else {
            raw_path
        };
        let mut s = trimmed.replace('/', "\\");
        if s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
            s.push('\\');
        }
        Ok(PathBuf::from(s))
    }

    #[cfg(not(windows))]
    Ok(PathBuf::from(raw_path))
}

fn folder_inside_dir(parent: &Path, child: &Path) -> Option<String> {
    let name = child.file_name()?.to_string_lossy().into_owned();
    if !is_safe_single_folder_name(&name) {
        return None;
    }
    let child_parent = child.parent()?;
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.strip_prefix("//?/").unwrap_or(&s).trim_end_matches('/');
        if cfg!(windows) {
            s.to_ascii_lowercase()
        } else {
            s.to_owned()
        }
    };
    if norm(child_parent) == norm(parent) {
        return Some(name);
    }
    if let (Ok(cp), Ok(pp)) = (fs::canonicalize(child_parent), fs::canonicalize(parent)) {
        if cp == pp {
            return Some(name);
        }
    }
    None
}

fn is_safe_single_folder_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.contains('\0')
        && name != ".."
}

fn write_obsolete(user_dir: &Path, obsolete: &Map<String, Json>) -> Result<(), IpcError> {
    let path = user_dir.join(".obsolete");
    if obsolete.is_empty() {
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(IpcError::new("Delete", e.to_string())),
        }
    } else {
        fs::create_dir_all(user_dir).map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        let text = serde_json::to_string(obsolete)
            .map_err(|e| IpcError::new("Unknown", e.to_string()))?;
        fs::write(&path, text).map_err(|e| IpcError::new("Unknown", e.to_string()))
    }
}

fn read_json_object(path: &Path) -> Map<String, Json> {
    let text = fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
}

fn read_json_object_strict(path: &Path) -> Result<Map<String, Json>, IpcError> {
    let text = fs::read_to_string(path).map_err(|e| IpcError::new("Invalid", e.to_string()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| IpcError::new("Invalid", e.to_string()))
}

fn write_json_pretty(path: &Path, value: &Json) -> Result<(), IpcError> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| IpcError::new("UpdateMetadata", e.to_string()))?;
    fs::write(path, text).map_err(|e| IpcError::new("UpdateMetadata", e.to_string()))
}

fn meta_bool(meta: &Map<String, Json>, key: &str) -> bool {
    meta.get(key).and_then(Json::as_bool).unwrap_or(false)
}

fn localize(value: &mut Json, messages: &Map<String, Json>) {
    match value {
        Json::String(text) => {
            if let Some(key) = text.strip_prefix('%').and_then(|rest| rest.strip_suffix('%')) {
                if let Some(msg) = messages
                    .get(key)
                    .and_then(|m| m.as_str().or_else(|| m.get("message").and_then(Json::as_str)))
                {
                    *text = msg.to_owned();
                }
            }
        }
        Json::Array(items) => items.iter_mut().for_each(|i| localize(i, messages)),
        Json::Object(fields) => fields.values_mut().for_each(|f| localize(f, messages)),
        _ => {}
    }
}

fn compare_versions(a: &Json, b: &Json) -> Ordering {
    let parse = |v: &Json| {
        let text = v.as_str().unwrap_or_default().split('+').next().unwrap_or_default().to_owned();
        let (nums, pre) = text.split_once('-').map_or((text.as_str(), None), |(n, p)| (n, Some(p)));
        let nums: Vec<u64> = nums.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        (nums, pre.is_none(), pre.map(str::to_owned))
    };
    parse(a).cmp(&parse(b))
}

fn random_hex(len: usize) -> Result<String, IpcError> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|e| IpcError::new("Internal", e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::uri_path;
    use std::sync::Mutex as StdMutex;

    fn build_vsix(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        for (name, data, unix_mode) in entries {
            // `unix_permissions` descarta el tipo: un enlace hay que crearlo como tal.
            if unix_mode.is_some_and(|mode| mode & 0o170000 == 0o120000) {
                writer.add_symlink(*name, String::from_utf8_lossy(data), SimpleFileOptions::default()).unwrap();
                continue;
            }
            let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            if let Some(mode) = unix_mode {
                opts = opts.unix_permissions(*mode);
            }
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn standard_vsix(path: &Path, publisher: &str, name: &str, version: &str) {
        let pkg = json!({
            "name": name,
            "publisher": publisher,
            "version": version,
            "displayName": "%title%",
            "engines": { "vscode": "^1.80.0" }
        })
        .to_string();
        build_vsix(
            path,
            &[
                ("[Content_Types].xml", b"<Types/>", None),
                ("extension/package.json", pkg.as_bytes(), None),
                ("extension/package.nls.json", br#"{"title":"Demo Ext"}"#, None),
                ("extension/README.md", b"# Hello", None),
                ("extension/CHANGELOG.md", b"# Changes", None),
                ("extension/main.js", b"console.log('ok');", None),
            ],
        );
    }

    fn file_uri(path: &Path) -> Json {
        json!({ "$mid": 1, "scheme": "file", "authority": "", "path": uri_path(path) })
    }

    fn capture_events(channel: &ExtensionManagement, event: &str) -> (Arc<StdMutex<Vec<Json>>>, Subscription) {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let sink_log = log.clone();
        let sink: EventSink = Arc::new(move |val| {
            sink_log.lock().unwrap().push(val.into_json());
            true
        });
        let sub = channel.listen(event, Value::Undefined, sink).unwrap();
        (log, sub)
    }

    #[test]
    fn install_get_installed_update_and_uninstall() {
        let root = tempfile::tempdir().unwrap();
        let user_dir = root.path().join("user");
        let builtin_dir = root.path().join("builtin");
        fs::create_dir_all(builtin_dir.join("vscode.theme")).unwrap();
        fs::write(
            builtin_dir.join("vscode.theme/package.json"),
            json!({ "name": "theme", "publisher": "vscode", "version": "1.0.0", "engines": { "vscode": "*" } }).to_string(),
        )
        .unwrap();

        let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:4242");
        let (on_install, _s1) = capture_events(&mgr, "onInstallExtension");
        let (on_did_install, _s2) = capture_events(&mgr, "onDidInstallExtensions");
        let (on_uninstall, _s3) = capture_events(&mgr, "onUninstallExtension");
        let (on_did_uninstall, _s4) = capture_events(&mgr, "onDidUninstallExtension");

        // Instala v1 por URI vscode-remote.
        let vsix1 = root.path().join("demo-1.0.0.vsix");
        standard_vsix(&vsix1, "Acme", "Demo", "1.0.0");
        let uri1 = remote_uri("127.0.0.1:4242", &vsix1);
        let manifest = mgr.call("getManifest", Value::Array(vec![Value::Json(uri1.clone())])).unwrap().into_json();
        assert_eq!(manifest["name"], "Demo");

        let installed = mgr
            .call("install", Value::Array(vec![Value::Json(uri1)]))
            .unwrap()
            .into_json();
        assert_eq!(installed["identifier"]["id"], "acme.demo");
        assert_eq!(installed["type"], EXT_TYPE_USER);
        assert_eq!(installed["isBuiltin"], false);
        assert_eq!(installed["source"], "vsix");
        assert_eq!(installed["location"]["scheme"], "vscode-remote");
        assert!(installed["readmeUrl"]["path"].as_str().unwrap().ends_with("README.md"));
        assert!(installed["changelogUrl"]["path"].as_str().unwrap().ends_with("CHANGELOG.md"));
        assert!(installed["size"].as_u64().unwrap() > 0);
        assert!(installed["installedTimestamp"].as_u64().is_some());

        let folder1 = user_dir.join("acme.demo-1.0.0");
        assert!(folder1.is_dir());
        let raw_pkg: Json = serde_json::from_str(&fs::read_to_string(folder1.join("package.json")).unwrap()).unwrap();
        assert_eq!(raw_pkg["__metadata"]["source"], "vsix");
        assert!(raw_pkg["__metadata"]["installedTimestamp"].as_u64().is_some());

        // Filtra getInstalled por tipo.
        let all = mgr.call("getInstalled", Value::Array(vec![])).unwrap().into_json();
        assert_eq!(all.as_array().unwrap().len(), 2);
        let sys_only = mgr.call("getInstalled", Value::Array(vec![Value::Int(0)])).unwrap().into_json();
        assert_eq!(sys_only.as_array().unwrap().len(), 1);
        assert_eq!(sys_only[0]["identifier"]["id"], "vscode.theme");
        assert_eq!(sys_only[0]["isBuiltin"], true);
        let usr_only = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(usr_only.as_array().unwrap().len(), 1);
        assert_eq!(usr_only[0]["manifest"]["displayName"], "Demo Ext");

        // Actualiza a v2 por URI file://.
        let vsix2 = root.path().join("demo-2.0.0.vsix");
        standard_vsix(&vsix2, "Acme", "Demo", "2.0.0");
        let updated = mgr
            .call("install", Value::Array(vec![Value::Json(file_uri(&vsix2))]))
            .unwrap()
            .into_json();
        assert_eq!(updated["manifest"]["version"], "2.0.0");
        assert_eq!(updated["updated"], true);
        assert!(user_dir.join("acme.demo-2.0.0").is_dir());

        let obsolete: Json = serde_json::from_str(&fs::read_to_string(user_dir.join(".obsolete")).unwrap()).unwrap();
        assert_eq!(obsolete["acme.demo-1.0.0"], true);
        assert_eq!(on_install.lock().unwrap().len(), 2);
        assert_eq!(on_did_install.lock().unwrap()[0][0]["operation"], OP_INSTALL);
        assert_eq!(on_did_install.lock().unwrap()[1][0]["operation"], OP_UPDATE);

        // Desinstala v2: marca .obsolete pero no borra la carpeta hasta el siguiente arranque.
        mgr.call("uninstall", Value::Array(vec![Value::Json(updated.clone())])).unwrap();
        assert!(user_dir.join("acme.demo-2.0.0").is_dir());
        let usr_after = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert!(usr_after.as_array().unwrap().is_empty());
        assert_eq!(on_uninstall.lock().unwrap().len(), 1);
        assert_eq!(on_did_uninstall.lock().unwrap().len(), 1);

        // No deja desinstalar una integrada.
        assert!(mgr.call("uninstall", Value::Array(vec![Value::Json(sys_only[0].clone())])).is_err());

        // Siguiente arranque borra las carpetas obsoletas y limpia .obsolete.
        let _mgr2 = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:4242");
        assert!(!user_dir.join("acme.demo-1.0.0").exists());
        assert!(!user_dir.join("acme.demo-2.0.0").exists());
        assert!(!user_dir.join(".obsolete").exists());
    }

    #[test]
    fn metadata_pinned_scope_and_zip_roundtrip() {
        let root = tempfile::tempdir().unwrap();
        let (user_dir, builtin_dir) = (root.path().join("u"), root.path().join("b"));
        let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:9999");
        let (on_meta, _sub) = capture_events(&mgr, "onDidUpdateExtensionMetadata");

        let vsix = root.path().join("ext.vsix");
        standard_vsix(&vsix, "Pub", "Ext", "1.0.0");
        let local = mgr.call("install", Value::Array(vec![Value::Json(file_uri(&vsix))])).unwrap().into_json();

        let local = mgr
            .call(
                "updateMetadata",
                Value::Array(vec![Value::Json(local), Value::Json(json!({ "pinned": true, "isPreReleaseVersion": true }))]),
            )
            .unwrap()
            .into_json();
        assert_eq!(local["pinned"], true);
        assert_eq!(local["preRelease"], true);
        assert_eq!(local["hasPreReleaseVersion"], true);

        let local = mgr
            .call("toggleApplicationScope", Value::Array(vec![Value::Json(local)]))
            .unwrap()
            .into_json();
        assert_eq!(local["isApplicationScoped"], true);

        mgr.call("resetPinnedStateForAllUserExtensions", Value::Array(vec![Value::Json(json!(false))])).unwrap();
        let usr = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(usr[0]["pinned"], false);
        assert_eq!(on_meta.lock().unwrap().len(), 3);

        // zip empaca y getManifest lo lee de vuelta.
        let zipped_uri = mgr.call("zip", Value::Array(vec![Value::Json(usr[0].clone())])).unwrap();
        let manifest = mgr.call("getManifest", Value::Array(vec![zipped_uri])).unwrap().into_json();
        assert_eq!(manifest["publisher"], "Pub");
        assert_eq!(manifest["name"], "Ext");
    }

    #[test]
    fn rejects_malicious_zip_entries_and_limits() {
        let root = tempfile::tempdir().unwrap();
        let (user_dir, builtin_dir) = (root.path().join("u"), root.path().join("b"));
        let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:1");
        let pkg = br#"{"name":"bad","publisher":"pub","version":"1.0.0"}"#;

        let cases: &[(&str, &[(&str, &[u8], Option<u32>)])] = &[
            ("dotdot_inside", &[("extension/package.json", pkg, None), ("extension/../../escape.txt", b"x", None)]),
            ("dotdot_top", &[("extension/package.json", pkg, None), ("../escape.txt", b"x", None)]),
            ("abs_unix", &[("extension/package.json", pkg, None), ("/etc/passwd", b"x", None)]),
            ("abs_win", &[("extension/package.json", pkg, None), ("\\windows\\evil.dll", b"x", None)]),
            ("drive_letter", &[("extension/package.json", pkg, None), ("C:/evil.txt", b"x", None)]),
            ("nested_drive", &[("extension/package.json", pkg, None), ("extension/D:evil.txt", b"x", None)]),
            ("symlink", &[("extension/package.json", pkg, None), ("extension/link", b"/etc/passwd", Some(0o120777))]),
        ];

        for (label, entries) in cases {
            let p = root.path().join(format!("{label}.vsix"));
            build_vsix(&p, entries);
            let res = mgr.call("install", Value::Array(vec![Value::Json(file_uri(&p))]));
            assert!(res.is_err(), "debio rechazar caso malicioso: {label}");
        }
        // No deben quedar carpetas temporales tras los rechazos.
        if user_dir.exists() {
            let leftovers: Vec<_> = fs::read_dir(&user_dir).unwrap().flatten().collect();
            assert!(leftovers.is_empty(), "quedaron restos: {leftovers:?}");
        }

        // Limites de entradas y tamano extraido.
        let small = root.path().join("small.vsix");
        standard_vsix(&small, "pub", "lim", "1.0.0");
        let tmp = root.path().join("out_lim");
        fs::create_dir_all(&tmp).unwrap();
        assert!(extract_vsix_secure(&small, &tmp, 2, MAX_EXTRACTED_BYTES).is_err());
        assert!(extract_vsix_secure(&small, &tmp, MAX_ZIP_ENTRIES, 10).is_err());
    }

    #[test]
    fn rejects_id_mismatch_and_bad_sha256() {
        let root = tempfile::tempdir().unwrap();
        let (user_dir, builtin_dir) = (root.path().join("u"), root.path().join("b"));
        let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:1");

        let vsix = root.path().join("other.vsix");
        standard_vsix(&vsix, "realpub", "realname", "1.0.0");

        let err = mgr
            .install_from_local_vsix(&vsix, Some("other.expected"), "win32-x64", None, None)
            .unwrap_err();
        assert_eq!(err.name, "Invalid");
        assert!(!user_dir.join("realpub.realname-1.0.0-win32-x64").exists());

        // Con el id correcto y plataforma especifica crea carpeta con sufijo de plataforma.
        let (local, _) = mgr
            .install_from_local_vsix(&vsix, Some("RealPub.RealName"), "win32-x64", None, None)
            .unwrap();
        assert_eq!(local["targetPlatform"], "win32-x64");
        assert!(user_dir.join("realpub.realname-1.0.0-win32-x64").is_dir());

        // Verificacion SHA-256 con archivo real y vectores NIST.
        let mut h_empty = Sha256::new();
        h_empty.update(b"");
        assert_eq!(
            hex(h_empty),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut h_abc = Sha256::new();
        h_abc.update(b"abc");
        assert_eq!(
            hex(h_abc),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let mut h_file = Sha256::new();
        h_file.update(&fs::read(&vsix).unwrap());
        let good = hex(h_file);
        assert!(verify_file_sha256(&vsix, &good).is_ok());
        assert!(verify_file_sha256(&vsix, &"0".repeat(64)).is_err());
    }

    #[test]
    fn gallery_platform_selection_and_url_security() {
        let multi = json!({
            "identifier": { "id": "pub.ext" },
            "versions": [
                { "targetPlatform": "linux-x64", "assets": { "download": { "uri": "https://open-vsx.org/linux.vsix" } } },
                { "targetPlatform": "universal", "assets": { "download": { "uri": "https://open-vsx.org/univ.vsix" } } },
                { "targetPlatform": "win32-x64", "assets": { "download": { "uri": "https://open-vsx.org/win.vsix" } } }
            ]
        });
        let picked = select_gallery_download(&multi, "win32-x64").unwrap();
        assert_eq!(picked.target_platform, "win32-x64");
        assert_eq!(picked.uri, "https://open-vsx.org/win.vsix");

        let fallback = select_gallery_download(&multi, "darwin-arm64").unwrap();
        assert_eq!(fallback.target_platform, "universal");
        assert_eq!(fallback.uri, "https://open-vsx.org/univ.vsix");

        let linux_only = json!({
            "identifier": { "id": "pub.ext" },
            "properties": { "targetPlatform": "linux-x64" },
            "allTargetPlatforms": ["linux-x64"],
            "assets": { "download": { "uri": "https://open-vsx.org/linux.vsix" } }
        });
        assert!(select_gallery_download(&linux_only, "win32-x64").is_err());

        // Politica de URLs y redirecciones.
        assert!(validate_initial_gallery_url("https://open-vsx.org/vscode/asset/a/b/1/pkg").is_ok());
        assert!(validate_initial_gallery_url("https://cdn.open-vsx.org/a.vsix").is_ok());
        assert!(validate_initial_gallery_url("http://open-vsx.org/a.vsix").is_err());
        assert!(validate_initial_gallery_url("https://evil.com/a.vsix").is_err());
        assert!(validate_initial_gallery_url("https://evil-open-vsx.org/a.vsix").is_err());
        assert!(validate_initial_gallery_url("https://open-vsx.org@evil.com/a.vsix").is_err());
        assert!(validate_initial_gallery_url("https://open-vsx.org.evil.com/a.vsix").is_err());

        assert_eq!(
            resolve_https_redirect("https://open-vsx.org/a/b", "https://cdn.eclipse.org/file.vsix").unwrap(),
            "https://cdn.eclipse.org/file.vsix"
        );
        assert_eq!(
            resolve_https_redirect("https://open-vsx.org/a/b", "/c/file.vsix").unwrap(),
            "https://open-vsx.org/c/file.vsix"
        );
        assert!(resolve_https_redirect("https://open-vsx.org/a/b", "http://cdn.eclipse.org/file.vsix").is_err());
    }

    #[test]
    fn control_manifest_and_target_platform() {
        let root = tempfile::tempdir().unwrap();
        let mgr = ExtensionManagement::new(&root.path().join("u"), &root.path().join("b"), "127.0.0.1:1");
        let tp = mgr.call("getTargetPlatform", Value::Undefined).unwrap();
        assert_eq!(tp.as_str(), Some(current_target_platform()));
        let ctrl = mgr.call("getExtensionsControlManifest", Value::Undefined).unwrap().into_json();
        assert!(ctrl["malicious"].as_array().unwrap().is_empty());
        assert!(ctrl["deprecated"].as_object().unwrap().is_empty());
        assert!(ctrl["search"].as_array().unwrap().is_empty());
    }
}
