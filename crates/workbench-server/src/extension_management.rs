//! Canal `extensions` de VS Code (`ExtensionManagementChannel`): instalar, desinstalar y listar.

mod import;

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

const EXT_TYPE_SYSTEM: i64 = 0;
const EXT_TYPE_USER: i64 = 1;

const OP_INSTALL: i32 = 2;
const OP_UPDATE: i32 = 3;

const MAX_ZIP_ENTRIES: usize = 100_000;
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SHA256_BODY_BYTES: u64 = 4096;
const MAX_REDIRECTS: usize = 10;

const DEFAULT_PRODUCT_VERSION: &str = "1.151.0";
const DEFAULT_GALLERY_URL: &str = "https://open-vsx.org/vscode/gallery";
const PORT_PRODUCT_JSON: &str = include_str!("../../../port/product.json");
const DEP_PACK_CONTEXT_KEY: &str = "dependecyOrPackExtensionInstall";
// IncludeVersions | IncludeFiles | IncludeCategoryAndTags | IncludeVersionProperties | ExcludeNonValidated | IncludeAssetUri | IncludeStatistics
const GALLERY_QUERY_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x10 | 0x20 | 0x80 | 0x100;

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

#[derive(Clone, Debug)]
struct ProductVersion {
    version: String,
    date: Option<String>,
}

trait GalleryProvider: Send + Sync {
    /// Consulta extensiones por id (`publisher.name`) en la galeria.
    fn query_extensions(&self, ids: &[String]) -> Result<Vec<Json>, IpcError>;
    /// Descarga el manifiesto remoto de una version cuando no viene `engine` en propiedades.
    fn fetch_manifest(&self, url: &str) -> Result<Option<Json>, IpcError>;
    /// Descarga un VSIX verificado dentro de `downloads_dir`.
    fn download_vsix(&self, dl: &GalleryDownload, downloads_dir: &Path) -> Result<(PathBuf, TempFileGuard), IpcError>;
}

struct OpenVsxGallery {
    query_url: String,
}

impl OpenVsxGallery {
    fn new(base_url: &str) -> Self {
        let base = base_url.trim_end_matches('/');
        Self { query_url: format!("{base}/extensionquery") }
    }
}

impl GalleryProvider for OpenVsxGallery {
    fn query_extensions(&self, ids: &[String]) -> Result<Vec<Json>, IpcError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut criteria: Vec<Json> = ids
            .iter()
            .map(|id| json!({ "filterType": 7, "value": id }))
            .collect();
        criteria.push(json!({ "filterType": 8, "value": "Microsoft.VisualStudio.Code" }));
        criteria.push(json!({ "filterType": 12, "value": "4096" }));
        let body = json!({
            "filters": [{
                "criteria": criteria,
                "pageNumber": 1,
                "pageSize": ids.len().max(10),
                "sortBy": 0,
                "sortOrder": 0,
            }],
            "assetTypes": [],
            "flags": GALLERY_QUERY_FLAGS,
        })
        .to_string();

