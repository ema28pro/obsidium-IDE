//! Errores de disco con los nombres que espera VS Code.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FsErrorCode {
    FileExists,
    FileNotFound,
    FileNotADirectory,
    FileIsADirectory,
    #[allow(dead_code)]
    FileExceedsStorageQuota,
    FileTooLarge,
    FileWriteLocked,
    NoPermissions,
    Unavailable,
    Unknown,
}

impl FsErrorCode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::FileExists => "EntryExists",
            Self::FileNotFound => "EntryNotFound",
            Self::FileNotADirectory => "EntryNotADirectory",
            Self::FileIsADirectory => "EntryIsADirectory",
            Self::FileExceedsStorageQuota => "EntryExceedsStorageQuota",
            Self::FileTooLarge => "EntryTooLarge",
            Self::FileWriteLocked => "EntryWriteLocked",
            Self::NoPermissions => "NoPermissions",
            Self::Unavailable => "Unavailable",
            Self::Unknown => "Unknown",
        }
    }

    pub(super) fn ipc_name(self) -> String {
        format!("{} (FileSystemError)", self.as_str())
    }
}

pub(super) fn fs_error(code: FsErrorCode, message: impl Into<String>) -> IpcError {
    IpcError::new(code.ipc_name(), message)
}

pub(super) fn io_error_code(err: &io::Error) -> FsErrorCode {
    match err.kind() {
        io::ErrorKind::NotFound => FsErrorCode::FileNotFound,
        io::ErrorKind::AlreadyExists => FsErrorCode::FileExists,
        io::ErrorKind::PermissionDenied => FsErrorCode::NoPermissions,
        io::ErrorKind::IsADirectory => FsErrorCode::FileIsADirectory,
        io::ErrorKind::NotADirectory => FsErrorCode::FileNotADirectory,
        _ => {
            #[cfg(windows)]
            {
                if err.raw_os_error() == Some(267) {
                    // ERROR_DIRECTORY
                    return FsErrorCode::FileNotADirectory;
                }
            }
            FsErrorCode::Unknown
        }
    }
}

pub(super) fn to_fs_error(err: io::Error) -> IpcError {
    let code = io_error_code(&err);
    fs_error(code, err.to_string())
}

pub(super) fn to_fs_open_read_error(path: &Path, err: io::Error) -> IpcError {
    let code = io_error_code(&err);
    if matches!(code, FsErrorCode::NoPermissions | FsErrorCode::Unknown) {
        if let Ok(meta) = fs::metadata(path) {
            if meta.is_dir() {
                return fs_error(FsErrorCode::FileIsADirectory, "File is a directory");
            }
        }
    }
    fs_error(code, err.to_string())
}

pub(super) fn to_fs_write_error(path: Option<&Path>, err: io::Error) -> IpcError {
    let code = io_error_code(&err);
    if let Some(p) = path {
        if matches!(code, FsErrorCode::NoPermissions | FsErrorCode::Unknown) {
            if let Ok(meta) = fs::metadata(p) {
                if meta.is_dir() {
                    return fs_error(FsErrorCode::FileIsADirectory, "File is a directory");
                }
                if code == FsErrorCode::NoPermissions && is_write_locked(&meta) {
                    return fs_error(FsErrorCode::FileWriteLocked, err.to_string());
                }
            }
        }
    }
    fs_error(code, err.to_string())
}

pub(super) fn is_cross_device_error(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_NOT_SAME_DEVICE
        err.raw_os_error() == Some(17)
    }
    #[cfg(unix)]
    {
        // EXDEV
        err.raw_os_error() == Some(18)
    }
}

pub(super) fn code_from_ipc_name(name: &str) -> FsErrorCode {
    let prefix = name.strip_suffix(" (FileSystemError)").unwrap_or(name);
    match prefix {
        "EntryExists" => FsErrorCode::FileExists,
        "EntryNotFound" => FsErrorCode::FileNotFound,
        "EntryNotADirectory" => FsErrorCode::FileNotADirectory,
        "EntryIsADirectory" => FsErrorCode::FileIsADirectory,
        "EntryExceedsStorageQuota" => FsErrorCode::FileExceedsStorageQuota,
        "EntryTooLarge" => FsErrorCode::FileTooLarge,
        "EntryWriteLocked" => FsErrorCode::FileWriteLocked,
        "NoPermissions" => FsErrorCode::NoPermissions,
        "Unavailable" => FsErrorCode::Unavailable,
        _ => FsErrorCode::Unknown,
    }
}
