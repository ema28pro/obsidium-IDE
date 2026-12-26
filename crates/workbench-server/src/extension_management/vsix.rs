//! Leer, comprobar, extraer y crear archivos VSIX.

use super::*;

pub(super) fn atomic_install_dir(temp_dir: &Path, target_dir: &Path, user_dir: &Path) -> Result<(), IpcError> {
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

pub(super) fn read_vsix_manifest(vsix_path: &Path) -> Result<Json, IpcError> {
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

pub(super) fn extract_vsix_secure(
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

pub(super) fn validate_manifest_identity(manifest: &Json) -> Result<(String, String, String), IpcError> {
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

pub(super) fn is_valid_id_part(s: &str) -> bool {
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

pub(super) fn write_dir_to_zip(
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
