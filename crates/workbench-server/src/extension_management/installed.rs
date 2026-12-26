//! Lista de extensiones instaladas.

use super::*;

fn normalize_ext_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (pub_s, name_s) = trimmed.split_once('.')?;
    if !is_valid_id_part(pub_s) || !is_valid_id_part(name_s) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

pub(super) fn manifest_id_list(manifest: &Json, key: &str) -> Vec<String> {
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

pub(super) fn local_id(local: &Json) -> Option<String> {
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

pub(super) fn display_name_of(local: &Json) -> String {
    local
        .get("manifest")
        .and_then(|m| m.get("displayName").or_else(|| m.get("name")))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| local.get("identifier").and_then(|i| i.get("id")).and_then(Json::as_str))
        .unwrap_or("")
        .to_owned()
}

impl ExtensionManagement {
    pub(super) fn get_installed(&self, filter_type: Option<i64>, language: &str) -> Vec<Json> {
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

    pub(super) fn read_local_extension(&self, dir: &Path, builtin: bool, language: &str) -> Option<(String, Json)> {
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

    pub(super) fn installed_ids(&self) -> HashSet<String> {
        self.get_installed(None, "en")
            .into_iter()
            .filter_map(|ext| local_id(&ext))
            .collect()
    }

    pub(super) fn find_user_folders_by_id(&self, target_id: &str) -> Vec<(PathBuf, String)> {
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
}
