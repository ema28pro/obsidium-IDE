//! Rutas de extension y archivos JSON de la carpeta de extensiones.

use super::*;

// ---------- Utilidades URI, JSON y archivos ----------

pub(super) fn uri_value_to_path(val: &Value) -> Result<PathBuf, IpcError> {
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

pub(super) fn folder_inside_dir(parent: &Path, child: &Path) -> Option<String> {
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

pub(super) fn is_safe_single_folder_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.contains('\0')
        && name != ".."
}

pub(super) fn write_obsolete(user_dir: &Path, obsolete: &Map<String, Json>) -> Result<(), IpcError> {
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

pub(super) fn read_json_object_strict(path: &Path) -> Result<Map<String, Json>, IpcError> {
    let text = fs::read_to_string(path).map_err(|e| IpcError::new("Invalid", e.to_string()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| IpcError::new("Invalid", e.to_string()))
}

pub(super) fn write_json_pretty(path: &Path, value: &Json) -> Result<(), IpcError> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| IpcError::new("UpdateMetadata", e.to_string()))?;
    fs::write(path, text).map_err(|e| IpcError::new("UpdateMetadata", e.to_string()))
}

pub(super) fn meta_bool(meta: &Map<String, Json>, key: &str) -> bool {
    meta.get(key).and_then(Json::as_bool).unwrap_or(false)
}

pub(super) fn random_hex(len: usize) -> Result<String, IpcError> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|e| IpcError::new("Internal", e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
