//! Galeria de extensiones: consulta, plataforma y enlaces de descarga.

use super::*;

const DEFAULT_PRODUCT_VERSION: &str = "1.151.0";
const DEFAULT_GALLERY_URL: &str = "https://open-vsx.org/vscode/gallery";
const PORT_PRODUCT_JSON: &str = include_str!("../../../../port/product.json");
// IncludeVersions | IncludeFiles | IncludeCategoryAndTags | IncludeVersionProperties | ExcludeNonValidated | IncludeAssetUri | IncludeStatistics
const GALLERY_QUERY_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x10 | 0x20 | 0x80 | 0x100;

#[derive(Clone, Debug)]
pub(super) struct ProductVersion {
    pub(super) version: String,
    pub(super) date: Option<String>,
}

pub(super) trait GalleryProvider: Send + Sync {
    /// Consulta extensiones por id (`publisher.name`) en la galeria.
    fn query_extensions(&self, ids: &[String]) -> Result<Vec<Json>, IpcError>;
    /// Descarga el manifiesto remoto de una version cuando no viene `engine` en propiedades.
    fn fetch_manifest(&self, url: &str) -> Result<Option<Json>, IpcError>;
    /// Descarga un VSIX verificado dentro de `downloads_dir`.
    fn download_vsix(&self, dl: &GalleryDownload, downloads_dir: &Path) -> Result<(PathBuf, TempFileGuard), IpcError>;
}

pub(super) struct OpenVsxGallery {
    query_url: String,
}

impl OpenVsxGallery {
    pub(super) fn new(base_url: &str) -> Self {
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

pub(super) fn load_product_config(builtin_dir: &Path) -> (String, ProductVersion) {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GalleryDownload {
    pub(super) uri: String,
    pub(super) fallback_uri: Option<String>,
    pub(super) target_platform: String,
    pub(super) expected_sha256: Option<ExpectedSha256>,
}

pub(super) fn gallery_extension_id(gallery: &Json) -> Option<String> {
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

pub(super) fn gallery_identifier_json(gallery: &Json) -> Json {
    if let Some(id) = gallery.get("identifier").filter(|v| v.is_object()) {
        return id.clone();
    }
    json!({ "id": gallery_extension_id(gallery).unwrap_or_default() })
}

fn is_universal_platform(tp: &str) -> bool {
    tp.is_empty() || tp == "universal" || tp == "undefined"
}

pub(super) fn is_compatible_platform(tp: &str, preferred: &str) -> bool {
    tp == preferred || is_universal_platform(tp)
}

pub(super) fn select_gallery_download(gallery: &Json, preferred: &str) -> Result<GalleryDownload, IpcError> {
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

pub(super) fn version_target_platform(v: &Json) -> &str {
    v.get("targetPlatform")
        .and_then(Json::as_str)
        .or_else(|| v.get("properties").and_then(|p| p.get("targetPlatform")).and_then(Json::as_str))
        .unwrap_or("universal")
}

pub(super) fn extract_download_urls(obj: &Json) -> Option<(String, Option<String>)> {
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

pub(super) fn extract_expected_sha256(obj: &Json) -> Option<ExpectedSha256> {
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

pub(super) fn raw_version_prop<'a>(v: &'a Json, key: &str) -> Option<&'a str> {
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

pub(super) fn raw_version_is_pre_release(v: &Json) -> bool {
    raw_version_prop(v, "Microsoft.VisualStudio.Code.PreRelease") == Some("true")
        || v.get("properties")
            .and_then(|p| p.get("isPreReleaseVersion"))
            .and_then(Json::as_bool)
            .unwrap_or(false)
        || v.get("isPreReleaseVersion")
            .and_then(Json::as_bool)
            .unwrap_or(false)
}

pub(super) fn is_blocked_flags_or_obj(flags: Option<&str>, blocking: Option<&Json>) -> bool {
    if blocking.is_some_and(|b| !b.is_null()) {
        return true;
    }
    flags.is_some_and(|f| {
        f.split(',')
            .any(|tok| tok.trim().eq_ignore_ascii_case("blocked"))
    })
}

pub(super) fn extract_manifest_url(v: &Json) -> Option<String> {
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
pub(super) fn add_gallery_details(out: &mut Json, raw_ext: &Json, version: &Json) {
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
