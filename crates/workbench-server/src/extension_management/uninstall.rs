//! Desinstalar y limpiar lo que quede.

use super::*;

struct UninstallTask {
    id: String,
    identifier: Json,
    local: Json,
    profile: Json,
    app_scoped: bool,
    donot_include_pack: bool,
    donot_check_dependents: bool,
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

impl ExtensionManagement {
    pub(super) fn uninstall_extensions(&self, items: &[(&Json, Option<&Json>)]) -> Result<(), IpcError> {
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

    pub(super) fn clean_up(&self) -> Result<(), IpcError> {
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
