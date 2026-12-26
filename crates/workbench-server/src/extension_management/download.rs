//! Descargas por HTTPS con comprobacion de SHA-256.

use super::*;

const MAX_SHA256_BODY_BYTES: u64 = 4096;
const MAX_REDIRECTS: usize = 10;

pub(super) struct TempFileGuard(pub(super) Option<PathBuf>);

impl TempFileGuard {
    pub(super) fn disarm(&mut self) {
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

// ---------- Seleccion de galeria y descarga HTTPS segura ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ExpectedSha256 {
    Hex(String),
    Url(String),
}

pub(super) fn is_sha256_hex(s: &str) -> bool {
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

pub(super) fn validate_initial_gallery_url(url: &str) -> Result<(), IpcError> {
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

pub(super) fn resolve_https_redirect(current: &str, location: &str) -> Result<String, IpcError> {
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
            // Los demas errores no significan que la extension no exista: puede ser el limite de peticiones.
            Err(ureq::Error::Status(404, _)) if post_json.is_some() => return Ok(None),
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

pub(super) fn open_https_stream(initial_url: &str) -> Result<ureq::Response, IpcError> {
    open_https_request(initial_url, None)?
        .ok_or_else(|| IpcError::new("Download", "Respuesta vacia al descargar"))
}

pub(super) fn open_https_post_json(initial_url: &str, body: &str) -> Result<Option<ureq::Response>, IpcError> {
    open_https_request(initial_url, Some(body))
}

pub(super) fn download_verified_vsix_to_dir(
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

pub(super) fn hex(hasher: Sha256) -> String {
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), IpcError> {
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
