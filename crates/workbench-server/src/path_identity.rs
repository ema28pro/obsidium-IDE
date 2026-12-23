use std::io::ErrorKind;
use std::path::Path;

pub(crate) enum PathProbe {
    Present(Option<(u64, u64)>),
    Missing,
    Error,
}

/// Identidad de una carpeta en disco: cambia si se borra y se crea otra con el mismo nombre.
pub(crate) fn path_identity(path: &Path) -> Option<(u64, u64)> {
    match probe_path_identity(path) {
        PathProbe::Present(id) => id,
        PathProbe::Missing | PathProbe::Error => None,
    }
}

#[cfg(windows)]
pub(crate) fn probe_path_identity(path: &Path) -> PathProbe {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };
    let file = match std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return PathProbe::Missing,
        Err(_) => return PathProbe::Error,
    };
    // SAFETY: es una estructura de enteros; todo a cero es un valor valido.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file` mantiene abierto el identificador y `info` vive durante la llamada.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return PathProbe::Present(None);
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    PathProbe::Present(Some((u64::from(info.dwVolumeSerialNumber), index)))
}

#[cfg(not(windows))]
pub(crate) fn probe_path_identity(path: &Path) -> PathProbe {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(path) {
        Ok(m) => PathProbe::Present(Some((m.dev(), m.ino()))),
        Err(err) if err.kind() == ErrorKind::NotFound => PathProbe::Missing,
        Err(_) => PathProbe::Error,
    }
}