        let Some(resp) = open_https_post_json(&self.query_url, &body)? else {
            return Ok(Vec::new());
        };
        let mut raw = Vec::new();
        resp.into_reader()
            .take(MAX_MANIFEST_BYTES)
            .read_to_end(&mut raw)
            .map_err(|e| IpcError::new("Gallery", e.to_string()))?;
        let payload: Json = serde_json::from_slice(&raw)
            .map_err(|e| IpcError::new("Gallery", format!("Respuesta de galeria invalida: {e}")))?;
        Ok(payload
            .get("results")
            .and_then(Json::as_array)
            .and_then(|r| r.first())
            .and_then(|r| r.get("extensions"))
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default())
    }

    fn fetch_manifest(&self, url: &str) -> Result<Option<Json>, IpcError> {
        let Ok(resp) = open_https_stream(url) else {
            return Ok(None);
        };
        let mut raw = Vec::new();
        if resp.into_reader().take(MAX_MANIFEST_BYTES).read_to_end(&mut raw).is_err() {
            return Ok(None);
        }
        Ok(serde_json::from_slice(&raw).ok())
    }

    fn download_vsix(&self, dl: &GalleryDownload, downloads_dir: &Path) -> Result<(PathBuf, TempFileGuard), IpcError> {
        download_verified_vsix_to_dir(dl, downloads_dir)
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
            read_object(&self.user_dir.join(".obsolete"))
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
        let mut manifest = read_object(&dir.join("package.json"));
        let text = |key: &str| manifest.get(key)?.as_str().filter(|s| !s.is_empty());
        let publisher = text("publisher")?.to_owned();
        let name = text("name")?.to_owned();
        text("version")?;

        let metadata = manifest
            .remove("__metadata")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();

        let mut messages = read_object(&dir.join("package.nls.json"));
        if !language.is_empty() && !language.eq_ignore_ascii_case("en") {
            messages.extend(read_object(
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
        let app_scoped = options_is_app_scoped(options, Some(&manifest));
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

        let installed_before = self.installed_ids();
        match self.install_from_local_vsix_tx(&path, None, "undefined", None, options) {
            Ok((local, operation, _tx)) => {
                let root_result = build_install_result(
                    local["identifier"].clone(),
                    operation,
                    source,
                    Some(local.clone()),
                    None,
                    profile.clone(),
                    options,
                );
                let mut results = vec![root_result];
                if !donot_include_pack_and_deps(options) {
                    let mut visited = HashSet::from([id]);
                    let mut child_tx = Vec::new();
                    let mut child_results = Vec::new();
                    // Al instalar un VSIX, los fallos al preparar dependencias/paquetes se ignoran como en VS Code.
                    if self
                        .install_children_for_manifest(
                            &local["manifest"],
                            options,
                            &profile,
                            &installed_before,
                            &mut visited,
                            &mut child_tx,
                            &mut child_results,
                        )
                        .is_ok()
                    {
                        results.extend(child_results);
                    } else {
                        let _ = self.rollback_installs(&child_tx);
                    }
                }
                self.emit("onDidInstallExtensions", Json::Array(results));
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
        let (results, mut outcomes) = self.install_gallery_batch(&[(gallery, options)]);
        self.emit("onDidInstallExtensions", Json::Array(results));
        outcomes
            .pop()
            .unwrap_or_else(|| Err(IpcError::new("Unknown", "Error desconocido instalando extension")))
    }

    fn install_gallery_extensions(&self, infos: &[Json]) -> Result<Json, IpcError> {
        let mut items = Vec::with_capacity(infos.len());
        for info in infos {
            let Some(gallery) = info.get("extension") else {
                return Err(IpcError::new("Invalid", "Falta extension en installGalleryExtensions"));
            };
            items.push((gallery, info.get("options")));
        }
        let (results, _) = self.install_gallery_batch(&items);
        self.emit("onDidInstallExtensions", Json::Array(results.clone()));
        Ok(Json::Array(results))
    }

    fn install_gallery_batch(
        &self,
        items: &[(&Json, Option<&Json>)],
    ) -> (Vec<Json>, Vec<Result<Json, IpcError>>) {
        let installed_before = self.installed_ids();
        let mut visited: HashSet<String> = items
            .iter()
            .filter_map(|(g, _)| gallery_extension_id(g))
            .collect();
        let mut all_results = Vec::with_capacity(items.len());
        let mut outcomes = Vec::with_capacity(items.len());

        for &(gallery, options) in items {
            let profile = self.profile_uri(options.and_then(|o| o.get("profileLocation")));
            let identifier = gallery_identifier_json(gallery);
            let expected_id = gallery_extension_id(gallery);
            let app_scoped = options_is_app_scoped(options, None);

            self.emit(
                "onInstallExtension",
                json!({
                    "identifier": identifier,
                    "source": gallery,
                    "profileLocation": profile,
                    "applicationScoped": app_scoped,
                }),
            );

            let root_res = (|| -> Result<(Json, i32, InstallTxRecord), IpcError> {
                let expected_id = expected_id
                    .as_deref()
                    .ok_or_else(|| IpcError::new("Invalid", "Falta identificador de extension"))?;
                let dl = select_gallery_download(gallery, current_target_platform())?;
                let (vsix_path, _cleanup_file) = self
                    .gallery
                    .download_vsix(&dl, &self.user_dir.join(".downloads"))?;
                self.install_from_local_vsix_tx(
                    &vsix_path,
                    Some(expected_id),
                    &dl.target_platform,
                    Some(gallery),
                    options,
                )
            })();

            match root_res {
                Ok((local, operation, root_tx)) => {
                    if let Some(id) = expected_id.as_deref() {
                        visited.insert(id.to_owned());
                    }
                    let root_event = build_install_result(
                        local["identifier"].clone(),
                        operation,
                        gallery.clone(),
                        Some(local.clone()),
                        None,
                        profile.clone(),
                        options,
                    );
                    if donot_include_pack_and_deps(options) {
                        all_results.push(root_event);
                        outcomes.push(Ok(local));
                        continue;
                    }

                    let mut child_tx = Vec::new();
                    let mut child_results = Vec::new();
                    match self.install_children_for_manifest(
                        &local["manifest"],
                        options,
                        &profile,
                        &installed_before,
                        &mut visited,
                        &mut child_tx,
                        &mut child_results,
                    ) {
                        Ok(()) => {
                            all_results.push(root_event);
                            all_results.extend(child_results);
                            outcomes.push(Ok(local));
                        }
                        Err(err) => {
                            let mut rollback_list = vec![root_tx];
                            rollback_list.extend(child_tx);
                            let _ = self.rollback_installs(&rollback_list);
                            let root_err_event = build_install_result(
                                identifier,
                                OP_INSTALL,
                                gallery.clone(),
                                None,
                                Some(&err),
                                profile.clone(),
                                options,
                            );
                            all_results.push(root_err_event);
                            for mut child_ev in child_results {
                                if let Some(obj) = child_ev.as_object_mut() {
                                    obj.remove("local");
                                    obj.insert("operation".into(), Json::from(OP_INSTALL));
                                    obj.insert(
                                        "error".into(),
                                        json!({ "name": err.name, "message": err.message }),
                                    );
                                }
                                all_results.push(child_ev);
                            }
                            outcomes.push(Err(err));
                        }
                    }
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
                    all_results.push(event);
                    outcomes.push(Err(err));
                }
            }
        }

        (all_results, outcomes)
    }

    #[allow(clippy::too_many_arguments)]
    fn install_children_for_manifest(
        &self,
        manifest: &Json,
        parent_options: Option<&Json>,
        profile: &Json,
        installed_before: &HashSet<String>,
        visited: &mut HashSet<String>,
        tx_records: &mut Vec<InstallTxRecord>,
        results: &mut Vec<Json>,
    ) -> Result<(), IpcError> {
        let deps = manifest_id_list(manifest, "extensionDependencies");
        let packs = manifest_id_list(manifest, "extensionPack");

        let mut to_query: Vec<(String, bool)> = Vec::new();
        let mut seen_local: HashMap<String, usize> = HashMap::new();
        for id in deps {
            if installed_before.contains(&id) || visited.contains(&id) {
                continue;
            }
            if !seen_local.contains_key(&id) {
                seen_local.insert(id.clone(), to_query.len());
                to_query.push((id, true));
            }
        }
        for id in packs {
            if installed_before.contains(&id) || visited.contains(&id) {
                continue;
            }
            if !seen_local.contains_key(&id) {
                seen_local.insert(id.clone(), to_query.len());
                to_query.push((id, false));
            }
        }
        if to_query.is_empty() {
            return Ok(());
        }

        for (id, _) in &to_query {
            visited.insert(id.clone());
        }

        let query_ids: Vec<String> = to_query.iter().map(|(id, _)| id.clone()).collect();
        let raw_list = self.gallery.query_extensions(&query_ids)?;
        let mut by_id: HashMap<String, Json> = HashMap::new();
        for raw in raw_list {
            if let Some(id) = gallery_extension_id(&raw) {
                by_id.insert(id, raw);
            }
        }

        let child_options = build_child_install_options(parent_options);
        let install_pre = parent_options
            .and_then(|o| o.get("installPreReleaseVersion"))
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let (prod_version, prod_date) = self.effective_product_version(parent_options);
        let preferred_tp = current_target_platform();

        for (child_id, is_dependency) in &to_query {
            let Some(raw_ext) = by_id.get(child_id) else {
                // Igual que VS Code: si no existe en la galeria, se omite sin fallar.
                continue;
            };
            let child_gallery = match resolve_compatible_gallery_version(
                raw_ext,
                preferred_tp,
                install_pre,
                &prod_version,
                prod_date.as_deref(),
                &*self.gallery,
            ) {
                Ok(g) => g,
                Err(err) => {
                    if !*is_dependency {
                        continue;
                    }
                    return Err(err);
                }
            };

            let child_identifier = gallery_identifier_json(&child_gallery);
            let child_app_scoped = options_is_app_scoped(Some(&child_options), None);
            self.emit(
                "onInstallExtension",
                json!({
                    "identifier": child_identifier.clone(),
                    "source": child_gallery,
                    "profileLocation": profile,
                    "applicationScoped": child_app_scoped,
                }),
            );

            let install_res = (|| -> Result<(Json, i32, InstallTxRecord), IpcError> {
                let dl = select_gallery_download(&child_gallery, preferred_tp)?;
                let (vsix_path, _cleanup_file) = self
                    .gallery
                    .download_vsix(&dl, &self.user_dir.join(".downloads"))?;
                self.install_from_local_vsix_tx(
                    &vsix_path,
                    Some(child_id.as_str()),
                    &dl.target_platform,
                    Some(&child_gallery),
                    Some(&child_options),
                )
            })();

            match install_res {
                Ok((child_local, child_op, child_tx)) => {
                    tx_records.push(child_tx);
                    results.push(build_install_result(
                        child_local["identifier"].clone(),
                        child_op,
                        child_gallery,
                        Some(child_local.clone()),
                        None,
                        profile.clone(),
                        Some(&child_options),
                    ));
                    self.install_children_for_manifest(
                        &child_local["manifest"],
                        parent_options,
                        profile,
                        installed_before,
                        visited,
                        tx_records,
                        results,
                    )?;
                }
                Err(err) => {
                    results.push(build_install_result(
                        child_identifier,
                        OP_INSTALL,
                        child_gallery,
                        None,
                        Some(&err),
                        profile.clone(),
                        Some(&child_options),
                    ));
                    // Un miembro del paquete es opcional: su fallo no deshace la principal.
                    if *is_dependency {
                        return Err(err);
                    }
                }
            }
        }

        Ok(())
    }

    fn installed_ids(&self) -> HashSet<String> {
        self.get_installed(None, "en")
            .into_iter()
            .filter_map(|ext| local_id(&ext))
            .collect()
    }

    fn effective_product_version(&self, options: Option<&Json>) -> (String, Option<String>) {
        let pv = options.and_then(|o| o.get("productVersion"));
        let version = pv
            .and_then(|p| p.get("version"))
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.product_version.version.clone());
        let date = pv
            .and_then(|p| p.get("date"))
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| self.product_version.date.clone());
        (version, date)
    }

    fn download_gallery(&self, gallery: &Json) -> Result<Json, IpcError> {
        let expected_id = gallery_extension_id(gallery)
            .ok_or_else(|| IpcError::new("Invalid", "Falta identificador de extension"))?;
        let dl = select_gallery_download(gallery, current_target_platform())?;
        let (path, mut cleanup) = self
            .gallery
            .download_vsix(&dl, &self.user_dir.join(".downloads"))?;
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

    #[cfg(test)]
    fn install_from_local_vsix(
        &self,
        vsix_path: &Path,
        expected_id: Option<&str>,
        target_platform: &str,
        gallery: Option<&Json>,
        options: Option<&Json>,
    ) -> Result<(Json, i32), IpcError> {
        let (local, op, _) =
            self.install_from_local_vsix_tx(vsix_path, expected_id, target_platform, gallery, options)?;
        Ok((local, op))
    }

    fn install_from_local_vsix_tx(
        &self,
        vsix_path: &Path,
        expected_id: Option<&str>,
        target_platform: &str,
        gallery: Option<&Json>,
        options: Option<&Json>,
    ) -> Result<(Json, i32, InstallTxRecord), IpcError> {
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

        let is_app_scoped_manifest = is_application_scoped_manifest(&Json::Object(manifest.clone()));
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
            is_app_scoped_manifest,
        );
        manifest.insert("__metadata".into(), Json::Object(metadata));
        write_json_pretty(&pkg_path, &Json::Object(manifest))?;

        let folder_name = extension_folder_name(&publisher, &name, &version, target_platform);
        let target_dir = self.user_dir.join(&folder_name);
        atomic_install_dir(temp_guard.path(), &target_dir, &self.user_dir)?;
        temp_guard.disarm();

        // Quita la nueva carpeta de .obsolete y marca versiones previas distintas como obsoletas.
        let mut obsolete = read_object(&self.user_dir.join(".obsolete"));
        let was_obsolete = obsolete.remove(&folder_name).is_some();
        let mut newly_obsoleted = Vec::new();
        for (_, old_folder) in &existing_dirs {
            if old_folder != &folder_name && !obsolete.contains_key(old_folder) {
                obsolete.insert(old_folder.clone(), Json::Bool(true));
                newly_obsoleted.push(old_folder.clone());
            }
        }
        write_obsolete(&self.user_dir, &obsolete)?;

        let (_, local) = self
            .read_local_extension(&target_dir, false, "en")
            .ok_or_else(|| IpcError::new("ScanningExtension", "No se pudo leer la extension instalada"))?;
        let existed = existing_dirs.iter().any(|(_, folder)| *folder == folder_name);
        let tx = InstallTxRecord { folder_name, existed, was_obsolete, newly_obsoleted };
        Ok((local, operation, tx))
    }

    fn rollback_installs(&self, records: &[InstallTxRecord]) -> Result<(), IpcError> {
        if records.is_empty() {
            return Ok(());
        }
        let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;
        let mut obsolete = read_object(&self.user_dir.join(".obsolete"));
        for tx in records.iter().rev() {
            // Ya estaba instalada: borrarla quitaria la extension que tenia el usuario.
            if tx.existed {
                continue;
            }
            if tx.was_obsolete {
                obsolete.insert(tx.folder_name.clone(), Json::Bool(true));
            } else {
                let target = self.user_dir.join(&tx.folder_name);
                if fs::remove_dir_all(&target).is_err() && target.exists() {
                    obsolete.insert(tx.folder_name.clone(), Json::Bool(true));
                }
            }
            for old in &tx.newly_obsoleted {
                obsolete.remove(old);
            }
        }
        write_obsolete(&self.user_dir, &obsolete)
    }

    fn find_user_folders_by_id(&self, target_id: &str) -> Vec<(PathBuf, String)> {
        let obsolete = read_object(&self.user_dir.join(".obsolete"));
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
            let manifest = read_object(&path.join("package.json"));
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

    fn uninstall_extensions(&self, items: &[(&Json, Option<&Json>)]) -> Result<(), IpcError> {
        if items.is_empty() {
            return Ok(());
        }
        let installed = self.get_installed(Some(EXT_TYPE_USER), "en");
        let mut tasks: Vec<UninstallTask> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        let make_task = |raw_local: &Json, options: Option<&Json>| -> UninstallTask {
            let id = local_id(raw_local).unwrap_or_default();
            // Si el cliente paso un objeto reducido, completamos con el manifiesto escaneado.
            let local = if raw_local.get("manifest").is_some() {
                raw_local.clone()
            } else {
                installed
                    .iter()
                    .find(|e| local_id(e).as_deref() == Some(id.as_str()))
                    .cloned()
                    .unwrap_or_else(|| raw_local.clone())
            };
            UninstallTask {
                identifier: local
                    .get("identifier")
                    .cloned()
                    .unwrap_or_else(|| json!({ "id": id })),
                id,
                profile: self.profile_uri(options.and_then(|o| o.get("profileLocation"))),
                app_scoped: local
                    .get("isApplicationScoped")
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                donot_include_pack: options
                    .and_then(|o| o.get("donotIncludePack"))
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                donot_check_dependents: options
                    .and_then(|o| o.get("donotCheckDependents"))
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                local,
            }
        };

        for &(local, options) in items {
            let task = make_task(local, options);
            if !task.id.is_empty() && !seen_ids.insert(task.id.clone()) {
                continue;
            }
            self.emit(
                "onUninstallExtension",
                json!({
                    "identifier": task.identifier,
                    "profileLocation": task.profile,
                    "applicationScoped": task.app_scoped,
                }),
            );
            tasks.push(task);
        }

        let initial_count = tasks.len();
        let mut checked = HashSet::new();
        for i in 0..initial_count {
            if tasks[i].donot_include_pack {
                continue;
            }
            let packed = collect_pack_extensions_to_uninstall(&tasks[i].local, &installed, &mut checked);
            let parent_profile = tasks[i].profile.clone();
            let donot_include_pack = tasks[i].donot_include_pack;
            let donot_check_dependents = tasks[i].donot_check_dependents;
            for ext in packed {
                let Some(pid) = local_id(&ext) else { continue };
                if !seen_ids.insert(pid.clone()) {
                    continue;
                }
                let identifier = ext
                    .get("identifier")
                    .cloned()
                    .unwrap_or_else(|| json!({ "id": pid }));
                let app_scoped = ext
                    .get("isApplicationScoped")
                    .and_then(Json::as_bool)
                    .unwrap_or(false);
                let ptask = UninstallTask {
                    id: pid,
                    identifier: identifier.clone(),
                    local: ext,
                    profile: parent_profile.clone(),
                    app_scoped,
                    donot_include_pack,
                    donot_check_dependents,
                };
                self.emit(
                    "onUninstallExtension",
                    json!({
                        "identifier": ptask.identifier,
                        "profileLocation": ptask.profile,
                        "applicationScoped": ptask.app_scoped,
                    }),
                );
                tasks.push(ptask);
            }
        }

        let emit_err = |err: &IpcError| {
            for t in &tasks {
                self.emit(
                    "onDidUninstallExtension",
                    json!({
                        "identifier": t.identifier,
                        "error": err.message,
                        "profileLocation": t.profile,
                        "applicationScoped": t.app_scoped,
                    }),
                );
            }
        };

        for i in 0..initial_count {
            if !tasks[i].donot_check_dependents {
                if let Err(err) = check_for_dependents(&tasks, &installed, &tasks[i].local) {
                    emit_err(&err);
                    return Err(err);
                }
            }
        }

        let locals: Vec<Json> = tasks.iter().map(|t| t.local.clone()).collect();
        match self.mark_extensions_obsolete(&locals) {
            Ok(()) => {
                for t in &tasks {
                    self.emit(
                        "onDidUninstallExtension",
                        json!({
                            "identifier": t.identifier,
                            "profileLocation": t.profile,
                            "applicationScoped": t.app_scoped,
                        }),
                    );
                }
                Ok(())
            }
            Err(err) => {
                emit_err(&err);
                Err(err)
            }
        }
    }

    fn mark_extensions_obsolete(&self, locals: &[Json]) -> Result<(), IpcError> {
        for local in locals {
            if local.get("type").and_then(Json::as_i64) == Some(EXT_TYPE_SYSTEM)
                || local.get("isBuiltin").and_then(Json::as_bool) == Some(true)
            {
                return Err(IpcError::new("Unsupported", "No se puede desinstalar una extension integrada"));
            }
        }

        let _lock = self.op_lock.lock().map_err(|_| IpcError::new("Internal", "Lock poisoned"))?;

        let mut folders = Vec::with_capacity(locals.len());
        for local in locals {
            folders.push(self.resolve_user_folder(local)?);
        }
        let mut obsolete = read_object(&self.user_dir.join(".obsolete"));
        for folder in folders {
            obsolete.insert(folder, Json::Bool(true));
        }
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
            let obsolete = read_object(&self.user_dir.join(".obsolete"));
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
        let mut obsolete = read_object(&obsolete_path);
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

struct InstallTxRecord {
    folder_name: String,
    existed: bool,
    was_obsolete: bool,
    newly_obsoleted: Vec<String>,
}

struct UninstallTask {
    id: String,
    identifier: Json,
    local: Json,
    profile: Json,
    app_scoped: bool,
    donot_include_pack: bool,
    donot_check_dependents: bool,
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
    is_app_scoped_manifest: bool,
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

    if opt_bool("isApplicationScoped").unwrap_or(false)
        || old_bool("isApplicationScoped")
        || is_app_scoped_manifest
    {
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
    let local_app_scoped = local
        .as_ref()
        .and_then(|l| l.get("isApplicationScoped"))
        .and_then(Json::as_bool);
    if let Some(local) = local {
        obj.insert("local".into(), local);
    }
    if let Some(err) = error {
        obj.insert("error".into(), json!({ "name": err.name, "message": err.message }));
    }
    if let Some(ctx) = options.and_then(|o| o.get("context")).filter(|v| v.is_object()) {
        obj.insert("context".into(), ctx.clone());
    }
    if let Some(app) = local_app_scoped.or_else(|| options.and_then(|o| o.get("isApplicationScoped")).and_then(Json::as_bool)) {
        obj.insert("applicationScoped".into(), Json::Bool(app));
    }
    Json::Object(obj)
}

fn load_product_config(builtin_dir: &Path) -> (String, ProductVersion) {
    let runtime = builtin_dir
        .parent()
        .map(|p| read_object(&p.join("product.json")))
        .unwrap_or_default();
    let port: Map<String, Json> = serde_json::from_str(PORT_PRODUCT_JSON).unwrap_or_default();
    let gallery_url = extract_gallery_base_url(&runtime)
        .or_else(|| extract_gallery_base_url(&port))
        .unwrap_or_else(|| DEFAULT_GALLERY_URL.to_owned());
    let version = runtime
        .get("version")
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PRODUCT_VERSION)
        .to_owned();
    let date = runtime
        .get("date")
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (gallery_url, ProductVersion { version, date })
}

fn extract_gallery_base_url(product: &Map<String, Json>) -> Option<String> {
    product
        .get("extensionsGallery")
        .and_then(|g| g.get("serviceUrl"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_owned())
        .or_else(|| {
            product
                .get("extensionStores")
                .and_then(Json::as_array)?
                .iter()
                .find_map(|s| s.get("url").and_then(Json::as_str).filter(|u| !u.is_empty()))
                .map(|s| s.trim_end_matches('/').to_owned())
        })
}

fn donot_include_pack_and_deps(options: Option<&Json>) -> bool {
    options
        .and_then(|o| o.get("donotIncludePackAndDependencies"))
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

fn is_application_scoped_manifest(manifest: &Json) -> bool {
    manifest
        .get("contributes")
        .and_then(|c| c.get("localizations"))
        .and_then(Json::as_array)
        .is_some_and(|a| !a.is_empty())
}

fn options_is_app_scoped(options: Option<&Json>, manifest: Option<&Json>) -> bool {
    options
        .and_then(|o| o.get("isApplicationScoped"))
        .and_then(Json::as_bool)
        .unwrap_or(false)
        || options
            .and_then(|o| o.get("isBuiltin"))
            .and_then(Json::as_bool)
            .unwrap_or(false)
        || manifest.is_some_and(is_application_scoped_manifest)
}

fn build_child_install_options(parent_options: Option<&Json>) -> Json {
    let mut obj = parent_options
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default();
    obj.remove("operation");
    obj.insert("pinned".into(), Json::Bool(false));
    obj.insert("installGivenVersion".into(), Json::Bool(false));
    let mut ctx = obj
        .get("context")
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default();
    ctx.insert(DEP_PACK_CONTEXT_KEY.into(), Json::Bool(true));
    obj.insert("context".into(), Json::Object(ctx));
    Json::Object(obj)
}

fn normalize_ext_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (pub_s, name_s) = trimmed.split_once('.')?;
    if !is_valid_id_part(pub_s) || !is_valid_id_part(name_s) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn manifest_id_list(manifest: &Json, key: &str) -> Vec<String> {
    manifest
        .get(key)
        .and_then(Json::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Json::as_str)
                .filter_map(normalize_ext_id)
                .collect()
        })
        .unwrap_or_default()
}

fn local_id(local: &Json) -> Option<String> {
    local
        .get("identifier")
        .and_then(|i| i.get("id"))
        .and_then(Json::as_str)
        .and_then(normalize_ext_id)
        .or_else(|| {
            let m = local.get("manifest")?;
            let pub_s = m.get("publisher").and_then(Json::as_str)?;
            let name_s = m.get("name").and_then(Json::as_str)?;
            normalize_ext_id(&format!("{pub_s}.{name_s}"))
        })
}

fn display_name_of(local: &Json) -> String {
    local
        .get("manifest")
        .and_then(|m| m.get("displayName").or_else(|| m.get("name")))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| local.get("identifier").and_then(|i| i.get("id")).and_then(Json::as_str))
        .unwrap_or("")
        .to_owned()
}

fn collect_pack_extensions_to_uninstall(
    local: &Json,
    installed: &[Json],
    checked: &mut HashSet<String>,
) -> Vec<Json> {
    let Some(id) = local_id(local) else {
        return Vec::new();
    };
    if !checked.insert(id) {
        return Vec::new();
    }
    let Some(manifest) = local.get("manifest") else {
        return Vec::new();
    };
    let pack_ids = manifest_id_list(manifest, "extensionPack");
    if pack_ids.is_empty() {
        return Vec::new();
    }
    let packed: Vec<Json> = installed
        .iter()
        .filter(|ext| {
            ext.get("isBuiltin").and_then(Json::as_bool) != Some(true)
                && ext.get("type").and_then(Json::as_i64) != Some(EXT_TYPE_SYSTEM)
                && local_id(ext).is_some_and(|eid| pack_ids.iter().any(|p| p == &eid))
        })
        .cloned()
        .collect();
    let mut all = packed.clone();
    for ext in &packed {
        all.extend(collect_pack_extensions_to_uninstall(ext, installed, checked));
    }
    all
}

fn check_for_dependents(
    to_uninstall: &[UninstallTask],
    installed: &[Json],
    root: &Json,
) -> Result<(), IpcError> {
    let uninstall_ids: HashSet<&str> = to_uninstall.iter().map(|t| t.id.as_str()).collect();
    let root_id = local_id(root).unwrap_or_default();
    let root_name = display_name_of(root);
    for task in to_uninstall {
        let dependents: Vec<&Json> = installed
            .iter()
            .filter(|ext| {
                let Some(eid) = local_id(ext) else {
                    return false;
                };
                if uninstall_ids.contains(eid.as_str()) {
                    return false;
                }
                manifest_id_list(&ext["manifest"], "extensionDependencies")
                    .iter()
                    .any(|dep| dep == &task.id)
            })
            .collect();
        if !dependents.is_empty() {
            let dep_name = display_name_of(&task.local);
            let other_name = display_name_of(dependents[0]);
            let msg = if task.id == root_id {
                format!("No se puede desinstalar '{root_name}': '{other_name}' depende de ella.")
            } else {
                format!(
                    "No se puede desinstalar '{root_name}': incluye '{dep_name}' y '{other_name}' depende de ella."
                )
            };
            return Err(IpcError::new("Error", msg));
        }
    }
    Ok(())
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
    let pub_s = gallery
        .get("publisher")
        .and_then(|p| p.as_str().or_else(|| p.get("publisherName").and_then(Json::as_str)))
        .filter(|s| !s.is_empty())?;
    let name_s = gallery
        .get("name")
        .or_else(|| gallery.get("extensionName"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())?;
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
    if let Some(base) = obj
        .get("fallbackAssetUri")
        .or_else(|| obj.get("assetUri"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
    {
        let tp = version_target_platform(obj);
        let q = if !tp.is_empty() && tp != "undefined" && tp != "universal" {
            format!("?targetPlatform={tp}")
        } else {
            String::new()
        };
        let uri = format!("{base}/Microsoft.VisualStudio.Services.VSIXPackage{q}");
        return Some((uri, None));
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
    if let Some(val) = raw_version_prop(obj, "sha256") {
        let trimmed = val.trim();
        if is_sha256_hex(trimmed) {
            return Some(ExpectedSha256::Hex(trimmed.to_ascii_lowercase()));
        }
        if trimmed.starts_with("https://") || trimmed.starts_with("HTTPS://") {
            return Some(ExpectedSha256::Url(trimmed.to_owned()));
        }
    }
    if let Some(arr) = obj.get("files").and_then(Json::as_array) {
        for f in arr {
            let asset_type = f.get("assetType").and_then(Json::as_str).unwrap_or("");
            if asset_type.eq_ignore_ascii_case("sha256")
                || asset_type.ends_with(".sha256")
            {
                if let Some(src) = f.get("source").and_then(Json::as_str).map(str::trim) {
                    if src.starts_with("https://") || src.starts_with("HTTPS://") {
                        return Some(ExpectedSha256::Url(src.to_owned()));
                    }
                }
            }
        }
    }
    None
}

fn raw_version_prop<'a>(v: &'a Json, key: &str) -> Option<&'a str> {
    if let Some(arr) = v.get("properties").and_then(Json::as_array) {
        for p in arr {
            if p.get("key").and_then(Json::as_str) == Some(key) {
                if let Some(val) = p.get("value").and_then(Json::as_str) {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn raw_version_is_pre_release(v: &Json) -> bool {
    raw_version_prop(v, "Microsoft.VisualStudio.Code.PreRelease") == Some("true")
        || v.get("properties")
            .and_then(|p| p.get("isPreReleaseVersion"))
            .and_then(Json::as_bool)
            .unwrap_or(false)
        || v.get("isPreReleaseVersion")
            .and_then(Json::as_bool)
            .unwrap_or(false)
}

fn is_blocked_flags_or_obj(flags: Option<&str>, blocking: Option<&Json>) -> bool {
    if blocking.is_some_and(|b| !b.is_null()) {
        return true;
    }
    flags.is_some_and(|f| {
        f.split(',')
            .any(|tok| tok.trim().eq_ignore_ascii_case("blocked"))
    })
}

fn extract_manifest_url(v: &Json) -> Option<String> {
    if let Some(uri) = v
        .get("assets")
        .and_then(|a| a.get("manifest"))
        .and_then(|m| m.get("uri"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(uri.to_owned());
    }
    if let Some(arr) = v.get("files").and_then(Json::as_array) {
        for f in arr {
            if f.get("assetType").and_then(Json::as_str)
                == Some("Microsoft.VisualStudio.Code.Manifest")
            {
                if let Some(src) = f.get("source").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                    return Some(src.to_owned());
                }
            }
        }
    }
    None
}

/// El resto de campos de `toExtension` de VS Code. La lista de extensiones los da por presentes:
/// sin `tags`, por ejemplo, falla a mitad de dibujar la fila.
fn add_gallery_details(out: &mut Json, raw_ext: &Json, version: &Json) {
    let text = |key: &str| raw_ext.get(key).and_then(Json::as_str);
    let list = |key: &str| raw_ext.get(key).filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([]));
    let statistic = |name: &str| {
        raw_ext
            .get("statistics")
            .and_then(Json::as_array)
            .and_then(|all| all.iter().find(|s| s["statisticName"] == name))
            .and_then(|s| s.get("value").cloned())
            .unwrap_or_else(|| json!(0))
    };
    out["description"] = json!(text("shortDescription").unwrap_or_default());
    out["installCount"] = statistic("install");
    out["rating"] = statistic("averagerating");
    out["ratingCount"] = statistic("ratingcount");
    out["categories"] = list("categories");
    out["tags"] = list("tags");
    out["releaseDate"] = json!(text("releaseDate").and_then(iso_to_millis));
    out["lastUpdated"] = json!(text("lastUpdated").and_then(iso_to_millis));
    out["preview"] = json!(text("flags").is_some_and(|flags| flags.contains("preview")));
    if let Some(domain) = raw_ext["publisher"]["domain"].as_str().filter(|d| !d.is_empty()) {
        let verified = raw_ext["publisher"]["isDomainVerified"].as_bool().unwrap_or(false);
        out["publisherDomain"] = json!({ "link": domain, "verified": verified });
    }
    for (field, key) in [
        ("publisherSponsorLink", "Microsoft.VisualStudio.Code.SponsorLink"),
        ("supportLink", "Microsoft.VisualStudio.Services.Links.Support"),
    ] {
        if let Some(link) = raw_version_prop(version, key).filter(|l| !l.is_empty()) {
            out[field] = json!(link);
        }
    }

    let platform = version
        .get("targetPlatform")
        .and_then(Json::as_str)
        .map(|tp| format!("?targetPlatform={tp}"))
        .unwrap_or_default();
    let files = version.get("files").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
    let asset = |kind: &str| -> Json {
        if !files.iter().any(|f| f["assetType"] == kind) {
            return Json::Null;
        }
        let Some(base) = version.get("assetUri").and_then(Json::as_str) else { return Json::Null };
        let fallback = version.get("fallbackAssetUri").and_then(Json::as_str).unwrap_or(base);
        json!({ "uri": format!("{base}/{kind}{platform}"), "fallbackUri": format!("{fallback}/{kind}{platform}") })
    };
    for (field, kind) in [
        ("manifest", "Microsoft.VisualStudio.Code.Manifest"),
        ("readme", "Microsoft.VisualStudio.Services.Content.Details"),
        ("changelog", "Microsoft.VisualStudio.Services.Content.Changelog"),
        ("license", "Microsoft.VisualStudio.Services.Content.License"),
        ("icon", "Microsoft.VisualStudio.Services.Icons.Default"),
        ("signature", "Microsoft.VisualStudio.Services.VsixSignature"),
    ] {
        out["assets"][field] = asset(kind);
    }
    out["isSigned"] = json!(!out["assets"]["signature"].is_null());
    out["assets"]["repository"] = raw_version_prop(version, "Microsoft.VisualStudio.Services.Links.Source")
        .filter(|uri| uri.contains(".git"))
        .map_or(Json::Null, |uri| json!({ "uri": uri, "fallbackUri": uri }));
    let translation = "Microsoft.VisualStudio.Code.Translation.";
    out["assets"]["coreTranslations"] = files
        .iter()
        .filter_map(|f| f["assetType"].as_str())
        .filter_map(|kind| kind.strip_prefix(translation).map(|lang| json!([lang, asset(kind)])))
        .collect();

    for (field, key) in [
        ("dependencies", "Microsoft.VisualStudio.Code.ExtensionDependencies"),
        ("extensionPack", "Microsoft.VisualStudio.Code.ExtensionPack"),
        ("enabledApiProposals", "Microsoft.VisualStudio.Code.EnabledApiProposals"),
        ("localizedLanguages", "Microsoft.VisualStudio.Code.LocalizedLanguages"),
    ] {
        let value = raw_version_prop(version, key).unwrap_or_default();
        out["properties"][field] = value.split(',').filter(|v| !v.is_empty()).collect();
    }
    if let Some(value) = raw_version_prop(version, "Microsoft.VisualStudio.Code.ExecutesCode") {
        out["properties"]["executesCode"] = json!(value == "true");
    }
}

/// `2025-09-01T12:34:56.789Z` a milisegundos desde 1970, como `Date.parse`.
fn iso_to_millis(date: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| date.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let seconds = number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?;
    // Dias desde 1970 con el anio contado desde marzo, para que el dia bisiesto quede al final.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day - 719_469;
    Some((days * 86_400 + seconds) * 1000)
}

fn resolve_compatible_gallery_version(
    raw_ext: &Json,
    preferred_platform: &str,
    install_pre_release: bool,
    product_version: &str,
    product_date: Option<&str>,
    gallery: &dyn GalleryProvider,
) -> Result<Json, IpcError> {
    let ext_id = gallery_extension_id(raw_ext)
        .ok_or_else(|| IpcError::new("Invalid", "Falta identificador en respuesta de galeria"))?;
    if is_blocked_flags_or_obj(
        raw_ext.get("flags").and_then(Json::as_str),
        raw_ext.get("blocking"),
    ) {
        return Err(IpcError::new("NotAllowed", format!("Extension bloqueada: {ext_id}")));
    }

    let versions: Vec<&Json> = match raw_ext.get("versions").and_then(Json::as_array) {
        Some(arr) => {
            if arr.is_empty() {
                return Err(IpcError::new("Incompatible", format!("Sin versiones para {ext_id}")));
            }
            arr.iter().collect()
        }
        None => vec![raw_ext],
    };

    let mut all_tps: Vec<String> = Vec::new();
    for v in &versions {
        let tp = version_target_platform(v);
        let norm = if tp.is_empty() { "universal" } else { tp };
        if !all_tps.iter().any(|p| p == norm) {
            all_tps.push(norm.to_owned());
        }
    }

    let mut candidates: Vec<(&Json, Json, &str, bool)> = Vec::new();
    for v in &versions {
        if is_blocked_flags_or_obj(v.get("flags").and_then(Json::as_str), v.get("blocking")) {
            continue;
        }
        let is_pre = raw_version_is_pre_release(v);
        if is_pre && !install_pre_release {
            continue;
        }
        let tp = version_target_platform(v);
        if !is_compatible_platform(tp, preferred_platform) {
            continue;
        }
        if extract_download_urls(v).is_none() && extract_download_urls(raw_ext).is_none() {
            continue;
        }
        let ver_json = v
            .get("version")
            .or_else(|| raw_ext.get("version"))
            .cloned()
            .unwrap_or_else(|| Json::String(String::new()));
        if ver_json.as_str().unwrap_or_default().is_empty() {
            continue;
        }
        candidates.push((*v, ver_json, tp, is_pre));
    }

    // Version mas nueva primero; a igualdad de version, plataforma exacta antes que universal.
    candidates.sort_by(|a, b| {
        compare_versions(&b.1, &a.1).then_with(|| {
            let a_exact = a.2 == preferred_platform;
            let b_exact = b.2 == preferred_platform;
            b_exact.cmp(&a_exact)
        })
    });

    for (chosen, ver_json, tp, is_pre) in candidates {
        let mut engine = raw_version_prop(chosen, "Microsoft.VisualStudio.Code.Engine")
            .or_else(|| {
                chosen
                    .get("engines")
                    .and_then(|e| e.get("vscode"))
                    .and_then(Json::as_str)
            })
            .or_else(|| {
                chosen
                    .get("properties")
                    .and_then(|p| p.get("engine"))
                    .and_then(Json::as_str)
            })
            .map(str::to_owned);
        if engine.is_none() {
            if let Some(manifest_url) = extract_manifest_url(chosen) {
                if let Ok(Some(remote_manifest)) = gallery.fetch_manifest(&manifest_url) {
                    engine = remote_manifest
                        .get("engines")
                        .and_then(|e| e.get("vscode"))
                        .and_then(Json::as_str)
                        .map(str::to_owned);
                }
            }
        }
        if let Some(ref eng) = engine {
            if !is_engine_valid(eng, product_version, product_date) {
                continue;
            }
        }

        let (dl_uri, dl_fallback) = extract_download_urls(chosen)
            .or_else(|| extract_download_urls(raw_ext))
            .ok_or_else(|| IpcError::new("Download", "Falta URL de descarga en galeria"))?;
        let mut download_obj = json!({ "uri": dl_uri });
        if let Some(fb) = dl_fallback {
            download_obj["fallbackUri"] = Json::String(fb);
        }
        match extract_expected_sha256(chosen).or_else(|| extract_expected_sha256(raw_ext)) {
            Some(ExpectedSha256::Hex(h)) => {
                download_obj["sha256"] = Json::String(h);
            }
            Some(ExpectedSha256::Url(u)) => {
                download_obj["sha256"] = Json::String(u);
            }
            None => {}
        }

        let tp_norm = if tp.is_empty() { "universal" } else { tp };
        let has_pre = versions.iter().any(|v| raw_version_is_pre_release(v))
            || raw_ext
                .get("hasPreReleaseVersion")
                .and_then(Json::as_bool)
                .unwrap_or(false);
        let is_private = raw_version_prop(chosen, "PrivateMarketplace") == Some("true")
            || raw_ext.get("private").and_then(Json::as_bool).unwrap_or(false);

        let uuid = raw_ext
            .get("extensionId")
            .or_else(|| raw_ext.get("identifier").and_then(|i| i.get("uuid")))
            .and_then(Json::as_str)
            .unwrap_or("");
        let publisher = raw_ext
            .get("publisher")
            .and_then(|p| p.as_str().or_else(|| p.get("publisherName").and_then(Json::as_str)))
            .unwrap_or("");
        let publisher_id = raw_ext
            .get("publisherId")
            .or_else(|| raw_ext.get("publisher").and_then(|p| p.get("publisherId")))
            .and_then(Json::as_str)
            .unwrap_or("");
        let publisher_display = raw_ext
            .get("publisherDisplayName")
            .or_else(|| raw_ext.get("publisher").and_then(|p| p.get("displayName")))
            .and_then(Json::as_str)
            .unwrap_or("");
        let ext_name = raw_ext
            .get("extensionName")
            .or_else(|| raw_ext.get("name"))
            .and_then(Json::as_str)
            .unwrap_or("");
        let display_name = raw_ext
            .get("displayName")
            .and_then(Json::as_str)
            .unwrap_or(ext_name);

        let mut identifier = Map::new();
        identifier.insert("id".into(), Json::String(ext_id));
        if !uuid.is_empty() {
            identifier.insert("uuid".into(), Json::String(uuid.to_owned()));
        }

        let mut gallery_ext = json!({
            "type": "gallery",
            "identifier": Json::Object(identifier),
            "name": ext_name,
            "version": ver_json,
            "displayName": display_name,
            "publisherId": publisher_id,
            "publisher": publisher,
            "publisherDisplayName": publisher_display,
            "allTargetPlatforms": all_tps,
            "hasPreReleaseVersion": has_pre,
            "hasReleaseVersion": true,
            "private": is_private,
            "assets": { "download": download_obj },
            "properties": {
                "targetPlatform": tp_norm,
                "isPreReleaseVersion": is_pre,
                "engine": engine.unwrap_or_default(),
            }
        });
        add_gallery_details(&mut gallery_ext, raw_ext, chosen);
        return Ok(gallery_ext);
    }

    Err(IpcError::new(
        "Incompatible",
        format!("Ninguna version compatible de {ext_id} para {preferred_platform} y Code {product_version}"),
    ))
}

#[derive(Clone, Copy)]
struct ParsedEngineVersion {
    has_caret: bool,
    has_ge: bool,
    major: u64,
    major_eq: bool,
    minor: u64,
    minor_eq: bool,
    patch: u64,
    patch_eq: bool,
    not_before: Option<(u32, u8, u8, u8, u8)>,
}

fn parse_engine_version(raw: &str) -> Option<ParsedEngineVersion> {
    let s = raw.trim();
    if s == "*" {
        return Some(ParsedEngineVersion {
            has_caret: false,
            has_ge: false,
            major: 0,
            major_eq: false,
            minor: 0,
            minor_eq: false,
            patch: 0,
            patch_eq: false,
            not_before: None,
        });
    }
    let (has_caret, has_ge, rest) = if let Some(r) = s.strip_prefix('^') {
        (true, false, r)
    } else if let Some(r) = s.strip_prefix(">=") {
        (false, true, r)
    } else {
        (false, false, s)
    };
    let (nums, pre) = rest.split_once('-').map_or((rest, None), |(a, b)| (a, Some(b)));
    let mut parts = nums.split('.');
    let parse_part = |p: &str| -> Option<(u64, bool)> {
        if p == "x" {
            Some((0, false))
        } else if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
            p.parse::<u64>().ok().map(|n| (n, true))
        } else {
            None
        }
    };
    let (major, major_eq) = parse_part(parts.next()?)?;
    let (minor, minor_eq) = parse_part(parts.next()?)?;
    let (patch, patch_eq) = parse_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let not_before = pre.and_then(parse_not_before_tag);
    Some(ParsedEngineVersion {
        has_caret,
        has_ge,
        major,
        major_eq,
        minor,
        minor_eq,
        patch,
        patch_eq,
        not_before,
    })
}

fn parse_not_before_tag(pre: &str) -> Option<(u32, u8, u8, u8, u8)> {
    if !matches!(pre.len(), 8 | 10 | 12) || !pre.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let y: u32 = pre[0..4].parse().ok()?;
    let m: u8 = pre[4..6].parse().ok()?;
    let d: u8 = pre[6..8].parse().ok()?;
    let hh: u8 = if pre.len() >= 10 { pre[8..10].parse().ok()? } else { 0 };
    let mm: u8 = if pre.len() == 12 { pre[10..12].parse().ok()? } else { 0 };
    Some((y, m, d, hh, mm))
}

fn parse_iso_date_tuple(date: &str) -> Option<(u32, u8, u8, u8, u8)> {
    let bytes = date.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let y: u32 = date[0..4].parse().ok()?;
    let m: u8 = date[5..7].parse().ok()?;
    let d: u8 = date[8..10].parse().ok()?;
    let (hh, mm) = if bytes.len() >= 16 && (bytes[10] == b'T' || bytes[10] == b' ') && bytes[13] == b':' {
        (date[11..13].parse().ok()?, date[14..16].parse().ok()?)
    } else {
        (0, 0)
    };
    Some((y, m, d, hh, mm))
}

/// Comprueba compatibilidad de `engines.vscode` igual que `isEngineValid` en `extensionValidator.ts`.
fn is_engine_valid(engine: &str, product_version: &str, product_date: Option<&str>) -> bool {
    if engine.trim() == "*" {
        return true;
    }
    let Some(current) = parse_engine_version(product_version) else {
        return false;
    };
    let Some(mut desired) = parse_engine_version(engine) else {
        return false;
    };
    if desired.has_caret {
        if desired.major == 0 {
            desired.patch_eq = false;
        } else {
            desired.minor_eq = false;
            desired.patch_eq = false;
        }
    }
    if desired.major == 0 {
        if !desired.major_eq || !desired.minor_eq {
            return false;
        }
    } else if !desired.major_eq {
        return false;
    }

    let prod_ts = product_date.and_then(parse_iso_date_tuple);
    let not_before = desired.not_before;
    let date_ok = || match (prod_ts, not_before) {
        (Some(p), Some(nb)) => p >= nb,
        _ => true,
    };

    if desired.has_ge {
        if current.major != desired.major {
            return current.major > desired.major;
        }
        if current.minor != desired.minor {
            return current.minor > desired.minor;
        }
        if !date_ok() {
            return false;
        }
        return current.patch >= desired.patch;
    }

    if current.major == 1 && desired.major == 0 && (!desired.major_eq || !desired.minor_eq || !desired.patch_eq) {
        desired.major = 1;
        desired.minor = 0;
        desired.patch = 0;
        desired.major_eq = true;
        desired.minor_eq = false;
        desired.patch_eq = false;
    }

    if current.major != desired.major {
        return current.major > desired.major && !desired.major_eq;
    }
    if current.minor != desired.minor {
        return current.minor > desired.minor && !desired.minor_eq;
    }
    if current.patch != desired.patch {
        return current.patch > desired.patch && !desired.patch_eq;
    }
    date_ok()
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

fn open_https_request(initial_url: &str, post_json: Option<&str>) -> Result<Option<ureq::Response>, IpcError> {
    validate_initial_gallery_url(initial_url)?;
    let err_code = if post_json.is_some() { "Gallery" } else { "Download" };
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(120))
        .build();
    let mut url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        let call = match post_json {
            Some(body) => agent
                .post(&url)
                .set("Content-Type", "application/json")
                .set("Accept", "application/json;api-version=3.0-preview.1")
                .send_string(body),
            None => agent.get(&url).call(),
        };
        let resp = match call {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, _)) if post_json.is_some() && (400..500).contains(&code) => {
                return Ok(None);
            }
            Err(e) => return Err(IpcError::new(err_code, format!("Error HTTP en {url}: {e}"))),
        };
        let status = resp.status();
        if (300..400).contains(&status) {
            let loc = resp
                .header("location")
                .ok_or_else(|| IpcError::new(err_code, "Redireccion sin cabecera Location"))?;
            url = resolve_https_redirect(&url, loc)?;
            continue;
        }
        if status != 200 {
            return Err(IpcError::new(err_code, format!("HTTP {status}")));
        }
        return Ok(Some(resp));
    }
    Err(IpcError::new(err_code, "Demasiadas redirecciones"))
}

fn open_https_stream(initial_url: &str) -> Result<ureq::Response, IpcError> {
    open_https_request(initial_url, None)?
        .ok_or_else(|| IpcError::new("Download", "Respuesta vacia al descargar"))
}

fn open_https_post_json(initial_url: &str, body: &str) -> Result<Option<ureq::Response>, IpcError> {
    open_https_request(initial_url, Some(body))
}

fn download_verified_vsix_to_dir(
    dl: &GalleryDownload,
    downloads_dir: &Path,
) -> Result<(PathBuf, TempFileGuard), IpcError> {
    fs::create_dir_all(downloads_dir)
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

    #[test]
    fn la_ficha_de_un_acompanante_trae_todo_lo_que_dibuja_la_lista() {
        let raw = json!({
            "extensionId": "u", "extensionName": "tags", "displayName": "Cell Tags",
            "shortDescription": "Etiquetas", "flags": "public, preview",
            "publisher": { "publisherName": "ms", "displayName": "Microsoft", "publisherId": "p" },
            "categories": ["Notebooks"], "lastUpdated": "2024-02-29T12:00:01.5Z",
            "statistics": [{ "statisticName": "install", "value": 7 }],
            "versions": [{
                "version": "1.0.0", "assetUri": "https://x/a", "fallbackAssetUri": "https://x/b",
                "files": [
                    { "assetType": "Microsoft.VisualStudio.Services.Icons.Default", "source": "https://x/i" },
                    { "assetType": "Microsoft.VisualStudio.Services.VSIXPackage", "source": "https://x/v" }
                ],
                "properties": [
                    { "key": "Microsoft.VisualStudio.Code.Engine", "value": "^1.50.0" },
                    { "key": "Microsoft.VisualStudio.Code.ExtensionDependencies", "value": "a.b,c.d" }
                ]
            }]
        });
        let g = resolve_compatible_gallery_version(&raw, "win32-x64", false, "1.100.0", None, &MockGallery::default()).unwrap();
        assert_eq!(g["description"], "Etiquetas");
        assert_eq!(g["categories"], json!(["Notebooks"]));
        assert_eq!(g["tags"], json!([]));
        assert_eq!(g["installCount"], 7);
        assert_eq!(g["preview"], true);
        assert_eq!(g["lastUpdated"], 1_709_208_001_000i64);
        assert_eq!(g["assets"]["icon"]["uri"], "https://x/a/Microsoft.VisualStudio.Services.Icons.Default");
        assert_eq!(g["assets"]["readme"], Json::Null);
        assert_eq!(g["properties"]["dependencies"], json!(["a.b", "c.d"]));
        assert_eq!(g["properties"]["extensionPack"], json!([]));
        assert_eq!(g["isSigned"], false);
    }

    #[derive(Default)]
    struct MockGallery {
        entries: HashMap<String, Json>,
        vsix_files: HashMap<String, PathBuf>,
        manifests: HashMap<String, Json>,
        queried_batches: StdMutex<Vec<Vec<String>>>,
        downloaded_uris: StdMutex<Vec<String>>,
    }

    impl MockGallery {
        fn add_raw_extension(&mut self, publisher: &str, name: &str, versions: Vec<Json>) {
            let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
            self.entries.insert(
                id.clone(),
                json!({
                    "extensionId": format!("uuid-{id}"),
                    "extensionName": name,
                    "displayName": format!("{publisher}.{name}"),
                    "publisher": {
                        "publisherId": format!("pid-{publisher}"),
                        "publisherName": publisher,
                        "displayName": publisher,
                    },
                    "flags": "validated",
                    "versions": versions,
                }),
            );
        }

        fn add_vsix_version(
            &mut self,
            root: &Path,
            publisher: &str,
            name: &str,
            version: &str,
            tp: &str,
            is_pre: bool,
            engine: &str,
            deps: &[&str],
            pack: &[&str],
        ) -> String {
            let uri = format!("https://open-vsx.org/mock/{publisher}.{name}-{version}-{tp}.vsix");
            let file_path = root.join(format!("mock-{publisher}.{name}-{version}-{tp}.vsix"));
            let mut pkg = json!({
                "publisher": publisher,
                "name": name,
                "version": version,
                "engines": { "vscode": engine },
            });
            if !deps.is_empty() {
                pkg["extensionDependencies"] = json!(deps);
            }
            if !pack.is_empty() {
                pkg["extensionPack"] = json!(pack);
            }
            build_vsix(&file_path, &[("extension/package.json", pkg.to_string().as_bytes(), None)]);
            self.vsix_files.insert(uri.clone(), file_path);

            let mut props = vec![json!({ "key": "Microsoft.VisualStudio.Code.Engine", "value": engine })];
            if is_pre {
                props.push(json!({ "key": "Microsoft.VisualStudio.Code.PreRelease", "value": "true" }));
            }
            let ver_json = json!({
                "version": version,
                "targetPlatform": tp,
                "files": [{ "assetType": "Microsoft.VisualStudio.Services.VSIXPackage", "source": uri }],
                "properties": props,
            });
            let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
            if let Some(entry) = self.entries.get_mut(&id) {
                entry["versions"].as_array_mut().unwrap().push(ver_json);
            } else {
                self.add_raw_extension(publisher, name, vec![ver_json]);
            }
            uri
        }
    }

    impl GalleryProvider for MockGallery {
        fn query_extensions(&self, ids: &[String]) -> Result<Vec<Json>, IpcError> {
            self.queried_batches.lock().unwrap().push(ids.to_vec());
            Ok(ids
                .iter()
                .filter_map(|id| self.entries.get(&id.to_ascii_lowercase()).cloned())
                .collect())
        }

        fn fetch_manifest(&self, url: &str) -> Result<Option<Json>, IpcError> {
            Ok(self.manifests.get(url).cloned())
        }

        fn download_vsix(&self, dl: &GalleryDownload, downloads_dir: &Path) -> Result<(PathBuf, TempFileGuard), IpcError> {
            self.downloaded_uris.lock().unwrap().push(dl.uri.clone());
            let src = self
                .vsix_files
                .get(&dl.uri)
                .ok_or_else(|| IpcError::new("Download", format!("Mock VSIX no encontrado: {}", dl.uri)))?;
            fs::create_dir_all(downloads_dir).unwrap();
            let dest = downloads_dir.join(format!("{}.vsix", random_hex(8)?));
            fs::copy(src, &dest).map_err(|e| IpcError::new("DownloadFailedWriting", e.to_string()))?;
            if let Some(ExpectedSha256::Hex(h)) = &dl.expected_sha256 {
                verify_file_sha256(&dest, h)?;
            }
            Ok((dest.clone(), TempFileGuard(Some(dest))))
        }
    }

    fn gallery_arg(publisher: &str, name: &str, version: &str, uri: &str) -> Json {
        let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
        json!({
            "type": "gallery",
            "identifier": { "id": id, "uuid": format!("uuid-{id}") },
            "publisher": publisher,
            "name": name,
            "version": version,
            "publisherId": format!("pid-{publisher}"),
            "publisherDisplayName": publisher,
            "properties": { "targetPlatform": "universal", "isPreReleaseVersion": false },
            "allTargetPlatforms": ["universal"],
            "assets": { "download": { "uri": uri } },
        })
    }

    fn mock_manager(root: &Path, gallery: Arc<MockGallery>) -> ExtensionManagement {
        ExtensionManagement::with_dependencies(
            &root.join("user"),
            &root.join("builtin"),
            "127.0.0.1:4242",
            gallery,
            ProductVersion { version: "1.151.0".into(), date: None },
        )
    }

    #[test]
    fn instala_paquete_y_dependencias_recursivas_en_galeria_y_vsix() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        let root_uri = g.add_vsix_version(root.path(), "ms-python", "python", "2025.0.0", "universal", false, "^1.80.0", &["ms-python.vscode-python-envs"], &["ms-python.debugpy"]);
        g.add_vsix_version(root.path(), "ms-python", "debugpy", "2025.1.0", "universal", false, "^1.80.0", &["pub.shared"], &[]);
        g.add_vsix_version(root.path(), "ms-python", "vscode-python-envs", "1.0.0", "universal", false, "^1.80.0", &["pub.shared"], &[]);
        g.add_vsix_version(root.path(), "pub", "shared", "0.9.0", "universal", false, "^1.80.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "shared", "1.0.0-pre", "universal", true, "^1.80.0", &[], &[]);

        let gallery = Arc::new(g);
        let mgr = mock_manager(root.path(), gallery.clone());
        let (on_install, _s1) = capture_events(&mgr, "onInstallExtension");
        let (on_did_install, _s2) = capture_events(&mgr, "onDidInstallExtensions");

        let opts = json!({
            "pinned": true,
            "installGivenVersion": true,
            "isApplicationScoped": true,
            "installPreReleaseVersion": true,
            "context": { "origen": "test" }
        });
        let main = mgr
            .call(
                "installFromGallery",
                Value::Array(vec![Value::Json(gallery_arg("ms-python", "python", "2025.0.0", &root_uri)), Value::Json(opts)]),
            )
            .unwrap()
            .into_json();
        assert_eq!(main["identifier"]["id"], "ms-python.python");

        let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        let arr = installed.as_array().unwrap();
        assert_eq!(arr.len(), 4);
        let by_id: HashMap<&str, &Json> = arr
            .iter()
            .map(|e| (e["identifier"]["id"].as_str().unwrap(), e))
            .collect();
        assert_eq!(by_id["ms-python.python"]["pinned"], true);
        assert_eq!(by_id["ms-python.debugpy"]["pinned"], false);
        assert_eq!(by_id["ms-python.debugpy"]["isApplicationScoped"], true);
        assert_eq!(by_id["ms-python.debugpy"]["preRelease"], true);
        assert_eq!(by_id["pub.shared"]["manifest"]["version"], "1.0.0-pre");
        assert_eq!(by_id["pub.shared"]["isPreReleaseVersion"], true);
        assert_eq!(by_id["pub.shared"]["pinned"], false);

        // Eventos: un onInstallExtension por cada una (principal primero) y un unico onDidInstallExtensions.
        let installs = on_install.lock().unwrap();
        assert_eq!(installs.len(), 4);
        assert_eq!(installs[0]["identifier"]["id"], "ms-python.python");
        let did_batches = on_did_install.lock().unwrap();
        assert_eq!(did_batches.len(), 1);
        let did_list = did_batches[0].as_array().unwrap();
        assert_eq!(did_list.len(), 4);
        assert_eq!(did_list[0]["identifier"]["id"], "ms-python.python");
        assert!(did_list[1..].iter().all(|r| r["context"][DEP_PACK_CONTEXT_KEY] == true && r["context"]["origen"] == "test"));

        // Tambien funciona en install (VSIX) e installGalleryExtensions.
        let root2 = tempfile::tempdir().unwrap();
        let mgr2 = mock_manager(root2.path(), gallery.clone());
        let vsix_path = root2.path().join("local-pack.vsix");
        let pkg = json!({
            "publisher": "acme",
            "name": "pack",
            "version": "1.0.0",
            "engines": { "vscode": "^1.80.0" },
            "extensionPack": ["ms-python.debugpy"],
        });
        build_vsix(&vsix_path, &[("extension/package.json", pkg.to_string().as_bytes(), None)]);
        let local_main = mgr2
            .call("install", Value::Array(vec![Value::Json(file_uri(&vsix_path))]))
            .unwrap()
            .into_json();
        assert_eq!(local_main["identifier"]["id"], "acme.pack");
        let installed2 = mgr2.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(installed2.as_array().unwrap().len(), 3);

        let root3 = tempfile::tempdir().unwrap();
        let mgr3 = mock_manager(root3.path(), gallery);
        let batch_res = mgr3
            .call(
                "installGalleryExtensions",
                Value::Array(vec![Value::Array(vec![Value::Json(json!({
                    "extension": gallery_arg("ms-python", "python", "2025.0.0", &root_uri),
                    "options": {}
                }))])]),
            )
            .unwrap()
            .into_json();
        assert_eq!(batch_res.as_array().unwrap().len(), 4);
    }

    #[test]
    fn importa_varias_extensiones_a_la_vez() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        for name in ["uno", "dos", "tres", "cuatro", "cinco", "seis"] {
            g.add_vsix_version(root.path(), "pub", name, "1.0.0", "universal", false, "^1.80.0", &[], &[]);
        }
        g.add_vsix_version(root.path(), "pub", "pack", "1.0.0", "universal", false, "^1.80.0", &[], &["pub.uno"]);
        let pack = g.entries.get_mut("pub.pack").unwrap();
        pack["versions"][0]["properties"].as_array_mut().unwrap().push(json!({ "key": "Microsoft.VisualStudio.Code.ExtensionPack", "value": "pub.uno" }));
        g.add_vsix_version(root.path(), "pub", "vieja", "1.0.0", "universal", false, "^99.0.0", &[], &[]);
        let gallery = Arc::new(g);
        let mgr = mock_manager(root.path(), gallery.clone());
        let (on_did_install, _sub) = capture_events(&mgr, "onDidInstallExtensions");

        let ids = json!(["Pub.Uno", "pub.dos", "pub.tres", "pub.vieja", "pub.no-esta", "pub.cuatro", "pub.pack", "pub.cinco", "pub.seis"]);
        let import = |id: &str| {
            let options = json!({ "isMachineScoped": false, "context": { "extensionInstallSource": "settingsSync" } });
            mgr.call("obsidiumImport", Value::Array(vec![Value::String(id.into()), Value::Json(ids.clone()), Value::Json(options)])).unwrap().into_json()
        };
        // `uno` llega con el paquete.
        assert_eq!(import("1"), json!({ "installed": 6, "notFound": ["pub.no-esta"], "failed": ["pub.vieja"] }));
        assert_eq!(mgr.get_installed(Some(EXT_TYPE_USER), "en").len(), 7);
        assert_eq!(gallery.downloaded_uris.lock().unwrap().len(), 7);
        let events = on_did_install.lock().unwrap();
        assert!(events.iter().flat_map(|e| e.as_array().unwrap()).all(|r| r["context"]["extensionInstallSource"] == "settingsSync"));

        // Cancelada antes de empezar no pide nada.
        let running = mgr.imports.start("2");
        mgr.call("obsidiumCancelImport", Value::Array(vec![Value::String("2".into())])).unwrap();
        assert_eq!(mgr.import_extensions(&["pub.otra".into()], &json!({}), &running), json!({ "installed": 0, "notFound": [], "failed": [] }));
    }

    #[test]
    fn paquete_con_miembro_y_dependencia_ausentes() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        let root_uri = g.add_vsix_version(
            root.path(),
            "ms-python",
            "python",
            "2025.0.0",
            "universal",
            false,
            "^1.80.0",
            &["missing.dep"],
            &["ms-python.debugpy", "ms-python.vscode-pylance"],
        );
        g.add_vsix_version(root.path(), "ms-python", "debugpy", "2025.1.0", "universal", false, "^1.80.0", &[], &[]);
        // Miembro de paquete incompatible se omite sin hacer fallar el paquete.
        g.add_vsix_version(root.path(), "pub", "badpack", "1.0.0", "universal", false, "^99.0.0", &[], &[]);
        let pack_uri = g.add_vsix_version(
            root.path(),
            "pub",
            "withbadpack",
            "1.0.0",
            "universal",
            false,
            "^1.80.0",
            &[],
            &["pub.badpack", "ms-python.debugpy"],
        );
        // Dependencia incompatible en galeria si hace fallar y revierte la principal.
        let bad_dep_parent = g.add_vsix_version(
            root.path(),
            "pub",
            "needsbad",
            "1.0.0",
            "universal",
            false,
            "^1.80.0",
            &["pub.badpack"],
            &[],
        );

        let mgr = mock_manager(root.path(), Arc::new(g));
        let main = mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("ms-python", "python", "2025.0.0", &root_uri))]))
            .unwrap()
            .into_json();
        assert_eq!(main["identifier"]["id"], "ms-python.python");
        let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(installed.as_array().unwrap().len(), 2);

        let ok_pack = mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "withbadpack", "1.0.0", &pack_uri))]))
            .unwrap()
            .into_json();
        assert_eq!(ok_pack["identifier"]["id"], "pub.withbadpack");

        assert!(mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "needsbad", "1.0.0", &bad_dep_parent))]))
            .is_err());
        let after_fail = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert!(!after_fail.as_array().unwrap().iter().any(|e| e["identifier"]["id"] == "pub.needsbad"));
    }

    #[test]
    fn ciclo_entre_dependencias_y_paquetes() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        let uri_a = g.add_vsix_version(root.path(), "Pub", "A", "1.0.0", "universal", false, "^1.80.0", &["Pub.B"], &[]);
        g.add_vsix_version(root.path(), "Pub", "B", "1.0.0", "universal", false, "^1.80.0", &[], &["pub.a"]);

        let gallery = Arc::new(g);
        let mgr = mock_manager(root.path(), gallery.clone());
        mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("Pub", "A", "1.0.0", &uri_a))]))
            .unwrap();

        let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(installed.as_array().unwrap().len(), 2);
        // Solo consulto `pub.b` una vez; nunca reconsulto `pub.a`.
        let queries = gallery.queried_batches.lock().unwrap();
        assert_eq!(queries.as_slice(), &[vec!["pub.b".to_owned()]]);
    }

    #[test]
    fn no_reinstala_hija_ya_instalada_ni_integrada() {
        let root = tempfile::tempdir().unwrap();
        let builtin_dir = root.path().join("builtin");
        fs::create_dir_all(builtin_dir.join("vscode.base")).unwrap();
        fs::write(
            builtin_dir.join("vscode.base/package.json"),
            json!({ "publisher": "vscode", "name": "base", "version": "1.0.0", "engines": { "vscode": "*" } }).to_string(),
        )
        .unwrap();

        let mut g = MockGallery::default();
        g.add_vsix_version(root.path(), "vscode", "base", "2.0.0", "universal", false, "^1.80.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "already", "2.0.0", "universal", false, "^1.80.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "fresh", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
        let parent_uri = g.add_vsix_version(
            root.path(),
            "pub",
            "parent",
            "1.0.0",
            "universal",
            false,
            "^1.80.0",
            &["vscode.base", "PUB.ALREADY"],
            &["pub.fresh"],
        );

        let gallery = Arc::new(g);
        let mgr = mock_manager(root.path(), gallery.clone());
        // Preinstala `pub.already` v1.0.0 por VSIX.
        let pre_vsix = root.path().join("already-1.0.0.vsix");
        standard_vsix(&pre_vsix, "pub", "already", "1.0.0");
        mgr.call("install", Value::Array(vec![Value::Json(file_uri(&pre_vsix))])).unwrap();

        mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "parent", "1.0.0", &parent_uri))]))
            .unwrap();

        let user_exts = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        let versions: HashMap<&str, &str> = user_exts
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["identifier"]["id"].as_str().unwrap(), e["manifest"]["version"].as_str().unwrap()))
            .collect();
        assert_eq!(versions.get("pub.already"), Some(&"1.0.0"));
        assert_eq!(versions.get("pub.fresh"), Some(&"1.0.0"));
        assert!(!versions.contains_key("vscode.base"));

        let queries = gallery.queried_batches.lock().unwrap();
        assert_eq!(queries.as_slice(), &[vec!["pub.fresh".to_owned()]]);
        let downloads = gallery.downloaded_uris.lock().unwrap();
        assert!(!downloads.iter().any(|u| u.contains("already") || u.contains("base")));
    }

    #[test]
    fn respeta_donot_include_pack_and_dependencies() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        let uri = g.add_vsix_version(root.path(), "pub", "pack", "1.0.0", "universal", false, "^1.80.0", &["pub.dep"], &["pub.mem"]);
        g.add_vsix_version(root.path(), "pub", "dep", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "mem", "1.0.0", "universal", false, "^1.80.0", &[], &[]);

        let gallery = Arc::new(g);
        let mgr = mock_manager(root.path(), gallery.clone());
        let opts = json!({ "donotIncludePackAndDependencies": true });
        mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &uri)), Value::Json(opts.clone())]))
            .unwrap();

        let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(installed.as_array().unwrap().len(), 1);
        assert!(gallery.queried_batches.lock().unwrap().is_empty());

        // Tambien en install (VSIX).
        let vsix = root.path().join("pack-vsix.vsix");
        let pkg = json!({ "publisher": "pub", "name": "vsixpack", "version": "1.0.0", "engines": { "vscode": "^1.80.0" }, "extensionDependencies": ["pub.dep"] });
        build_vsix(&vsix, &[("extension/package.json", pkg.to_string().as_bytes(), None)]);
        mgr.call("install", Value::Array(vec![Value::Json(file_uri(&vsix)), Value::Json(opts)])).unwrap();
        let installed_after = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(installed_after.as_array().unwrap().len(), 2);
        assert!(gallery.queried_batches.lock().unwrap().is_empty());
    }

    #[test]
    fn seleccion_de_version_por_plataforma_engines_prerelease_y_config() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        let tp = current_target_platform();
        g.add_vsix_version(root.path(), "pub", "ext", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
        let u_exact = g.add_vsix_version(root.path(), "pub", "ext", "1.2.0", tp, false, "^1.90.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "ext", "1.2.0", "universal", false, "^1.90.0", &[], &[]);
        let u_pre = g.add_vsix_version(root.path(), "pub", "ext", "1.3.0-pre", tp, true, "^1.90.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "ext", "2.0.0", tp, false, "^1.200.0", &[], &[]);

        let raw = g.entries.get("pub.ext").unwrap();
        let release = resolve_compatible_gallery_version(raw, tp, false, "1.151.0", None, &g).unwrap();
        assert_eq!(release["version"], "1.2.0");
        assert_eq!(release["properties"]["targetPlatform"], tp);
        assert_eq!(release["assets"]["download"]["uri"], u_exact);

        let pre = resolve_compatible_gallery_version(raw, tp, true, "1.151.0", None, &g).unwrap();
        assert_eq!(pre["version"], "1.3.0-pre");
        assert_eq!(pre["properties"]["isPreReleaseVersion"], true);
        assert_eq!(pre["assets"]["download"]["uri"], u_pre);

        // Reglas de engines.vscode.
        assert!(is_engine_valid("*", "1.151.0", None));
        assert!(is_engine_valid("^1.80.0", "1.151.0", None));
        assert!(is_engine_valid(">=1.151.0", "1.151.0", None));
        assert!(is_engine_valid("1.151.x", "1.151.4", None));
        assert!(!is_engine_valid("^1.152.0", "1.151.0", None));
        assert!(!is_engine_valid("^2.0.0", "1.151.0", None));
        assert!(!is_engine_valid("1.150.x", "1.151.0", None));

        // Configuracion desde product.json junto a builtin_dir y respaldo port/product.json.
        let wb_dir = root.path().join("wb");
        let builtin_dir = wb_dir.join("extensions");
        fs::create_dir_all(&builtin_dir).unwrap();
        let (port_url, _) = load_product_config(&builtin_dir);
        assert_eq!(port_url, "https://open-vsx.org/vscode/gallery");

        fs::write(
            wb_dir.join("product.json"),
            json!({
                "version": "1.160.0",
                "extensionsGallery": { "serviceUrl": "https://sub.open-vsx.org/vscode/gallery/" }
            })
            .to_string(),
        )
        .unwrap();
        let (cfg_url, cfg_pv) = load_product_config(&builtin_dir);
        assert_eq!(cfg_url, "https://sub.open-vsx.org/vscode/gallery");
        assert_eq!(cfg_pv.version, "1.160.0");
    }

    #[test]
    fn desinstalar_paquete_conserva_hija_con_dependiente() {
        let root = tempfile::tempdir().unwrap();
        let mut g = MockGallery::default();
        let pack_uri = g.add_vsix_version(root.path(), "pub", "pack", "1.0.0", "universal", false, "^1.80.0", &[], &["pub.c1", "pub.c2"]);
        g.add_vsix_version(root.path(), "pub", "c1", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
        g.add_vsix_version(root.path(), "pub", "c2", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
        let other_uri = g.add_vsix_version(root.path(), "pub", "other", "1.0.0", "universal", false, "^1.80.0", &["pub.c1"], &[]);

        let mgr = mock_manager(root.path(), Arc::new(g));
        let pack_local = mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &pack_uri))]))
            .unwrap()
            .into_json();
        let other_local = mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "other", "1.0.0", &other_uri))]))
            .unwrap()
            .into_json();

        // Como `pub.other` depende de `pub.c1`, desinstalar `pub.pack` falla y conserva la hija.
        assert!(mgr.call("uninstall", Value::Array(vec![Value::Json(pack_local.clone())])).is_err());
        let after_blocked = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(after_blocked.as_array().unwrap().len(), 4);

        // Con `donotIncludePack: true` desinstala solo el paquete y deja las hijas intactas.
        mgr.call(
            "uninstall",
            Value::Array(vec![Value::Json(pack_local.clone()), Value::Json(json!({ "donotIncludePack": true }))]),
        )
        .unwrap();
        let after_no_pack = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        let ids_no_pack: HashSet<&str> = after_no_pack
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["identifier"]["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids_no_pack, HashSet::from(["pub.c1", "pub.c2", "pub.other"]));

        // Reinstala el paquete y desinstala junto al dependiente en `uninstallExtensions`: quita todo el paquete y `other`.
        let pack_local2 = mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &pack_uri))]))
            .unwrap()
            .into_json();
        mgr.call(
            "uninstallExtensions",
            Value::Array(vec![Value::Array(vec![
                Value::Json(json!({ "extension": pack_local2 })),
                Value::Json(json!({ "extension": other_local })),
            ])]),
        )
        .unwrap();
        let after_all = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert!(after_all.as_array().unwrap().is_empty());

        // Con `donotCheckDependents: true` permite desinstalar aunque exista dependiente.
        let pack_local3 = mgr
            .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &pack_uri))]))
            .unwrap()
            .into_json();
        mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "other", "1.0.0", &other_uri))])).unwrap();
        mgr.call(
            "uninstall",
            Value::Array(vec![Value::Json(pack_local3), Value::Json(json!({ "donotCheckDependents": true }))]),
        )
        .unwrap();
        let after_force = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
        assert_eq!(after_force.as_array().unwrap().len(), 1);
        assert_eq!(after_force[0]["identifier"]["id"], "pub.other");
    }
}
