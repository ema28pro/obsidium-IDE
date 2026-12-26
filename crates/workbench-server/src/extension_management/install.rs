//! Instalar desde un VSIX o desde la galeria, con sus dependencias.

use super::*;

pub(super) const OP_INSTALL: i32 = 2;
pub(super) const OP_UPDATE: i32 = 3;
pub(super) const DEP_PACK_CONTEXT_KEY: &str = "dependecyOrPackExtensionInstall";

struct InstallTxRecord {
    folder_name: String,
    existed: bool,
    was_obsolete: bool,
    newly_obsoleted: Vec<String>,
}

pub(super) fn current_target_platform() -> &'static str {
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

impl ExtensionManagement {
    pub(super) fn get_manifest(&self, vsix_uri: &Value) -> Result<Json, IpcError> {
        let path = uri_value_to_path(vsix_uri)?;
        read_vsix_manifest(&path)
    }

    pub(super) fn install_vsix(&self, vsix_uri: &Value, options: Option<&Json>) -> Result<Json, IpcError> {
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

    pub(super) fn install_from_gallery(&self, gallery: &Json, options: Option<&Json>) -> Result<Json, IpcError> {
        let (results, mut outcomes) = self.install_gallery_batch(&[(gallery, options)]);
        self.emit("onDidInstallExtensions", Json::Array(results));
        outcomes
            .pop()
            .unwrap_or_else(|| Err(IpcError::new("Unknown", "Error desconocido instalando extension")))
    }

    pub(super) fn install_gallery_extensions(&self, infos: &[Json]) -> Result<Json, IpcError> {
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

                    let visited_before = visited.clone();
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
                            // Lo que se acaba de quitar puede hacerle falta a la siguiente.
                            visited = visited_before;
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

    pub(super) fn effective_product_version(&self, options: Option<&Json>) -> (String, Option<String>) {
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

    pub(super) fn download_gallery(&self, gallery: &Json) -> Result<Json, IpcError> {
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
    pub(super) fn install_from_local_vsix(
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
}
