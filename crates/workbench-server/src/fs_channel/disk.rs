//! Operaciones de disco que no dependen del canal.

use super::*;

pub(super) const FILE_TYPE_SYMBOLIC_LINK: i32 = 64;

pub(super) const FILE_PERMISSION_LOCKED: u32 = 2;
#[cfg(unix)]
const FILE_PERMISSION_EXECUTABLE: u32 = 4;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

pub(super) fn is_write_locked(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o200) == 0
    }
    #[cfg(windows)]
    {
        !meta.is_dir() && meta.permissions().readonly()
    }
}

pub(super) fn try_unlock_file(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if is_write_locked(&meta) {
            let mut perms = meta.permissions();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                perms.set_mode(perms.mode() | 0o200);
            }
            #[cfg(windows)]
            {
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
            }
            let _ = fs::set_permissions(path, perms);
        }
    }
}

pub(super) fn is_symlink_or_junction(path: &Path, lstat: &Metadata) -> bool {
    if lstat.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (lstat.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return fs::read_link(path).is_ok();
        }
    }
    let _ = path;
    false
}

pub(super) fn remove_link(path: &Path, lstat: &Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        if lstat.is_dir() {
            fs::remove_dir(path)
        } else {
            match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    fs::remove_dir(path).or(Err(e))
                }
                Err(e) => Err(e),
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = lstat;
        fs::remove_file(path)
    }
}

pub(super) fn remove_recursive(path: &Path) -> io::Result<()> {
    let lstat = fs::symlink_metadata(path)?;
    if is_symlink_or_junction(path, &lstat) {
        return remove_link(path, &lstat);
    }
    if lstat.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            remove_recursive(&entry.path())?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

pub(super) fn copy_recursive(from: &Path, to: &Path) -> io::Result<()> {
    let lstat = fs::symlink_metadata(from)?;
    if is_symlink_or_junction(from, &lstat) {
        let target = fs::read_link(from)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, to)
        }
        #[cfg(windows)]
        {
            if lstat.is_dir() {
                std::os::windows::fs::symlink_dir(&target, to)
            } else {
                std::os::windows::fs::symlink_file(&target, to)
            }
        }
    } else if lstat.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let child_from = entry.path();
            let child_to = to.join(entry.file_name());
            copy_recursive(&child_from, &child_to)?;
        }
        Ok(())
    } else {
        fs::copy(from, to)?;
        Ok(())
    }
}

fn system_time_to_millis(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

pub(super) struct StatInfo {
    pub(super) file_type: i32,
    ctime: i64,
    mtime: i64,
    size: u64,
    pub(super) permissions: Option<u32>,
}

impl StatInfo {
    pub(super) fn to_json(&self) -> JsonValue {
        let mut map = JsonMap::new();
        map.insert("type".to_string(), json!(self.file_type));
        map.insert("ctime".to_string(), json!(self.ctime));
        map.insert("mtime".to_string(), json!(self.mtime));
        map.insert("size".to_string(), json!(self.size));
        if let Some(perms) = self.permissions {
            map.insert("permissions".to_string(), json!(perms));
        }
        JsonValue::Object(map)
    }
}

pub(super) fn stat_path(path: &Path) -> Result<StatInfo, IpcError> {
    let lstat = fs::symlink_metadata(path).map_err(to_fs_error)?;
    let is_link = is_symlink_or_junction(path, &lstat);

    let (effective_meta, file_type) = if is_link {
        match fs::metadata(path) {
            Ok(target_meta) => {
                let base = if target_meta.is_file() {
                    FILE_TYPE_FILE
                } else if target_meta.is_dir() {
                    FILE_TYPE_DIRECTORY
                } else {
                    FILE_TYPE_UNKNOWN
                };
                (target_meta, base | FILE_TYPE_SYMBOLIC_LINK)
            }
            Err(_) => {
                // Dangling symbolic link: Unknown | SymbolicLink
                (lstat, FILE_TYPE_UNKNOWN | FILE_TYPE_SYMBOLIC_LINK)
            }
        }
    } else {
        let base = if lstat.is_file() {
            FILE_TYPE_FILE
        } else if lstat.is_dir() {
            FILE_TYPE_DIRECTORY
        } else {
            FILE_TYPE_UNKNOWN
        };
        (lstat, base)
    };

    let mtime = effective_meta
        .modified()
        .map(system_time_to_millis)
        .unwrap_or(0);
    let ctime = effective_meta
        .created()
        .map(system_time_to_millis)
        .unwrap_or(mtime);
    let size = effective_meta.len();

    let mut perms_bits: u32 = 0;
    if is_write_locked(&effective_meta) {
        perms_bits |= FILE_PERMISSION_LOCKED;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (effective_meta.permissions().mode() & 0o111) != 0 {
            perms_bits |= FILE_PERMISSION_EXECUTABLE;
        }
    }

    let permissions = if perms_bits == 0 {
        None
    } else {
        Some(perms_bits)
    };

    Ok(StatInfo {
        file_type,
        ctime,
        mtime,
        size,
        permissions,
    })
}

pub(super) fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        const MAX_RETRIES: u32 = 5;
        let mut attempt = 0;
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    let transient = err.kind() == io::ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(5) | Some(32));
                    if transient && attempt < MAX_RETRIES {
                        attempt += 1;
                        thread::sleep(Duration::from_millis(20 * u64::from(attempt)));
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

pub(super) fn open_file_for_write(path: &Path, append: bool) -> io::Result<File> {
    if append {
        return OpenOptions::new().create(true).append(true).open(path);
    }

    #[cfg(windows)]
    {
        // Preservar atributos (p. ej. archivos ocultos) y ADS al sobrescribir un archivo existente,
        // igual que DiskFileSystemProvider en Windows.
        match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => {
                if let Err(e) = file.set_len(0) {
                    drop(file);
                    // Fallback a create+truncate
                    let _ = e;
                } else {
                    return Ok(file);
                }
            }
            Err(_) => {}
        }
    }

    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}
