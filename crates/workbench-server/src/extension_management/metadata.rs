//! Datos guardados de cada extension: version fijada y ambito.

use super::*;

impl ExtensionManagement {
    pub(super) fn update_metadata(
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

    pub(super) fn reset_pinned_all(&self, pinned: bool) -> Result<(), IpcError> {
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

    pub(super) fn toggle_application_scope(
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
}
