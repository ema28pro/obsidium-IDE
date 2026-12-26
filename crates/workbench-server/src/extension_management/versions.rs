//! Que version de una extension sirve para este editor.

use super::*;

pub(super) fn resolve_compatible_gallery_version(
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
pub(super) fn is_engine_valid(engine: &str, product_version: &str, product_date: Option<&str>) -> bool {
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
