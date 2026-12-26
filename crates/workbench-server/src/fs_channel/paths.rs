//! De URI a ruta y al reves, y comparaciones entre rutas.

use super::*;

pub(super) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

fn is_drive_letter_uri_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
}

pub(super) fn uri_to_fs_path(val: &Value, support_vscode_resource: bool) -> Result<PathBuf, IpcError> {
    let obj = match val {
        Value::Json(JsonValue::Object(map)) => map,
        _ => {
            return Err(fs_error(
                FsErrorCode::Unknown,
                "Expected URI JSON object",
            ));
        }
    };

    let scheme = obj
        .get("scheme")
        .and_then(|v| v.as_str())
        .ok_or_else(|| fs_error(FsErrorCode::Unknown, "URI missing scheme"))?;

    if scheme != "file" && scheme != "vscode-remote" {
        return Err(fs_error(
            FsErrorCode::Unknown,
            format!("Unsupported URI scheme: {scheme}"),
        ));
    }

    let authority = obj
        .get("authority")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let raw_path = obj
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if authority.contains('\0') || raw_path.contains('\0') {
        return Err(fs_error(
            FsErrorCode::Unknown,
            "URI contains invalid NUL byte",
        ));
    }

    if support_vscode_resource && raw_path == "/vscode-resource" {
        if let Some(query) = obj.get("query").and_then(|v| v.as_str()) {
            if let Ok(JsonValue::Object(qmap)) = serde_json::from_str::<JsonValue>(query) {
                if let Some(req_path) = qmap.get("requestResourcePath").and_then(|v| v.as_str()) {
                    if req_path.contains('\0') {
                        return Err(fs_error(
                            FsErrorCode::Unknown,
                            "URI contains invalid NUL byte",
                        ));
                    }
                    return raw_uri_parts_to_path("file", "", req_path);
                }
            }
        }
    }

    raw_uri_parts_to_path(scheme, authority, raw_path)
}

fn raw_uri_parts_to_path(scheme: &str, authority: &str, path: &str) -> Result<PathBuf, IpcError> {
    if path.is_empty() {
        return Err(fs_error(FsErrorCode::Unknown, "URI path is empty"));
    }

    // UNC authority is only interpreted for scheme "file".
    if scheme == "file" && !authority.is_empty() && path.len() > 1 {
        if authority.contains('/') || authority.contains('\\') {
            return Err(fs_error(
                FsErrorCode::Unknown,
                "Invalid characters in UNC authority",
            ));
        }
        #[cfg(windows)]
        {
            let rest = path.replace('/', "\\");
            return Ok(PathBuf::from(format!("\\\\{authority}{rest}")));
        }
        #[cfg(not(windows))]
        {
            return Ok(PathBuf::from(format!("//{authority}{path}")));
        }
    }

    #[cfg(windows)]
    {
        // Como uriTransformer + URI.from + URI.fsPath: asegura '/' inicial y extrae la unidad aunque siga '\'.
        let prefixed = if path.starts_with('/') {
            std::borrow::Cow::Borrowed(path)
        } else {
            std::borrow::Cow::Owned(format!("/{path}"))
        };
        let mut s = if is_drive_letter_uri_path(&prefixed) {
            format!("{}{}", (prefixed.as_bytes()[1] as char).to_ascii_lowercase(), &prefixed[2..])
        } else {
            prefixed.into_owned()
        };
        s = s.replace('/', "\\");
        if s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
            s.push('\\');
        }
        Ok(PathBuf::from(s))
    }

    #[cfg(not(windows))]
    {
        let _ = is_drive_letter_uri_path;
        Ok(PathBuf::from(path))
    }
}

pub(super) fn fs_path_to_uri_json(path: &Path) -> JsonValue {
    let cleaned = strip_verbatim_prefix(path);
    let raw = cleaned.to_string_lossy();

    #[cfg(windows)]
    {
        let mut slashes = raw.replace('\\', "/");
        if let Some(rest) = slashes.strip_prefix("//") {
            let (authority, uri_path) = match rest.find('/') {
                Some(idx) => (&rest[..idx], &rest[idx..]),
                None => (rest, "/"),
            };
            return json!({
                "$mid": 1,
                "scheme": "file",
                "authority": authority,
                "path": uri_path,
            });
        }
        let bytes = slashes.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            slashes.insert(0, '/');
        } else if !slashes.starts_with('/') {
            slashes.insert(0, '/');
        }
        json!({
            "$mid": 1,
            "scheme": "file",
            "authority": "",
            "path": slashes,
        })
    }

    #[cfg(not(windows))]
    {
        let uri_path = if raw.starts_with('/') {
            raw.into_owned()
        } else {
            format!("/{raw}")
        };
        json!({
            "$mid": 1,
            "scheme": "file",
            "authority": "",
            "path": uri_path,
        })
    }
}

pub(super) fn normalize_path_for_comparison(path: &Path) -> String {
    let cleaned = strip_verbatim_prefix(path);
    #[cfg(windows)]
    let mut s = cleaned.to_string_lossy().replace('\\', "/");
    // Fuera de Windows la barra invertida es un caracter mas del nombre.
    #[cfg(not(windows))]
    let mut s = cleaned.to_string_lossy().into_owned();
    // Strip redundant trailing slash unless it's root ("/" or "c:/")
    while s.len() > 1 && s.ends_with('/') {
        #[cfg(windows)]
        {
            let b = s.as_bytes();
            if b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/' {
                break;
            }
        }
        s.pop();
    }
    s
}

pub(super) fn path_lock_key(path: &Path) -> String {
    let s = normalize_path_for_comparison(path);
    #[cfg(windows)]
    {
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

pub(super) fn same_path_exact(a: &Path, b: &Path) -> bool {
    normalize_path_for_comparison(a) == normalize_path_for_comparison(b)
}

pub(super) fn same_path_ignore_case(a: &Path, b: &Path) -> bool {
    normalize_path_for_comparison(a).to_lowercase()
        == normalize_path_for_comparison(b).to_lowercase()
}

pub(super) fn is_ancestor_path(parent: &Path, candidate: &Path) -> bool {
    let p = path_lock_key(parent);
    let c = path_lock_key(candidate);
    if c.len() <= p.len() {
        return false;
    }
    if p == "/" {
        return c.starts_with('/');
    }
    if p.ends_with('/') {
        c.starts_with(&p)
    } else {
        c.starts_with(&p) && c.as_bytes().get(p.len()) == Some(&b'/')
    }
}

pub(super) fn canonicalize_stripped(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(path))
}

pub(super) fn child_prefix(key: &str) -> String {
    if key.ends_with('/') {
        key.to_string()
    } else {
        format!("{key}/")
    }
}

pub(super) fn same_path_exact_or_key(a: &Path, b: &Path) -> bool {
    path_lock_key(a) == path_lock_key(b)
}
