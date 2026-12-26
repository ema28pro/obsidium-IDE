#![forbid(unsafe_code)]

//! Implementación del canal `remoteFilesystem` de VS Code (`DiskFileSystemProviderServer`).

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::path_identity::{PathProbe, path_identity, probe_path_identity};
use crate::value::Value;
use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Tope de memoria por lectura. VS Code pide 256 KB y sigue pidiendo hasta el final del archivo.
const MAX_READ: u64 = 16 * 1024 * 1024;

const FILE_TYPE_UNKNOWN: i32 = 0;
const FILE_TYPE_FILE: i32 = 1;
const FILE_TYPE_DIRECTORY: i32 = 2;
const FILE_TYPE_SYMBOLIC_LINK: i32 = 64;

const FILE_PERMISSION_LOCKED: u32 = 2;
#[cfg(unix)]
const FILE_PERMISSION_EXECUTABLE: u32 = 4;

const FILE_CHANGE_UPDATED: i32 = 0;
const FILE_CHANGE_ADDED: i32 = 1;
const FILE_CHANGE_DELETED: i32 = 2;

const FILE_CHANGE_FILTER_UPDATED: u32 = 1 << 1;
const FILE_CHANGE_FILTER_ADDED: u32 = 1 << 2;
const FILE_CHANGE_FILTER_DELETED: u32 = 1 << 3;

const STREAM_CHUNK_SIZE: usize = 256 * 1024;
const WATCH_COALESCE_WINDOW: Duration = Duration::from_millis(75);
const WATCH_MONITOR_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_millis(5007)
};
const RESCAN_COALESCE_WINDOW: Duration = Duration::from_millis(15);
const RESCAN_MAX_PER_REQUEST: usize = 200;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FsErrorCode {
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
    fn as_str(self) -> &'static str {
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

    fn ipc_name(self) -> String {
        format!("{} (FileSystemError)", self.as_str())
    }
}

fn fs_error(code: FsErrorCode, message: impl Into<String>) -> IpcError {
    IpcError::new(code.ipc_name(), message)
}

fn io_error_code(err: &io::Error) -> FsErrorCode {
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

fn to_fs_error(err: io::Error) -> IpcError {
    let code = io_error_code(&err);
    fs_error(code, err.to_string())
}

fn to_fs_open_read_error(path: &Path, err: io::Error) -> IpcError {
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

fn to_fs_write_error(path: Option<&Path>, err: io::Error) -> IpcError {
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

fn is_cross_device_error(err: &io::Error) -> bool {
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

fn is_write_locked(meta: &Metadata) -> bool {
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

fn try_unlock_file(path: &Path) {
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

fn is_symlink_or_junction(path: &Path, lstat: &Metadata) -> bool {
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

fn remove_link(path: &Path, lstat: &Metadata) -> io::Result<()> {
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

fn remove_recursive(path: &Path) -> io::Result<()> {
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

fn copy_recursive(from: &Path, to: &Path) -> io::Result<()> {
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

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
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

fn uri_to_fs_path(val: &Value, support_vscode_resource: bool) -> Result<PathBuf, IpcError> {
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

fn fs_path_to_uri_json(path: &Path) -> JsonValue {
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

fn normalize_path_for_comparison(path: &Path) -> String {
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

fn path_lock_key(path: &Path) -> String {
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

fn same_path_exact(a: &Path, b: &Path) -> bool {
    normalize_path_for_comparison(a) == normalize_path_for_comparison(b)
}

fn same_path_ignore_case(a: &Path, b: &Path) -> bool {
    normalize_path_for_comparison(a).to_lowercase()
        == normalize_path_for_comparison(b).to_lowercase()
}

fn is_ancestor_path(parent: &Path, candidate: &Path) -> bool {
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

fn system_time_to_millis(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

struct StatInfo {
    file_type: i32,
    ctime: i64,
    mtime: i64,
    size: u64,
    permissions: Option<u32>,
}

impl StatInfo {
    fn to_json(&self) -> JsonValue {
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

fn stat_path(path: &Path) -> Result<StatInfo, IpcError> {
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

fn as_args(arg: &Value) -> Result<&[Value], IpcError> {
    match arg {
        Value::Array(items) => Ok(items.as_slice()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected array arguments")),
    }
}

fn arg_at<'a>(args: &'a [Value], idx: usize) -> Result<&'a Value, IpcError> {
    args.get(idx)
        .ok_or_else(|| fs_error(FsErrorCode::Unknown, format!("Missing argument at index {idx}")))
}

fn opt_json_object(args: &[Value], idx: usize) -> Option<&JsonMap<String, JsonValue>> {
    match args.get(idx) {
        Some(Value::Json(JsonValue::Object(map))) => Some(map),
        _ => None,
    }
}

fn value_as_string(val: &Value) -> Result<String, IpcError> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Json(JsonValue::String(s)) => Ok(s.clone()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected string argument")),
    }
}

fn value_as_id_string(val: &Value) -> Result<String, IpcError> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Int(n) => Ok(n.to_string()),
        Value::Json(JsonValue::String(s)) => Ok(s.clone()),
        Value::Json(JsonValue::Number(n)) => Ok(n.to_string()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected string or number ID")),
    }
}

fn value_as_i32(val: &Value) -> Result<i32, IpcError> {
    match val {
        Value::Int(n) => Ok(*n),
        Value::Json(JsonValue::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Integer out of i32 range")),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected integer argument")),
    }
}

fn value_as_u64(val: &Value) -> Result<u64, IpcError> {
    match val {
        Value::Int(n) if *n >= 0 => Ok(*n as u64),
        Value::Json(JsonValue::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64))
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Expected non-negative integer")),
        _ => Err(fs_error(
            FsErrorCode::Unknown,
            "Expected non-negative integer argument",
        )),
    }
}

fn value_as_bytes(val: &Value) -> Result<&[u8], IpcError> {
    match val {
        Value::VsBuffer(b) | Value::Buffer(b) => Ok(b.as_slice()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected buffer argument")),
    }
}

fn json_bool(map: Option<&JsonMap<String, JsonValue>>, key: &str, default: bool) -> bool {
    map.and_then(|m| m.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn json_u64(map: Option<&JsonMap<String, JsonValue>>, key: &str) -> Option<u64> {
    map.and_then(|m| m.get(key)).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64))
    })
}

fn json_atomic_postfix(map: Option<&JsonMap<String, JsonValue>>) -> Result<Option<String>, IpcError> {
    let Some(val) = map.and_then(|m| m.get("atomic")) else {
        return Ok(None);
    };
    match val {
        JsonValue::Bool(false) | JsonValue::Null => Ok(None),
        JsonValue::Object(atomic_obj) => {
            let Some(postfix) = atomic_obj.get("postfix").and_then(|v| v.as_str()) else {
                return Ok(None);
            };
            if postfix.is_empty() {
                return Ok(None);
            }
            if postfix.contains('/') || postfix.contains('\\') || postfix.contains('\0') {
                return Err(fs_error(
                    FsErrorCode::Unknown,
                    "Invalid atomic postfix",
                ));
            }
            Ok(Some(postfix.to_string()))
        }
        _ => Ok(None),
    }
}

/// Bloqueo por ruta (`Send + Sync`) para serializar escrituras/lecturas atómicas en este proceso.
#[derive(Default)]
struct ResourceLocks {
    locked: Mutex<HashSet<String>>,
    cvar: Condvar,
}

struct ResourceLockGuard {
    locks: Arc<ResourceLocks>,
    key: String,
}

impl Drop for ResourceLockGuard {
    fn drop(&mut self) {
        let mut locked = self.locks.locked.lock().unwrap_or_else(|e| e.into_inner());
        locked.remove(&self.key);
        self.locks.cvar.notify_all();
    }
}

impl ResourceLocks {
    fn acquire(self: &Arc<Self>, path: &Path) -> ResourceLockGuard {
        let key = path_lock_key(path);
        let mut locked = self.locked.lock().unwrap_or_else(|e| e.into_inner());
        while locked.contains(&key) {
            locked = self.cvar.wait(locked).unwrap_or_else(|e| e.into_inner());
        }
        locked.insert(key.clone());
        ResourceLockGuard {
            locks: Arc::clone(self),
            key,
        }
    }

    fn acquire_pair(self: &Arc<Self>, a: &Path, b: &Path) -> Vec<ResourceLockGuard> {
        let ka = path_lock_key(a);
        let kb = path_lock_key(b);
        if ka == kb {
            return vec![self.acquire(a)];
        }
        if ka < kb {
            vec![self.acquire(a), self.acquire(b)]
        } else {
            vec![self.acquire(b), self.acquire(a)]
        }
    }
}

struct OpenHandle {
    file: File,
    path: PathBuf,
    pos: u64,
    is_write: bool,
    is_append: bool,
    _lock: Option<ResourceLockGuard>,
}

type OpenHandles = Arc<Mutex<HashMap<i32, OpenHandle>>>;

/// Cierra el archivo si sigue abierto: uno a medio escribir impediria volver a guardarlo.
struct HeldHandle(OpenHandles, i32);

impl Drop for HeldHandle {
    fn drop(&mut self) {
        let handle = self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
        drop(handle);
    }
}

struct StreamSubscription {
    cancelled: Arc<AtomicBool>,
}

impl Drop for StreamSubscription {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone)]
struct CoalescedChange {
    change_type: i32,
    path: PathBuf,
    c_id: Option<i64>,
}

struct PendingChanges {
    stopped: bool,
    /// Clave `(normalized_key, c_id)` -> índice en `order` o entrada activa.
    events: Vec<Option<CoalescedChange>>,
    index: HashMap<(String, Option<i64>), usize>,
    first_event_at: Option<Instant>,
}

impl PendingChanges {
    fn new() -> Self {
        Self {
            stopped: false,
            events: Vec::new(),
            index: HashMap::new(),
            first_event_at: None,
        }
    }

    fn push(&mut self, change_type: i32, path: PathBuf, c_id: Option<i64>) {
        if self.stopped {
            return;
        }
        let key = (path_lock_key(&path), c_id);
        if let Some(&idx) = self.index.get(&key) {
            if let Some(existing) = self.events[idx].as_mut() {
                match (existing.change_type, change_type) {
                    // ADDED + UPDATED => ADDED
                    (FILE_CHANGE_ADDED, FILE_CHANGE_UPDATED) => {}
                    // ADDED + DELETED => cancelar ambos
                    (FILE_CHANGE_ADDED, FILE_CHANGE_DELETED) => {
                        self.events[idx] = None;
                        self.index.remove(&key);
                    }
                    // DELETED + ADDED => UPDATED (reemplazo atómico)
                    (FILE_CHANGE_DELETED, FILE_CHANGE_ADDED) => {
                        existing.change_type = FILE_CHANGE_UPDATED;
                        existing.path = path;
                    }
                    // DELETED + UPDATED => UPDATED
                    (FILE_CHANGE_DELETED, FILE_CHANGE_UPDATED) => {
                        existing.change_type = FILE_CHANGE_UPDATED;
                        existing.path = path;
                    }
                    // Resto: prevalece el nuevo tipo
                    (_, new_type) => {
                        existing.change_type = new_type;
                        existing.path = path;
                    }
                }
            }
        } else {
            let idx = self.events.len();
            self.events.push(Some(CoalescedChange {
                change_type,
                path,
                c_id,
            }));
            self.index.insert(key, idx);
        }

        if self.first_event_at.is_none() && !self.index.is_empty() {
            self.first_event_at = Some(Instant::now());
        } else if self.index.is_empty() {
            self.first_event_at = None;
            self.events.clear();
        }
    }

    fn drain(&mut self) -> Vec<CoalescedChange> {
        self.index.clear();
        self.first_event_at = None;
        self.events.drain(..).flatten().collect()
    }
}

// Orden de bloqueos: sessions -> watcher_ctl -> subs -> pending -> monitor (no llamar a notify con subs o pending bloqueados).

struct WatchRoot {
    path: PathBuf,
    identity: Option<(u64, u64)>,
    recursive: bool,
    count: usize,
    attached: bool,
}

struct WatcherCtl {
    stopped: bool,
    watcher: Option<RecommendedWatcher>,
    roots: BTreeMap<String, WatchRoot>,
}

struct SubEntry {
    req_id: String,
    filter: WatchFilterConfig,
    requested_path: PathBuf,
    /// Carpeta que se vigila en el sistema para esta peticion.
    root_path: PathBuf,
    requested_recursive: bool,
    deleted_emitted: bool,
}

struct WaitingEntry {
    req_id: String,
    requested_path: PathBuf,
    match_keys: Vec<String>,
    recursive: bool,
    excludes: Vec<String>,
    correlation_id: Option<i64>,
    event_filter: Option<u32>,
    added_emitted: bool,
}

#[derive(Default)]
struct Subs {
    by_path: HashMap<String, Vec<SubEntry>>,
    by_req: HashMap<String, String>,
    waiting: HashMap<String, WaitingEntry>,
}

impl Subs {
    fn insert_replacing(&mut self, key: String, entry: SubEntry) -> Option<PathBuf> {
        let old = self.remove(&entry.req_id);
        self.by_req.insert(entry.req_id.clone(), key.clone());
        self.by_path.entry(key).or_default().push(entry);
        old
    }

    fn insert_waiting_replacing(&mut self, entry: WaitingEntry) -> Option<PathBuf> {
        let old = self.remove(&entry.req_id);
        self.waiting.insert(entry.req_id.clone(), entry);
        old
    }

    fn remove(&mut self, req_id: &str) -> Option<PathBuf> {
        if self.waiting.remove(req_id).is_some() {
            return None;
        }
        let key = self.by_req.remove(req_id)?;
        let entries = self.by_path.get_mut(&key)?;
        let pos = entries.iter().position(|e| e.req_id == req_id)?;
        let removed = entries.swap_remove(pos);
        if entries.is_empty() {
            self.by_path.remove(&key);
        }
        Some(removed.root_path)
    }

    fn move_root_entries_to_waiting(
        &mut self,
        root_key: &str,
        root_path: &Path,
        root_recursive: bool,
        events_to_emit: &mut Vec<(i32, PathBuf, Option<i64>)>,
    ) {
        let keys: Vec<String> = self.by_path.keys().cloned().collect();
        for k in keys {
            let Some(entries) = self.by_path.get_mut(&k) else {
                continue;
            };
            let mut idx = 0;
            while idx < entries.len() {
                if root_owns_entry(root_key, root_path, root_recursive, &entries[idx]) {
                    let entry = entries.swap_remove(idx);
                    self.by_req.remove(&entry.req_id);
                    if !entry.deleted_emitted
                        && entry.filter.accepts_change_type(FILE_CHANGE_DELETED)
                    {
                        events_to_emit.push((
                            FILE_CHANGE_DELETED,
                            entry.requested_path.clone(),
                            entry.filter.correlation_id,
                        ));
                    }
                    let match_keys = missing_match_keys(&entry.requested_path);
                    self.waiting.insert(
                        entry.req_id.clone(),
                        WaitingEntry {
                            req_id: entry.req_id,
                            requested_path: entry.requested_path,
                            match_keys,
                            recursive: entry.requested_recursive,
                            excludes: entry.filter.excludes,
                            correlation_id: entry.filter.correlation_id,
                            event_filter: entry.filter.event_filter,
                            added_emitted: false,
                        },
                    );
                } else {
                    idx += 1;
                }
            }
            if entries.is_empty() {
                self.by_path.remove(&k);
            }
        }
    }

    fn clear(&mut self) {
        self.by_path.clear();
        self.by_req.clear();
        self.waiting.clear();
    }
}

fn root_owns_entry(
    root_key: &str,
    root_path: &Path,
    root_recursive: bool,
    entry: &SubEntry,
) -> bool {
    path_lock_key(&entry.root_path) == root_key
        || (root_recursive && is_ancestor_path(root_path, &entry.root_path))
}

fn canonicalize_stripped(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(path))
}

// Adaptada de RSCode (native/crates/files/src/watcher.rs), Apache 2.0.
fn resolve_missing_path(path: &Path) -> Option<PathBuf> {
    let mut suffix = Vec::new();
    let mut current = path;
    loop {
        let name = current.file_name()?;
        suffix.push(name.to_os_string());
        current = current.parent()?;
        match fs::canonicalize(current) {
            Ok(real_ancestor) => {
                if !real_ancestor.is_dir() {
                    return None;
                }
                let mut resolved = strip_verbatim_prefix(&real_ancestor);
                for component in suffix.into_iter().rev() {
                    resolved.push(component);
                }
                return Some(resolved);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(current).is_ok() {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

fn missing_match_keys(path: &Path) -> Vec<String> {
    let cleaned = strip_verbatim_prefix(path);
    let mut keys = vec![path_lock_key(&cleaned)];
    if let Some(resolved) = resolve_missing_path(&cleaned) {
        let rk = path_lock_key(&resolved);
        if rk != keys[0] {
            keys.push(rk);
        }
    }
    keys
}

fn child_prefix(key: &str) -> String {
    if key.ends_with('/') {
        key.to_string()
    } else {
        format!("{key}/")
    }
}

impl WatcherCtl {
    fn absorb_covered(&mut self, parent_key: &str) -> usize {
        let prefix = child_prefix(parent_key);
        let covered: Vec<String> = self
            .roots
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| k.as_str() != parent_key)
            .map(|(k, _)| k.clone())
            .collect();
        let mut absorbed = 0usize;
        for k in covered {
            if let Some(root) = self.roots.remove(&k) {
                // En notify 9, unwatch sobre la hija bajo raiz madre la convierte en heredada sin cegar la madre.
                if let Some(w) = self.watcher.as_mut() {
                    let _ = w.unwatch(&root.path);
                }
                absorbed += root.count;
            }
        }
        absorbed
    }

    /// Vigila en el sistema; si falla no deja nada a medias.
    fn watch_native(&mut self, path: &Path, recursive: bool) -> Result<(), IpcError> {
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        let Some(w) = self.watcher.as_mut() else {
            return Ok(());
        };
        if let Err(e) = w.watch(path, mode) {
            let _ = w.unwatch(path);
            #[cfg(not(windows))]
            if recursive {
                let prefix = child_prefix(&path_lock_key(path));
                for (_, root) in self
                    .roots
                    .range(prefix.clone()..)
                    .take_while(|(k, _)| k.starts_with(&prefix))
                {
                    let mode = if root.recursive {
                        RecursiveMode::Recursive
                    } else {
                        RecursiveMode::NonRecursive
                    };
                    let _ = w.watch(&root.path, mode);
                }
            }
            let code = match &e.kind {
                notify::ErrorKind::PathNotFound => FsErrorCode::FileNotFound,
                notify::ErrorKind::Io(ioe) => io_error_code(ioe),
                _ => FsErrorCode::Unknown,
            };
            return Err(fs_error(code, e.to_string()));
        }
        Ok(())
    }

    /// Suma una peticion a una raiz que ya existe. Si no estaba enganchada o su carpeta
    /// se borro y se creo otra vez, se reengancha; si sigue igual no se toca.
    fn reuse_root(&mut self, key: &str) -> Result<(), IpcError> {
        let Some(root) = self.roots.get(key) else {
            return Ok(());
        };
        let (path, recursive, was_attached, old_identity) =
            (root.path.clone(), root.recursive, root.attached, root.identity);
        let identity = path_identity(&path);
        if !was_attached || (identity.is_some() && identity != old_identity) {
            if let Some(w) = self.watcher.as_mut() {
                let _ = w.unwatch(&path);
            }
            if let Err(e) = self.watch_native(&path, recursive) {
                if let Some(root) = self.roots.get_mut(key) {
                    root.attached = false;
                    root.identity = None;
                }
                return Err(e);
            }
        }
        if let Some(root) = self.roots.get_mut(key) {
            root.identity = identity;
            root.attached = true;
            root.count += 1;
        }
        Ok(())
    }

    fn acquire_root(&mut self, canonical: &Path, want_recursive: bool) -> Result<(), IpcError> {
        let key = path_lock_key(canonical);

        for (idx, anc) in canonical.ancestors().enumerate() {
            let anc_key = if idx == 0 {
                key.clone()
            } else {
                path_lock_key(anc)
            };
            let Some(existing) = self.roots.get(&anc_key) else {
                continue;
            };
            if idx == 0 {
                if existing.recursive || !want_recursive {
                    return self.reuse_root(&anc_key);
                }
                // Sustituir raiz no recursiva en la misma ruta; unwatch antes para evitar conflictos en notify.
                let old_path = existing.path.clone();
                if let Some(w) = self.watcher.as_mut() {
                    let _ = w.unwatch(&old_path);
                }
                if let Err(e) = self.watch_native(canonical, true) {
                    if self.watch_native(&old_path, false).is_err() {
                        // Sin vigilante: attached=false hace que la proxima peticion o revision lo reintente.
                        if let Some(root) = self.roots.get_mut(&key) {
                            root.attached = false;
                            root.identity = None;
                        }
                    } else if let Some(root) = self.roots.get_mut(&key) {
                        root.attached = true;
                    }
                    return Err(e);
                }
                let absorbed = self.absorb_covered(&key);
                if let Some(root) = self.roots.get_mut(&key) {
                    root.path = canonical.to_path_buf();
                    root.identity = path_identity(canonical);
                    root.recursive = true;
                    root.attached = true;
                    root.count += 1 + absorbed;
                }
                return Ok(());
            } else if existing.recursive {
                return self.reuse_root(&anc_key);
            }
        }

        self.watch_native(canonical, want_recursive)?;
        let absorbed = if want_recursive {
            self.absorb_covered(&key)
        } else {
            0
        };
        self.roots.insert(
            key,
            WatchRoot {
                path: canonical.to_path_buf(),
                identity: path_identity(canonical),
                recursive: want_recursive,
                count: 1 + absorbed,
                attached: true,
            },
        );
        Ok(())
    }

    fn release_root(&mut self, canonical: &Path) {
        for (idx, anc) in canonical.ancestors().enumerate() {
            let anc_key = path_lock_key(anc);
            let matches = self
                .roots
                .get(&anc_key)
                .is_some_and(|r| idx == 0 || r.recursive);
            if !matches {
                continue;
            }
            let remove = if let Some(root) = self.roots.get_mut(&anc_key) {
                root.count = root.count.saturating_sub(1);
                root.count == 0
            } else {
                false
            };
            if remove {
                if let Some(removed) = self.roots.remove(&anc_key) {
                    if let Some(w) = self.watcher.as_mut() {
                        let _ = w.unwatch(&removed.path);
                    }
                }
            }
            return;
        }
    }
}

#[derive(Default)]
struct MonitorState {
    stopped: bool,
    has_items: bool,
    wakeup: bool,
    rescan_all: bool,
    rescan_paths: Vec<PathBuf>,
    generation: u64,
}

fn dispatch_notify_event(
    res: notify::Result<Event>,
    subs: &Mutex<Subs>,
    pending: &(Mutex<PendingChanges>, Condvar),
    monitor: &(Mutex<MonitorState>, Condvar),
) {
    let Ok(event) = res else {
        return;
    };
    if event.need_rescan() {
        let (lock, cvar) = monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            if event.paths.is_empty() {
                state.rescan_all = true;
            } else {
                state.rescan_paths.extend(event.paths.iter().cloned());
            }
            cvar.notify_one();
        }
        return;
    }
    let mapped = map_notify_event(&event);
    if mapped.is_empty() {
        return;
    }
    let mut collected = Vec::new();
    // Varias peticiones pueden cubrir el mismo archivo: cada cambio se entrega una sola vez.
    let mut seen = HashSet::new();
    let mut wake_monitor = false;
    {
        let mut subs_guard = subs.lock().unwrap_or_else(|e| e.into_inner());
        let has_active = !subs_guard.by_path.is_empty();
        let has_waiting = !subs_guard.waiting.is_empty();
        if has_active || has_waiting {
            for (change_type, ev_path) in mapped {
                let cleaned = strip_verbatim_prefix(&ev_path);
                if has_active {
                    for anc in cleaned.ancestors() {
                        let anc_key = path_lock_key(anc);
                        let Some(entries) = subs_guard.by_path.get_mut(&anc_key) else {
                            continue;
                        };
                        for entry in entries.iter_mut() {
                            if let Some(rel) = entry.filter.matches_and_rel(&cleaned) {
                                if rel.is_empty() {
                                    if change_type == FILE_CHANGE_DELETED {
                                        entry.deleted_emitted = true;
                                        if entry.filter.watched_is_dir
                                            && path_lock_key(&entry.root_path) == anc_key
                                        {
                                            wake_monitor = true;
                                        }
                                    } else if change_type == FILE_CHANGE_ADDED {
                                        entry.deleted_emitted = false;
                                    }
                                }
                                if !entry.filter.accepts_change_type(change_type) {
                                    continue;
                                }
                                // Con la ruta que pidio el cliente: la real no coincide si la carpeta es un enlace.
                                let reported = if rel.is_empty() {
                                    entry.requested_path.clone()
                                } else {
                                    entry.requested_path.join(rel)
                                };
                                let c_id = entry.filter.correlation_id;
                                if seen.insert((change_type, path_lock_key(&reported), c_id)) {
                                    collected.push((change_type, reported, c_id));
                                }
                            }
                        }
                    }
                }
                if has_waiting && change_type == FILE_CHANGE_ADDED {
                    let ev_key = path_lock_key(&cleaned);
                    for w in subs_guard.waiting.values_mut() {
                        if w.match_keys.iter().any(|k| k == &ev_key) {
                            let c_id = w.correlation_id;
                            let rep_key = path_lock_key(&w.requested_path);
                            if accepts_change_type(w.event_filter, FILE_CHANGE_ADDED)
                                && seen.insert((FILE_CHANGE_ADDED, rep_key, c_id))
                            {
                                collected.push((
                                    FILE_CHANGE_ADDED,
                                    w.requested_path.clone(),
                                    c_id,
                                ));
                            }
                            w.added_emitted = true;
                            wake_monitor = true;
                        }
                    }
                }
            }
        }
    }
    if !collected.is_empty() {
        let (lock, cvar) = pending;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            for (change_type, reported, c_id) in collected {
                state.push(change_type, reported, c_id);
            }
            cvar.notify_one();
        }
    }
    if wake_monitor {
        let (lock, cvar) = monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            state.wakeup = true;
            state.has_items = true;
            cvar.notify_one();
        }
    }
}

fn start_watcher(
    subs: Arc<Mutex<Subs>>,
    pending: Arc<(Mutex<PendingChanges>, Condvar)>,
    monitor: Arc<(Mutex<MonitorState>, Condvar)>,
) -> Result<RecommendedWatcher, IpcError> {
    notify::recommended_watcher(move |res: notify::Result<Event>| {
        dispatch_notify_event(res, &subs, &pending, &monitor);
    })
    .map_err(|e| fs_error(FsErrorCode::Unknown, e.to_string()))
}

struct RootSnap {
    key: String,
    path: PathBuf,
    identity: Option<(u64, u64)>,
    attached: bool,
}

struct WaitingSnap {
    req_id: String,
    requested_path: PathBuf,
    added_emitted: bool,
}

struct SubEntrySnapshot {
    req_id: String,
    requested_path: PathBuf,
    filter: WatchFilterConfig,
}

fn rescan_affects_entry(rescan_paths: &[PathBuf], entry: &SubEntry) -> bool {
    rescan_paths.iter().any(|rp| {
        let cleaned = strip_verbatim_prefix(rp);
        path_lock_key(&cleaned) == path_lock_key(&entry.root_path)
            || path_lock_key(&cleaned) == path_lock_key(&entry.requested_path)
            || is_ancestor_path(&cleaned, &entry.root_path)
            || (entry.filter.recursive && is_ancestor_path(&entry.root_path, &cleaned))
    })
}

fn run_watch_monitor(
    session_weak: Weak<WatchSession>,
    monitor: Arc<(Mutex<MonitorState>, Condvar)>,
) {
    loop {
        let (generation, rescan_all, rescan_paths) = {
            let (lock, cvar) = &*monitor;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.stopped {
                    return;
                }
                if state.rescan_all || !state.rescan_paths.is_empty() {
                    let until = Instant::now() + RESCAN_COALESCE_WINDOW;
                    while !state.stopped {
                        let rem = until.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (g, res) = cvar
                            .wait_timeout(state, rem)
                            .unwrap_or_else(|e| e.into_inner());
                        state = g;
                        if res.timed_out() {
                            break;
                        }
                    }
                    if state.stopped {
                        return;
                    }
                    let all = std::mem::take(&mut state.rescan_all);
                    let paths = std::mem::take(&mut state.rescan_paths);
                    state.wakeup = false;
                    break (state.generation, all, paths);
                }
                if state.wakeup {
                    state.wakeup = false;
                    break (state.generation, false, Vec::new());
                }
                if !state.has_items {
                    state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                } else {
                    let (g, res) = cvar
                        .wait_timeout(state, WATCH_MONITOR_INTERVAL)
                        .unwrap_or_else(|e| e.into_inner());
                    state = g;
                    if res.timed_out() {
                        break (state.generation, false, Vec::new());
                    }
                }
            }
        };

        let Some(sess) = session_weak.upgrade() else {
            return;
        };
        if rescan_all || !rescan_paths.is_empty() {
            sess.run_rescan_pass(rescan_all, &rescan_paths);
        }
        let still_has_items = sess.poll_roots_and_waiting();
        let (lock, _) = &*monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation == generation && !state.wakeup && !state.rescan_all && state.rescan_paths.is_empty() {
            state.has_items = still_has_items;
        }
    }
}

struct WatchSession {
    watcher_ctl: Mutex<WatcherCtl>,
    subs: Arc<Mutex<Subs>>,
    pending: Arc<(Mutex<PendingChanges>, Condvar)>,
    monitor: Arc<(Mutex<MonitorState>, Condvar)>,
    coalescer_thread: Mutex<Option<JoinHandle<()>>>,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
    #[cfg(test)]
    rescan_passes: AtomicUsize,
}

impl WatchSession {
    fn new(
        session_id: String,
        sink: EventSink,
        sessions: Arc<Mutex<HashMap<String, Arc<WatchSession>>>>,
    ) -> Arc<Self> {
        let pending = Arc::new((Mutex::new(PendingChanges::new()), Condvar::new()));
        let monitor = Arc::new((Mutex::new(MonitorState::default()), Condvar::new()));
        let session = Arc::new(Self {
            watcher_ctl: Mutex::new(WatcherCtl {
                stopped: false,
                watcher: None,
                roots: BTreeMap::new(),
            }),
            subs: Arc::new(Mutex::new(Subs::default())),
            pending: Arc::clone(&pending),
            monitor,
            coalescer_thread: Mutex::new(None),
            monitor_thread: Mutex::new(None),
            #[cfg(test)]
            rescan_passes: AtomicUsize::new(0),
        });

        let session_weak = Arc::downgrade(&session);
        let thread_pending = Arc::clone(&pending);
        let handle = thread::Builder::new()
            .name("fs-watch-coalescer".to_string())
            .spawn(move || {
                let (lock, cvar) = &*thread_pending;
                loop {
                    let batch = {
                        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while !state.stopped && state.index.is_empty() {
                            state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                        if state.stopped {
                            break;
                        }
                        loop {
                            if state.stopped {
                                break;
                            }
                            let Some(start) = state.first_event_at else {
                                break;
                            };
                            let elapsed = start.elapsed();
                            if elapsed >= WATCH_COALESCE_WINDOW {
                                break;
                            }
                            let remaining = WATCH_COALESCE_WINDOW - elapsed;
                            let (guard, timeout_res) = cvar
                                .wait_timeout(state, remaining)
                                .unwrap_or_else(|e| e.into_inner());
                            state = guard;
                            if timeout_res.timed_out() {
                                break;
                            }
                        }
                        if state.stopped {
                            break;
                        }
                        state.drain()
                    };

                    if batch.is_empty() {
                        continue;
                    }

                    let json_events: Vec<JsonValue> = batch
                        .into_iter()
                        .map(|ev| {
                            let mut obj = JsonMap::new();
                            obj.insert("type".to_string(), json!(ev.change_type));
                            obj.insert("resource".to_string(), fs_path_to_uri_json(&ev.path));
                            if let Some(cid) = ev.c_id {
                                obj.insert("cId".to_string(), json!(cid));
                            }
                            JsonValue::Object(obj)
                        })
                        .collect();

                    if !sink(Value::Json(JsonValue::Array(json_events))) {
                        // El cliente cerró la conexión: limpiar la sesión completa.
                        if let Some(sess) = session_weak.upgrade() {
                            let mut map = sessions.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(current) = map.get(&session_id) {
                                if Arc::ptr_eq(current, &sess) {
                                    map.remove(&session_id);
                                }
                            }
                            drop(map);
                            sess.stop_watchers_and_queue();
                        }
                        break;
                    }
                }
            })
            .ok();

        if let Some(h) = handle {
            *session
                .coalescer_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(h);
        }

        session
    }

    fn ensure_monitor_started(session: &Arc<Self>) {
        let mut guard = session
            .monitor_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        if session
            .monitor
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopped
        {
            return;
        }
        let session_weak = Arc::downgrade(session);
        let monitor = Arc::clone(&session.monitor);
        if let Ok(h) = thread::Builder::new()
            .name("fs-watch-monitor".to_string())
            .spawn(move || run_watch_monitor(session_weak, monitor))
        {
            *guard = Some(h);
        }
    }

    fn wake_monitor_items(&self) {
        let (lock, cvar) = &*self.monitor;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return;
        }
        let was_idle = !state.has_items;
        state.has_items = true;
        state.generation = state.generation.wrapping_add(1);
        if was_idle {
            cvar.notify_one();
        }
    }

    #[cfg(test)]
    fn handle_notify_event(&self, res: notify::Result<Event>) {
        dispatch_notify_event(res, &self.subs, &self.pending, &self.monitor);
    }

    fn run_rescan_pass(&self, rescan_all: bool, rescan_paths: &[PathBuf]) {
        #[cfg(test)]
        self.rescan_passes.fetch_add(1, Ordering::SeqCst);

        let entries: Vec<SubEntrySnapshot> = {
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            if subs.by_path.is_empty() {
                return;
            }
            subs.by_path
                .values()
                .flat_map(|list| list.iter())
                .filter(|entry| {
                    entry.filter.accepts_change_type(FILE_CHANGE_UPDATED)
                        && (rescan_all || rescan_affects_entry(rescan_paths, entry))
                })
                .map(|entry| SubEntrySnapshot {
                    req_id: entry.req_id.clone(),
                    requested_path: entry.requested_path.clone(),
                    filter: entry.filter.clone(),
                })
                .collect()
        };
        if entries.is_empty() {
            return;
        }

        let mut collected: Vec<(String, PathBuf, Option<i64>)> = Vec::new();
        for entry in entries {
            let Ok(meta) = fs::metadata(&entry.requested_path) else {
                continue;
            };
            let c_id = entry.filter.correlation_id;
            let mut emitted_for_req = 0usize;
            collected.push((entry.req_id.clone(), entry.requested_path.clone(), c_id));
            emitted_for_req += 1;

            if entry.filter.watched_is_dir && meta.is_dir() && emitted_for_req < RESCAN_MAX_PER_REQUEST {
                if let Ok(read_dir) = fs::read_dir(&entry.requested_path) {
                    for item in read_dir {
                        if emitted_for_req >= RESCAN_MAX_PER_REQUEST {
                            break;
                        }
                        let Ok(dir_entry) = item else {
                            continue;
                        };
                        let name = dir_entry.file_name();
                        let name_lossy = name.to_string_lossy();
                        if entry.filter.excludes_direct_child(&name_lossy) {
                            continue;
                        }
                        collected.push((
                            entry.req_id.clone(),
                            entry.requested_path.join(&name),
                            c_id,
                        ));
                        emitted_for_req += 1;
                    }
                }
            }
        }
        if collected.is_empty() {
            return;
        }

        let active_ids: HashSet<String> = {
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            subs.by_req.keys().cloned().collect()
        };
        let (lock, cvar) = &*self.pending;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return;
        }
        let mut pushed = false;
        for (req_id, path, c_id) in collected {
            if active_ids.contains(&req_id) {
                state.push(FILE_CHANGE_UPDATED, path, c_id);
                pushed = true;
            }
        }
        if pushed {
            cvar.notify_one();
        }
    }

    fn poll_roots_and_waiting(&self) -> bool {
        let (roots_snap, waiting_snap) = {
            let ctl = self.watcher_ctl.lock().unwrap_or_else(|e| e.into_inner());
            if ctl.stopped {
                return false;
            }
            let r_snap: Vec<RootSnap> = ctl
                .roots
                .iter()
                .map(|(k, r)| RootSnap {
                    key: k.clone(),
                    path: r.path.clone(),
                    identity: r.identity,
                    attached: r.attached,
                })
                .collect();
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            let w_snap: Vec<WaitingSnap> = subs
                .waiting
                .values()
                .map(|w| WaitingSnap {
                    req_id: w.req_id.clone(),
                    requested_path: w.requested_path.clone(),
                    added_emitted: w.added_emitted,
                })
                .collect();
            (r_snap, w_snap)
        };

        if roots_snap.is_empty() && waiting_snap.is_empty() {
            return false;
        }

        let root_probes: Vec<(RootSnap, PathProbe)> = roots_snap
            .into_iter()
            .map(|snap| {
                let probe = probe_path_identity(&snap.path);
                (snap, probe)
            })
            .collect();

        let mut waiting_found: Vec<(String, PathBuf, Metadata)> = Vec::new();
        let mut waiting_missing_reset: Vec<String> = Vec::new();
        for w in waiting_snap {
            match fs::metadata(&w.requested_path) {
                Ok(meta) => waiting_found.push((w.req_id, w.requested_path, meta)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    if w.added_emitted {
                        waiting_missing_reset.push(w.req_id);
                    }
                }
                Err(_) => {}
            }
        }

        let has_root_changes = root_probes.iter().any(|(snap, probe)| match probe {
            PathProbe::Missing => true,
            PathProbe::Present(new_id) => {
                !snap.attached || (new_id.is_some() && *new_id != snap.identity)
            }
            PathProbe::Error => false,
        });

        if !has_root_changes && waiting_found.is_empty() && waiting_missing_reset.is_empty() {
            return true;
        }

        waiting_found.sort_by_key(|(_, p, _)| p.as_os_str().len());
        let mut events_to_emit: Vec<(i32, PathBuf, Option<i64>)> = Vec::new();

        let still_has_items = {
            let mut ctl = self.watcher_ctl.lock().unwrap_or_else(|e| e.into_inner());
            if ctl.stopped {
                return false;
            }

            if !waiting_missing_reset.is_empty() {
                let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                for req_id in waiting_missing_reset {
                    if let Some(w) = subs.waiting.get_mut(&req_id) {
                        w.added_emitted = false;
                    }
                }
            }

            for (snap, probe) in root_probes {
                // Pudo cambiar a recursiva desde que se miro el disco: vale lo de ahora.
                let Some(recursive) = ctl.roots.get(&snap.key).map(|r| r.recursive) else {
                    continue;
                };
                let reattach_id = match probe {
                    PathProbe::Missing => match probe_path_identity(&snap.path) {
                        PathProbe::Missing => {
                            if let Some(removed) = ctl.roots.remove(&snap.key) {
                                if let Some(w) = ctl.watcher.as_mut() {
                                    let _ = w.unwatch(&removed.path);
                                }
                                let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                                subs.move_root_entries_to_waiting(
                                    &snap.key,
                                    &removed.path,
                                    removed.recursive,
                                    &mut events_to_emit,
                                );
                            }
                            None
                        }
                        PathProbe::Present(new_id) => Some(new_id),
                        PathProbe::Error => None,
                    },
                    PathProbe::Present(new_id) => Some(new_id),
                    PathProbe::Error => None,
                };

                if let Some(new_id) = reattach_id {
                    let needs_reattach = !snap.attached
                        || (new_id.is_some() && new_id != snap.identity);
                    if needs_reattach {
                        if let Some(w) = ctl.watcher.as_mut() {
                            let _ = w.unwatch(&snap.path);
                        }
                        if ctl.watch_native(&snap.path, recursive).is_ok() {
                            if let Some(r) = ctl.roots.get_mut(&snap.key) {
                                r.identity = new_id;
                                r.attached = true;
                            }
                            let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                            for entries in subs.by_path.values_mut() {
                                for entry in entries.iter_mut() {
                                    if root_owns_entry(
                                        &snap.key,
                                        &snap.path,
                                        recursive,
                                        entry,
                                    ) && entry.deleted_emitted
                                        && ((entry.filter.watched_is_dir
                                            && path_lock_key(&entry.root_path) == snap.key)
                                            || fs::metadata(&entry.requested_path).is_ok())
                                    {
                                        entry.deleted_emitted = false;
                                        if entry.filter.accepts_change_type(FILE_CHANGE_ADDED) {
                                            events_to_emit.push((
                                                FILE_CHANGE_ADDED,
                                                entry.requested_path.clone(),
                                                entry.filter.correlation_id,
                                            ));
                                        }
                                    }
                                }
                            }
                        } else if let Some(r) = ctl.roots.get_mut(&snap.key) {
                            r.attached = false;
                            r.identity = None;
                        }
                    }
                }
            }

            for (req_id, requested_path, meta) in waiting_found {
                if ctl.stopped {
                    break;
                }
                let waiting_info = {
                    let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                    subs.waiting
                        .get(&req_id)
                        .filter(|w| same_path_exact_or_key(&w.requested_path, &requested_path))
                        .map(|w| (w.recursive, w.excludes.clone(), w.correlation_id, w.event_filter))
                };
                let Some((req_recursive, excludes, correlation_id, event_filter)) = waiting_info
                else {
                    continue;
                };

                let watched_is_dir = meta.is_dir();
                let effective_recursive = req_recursive && watched_is_dir;
                let canonical_watch = canonicalize_stripped(&requested_path);
                let root_path = match canonical_watch.parent() {
                    Some(parent) if !watched_is_dir => parent.to_path_buf(),
                    _ => canonical_watch.clone(),
                };

                if ctl.watcher.is_none() {
                    match start_watcher(
                        Arc::clone(&self.subs),
                        Arc::clone(&self.pending),
                        Arc::clone(&self.monitor),
                    ) {
                        Ok(w) => ctl.watcher = Some(w),
                        Err(_) => continue,
                    }
                }

                if ctl.acquire_root(&root_path, effective_recursive).is_err() {
                    continue;
                }

                let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(w) = subs.waiting.remove(&req_id) {
                    let key = path_lock_key(&canonical_watch);
                    let filter = WatchFilterConfig {
                        watched_norm: normalize_path_for_comparison(&canonical_watch),
                        watched_is_dir,
                        recursive: effective_recursive,
                        excludes,
                        correlation_id,
                        event_filter,
                    };
                    subs.by_req.insert(req_id.clone(), key.clone());
                    subs.by_path.entry(key).or_default().push(SubEntry {
                        req_id,
                        filter,
                        requested_path: w.requested_path.clone(),
                        root_path,
                        requested_recursive: w.recursive,
                        deleted_emitted: false,
                    });
                    if !w.added_emitted && accepts_change_type(event_filter, FILE_CHANGE_ADDED) {
                        events_to_emit.push((
                            FILE_CHANGE_ADDED,
                            w.requested_path,
                            w.correlation_id,
                        ));
                    }
                }
            }

            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            !ctl.roots.is_empty() || !subs.waiting.is_empty()
        };

        if !events_to_emit.is_empty() {
            let (lock, cvar) = &*self.pending;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !state.stopped {
                for (change_type, path, c_id) in events_to_emit {
                    state.push(change_type, path, c_id);
                }
                cvar.notify_one();
            }
        }

        still_has_items
    }

    fn stop_watchers_and_queue(&self) {
        {
            let (lock, cvar) = &*self.pending;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            state.drain();
            cvar.notify_all();
        }
        {
            let (lock, cvar) = &*self.monitor;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            cvar.notify_all();
        }
        // Soltar el vigilante fuera de subs y pending para evitar interbloqueos con el hilo de notify.
        let watcher = {
            let mut ctl = self.watcher_ctl.lock().unwrap_or_else(|e| e.into_inner());
            ctl.stopped = true;
            ctl.roots.clear();
            ctl.watcher.take()
        };
        {
            let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            subs.clear();
        }
        drop(watcher);
    }

    #[cfg(test)]
    fn root_count(&self) -> usize {
        self.watcher_ctl
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .roots
            .len()
    }

    #[cfg(test)]
    fn waiting_count(&self) -> usize {
        self.subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .waiting
            .len()
    }

    #[cfg(test)]
    fn rescan_pass_count(&self) -> usize {
        self.rescan_passes.load(Ordering::SeqCst)
    }

    fn shutdown(&self) {
        self.stop_watchers_and_queue();
        let handle = self
            .coalescer_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = handle {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
        let monitor_handle = self
            .monitor_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = monitor_handle {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
    }
}

fn same_path_exact_or_key(a: &Path, b: &Path) -> bool {
    path_lock_key(a) == path_lock_key(b)
}

struct FileChangeSubscription {
    session_id: String,
    session: Arc<WatchSession>,
    sessions: Arc<Mutex<HashMap<String, Arc<WatchSession>>>>,
}

impl Drop for FileChangeSubscription {
    fn drop(&mut self) {
        {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(current) = map.get(&self.session_id) {
                if Arc::ptr_eq(current, &self.session) {
                    map.remove(&self.session_id);
                }
            }
        }
        self.session.shutdown();
    }
}

fn accepts_change_type(event_filter: Option<u32>, change_type: i32) -> bool {
    let Some(mask) = event_filter else {
        return true;
    };
    let bit = match change_type {
        FILE_CHANGE_UPDATED => FILE_CHANGE_FILTER_UPDATED,
        FILE_CHANGE_ADDED => FILE_CHANGE_FILTER_ADDED,
        FILE_CHANGE_DELETED => FILE_CHANGE_FILTER_DELETED,
        _ => return true,
    };
    (mask & bit) != 0
}

#[derive(Clone)]
struct WatchFilterConfig {
    watched_norm: String,
    watched_is_dir: bool,
    recursive: bool,
    excludes: Vec<String>,
    correlation_id: Option<i64>,
    event_filter: Option<u32>,
}

impl WatchFilterConfig {
    fn matches_and_rel(&self, event_path: &Path) -> Option<String> {
        let ev_norm = normalize_path_for_comparison(event_path);
        let rel = strip_watched_prefix(&self.watched_norm, &ev_norm)?;

        if !self.recursive {
            if self.watched_is_dir {
                // Solo el directorio mismo o hijos directos.
                if rel.contains('/') {
                    return None;
                }
            } else {
                // Archivo individual: solo el propio archivo.
                if !rel.is_empty() {
                    return None;
                }
            }
        }

        if !rel.is_empty() && is_excluded(&rel, &ev_norm, &self.excludes) {
            return None;
        }

        Some(rel)
    }

    fn excludes_direct_child(&self, child_name: &str) -> bool {
        if self.excludes.is_empty() {
            return false;
        }
        let ev_norm = if self.watched_norm == "/" || self.watched_norm.ends_with('/') {
            format!("{}{child_name}", self.watched_norm)
        } else {
            format!("{}/{child_name}", self.watched_norm)
        };
        is_excluded(child_name, &ev_norm, &self.excludes)
    }

    fn accepts_change_type(&self, change_type: i32) -> bool {
        accepts_change_type(self.event_filter, change_type)
    }
}

fn strip_watched_prefix(watched_norm: &str, event_norm: &str) -> Option<String> {
    #[cfg(windows)]
    let (w_cmp, e_cmp) = (watched_norm.to_lowercase(), event_norm.to_lowercase());
    #[cfg(not(windows))]
    let (w_cmp, e_cmp) = (watched_norm.to_string(), event_norm.to_string());

    if e_cmp == w_cmp {
        return Some(String::new());
    }

    if w_cmp == "/" {
        return e_cmp
            .strip_prefix('/')
            .map(|_| event_norm[1..].to_string());
    }

    if w_cmp.ends_with('/') {
        if e_cmp.starts_with(&w_cmp) {
            return Some(event_norm[watched_norm.len()..].to_string());
        }
        return None;
    }

    if e_cmp.starts_with(&w_cmp) && e_cmp.as_bytes().get(w_cmp.len()) == Some(&b'/') {
        return Some(event_norm[watched_norm.len() + 1..].to_string());
    }

    None
}

fn is_excluded(rel_path: &str, full_norm: &str, excludes: &[String]) -> bool {
    if excludes.is_empty() {
        return false;
    }

    #[cfg(windows)]
    let (rel, full) = (rel_path.to_lowercase(), full_norm.to_lowercase());
    #[cfg(not(windows))]
    let (rel, full) = (rel_path.to_string(), full_norm.to_string());

    let rel_segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();

    for raw_pat in excludes {
        let mut pat = raw_pat.replace('\\', "/");
        #[cfg(windows)]
        {
            pat = pat.to_lowercase();
        }
        while pat.len() > 1 && pat.ends_with('/') {
            pat.pop();
        }
        if pat.is_empty() {
            continue;
        }

        // Patrón absoluto (empieza por '/' o letra de unidad 'c:/')
        let is_abs = pat.starts_with('/')
            || (pat.len() >= 2 && pat.as_bytes()[0].is_ascii_alphabetic() && pat.as_bytes()[1] == b':');
        if is_abs {
            let full_segs: Vec<&str> = full.split('/').filter(|s| !s.is_empty()).collect();
            let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
            if glob_match_segments(&pat_segs, &full_segs)
                || full.starts_with(&format!("{pat}/"))
                || full == pat
            {
                return true;
            }
            continue;
        }

        // Sin '/': nombre simple o glob de segmento (p. ej. "node_modules", "*.log")
        if !pat.contains('/') {
            let pat_chars: Vec<char> = pat.chars().collect();
            if rel_segs
                .iter()
                .any(|seg| glob_match_segment(&pat_chars, &seg.chars().collect::<Vec<_>>()))
            {
                return true;
            }
            continue;
        }

        // Patrón relativo con '/' (p. ej. "**/node_modules/**", "build/**", "**/a/b")
        let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
        if glob_match_segments(&pat_segs, &rel_segs) {
            return true;
        }
        // También excluir descendientes si el patrón coincide con un directorio prefijo
        // (p. ej. "**/ignored" debe excluir "ignored/file.txt").
        for prefix_len in 1..rel_segs.len() {
            if glob_match_segments(&pat_segs, &rel_segs[..prefix_len]) {
                return true;
            }
        }
    }

    false
}

fn glob_match_segment(pat: &[char], txt: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_p: Option<usize> = None;
    let mut star_t: usize = 0;

    while t < txt.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == txt[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star_p = Some(p);
            p += 1;
            star_t = t;
        } else if let Some(sp) = star_p {
            p = sp + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }

    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }

    p == pat.len()
}

fn glob_match_segments(pat: &[&str], txt: &[&str]) -> bool {
    let m = pat.len();
    let n = txt.len();
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;

    for i in 1..=m {
        if pat[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }

    for i in 1..=m {
        let p_seg = pat[i - 1];
        if p_seg == "**" {
            for j in 1..=n {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            }
        } else {
            let p_chars: Vec<char> = p_seg.chars().collect();
            for j in 1..=n {
                if dp[i - 1][j - 1] {
                    let t_chars: Vec<char> = txt[j - 1].chars().collect();
                    if glob_match_segment(&p_chars, &t_chars) {
                        dp[i][j] = true;
                    }
                }
            }
        }
    }

    dp[m][n]
}

fn map_notify_event(ev: &Event) -> Vec<(i32, PathBuf)> {
    let mut out = Vec::new();
    match &ev.kind {
        EventKind::Create(_) => {
            for p in &ev.paths {
                out.push((FILE_CHANGE_ADDED, p.clone()));
            }
        }
        EventKind::Remove(_) => {
            for p in &ev.paths {
                out.push((FILE_CHANGE_DELETED, p.clone()));
            }
        }
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => {
                for p in &ev.paths {
                    out.push((FILE_CHANGE_DELETED, p.clone()));
                }
            }
            RenameMode::To => {
                for p in &ev.paths {
                    out.push((FILE_CHANGE_ADDED, p.clone()));
                }
            }
            RenameMode::Both => {
                if ev.paths.len() >= 2 {
                    out.push((FILE_CHANGE_DELETED, ev.paths[0].clone()));
                    out.push((FILE_CHANGE_ADDED, ev.paths[1].clone()));
                } else {
                    for p in &ev.paths {
                        let ct = if fs::symlink_metadata(p).is_ok() {
                            FILE_CHANGE_ADDED
                        } else {
                            FILE_CHANGE_DELETED
                        };
                        out.push((ct, p.clone()));
                    }
                }
            }
            RenameMode::Any | RenameMode::Other => {
                for p in &ev.paths {
                    let ct = if fs::symlink_metadata(p).is_ok() {
                        FILE_CHANGE_ADDED
                    } else {
                        FILE_CHANGE_DELETED
                    };
                    out.push((ct, p.clone()));
                }
            }
        },
        EventKind::Modify(_) => {
            for p in &ev.paths {
                out.push((FILE_CHANGE_UPDATED, p.clone()));
            }
        }
        EventKind::Access(_) | EventKind::Any | EventKind::Other => {}
    }
    out
}

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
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

fn open_file_for_write(path: &Path, append: bool) -> io::Result<File> {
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

/// Servidor IPC para el canal `remoteFilesystem`.
pub struct FsChannel {
    /// Autoridad remota con la que el workbench nombra los archivos en los avisos de cambios.
    authority: Option<String>,
    locks: Arc<ResourceLocks>,
    handles: OpenHandles,
    next_fd: AtomicI32,
    sessions: Arc<Mutex<HashMap<String, Arc<WatchSession>>>>,
}

impl Default for FsChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl FsChannel {
    pub fn new() -> Self {
        Self {
            authority: None,
            locks: Arc::new(ResourceLocks::default()),
            handles: OpenHandles::default(),
            next_fd: AtomicI32::new(1),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Avisa de los cambios con URIs `vscode-remote://autoridad`, como `transformOutgoingURIs`.
    pub fn with_authority(authority: &str) -> Self {
        Self { authority: Some(authority.to_owned()), ..Self::new() }
    }

    fn cmd_stat(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, true)?;
        let stat = stat_path(&path)?;
        Ok(Value::Json(stat.to_json()))
    }

    fn cmd_realpath(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, true)?;
        let strict = json_bool(opt_json_object(args, 1), "strict", false);
        match fs::canonicalize(&path) {
            Ok(canon) => {
                let cleaned = strip_verbatim_prefix(&canon);
                Ok(Value::String(cleaned.to_string_lossy().into_owned()))
            }
            Err(err) => {
                if !strict
                    && err.kind() != io::ErrorKind::NotFound
                    && fs::symlink_metadata(&path).is_ok()
                {
                    let cleaned = strip_verbatim_prefix(&path);
                    return Ok(Value::String(cleaned.to_string_lossy().into_owned()));
                }
                Err(to_fs_error(err))
            }
        }
    }

    fn cmd_readdir(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        let iter = match fs::read_dir(&path) {
            Ok(it) => it,
            Err(err) => {
                let code = io_error_code(&err);
                if matches!(code, FsErrorCode::Unknown | FsErrorCode::NoPermissions) {
                    if let Ok(meta) = fs::metadata(&path) {
                        if !meta.is_dir() {
                            return Err(fs_error(
                                FsErrorCode::FileNotADirectory,
                                err.to_string(),
                            ));
                        }
                    }
                }
                return Err(fs_error(code, err.to_string()));
            }
        };

        let mut entries = Vec::new();
        for item in iter {
            let Ok(entry) = item else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let entry_path = entry.path();
            // En Windows ya viene con el listado: no se vuelve a preguntar por cada archivo.
            let file_type = match entry.metadata() {
                Ok(lstat) => {
                    if is_symlink_or_junction(&entry_path, &lstat) {
                        match stat_path(&entry_path) {
                            Ok(st) => st.file_type,
                            Err(_) => continue,
                        }
                    } else if lstat.is_file() {
                        FILE_TYPE_FILE
                    } else if lstat.is_dir() {
                        FILE_TYPE_DIRECTORY
                    } else {
                        FILE_TYPE_UNKNOWN
                    }
                }
                Err(_) => continue,
            };
            entries.push(Value::Array(vec![
                Value::String(name),
                Value::Int(file_type),
            ]));
        }

        Ok(Value::Array(entries))
    }

    fn cmd_read_file(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, true)?;
        let atomic = json_bool(opt_json_object(args, 1), "atomic", false);
        let _lock = if atomic {
            Some(self.locks.acquire(&path))
        } else {
            None
        };

        let mut file = File::open(&path).map_err(|e| to_fs_open_read_error(&path, e))?;
        let meta = file.metadata().map_err(to_fs_error)?;
        if meta.is_dir() {
            return Err(fs_error(FsErrorCode::FileIsADirectory, "File is a directory"));
        }
        if !meta.is_file() {
            return Err(fs_error(
                FsErrorCode::Unavailable,
                "File is not a regular file",
            ));
        }

        let mut buf = Vec::new();
        file.read_to_end(&mut buf).map_err(to_fs_error)?;
        Ok(Value::VsBuffer(buf))
    }

    fn cmd_write_file(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        let content = value_as_bytes(arg_at(args, 1)?)?;
        let opts = opt_json_object(args, 2);

        let create = json_bool(opts, "create", false);
        let overwrite = json_bool(opts, "overwrite", false);
        let unlock = json_bool(opts, "unlock", false);
        let append = json_bool(opts, "append", false);
        let atomic_postfix = json_atomic_postfix(opts)?;

        let can_atomic = if atomic_postfix.is_some() {
            match fs::symlink_metadata(&path) {
                Ok(lstat) => !is_symlink_or_junction(&path, &lstat),
                Err(_) => true,
            }
        } else {
            false
        };

        if let (Some(postfix), true) = (atomic_postfix, can_atomic) {
            self.write_file_atomic(&path, content, create, overwrite, unlock, append, &postfix)?;
        } else {
            self.write_file_direct(&path, content, create, overwrite, unlock, append)?;
        }

        Ok(Value::Undefined)
    }

    #[allow(clippy::too_many_arguments)]
    fn write_file_atomic(
        &self,
        path: &Path,
        content: &[u8],
        create: bool,
        overwrite: bool,
        unlock: bool,
        append: bool,
        postfix: &str,
    ) -> Result<(), IpcError> {
        let parent = path
            .parent()
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Invalid file path"))?;
        let file_name = path
            .file_name()
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Invalid file path"))?;

        let mut temp_name = file_name.to_os_string();
        temp_name.push(postfix);
        let temp_path = parent.join(temp_name);

        let _locks = self.locks.acquire_pair(path, &temp_path);

        // Validar destino antes de tocar el archivo original o crear el temporal.
        let mut target_exists = false;
        let mut target_locked = false;
        match fs::metadata(path) {
            Ok(meta) => {
                if meta.is_dir() {
                    return Err(fs_error(FsErrorCode::FileIsADirectory, "File is a directory"));
                }
                if !overwrite {
                    return Err(fs_error(FsErrorCode::FileExists, "File already exists"));
                }
                target_exists = true;
                target_locked = is_write_locked(&meta);
                if target_locked && !unlock {
                    return Err(fs_error(
                        FsErrorCode::FileWriteLocked,
                        "File is write locked",
                    ));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !create {
                    return Err(fs_error(FsErrorCode::FileNotFound, "File does not exist"));
                }
            }
            Err(e) => return Err(to_fs_write_error(Some(path), e)),
        }

        // Escribir el contenido completo en el archivo temporal en la misma carpeta.
        let write_result: io::Result<()> = (|| {
            let mut temp_file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&temp_path)?;
            if append && target_exists {
                let mut existing = File::open(path)?;
                io::copy(&mut existing, &mut temp_file)?;
            }
            temp_file.write_all(content)?;
            let _ = temp_file.sync_data();
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(to_fs_write_error(Some(path), err));
        }

        // Desbloquear el destino solo justo antes de renombrar si unlock=true.
        if target_locked && unlock {
            try_unlock_file(path);
        }

        if let Err(err) = rename_with_retry(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(to_fs_write_error(Some(path), err));
        }

        Ok(())
    }

    fn write_file_direct(
        &self,
        path: &Path,
        content: &[u8],
        create: bool,
        overwrite: bool,
        unlock: bool,
        append: bool,
    ) -> Result<(), IpcError> {
        let _lock = self.locks.acquire(path);

        if !create || !overwrite {
            match fs::metadata(path) {
                Ok(meta) => {
                    if meta.is_dir() {
                        return Err(fs_error(FsErrorCode::FileIsADirectory, "File is a directory"));
                    }
                    if !overwrite {
                        return Err(fs_error(FsErrorCode::FileExists, "File already exists"));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        return Err(fs_error(FsErrorCode::FileNotFound, "File does not exist"));
                    }
                }
                Err(e) => return Err(to_fs_write_error(Some(path), e)),
            }
        }

        if unlock {
            try_unlock_file(path);
        }

        let mut file =
            open_file_for_write(path, append).map_err(|e| to_fs_write_error(Some(path), e))?;
        file.write_all(content)
            .map_err(|e| to_fs_write_error(Some(path), e))?;
        let _ = file.sync_data();
        Ok(())
    }

    fn cmd_open(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, true)?;
        let opts = opt_json_object(args, 1);
        let for_write = json_bool(opts, "create", false);
        let unlock = json_bool(opts, "unlock", false);
        let append = json_bool(opts, "append", false);

        if for_write {
            let lock = self.locks.acquire(&path);
            if unlock {
                try_unlock_file(&path);
            }
            let file =
                open_file_for_write(&path, append).map_err(|e| to_fs_write_error(Some(&path), e))?;
            let fd = self.next_fd.fetch_add(1, Ordering::Relaxed);
            let handle = OpenHandle {
                file,
                path,
                pos: 0,
                is_write: true,
                is_append: append,
                _lock: Some(lock),
            };
            self.handles
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(fd, handle);
            Ok(Value::Int(fd))
        } else {
            let file = File::open(&path).map_err(|e| to_fs_open_read_error(&path, e))?;
            let meta = file.metadata().map_err(to_fs_error)?;
            if meta.is_dir() {
                return Err(fs_error(FsErrorCode::FileIsADirectory, "File is a directory"));
            }
            if !meta.is_file() {
                return Err(fs_error(
                    FsErrorCode::Unavailable,
                    "File is not a regular file",
                ));
            }
            let fd = self.next_fd.fetch_add(1, Ordering::Relaxed);
            let handle = OpenHandle {
                file,
                path,
                pos: 0,
                is_write: false,
                is_append: false,
                _lock: None,
            };
            self.handles
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(fd, handle);
            Ok(Value::Int(fd))
        }
    }

    fn cmd_close(&self, args: &[Value]) -> Result<Value, IpcError> {
        let fd = value_as_i32(arg_at(args, 0)?)?;
        let handle = self
            .handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&fd)
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, format!("Invalid file handle {fd}")))?;

        if handle.is_write {
            let _ = handle.file.sync_data();
        }
        // Cerrar el descriptor antes de soltar el bloqueo de recurso.
        let OpenHandle { file, _lock, .. } = handle;
        drop(file);
        drop(_lock);

        Ok(Value::Undefined)
    }

    fn cmd_read(&self, args: &[Value]) -> Result<Value, IpcError> {
        let fd = value_as_i32(arg_at(args, 0)?)?;
        let pos = value_as_u64(arg_at(args, 1)?)?;
        let length = value_as_u64(arg_at(args, 2)?)?.min(MAX_READ) as usize;

        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        let handle = handles
            .get_mut(&fd)
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, format!("Invalid file handle {fd}")))?;

        if pos != handle.pos {
            handle.file.seek(SeekFrom::Start(pos)).map_err(to_fs_error)?;
            handle.pos = pos;
        }

        let mut buf = vec![0u8; length];
        let bytes_read = handle.file.read(&mut buf).map_err(to_fs_error)?;
        handle.pos = pos.saturating_add(bytes_read as u64);
        buf.truncate(bytes_read);

        Ok(Value::Array(vec![
            Value::VsBuffer(buf),
            Value::Int(bytes_read as i32),
        ]))
    }

    fn cmd_write(&self, args: &[Value]) -> Result<Value, IpcError> {
        let fd = value_as_i32(arg_at(args, 0)?)?;
        let pos = value_as_u64(arg_at(args, 1)?)?;
        let data = value_as_bytes(arg_at(args, 2)?)?;
        let offset = value_as_u64(arg_at(args, 3)?)? as usize;
        let length = value_as_u64(arg_at(args, 4)?)? as usize;

        let end = offset
            .checked_add(length)
            .filter(|&e| e <= data.len())
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Write offset/length out of bounds"))?;
        let slice = &data[offset..end];

        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        let handle = handles
            .get_mut(&fd)
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, format!("Invalid file handle {fd}")))?;
        let path_clone = handle.path.clone();

        if !handle.is_append && pos != handle.pos {
            handle
                .file
                .seek(SeekFrom::Start(pos))
                .map_err(|e| to_fs_write_error(Some(&path_clone), e))?;
            handle.pos = pos;
        }

        handle
            .file
            .write_all(slice)
            .map_err(|e| to_fs_write_error(Some(&path_clone), e))?;
        handle.pos = pos.saturating_add(slice.len() as u64);

        Ok(Value::Int(slice.len() as i32))
    }

    fn cmd_mkdir(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        fs::create_dir(&path).map_err(to_fs_error)?;
        Ok(Value::Undefined)
    }

    fn cmd_delete(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        let opts = opt_json_object(args, 1);
        let recursive = json_bool(opts, "recursive", false);
        let atomic_postfix = json_atomic_postfix(opts)?;

        let lstat = fs::symlink_metadata(&path).map_err(to_fs_error)?;

        if json_bool(opts, "useTrash", false) {
            crate::trash::move_to_trash(&path).map_err(to_fs_error)?;
        } else if recursive {
            let target_to_delete = if let Some(postfix) = atomic_postfix {
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                    let mut tmp_name = name.to_os_string();
                    tmp_name.push(&postfix);
                    let moved = parent.join(tmp_name);
                    if rename_with_retry(&path, &moved).is_ok() {
                        moved
                    } else {
                        path
                    }
                } else {
                    path
                }
            } else {
                path
            };
            remove_recursive(&target_to_delete).map_err(to_fs_error)?;
        } else if is_symlink_or_junction(&path, &lstat) {
            remove_link(&path, &lstat).map_err(to_fs_error)?;
        } else if lstat.is_dir() {
            fs::remove_dir(&path).map_err(to_fs_error)?;
        } else {
            fs::remove_file(&path).map_err(to_fs_error)?;
        }

        Ok(Value::Undefined)
    }

    fn cmd_rename(&self, args: &[Value], atomic: bool) -> Result<Value, IpcError> {
        let from_path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        let to_path = uri_to_fs_path(arg_at(args, 1)?, false)?;
        let overwrite = json_bool(opt_json_object(args, 2), "overwrite", false);

        if same_path_exact(&from_path, &to_path) {
            return Ok(Value::Undefined);
        }

        let from_stat = stat_path(&from_path)?;
        if atomic && (from_stat.file_type & FILE_TYPE_FILE) == 0 {
            return Err(fs_error(
                FsErrorCode::Unavailable,
                "Atomic renames only support files.",
            ));
        }

        let same_case_insensitive = {
            #[cfg(windows)]
            {
                same_path_ignore_case(&from_path, &to_path)
            }
            #[cfg(not(windows))]
            {
                false
            }
        };

        if !same_case_insensitive {
            match stat_path(&to_path) {
                Ok(to_stat) => {
                    if atomic && (to_stat.file_type & FILE_TYPE_FILE) == 0 {
                        return Err(fs_error(
                            FsErrorCode::Unavailable,
                            "Atomic renames only support replacing files.",
                        ));
                    }
                    if !overwrite {
                        return Err(fs_error(
                            FsErrorCode::FileExists,
                            "File at target already exists and thus will not be moved/copied to unless overwrite is specified",
                        ));
                    }
                    if !atomic {
                        let both_files = (from_stat.file_type & FILE_TYPE_FILE) != 0
                            && (to_stat.file_type & FILE_TYPE_FILE) != 0
                            && (from_stat.file_type & FILE_TYPE_DIRECTORY) == 0
                            && (to_stat.file_type & FILE_TYPE_DIRECTORY) == 0;
                        if !both_files {
                            remove_recursive(&to_path).map_err(to_fs_error)?;
                        }
                    }
                }
                Err(err) if err.name == FsErrorCode::FileNotFound.ipc_name() => {}
                Err(err) => return Err(err),
            }
        }

        if atomic {
            match rename_with_retry(&from_path, &to_path) {
                Ok(()) => Ok(Value::Undefined),
                Err(err) if is_cross_device_error(&err) => Err(fs_error(
                    FsErrorCode::Unavailable,
                    format!("Atomic rename unsupported across devices: {err}"),
                )),
                Err(err) => Err(to_fs_error(err)),
            }
        } else {
            match rename_with_retry(&from_path, &to_path) {
                Ok(()) => Ok(Value::Undefined),
                Err(err) if is_cross_device_error(&err) => {
                    copy_recursive(&from_path, &to_path).map_err(to_fs_error)?;
                    remove_recursive(&from_path).map_err(to_fs_error)?;
                    Ok(Value::Undefined)
                }
                Err(err) => Err(to_fs_error(err)),
            }
        }
    }

    fn cmd_copy(&self, args: &[Value]) -> Result<Value, IpcError> {
        let from_path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        let to_path = uri_to_fs_path(arg_at(args, 1)?, false)?;
        let overwrite = json_bool(opt_json_object(args, 2), "overwrite", false);

        if same_path_exact(&from_path, &to_path) {
            return Ok(Value::Undefined);
        }

        let from_stat = stat_path(&from_path)?;

        #[cfg(windows)]
        {
            if same_path_ignore_case(&from_path, &to_path) {
                return Err(fs_error(
                    FsErrorCode::FileExists,
                    "File cannot be copied to same path with different path case",
                ));
            }
        }

        if (from_stat.file_type & FILE_TYPE_DIRECTORY) != 0 && is_ancestor_path(&from_path, &to_path)
        {
            return Err(fs_error(
                FsErrorCode::Unknown,
                "Cannot copy a folder into itself",
            ));
        }

        match stat_path(&to_path) {
            Ok(to_stat) => {
                if !overwrite {
                    return Err(fs_error(
                        FsErrorCode::FileExists,
                        "File at target already exists and thus will not be moved/copied to unless overwrite is specified",
                    ));
                }
                let both_plain_files = from_stat.file_type == FILE_TYPE_FILE
                    && to_stat.file_type == FILE_TYPE_FILE;
                if !both_plain_files {
                    remove_recursive(&to_path).map_err(to_fs_error)?;
                }
            }
            Err(err) if err.name == FsErrorCode::FileNotFound.ipc_name() => {}
            Err(err) => return Err(err),
        }

        copy_recursive(&from_path, &to_path).map_err(to_fs_error)?;
        Ok(Value::Undefined)
    }

    fn cmd_clone_file(&self, args: &[Value]) -> Result<Value, IpcError> {
        let from_path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        let to_path = uri_to_fs_path(arg_at(args, 1)?, false)?;

        let is_same = {
            #[cfg(windows)]
            {
                same_path_ignore_case(&from_path, &to_path)
            }
            #[cfg(not(windows))]
            {
                same_path_exact(&from_path, &to_path)
            }
        };
        if is_same {
            return Ok(Value::Undefined);
        }

        let _locks = self.locks.acquire_pair(&from_path, &to_path);

        match fs::copy(&from_path, &to_path) {
            Ok(_) => Ok(Value::Undefined),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Solo crear carpetas padre si el origen existe.
                fs::metadata(&from_path).map_err(to_fs_error)?;
                if let Some(parent) = to_path.parent() {
                    fs::create_dir_all(parent).map_err(to_fs_error)?;
                }
                fs::copy(&from_path, &to_path).map_err(to_fs_error)?;
                Ok(Value::Undefined)
            }
            Err(err) => Err(to_fs_error(err)),
        }
    }

    fn cmd_watch(&self, args: &[Value]) -> Result<Value, IpcError> {
        let session_id = value_as_string(arg_at(args, 0)?)?;
        let req_id = value_as_id_string(arg_at(args, 1)?)?;
        let path = uri_to_fs_path(arg_at(args, 2)?, false)?;
        let opts = opt_json_object(args, 3);

        let recursive = json_bool(opts, "recursive", false);
        let excludes: Vec<String> = opts
            .and_then(|m| m.get("excludes"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let correlation_id = opts
            .and_then(|m| m.get("correlationId"))
            .and_then(|v| v.as_i64());
        let event_filter = opts
            .and_then(|m| m.get("filter"))
            .and_then(|v| v.as_u64())
            .map(|v| v as u32);

        let session = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&session_id).cloned()
        };

        let Some(session) = session else {
            return Ok(Value::Undefined);
        };

        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut ctl = session
                    .watcher_ctl
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if ctl.stopped {
                    return Ok(Value::Undefined);
                }
                let match_keys = missing_match_keys(&path);
                let old_root = {
                    let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
                    subs.insert_waiting_replacing(WaitingEntry {
                        req_id,
                        requested_path: path,
                        match_keys,
                        recursive,
                        excludes,
                        correlation_id,
                        event_filter,
                        added_emitted: false,
                    })
                };
                if let Some(old) = old_root {
                    ctl.release_root(&old);
                }
                drop(ctl);
                WatchSession::ensure_monitor_started(&session);
                session.wake_monitor_items();
                return Ok(Value::Undefined);
            }
            Err(err) => return Err(to_fs_error(err)),
        };

        let watched_is_dir = meta.is_dir();
        let effective_recursive = recursive && watched_is_dir;

        // Canonicalizar si es posible para que coincida con las rutas que entrega notify
        // (p. ej. nombres cortos 8.3 en Windows o enlaces en /tmp en Linux).
        let canonical_watch = canonicalize_stripped(&path);

        let filter_cfg = WatchFilterConfig {
            watched_norm: normalize_path_for_comparison(&canonical_watch),
            watched_is_dir,
            recursive: effective_recursive,
            excludes,
            correlation_id,
            event_filter,
        };

        let key = path_lock_key(&canonical_watch);

        let mut ctl = session
            .watcher_ctl
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if ctl.stopped {
            return Ok(Value::Undefined);
        }
        if ctl.watcher.is_none() {
            ctl.watcher = Some(start_watcher(
                Arc::clone(&session.subs),
                Arc::clone(&session.pending),
                Arc::clone(&session.monitor),
            )?);
        }
        // Un archivo se vigila desde su carpeta, como ya hace notify en Windows: con dos vigilantes
        // sobre la misma carpeta cada cambio llegaria dos veces.
        let root_path = match canonical_watch.parent() {
            Some(parent) if !watched_is_dir => parent.to_path_buf(),
            _ => canonical_watch,
        };
        ctl.acquire_root(&root_path, effective_recursive)?;

        let old_root = {
            let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
            subs.insert_replacing(
                key,
                SubEntry {
                    req_id,
                    filter: filter_cfg,
                    requested_path: path,
                    root_path,
                    requested_recursive: recursive,
                    deleted_emitted: false,
                },
            )
        };
        if let Some(old) = old_root {
            ctl.release_root(&old);
        }
        drop(ctl);
        WatchSession::ensure_monitor_started(&session);
        session.wake_monitor_items();

        Ok(Value::Undefined)
    }

    fn cmd_unwatch(&self, args: &[Value]) -> Result<Value, IpcError> {
        let session_id = value_as_string(arg_at(args, 0)?)?;
        let req_id = value_as_id_string(arg_at(args, 1)?)?;

        let session = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&session_id).cloned()
        };

        if let Some(session) = session {
            let mut ctl = session
                .watcher_ctl
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !ctl.stopped {
                let old_root = {
                    let mut subs = session.subs.lock().unwrap_or_else(|e| e.into_inner());
                    subs.remove(&req_id)
                };
                if let Some(old) = old_root {
                    ctl.release_root(&old);
                }
            }
        }

        Ok(Value::Undefined)
    }

    #[cfg(test)]
    fn session_root_count(&self, session_id: &str) -> usize {
        let sess = self.session(session_id);
        sess.map_or(0, |s| s.root_count())
    }

    #[cfg(test)]
    fn session_waiting_count(&self, session_id: &str) -> usize {
        let sess = self.session(session_id);
        sess.map_or(0, |s| s.waiting_count())
    }

    #[cfg(test)]
    fn session(&self, session_id: &str) -> Option<Arc<WatchSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .cloned()
    }

    fn listen_read_file_stream(
        &self,
        args: &[Value],
        sink: EventSink,
    ) -> Result<Subscription, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, true)?;
        let opts = opt_json_object(args, 1);
        let position = json_u64(opts, "position");
        let length = json_u64(opts, "length");
        let limit_size = opts
            .and_then(|m| m.get("limits"))
            .and_then(|v| v.as_object())
            .and_then(|l| json_u64(Some(l), "size"));

        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_bg = Arc::clone(&cancelled);

        thread::Builder::new()
            .name("fs-read-stream".to_string())
            .spawn(move || {
                let emit_err = |code: FsErrorCode, message: String| {
                    let err = fs_error(code, message);
                    let _ = sink(Value::Json(json!({
                        "name": err.name,
                        "message": err.message,
                        "code": code.as_str(),
                    })));
                };

                if cancelled_bg.load(Ordering::SeqCst) {
                    return;
                }

                let mut file = match File::open(&path) {
                    Ok(f) => f,
                    Err(e) => {
                        let ipc = to_fs_open_read_error(&path, e);
                        let code = code_from_ipc_name(&ipc.name);
                        emit_err(code, ipc.message);
                        return;
                    }
                };

                let meta = match file.metadata() {
                    Ok(m) => m,
                    Err(e) => {
                        let code = io_error_code(&e);
                        emit_err(code, e.to_string());
                        return;
                    }
                };

                if meta.is_dir() {
                    emit_err(FsErrorCode::FileIsADirectory, "File is a directory".to_string());
                    return;
                }
                if !meta.is_file() {
                    emit_err(
                        FsErrorCode::Unavailable,
                        "File is not a regular file".to_string(),
                    );
                    return;
                }
                if let Some(max_size) = limit_size {
                    if meta.len() > max_size {
                        emit_err(
                            FsErrorCode::FileTooLarge,
                            format!("File size ({}) exceeds limit ({max_size})", meta.len()),
                        );
                        return;
                    }
                }

                if let Some(pos) = position {
                    if pos > 0 {
                        if let Err(e) = file.seek(SeekFrom::Start(pos)) {
                            let code = io_error_code(&e);
                            emit_err(code, e.to_string());
                            return;
                        }
                    }
                }

                let mut remaining = length;
                let mut total_read: u64 = 0;

                loop {
                    if cancelled_bg.load(Ordering::SeqCst) {
                        return;
                    }
                    let chunk_target = match remaining {
                        Some(0) => break,
                        Some(r) => r.min(STREAM_CHUNK_SIZE as u64) as usize,
                        None => STREAM_CHUNK_SIZE,
                    };

                    let mut buf = vec![0u8; chunk_target];
                    let mut filled = 0usize;
                    while filled < chunk_target {
                        if cancelled_bg.load(Ordering::SeqCst) {
                            return;
                        }
                        match file.read(&mut buf[filled..]) {
                            Ok(0) => break,
                            Ok(n) => filled += n,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => {
                                let code = io_error_code(&e);
                                emit_err(code, e.to_string());
                                return;
                            }
                        }
                    }

                    if filled == 0 {
                        break;
                    }

                    total_read = total_read.saturating_add(filled as u64);
                    if let Some(max_size) = limit_size {
                        if total_read > max_size {
                            emit_err(
                                FsErrorCode::FileTooLarge,
                                format!("File exceeds size limit ({max_size})"),
                            );
                            return;
                        }
                    }

                    if let Some(r) = &mut remaining {
                        *r = r.saturating_sub(filled as u64);
                    }

                    buf.truncate(filled);
                    if cancelled_bg.load(Ordering::SeqCst) {
                        return;
                    }
                    if !sink(Value::VsBuffer(buf)) {
                        return;
                    }
                }

                if !cancelled_bg.load(Ordering::SeqCst) {
                    let _ = sink(Value::String("end".to_string()));
                }
            })
            .map_err(|e| fs_error(FsErrorCode::Unknown, format!("Failed to spawn stream thread: {e}")))?;

        Ok(Box::new(StreamSubscription { cancelled }))
    }

    fn listen_file_change(
        &self,
        args: &[Value],
        sink: EventSink,
    ) -> Result<Subscription, IpcError> {
        let session_id = value_as_string(arg_at(args, 0)?)?;
        let sink = match self.authority.clone() {
            Some(authority) => remote_uris(sink, authority),
            None => sink,
        };
        let session = WatchSession::new(session_id.clone(), sink, Arc::clone(&self.sessions));

        let prev = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(session_id.clone(), Arc::clone(&session))
        };
        if let Some(old) = prev {
            old.shutdown();
        }

        Ok(Box::new(FileChangeSubscription {
            session_id,
            session,
            sessions: Arc::clone(&self.sessions),
        }))
    }
}

fn remote_uris(sink: EventSink, authority: String) -> EventSink {
    Arc::new(move |mut value| {
        if let Value::Json(JsonValue::Array(events)) = &mut value {
            for event in events {
                event["resource"]["scheme"] = json!("vscode-remote");
                event["resource"]["authority"] = json!(authority);
            }
        }
        sink(value)
    })
}

fn code_from_ipc_name(name: &str) -> FsErrorCode {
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

impl Channel for FsChannel {
    fn held(&self, command: &str, reply: &Value) -> Option<Subscription> {
        match (command, reply) {
            ("open", Value::Int(fd)) => Some(Box::new(HeldHandle(self.handles.clone(), *fd))),
            _ => None,
        }
    }

    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        let args = as_args(&arg)?;
        match command {
            "stat" => self.cmd_stat(args),
            "realpath" => self.cmd_realpath(args),
            "readdir" => self.cmd_readdir(args),
            "readFile" => self.cmd_read_file(args),
            "writeFile" => self.cmd_write_file(args),
            "open" => self.cmd_open(args),
            "close" => self.cmd_close(args),
            "read" => self.cmd_read(args),
            "write" => self.cmd_write(args),
            "mkdir" => self.cmd_mkdir(args),
            "delete" => self.cmd_delete(args),
            "rename" => self.cmd_rename(args, false),
            "renameFileAtomic" => self.cmd_rename(args, true),
            "copy" => self.cmd_copy(args),
            "cloneFile" => self.cmd_clone_file(args),
            "watch" => self.cmd_watch(args),
            "unwatch" => self.cmd_unwatch(args),
            _ => Err(IpcError::new(
                "Error",
                format!("IPC Command {command} not found"),
            )),
        }
    }

    fn lane(&self, command: &str, arg: &Value) -> Option<i64> {
        // TypeScript vigila miles de archivos uno por uno: en fila, sin un hilo por cada uno, y `unwatch` nunca antes que su `watch`.
        if !matches!(command, "watch" | "unwatch") {
            return None;
        }
        let Value::Array(args) = arg else { return Some(0) };
        let session = args.first().and_then(Value::as_str).unwrap_or_default();
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(session, &mut hasher);
        Some(std::hash::Hasher::finish(&hasher) as i64)
    }

    fn listen(&self, event: &str, arg: Value, sink: EventSink) -> Result<Subscription, IpcError> {
        let args = as_args(&arg)?;
        match event {
            "readFileStream" => self.listen_read_file_stream(args, sink),
            "fileChange" => self.listen_file_change(args, sink),
            _ => Err(IpcError::new("Error", format!("Unknown event {event}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tempfile::TempDir;

    fn uri_for(path: &Path) -> Value {
        Value::Json(fs_path_to_uri_json(path))
    }

    fn remote_uri_for(path: &Path) -> Value {
        let mut v = fs_path_to_uri_json(path);
        if let JsonValue::Object(ref mut m) = v {
            m.insert("scheme".to_string(), json!("vscode-remote"));
            m.insert("authority".to_string(), json!("localhost:8080"));
        }
        Value::Json(v)
    }

    #[test]
    fn un_archivo_a_medio_escribir_se_suelta_al_irse_la_ventana() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a.txt");
        let ch = Arc::new(FsChannel::new());
        let open = |ch: &FsChannel| ch.call("open", Value::Array(vec![uri_for(&path), Value::Json(json!({ "create": true }))])).unwrap();
        let first = open(&ch);
        let held = ch.held("open", &first).unwrap();
        assert!(ch.held("stat", &first).is_none());

        let (sent, received) = mpsc::channel();
        let (other, uri) = (ch.clone(), uri_for(&path));
        thread::spawn(move || sent.send(other.call("open", Value::Array(vec![uri, Value::Json(json!({ "create": true }))])).is_ok()));
        assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
        drop(held);
        assert!(received.recv_timeout(Duration::from_secs(10)).unwrap());
        assert!(ch.call("close", Value::Array(vec![first])).is_err());
    }

    #[test]
    fn uri_parsing_drive_unc_nul_and_schemes() {
        // Rechazar esquemas desconocidos
        let bad_scheme = Value::Json(json!({
            "scheme": "http",
            "authority": "example.com",
            "path": "/a/b"
        }));
        assert!(uri_to_fs_path(&bad_scheme, false).is_err());

        // Rechazar NUL en path y authority
        let nul_path = Value::Json(json!({
            "scheme": "file",
            "authority": "",
            "path": "/tmp/a\0b"
        }));
        assert!(uri_to_fs_path(&nul_path, false).is_err());

        let nul_auth = Value::Json(json!({
            "scheme": "file",
            "authority": "srv\0x",
            "path": "/share/a"
        }));
        assert!(uri_to_fs_path(&nul_auth, false).is_err());

        // vscode-remote nunca interpreta authority como UNC
        let remote = Value::Json(json!({
            "scheme": "vscode-remote",
            "authority": "remote-host:9999",
            "path": "/c:/dir/x"
        }));
        let p = uri_to_fs_path(&remote, false).unwrap();
        #[cfg(windows)]
        assert_eq!(p, PathBuf::from(r"c:\dir\x"));
        #[cfg(not(windows))]
        assert_eq!(p, PathBuf::from("/c:/dir/x"));

        // file con authority sí produce UNC
        let unc = Value::Json(json!({
            "scheme": "file",
            "authority": "fileserver",
            "path": "/share/doc.txt"
        }));
        let p_unc = uri_to_fs_path(&unc, false).unwrap();
        #[cfg(windows)]
        assert_eq!(p_unc, PathBuf::from(r"\\fileserver\share\doc.txt"));
        #[cfg(not(windows))]
        assert_eq!(p_unc, PathBuf::from("//fileserver/share/doc.txt"));
    }

    #[cfg(windows)]
    #[test]
    fn uri_con_ruta_windows_con_y_sin_barra_inicial() {
        for raw_path in [
            r"/c:\dir\newfile.txt",
            r"c:\dir\newfile.txt",
            r"/C:\dir\newfile.txt",
            "C:/dir/newfile.txt",
        ] {
            let uri = Value::Json(json!({
                "scheme": "vscode-remote",
                "authority": "127.0.0.1:57140",
                "path": raw_path
            }));
            assert_eq!(uri_to_fs_path(&uri, false).unwrap(), PathBuf::from(r"c:\dir\newfile.txt"), "{raw_path}");
        }
        let drive_only = Value::Json(json!({
            "scheme": "vscode-remote",
            "authority": "127.0.0.1:57140",
            "path": "D:"
        }));
        assert_eq!(uri_to_fs_path(&drive_only, false).unwrap(), PathBuf::from(r"d:\"));
    }

    #[test]
    fn stat_realpath_readdir_mkdir() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();

        let sub = tmp.path().join("sub");
        ch.call("mkdir", Value::Array(vec![remote_uri_for(&sub)]))
            .unwrap();

        // mkdir duplicado -> EntryExists
        let err = ch
            .call("mkdir", Value::Array(vec![uri_for(&sub)]))
            .unwrap_err();
        assert_eq!(err.name, "EntryExists (FileSystemError)");

        // mkdir con padre inexistente -> EntryNotFound
        let missing_parent = tmp.path().join("nope").join("child");
        let err = ch
            .call("mkdir", Value::Array(vec![uri_for(&missing_parent)]))
            .unwrap_err();
        assert_eq!(err.name, "EntryNotFound (FileSystemError)");

        let fpath = sub.join("hello.txt");
        fs::write(&fpath, b"hello world").unwrap();

        // stat de archivo
        let st = ch
            .call("stat", Value::Array(vec![remote_uri_for(&fpath)]))
            .unwrap();
        let Value::Json(JsonValue::Object(obj)) = st else {
            panic!("expected Json object");
        };
        assert_eq!(obj["type"], json!(FILE_TYPE_FILE));
        assert_eq!(obj["size"], json!(11));
        assert!(obj["mtime"].as_i64().unwrap() > 0);
        assert!(obj["ctime"].as_i64().unwrap() > 0);

        // stat de directorio
        let st_dir = ch
            .call("stat", Value::Array(vec![uri_for(&sub)]))
            .unwrap();
        let Value::Json(JsonValue::Object(dobj)) = st_dir else {
            panic!("expected Json object");
        };
        assert_eq!(dobj["type"], json!(FILE_TYPE_DIRECTORY));

        // stat de inexistente -> EntryNotFound
        let err = ch
            .call("stat", Value::Array(vec![uri_for(&tmp.path().join("missing"))]))
            .unwrap_err();
        assert_eq!(err.name, "EntryNotFound (FileSystemError)");

        // realpath
        let rp = ch
            .call("realpath", Value::Array(vec![uri_for(&fpath)]))
            .unwrap();
        let Value::String(rp_str) = rp else {
            panic!("expected String");
        };
        assert!(!rp_str.starts_with(r"\\?\"));
        assert!(Path::new(&rp_str).exists());

        // readdir
        let rd = ch
            .call("readdir", Value::Array(vec![uri_for(&sub)]))
            .unwrap();
        let Value::Array(entries) = rd else {
            panic!("expected Array");
        };
        assert_eq!(
            entries,
            vec![Value::Array(vec![
                Value::String("hello.txt".to_string()),
                Value::Int(FILE_TYPE_FILE),
            ])]
        );

        // readdir en archivo -> EntryNotADirectory
        let err = ch
            .call("readdir", Value::Array(vec![uri_for(&fpath)]))
            .unwrap_err();
        assert_eq!(err.name, "EntryNotADirectory (FileSystemError)");
    }

    #[test]
    fn read_file_write_file_options_and_errors() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let f = tmp.path().join("data.txt");

        // create: false en inexistente -> EntryNotFound
        let err = ch
            .call(
                "writeFile",
                Value::Array(vec![
                    uri_for(&f),
                    Value::VsBuffer(b"abc".to_vec()),
                    Value::Json(json!({ "create": false, "overwrite": true, "unlock": false, "atomic": false })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "EntryNotFound (FileSystemError)");

        // create: true crea archivo
        ch.call(
            "writeFile",
            Value::Array(vec![
                uri_for(&f),
                Value::VsBuffer(b"hello".to_vec()),
                Value::Json(json!({ "create": true, "overwrite": false, "unlock": false, "atomic": false })),
            ]),
        )
        .unwrap();

        // readFile
        let data = ch
            .call(
                "readFile",
                Value::Array(vec![uri_for(&f), Value::Json(json!({ "atomic": true }))]),
            )
            .unwrap();
        assert_eq!(data, Value::VsBuffer(b"hello".to_vec()));

        // readFile en directorio -> EntryIsADirectory
        let err = ch
            .call("readFile", Value::Array(vec![uri_for(tmp.path())]))
            .unwrap_err();
        assert_eq!(err.name, "EntryIsADirectory (FileSystemError)");

        // overwrite: false en existente -> EntryExists
        let err = ch
            .call(
                "writeFile",
                Value::Array(vec![
                    uri_for(&f),
                    Value::VsBuffer(b"nope".to_vec()),
                    Value::Json(json!({ "create": true, "overwrite": false, "unlock": false, "atomic": false })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "EntryExists (FileSystemError)");

        // append: true añade al final
        ch.call(
            "writeFile",
            Value::Array(vec![
                uri_for(&f),
                Value::VsBuffer(b" world".to_vec()),
                Value::Json(json!({ "create": true, "overwrite": true, "unlock": false, "append": true, "atomic": false })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"hello world");

        // Bloquear (readonly) y comprobar EntryWriteLocked + unlock: true
        let mut perms = fs::metadata(&f).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&f, perms).unwrap();

        // stat reporta permission Locked (bit 2)
        let st = ch.call("stat", Value::Array(vec![uri_for(&f)])).unwrap();
        if let Value::Json(JsonValue::Object(obj)) = st {
            let p = obj.get("permissions").and_then(|v| v.as_u64()).unwrap_or(0);
            assert_ne!(p & (FILE_PERMISSION_LOCKED as u64), 0);
        }

        // Sin unlock falla con EntryWriteLocked
        let err = ch
            .call(
                "writeFile",
                Value::Array(vec![
                    uri_for(&f),
                    Value::VsBuffer(b"blocked".to_vec()),
                    Value::Json(json!({ "create": true, "overwrite": true, "unlock": false, "atomic": false })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "EntryWriteLocked (FileSystemError)");
        assert_eq!(fs::read(&f).unwrap(), b"hello world");

        // Con unlock: true logra sobrescribir
        ch.call(
            "writeFile",
            Value::Array(vec![
                uri_for(&f),
                Value::VsBuffer(b"unlocked".to_vec()),
                Value::Json(json!({ "create": true, "overwrite": true, "unlock": true, "atomic": false })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"unlocked");
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_on_failure() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let f = tmp.path().join("config.json");
        let temp_f = tmp.path().join("config.json.vsctmp");
        fs::write(&f, b"original").unwrap();

        // Éxito atómico
        ch.call(
            "writeFile",
            Value::Array(vec![
                uri_for(&f),
                Value::VsBuffer(b"updated".to_vec()),
                Value::Json(json!({
                    "create": true,
                    "overwrite": true,
                    "unlock": false,
                    "atomic": { "postfix": ".vsctmp" }
                })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"updated");
        assert!(!temp_f.exists());

        // Fallo cuando está bloqueado: no trunca original ni deja temp
        let mut perms = fs::metadata(&f).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&f, perms).unwrap();

        let err = ch
            .call(
                "writeFile",
                Value::Array(vec![
                    uri_for(&f),
                    Value::VsBuffer(b"should-fail".to_vec()),
                    Value::Json(json!({
                        "create": true,
                        "overwrite": true,
                        "unlock": false,
                        "atomic": { "postfix": ".vsctmp" }
                    })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "EntryWriteLocked (FileSystemError)");
        assert_eq!(fs::read(&f).unwrap(), b"updated");
        assert!(!temp_f.exists());

        // Éxito con unlock: true en escritura atómica
        ch.call(
            "writeFile",
            Value::Array(vec![
                uri_for(&f),
                Value::VsBuffer(b"atomic-unlocked".to_vec()),
                Value::Json(json!({
                    "create": true,
                    "overwrite": true,
                    "unlock": true,
                    "atomic": { "postfix": ".vsctmp" }
                })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"atomic-unlocked");
        assert!(!temp_f.exists());

        // Fallo sobre directorio: no deja temp
        let dir = tmp.path().join("adir");
        fs::create_dir(&dir).unwrap();
        let dir_temp = tmp.path().join("adir.vsctmp");
        let err = ch
            .call(
                "writeFile",
                Value::Array(vec![
                    uri_for(&dir),
                    Value::VsBuffer(b"x".to_vec()),
                    Value::Json(json!({
                        "create": true,
                        "overwrite": true,
                        "unlock": false,
                        "atomic": { "postfix": ".vsctmp" }
                    })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "EntryIsADirectory (FileSystemError)");
        assert!(!dir_temp.exists());
    }

    #[test]
    fn open_read_write_close() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let f = tmp.path().join("rw.bin");

        // Abrir para escritura
        let Value::Int(wfd) = ch
            .call(
                "open",
                Value::Array(vec![uri_for(&f), Value::Json(json!({ "create": true, "unlock": false }))]),
            )
            .unwrap()
        else {
            panic!("expected Int fd");
        };

        // Escribir con offset y length
        let payload = b"xxHELLO_WORLDyy".to_vec();
        let written = ch
            .call(
                "write",
                Value::Array(vec![
                    Value::Int(wfd),
                    Value::Int(0),
                    Value::VsBuffer(payload),
                    Value::Int(2),
                    Value::Int(11),
                ]),
            )
            .unwrap();
        assert_eq!(written, Value::Int(11));

        ch.call("close", Value::Array(vec![Value::Int(wfd)]))
            .unwrap();

        // Abrir para lectura
        let Value::Int(rfd) = ch
            .call(
                "open",
                Value::Array(vec![uri_for(&f), Value::Json(json!({ "create": false }))]),
            )
            .unwrap()
        else {
            panic!("expected Int fd");
        };

        let res = ch
            .call(
                "read",
                Value::Array(vec![Value::Int(rfd), Value::Int(6), Value::Int(5)]),
            )
            .unwrap();
        assert_eq!(
            res,
            Value::Array(vec![Value::VsBuffer(b"WORLD".to_vec()), Value::Int(5)])
        );

        // Una longitud absurda no reserva esa memoria: devuelve lo que hay.
        let huge = ch
            .call(
                "read",
                Value::Array(vec![Value::Int(rfd), Value::Int(6), Value::Json(json!(1u64 << 50))]),
            )
            .unwrap();
        assert_eq!(huge, res);

        let eof = ch
            .call(
                "read",
                Value::Array(vec![Value::Int(rfd), Value::Int(11), Value::Int(5)]),
            )
            .unwrap();
        assert_eq!(
            eof,
            Value::Array(vec![Value::VsBuffer(Vec::new()), Value::Int(0)])
        );

        ch.call("close", Value::Array(vec![Value::Int(rfd)]))
            .unwrap();

        // Cerrar de nuevo falla
        assert!(ch.call("close", Value::Array(vec![Value::Int(rfd)])).is_err());
    }

    #[test]
    fn rename_rename_atomic_copy_clone_and_case_only() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();

        let a = tmp.path().join("alpha.txt");
        let b = tmp.path().join("beta.txt");
        fs::write(&a, b"content-a").unwrap();

        // copy
        ch.call(
            "copy",
            Value::Array(vec![
                uri_for(&a),
                uri_for(&b),
                Value::Json(json!({ "overwrite": false })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"content-a");

        // copy sin overwrite sobre existente -> EntryExists
        let err = ch
            .call(
                "copy",
                Value::Array(vec![
                    uri_for(&a),
                    uri_for(&b),
                    Value::Json(json!({ "overwrite": false })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "EntryExists (FileSystemError)");

        // renameFileAtomic sobre existente con overwrite: true
        fs::write(&a, b"new-a").unwrap();
        ch.call(
            "renameFileAtomic",
            Value::Array(vec![
                uri_for(&a),
                uri_for(&b),
                Value::Json(json!({ "overwrite": true })),
            ]),
        )
        .unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"new-a");

        // renameFileAtomic sobre directorio -> Unavailable
        let dir = tmp.path().join("folder");
        fs::create_dir(&dir).unwrap();
        let err = ch
            .call(
                "renameFileAtomic",
                Value::Array(vec![
                    uri_for(&dir),
                    uri_for(&tmp.path().join("folder2")),
                    Value::Json(json!({ "overwrite": false })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "Unavailable (FileSystemError)");

        // cloneFile creando carpetas padre automáticamente
        let cloned = tmp.path().join("deep").join("nested").join("clone.txt");
        ch.call(
            "cloneFile",
            Value::Array(vec![uri_for(&b), uri_for(&cloned)]),
        )
        .unwrap();
        assert_eq!(fs::read(&cloned).unwrap(), b"new-a");

        // Renombrado solo de mayúsculas/minúsculas (case-only rename)
        let lower = tmp.path().join("casefile.txt");
        let upper = tmp.path().join("CaseFile.txt");
        fs::write(&lower, b"keep-me").unwrap();
        ch.call(
            "rename",
            Value::Array(vec![
                uri_for(&lower),
                uri_for(&upper),
                Value::Json(json!({ "overwrite": false })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(&upper).unwrap(), b"keep-me");
        let names: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().any(|n| n == "CaseFile.txt"),
            "expected CaseFile.txt in {names:?}"
        );

        // Case-only rename de directorio con overwrite: true no debe borrar el origen
        let d_lower = tmp.path().join("casedir");
        let d_upper = tmp.path().join("CaseDir");
        fs::create_dir(&d_lower).unwrap();
        fs::write(d_lower.join("inside.txt"), b"intact").unwrap();
        ch.call(
            "rename",
            Value::Array(vec![
                uri_for(&d_lower),
                uri_for(&d_upper),
                Value::Json(json!({ "overwrite": true })),
            ]),
        )
        .unwrap();
        assert_eq!(fs::read(d_upper.join("inside.txt")).unwrap(), b"intact");

        // En Windows, copy a misma ruta con diferente caja rechaza con EntryExists y no borra/trunca origen
        #[cfg(windows)]
        {
            let err = ch
                .call(
                    "copy",
                    Value::Array(vec![
                        uri_for(&upper),
                        uri_for(&lower),
                        Value::Json(json!({ "overwrite": true })),
                    ]),
                )
                .unwrap_err();
            assert_eq!(err.name, "EntryExists (FileSystemError)");
            assert_eq!(fs::read(&upper).unwrap(), b"keep-me");
        }
    }

    #[test]
    fn delete_non_recursive_and_recursive_with_link_inside() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();

        // Carpeta no vacía sin recursive debe fallar
        let dir = tmp.path().join("nonempty");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("child.txt"), b"x").unwrap();

        let err = ch
            .call(
                "delete",
                Value::Array(vec![
                    uri_for(&dir),
                    Value::Json(json!({ "recursive": false, "useTrash": false, "atomic": false })),
                ]),
            )
            .unwrap_err();
        assert_eq!(err.name, "Unknown (FileSystemError)");
        assert!(dir.exists());

        // Carpeta externa con archivo precioso que NO debe borrarse
        let external = tmp.path().join("external_target");
        fs::create_dir(&external).unwrap();
        let precious = external.join("precious.txt");
        fs::write(&precious, b"do not delete").unwrap();

        // Carpeta a borrar recursivamente con un enlace simbólico hacia external_target
        let to_delete = tmp.path().join("to_delete");
        fs::create_dir(&to_delete).unwrap();
        fs::write(to_delete.join("normal.txt"), b"bye").unwrap();

        let link_path = to_delete.join("link_to_external");
        let link_created = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&external, &link_path).is_ok()
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_dir(&external, &link_path).is_ok()
            }
        };

        if link_created {
            // Verificar que stat reporta Directory | SymbolicLink (2 | 64 = 66)
            let st = ch
                .call("stat", Value::Array(vec![uri_for(&link_path)]))
                .unwrap();
            if let Value::Json(JsonValue::Object(obj)) = st {
                assert_eq!(obj["type"], json!(FILE_TYPE_DIRECTORY | FILE_TYPE_SYMBOLIC_LINK));
            }
        }

        // Borrado recursivo
        ch.call(
            "delete",
            Value::Array(vec![
                uri_for(&to_delete),
                Value::Json(json!({ "recursive": true, "useTrash": false, "atomic": false })),
            ]),
        )
        .unwrap();

        assert!(!to_delete.exists());
        // El destino del enlace debe seguir completamente intacto
        assert!(external.exists());
        assert_eq!(fs::read(&precious).unwrap(), b"do not delete");
    }

    #[test]
    fn read_file_stream_chunks_end_errors_and_cancel() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();

        // Archivo de 600 KiB -> 3 chunks (256 KiB + 256 KiB + 88 KiB) + "end"
        let big_size = 600 * 1024;
        let payload: Vec<u8> = (0..big_size).map(|i| (i % 251) as u8).collect();
        let f = tmp.path().join("big.bin");
        fs::write(&f, &payload).unwrap();

        let (tx, rx) = mpsc::channel::<Value>();
        let sink: EventSink = Arc::new(move |val| tx.send(val).is_ok());
        let _sub = ch
            .listen(
                "readFileStream",
                Value::Array(vec![uri_for(&f), Value::Json(json!({}))]),
                sink,
            )
            .unwrap();

        let mut received = Vec::new();
        let mut chunk_sizes = Vec::new();
        let mut got_end = false;
        while let Ok(val) = rx.recv_timeout(Duration::from_secs(5)) {
            match val {
                Value::VsBuffer(b) => {
                    chunk_sizes.push(b.len());
                    received.extend_from_slice(&b);
                }
                Value::String(s) if s == "end" => {
                    got_end = true;
                    break;
                }
                other => panic!("unexpected stream event: {other:?}"),
            }
        }
        assert!(got_end);
        assert_eq!(chunk_sizes, vec![256 * 1024, 256 * 1024, 88 * 1024]);
        assert_eq!(received, payload);

        // Error en archivo inexistente -> objeto Json {name, message, code}
        let (tx2, rx2) = mpsc::channel::<Value>();
        let sink2: EventSink = Arc::new(move |val| tx2.send(val).is_ok());
        let _sub2 = ch
            .listen(
                "readFileStream",
                Value::Array(vec![uri_for(&tmp.path().join("no_such.bin")), Value::Json(json!({}))]),
                sink2,
            )
            .unwrap();

        let ev = rx2.recv_timeout(Duration::from_secs(5)).unwrap();
        let Value::Json(JsonValue::Object(err_obj)) = ev else {
            panic!("expected error json, got {ev:?}");
        };
        assert_eq!(err_obj["code"], json!("EntryNotFound"));
        assert_eq!(err_obj["name"], json!("EntryNotFound (FileSystemError)"));

        // Error por límite de tamaño -> EntryTooLarge
        let (tx3, rx3) = mpsc::channel::<Value>();
        let sink3: EventSink = Arc::new(move |val| tx3.send(val).is_ok());
        let _sub3 = ch
            .listen(
                "readFileStream",
                Value::Array(vec![
                    uri_for(&f),
                    Value::Json(json!({ "limits": { "size": 1024 } })),
                ]),
                sink3,
            )
            .unwrap();
        let ev3 = rx3.recv_timeout(Duration::from_secs(5)).unwrap();
        let Value::Json(JsonValue::Object(err_obj3)) = ev3 else {
            panic!("expected EntryTooLarge json, got {ev3:?}");
        };
        assert_eq!(err_obj3["code"], json!("EntryTooLarge"));

        // Parar cuando sink devuelve false
        let count = Arc::new(AtomicI32::new(0));
        let count_c = Arc::clone(&count);
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let sink4: EventSink = Arc::new(move |_val| {
            let prev = count_c.fetch_add(1, Ordering::SeqCst);
            if prev == 0 {
                let _ = done_tx.send(());
            }
            false
        });
        let _sub4 = ch
            .listen(
                "readFileStream",
                Value::Array(vec![uri_for(&f), Value::Json(json!({}))]),
                sink4,
            )
            .unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn watch_unwatch_excludes_recursive_and_cleanup() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();

        let watched = tmp.path().join("workspace");
        let sub_dir = watched.join("sub");
        let ignored_dir = watched.join("ignored");
        let plain_ignored = watched.join("node_modules");
        fs::create_dir_all(&sub_dir).unwrap();
        fs::create_dir_all(&ignored_dir).unwrap();
        fs::create_dir_all(&plain_ignored).unwrap();

        let (tx, rx) = mpsc::channel::<Vec<(i32, String)>>();
        let sink: EventSink = Arc::new(move |val| {
            if let Value::Json(JsonValue::Array(arr)) = val {
                let parsed: Vec<(i32, String)> = arr
                    .into_iter()
                    .filter_map(|item| {
                        let ty = item.get("type")?.as_i64()? as i32;
                        let res = item.get("resource")?;
                        assert_eq!(res.get("scheme")?.as_str()?, "file");
                        let p = res.get("path")?.as_str()?.to_string();
                        Some((ty, p))
                    })
                    .collect();
                return tx.send(parsed).is_ok();
            }
            true
        });

        let session_id = "sess-1".to_string();
        let sub = ch
            .listen(
                "fileChange",
                Value::Array(vec![Value::String(session_id.clone())]),
                sink,
            )
            .unwrap();

        // Watch recursivo con excludes ("**/ignored/**" y nombre simple "node_modules")
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-1".to_string()),
                remote_uri_for(&watched),
                Value::Json(json!({
                    "recursive": true,
                    "excludes": ["**/ignored/**", "node_modules"]
                })),
            ]),
        )
        .unwrap();

        // Dar tiempo breve para que el watcher del SO esté activo
        thread::sleep(Duration::from_millis(100));

        // Escribir archivos excluidos y uno permitido
        fs::write(ignored_dir.join("skip1.txt"), b"skip").unwrap();
        fs::write(plain_ignored.join("skip2.txt"), b"skip").unwrap();
        let target_file = sub_dir.join("seen.txt");
        fs::write(&target_file, b"hello").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_target = false;
        let mut saw_excluded = false;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (_ty, p) in batch {
                        let pl = p.to_lowercase();
                        if pl.ends_with("/sub/seen.txt") {
                            saw_target = true;
                        }
                        if pl.contains("skip1.txt") || pl.contains("skip2.txt") {
                            saw_excluded = true;
                        }
                    }
                    if saw_target {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_target, "expected fileChange for sub/seen.txt");
        assert!(!saw_excluded, "excluded files must not be emitted");

        // unwatch detiene los eventos de req-1
        ch.call(
            "unwatch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-1".to_string()),
            ]),
        )
        .unwrap();

        // Soltar la suscripción libera la sesión completa
        drop(sub);
        assert!(ch.sessions.lock().unwrap().is_empty());
    }

    #[test]
    fn glob_exclude_rules() {
        assert!(is_excluded(
            "ignored/a.txt",
            "/w/ignored/a.txt",
            &["**/ignored/**".to_string()]
        ));
        assert!(is_excluded(
            "x/y/ignored/z/a.txt",
            "/w/x/y/ignored/z/a.txt",
            &["**/ignored/**".to_string()]
        ));
        assert!(is_excluded(
            "a/node_modules/pkg/index.js",
            "/w/a/node_modules/pkg/index.js",
            &["node_modules".to_string()]
        ));
        assert!(!is_excluded(
            "a/not_ignored/file.txt",
            "/w/a/not_ignored/file.txt",
            &["**/ignored/**".to_string(), "node_modules".to_string()]
        ));
    }

    fn watch_sink_with_cid() -> (EventSink, mpsc::Receiver<Vec<(i32, String, Option<i64>)>>) {
        let (tx, rx) = mpsc::channel::<Vec<(i32, String, Option<i64>)>>();
        let sink: EventSink = Arc::new(move |val| {
            if let Value::Json(JsonValue::Array(arr)) = val {
                let parsed: Vec<(i32, String, Option<i64>)> = arr
                    .into_iter()
                    .filter_map(|item| {
                        let ty = item.get("type")?.as_i64()? as i32;
                        let p = item.get("resource")?.get("path")?.as_str()?.to_string();
                        let cid = item.get("cId").and_then(|v| v.as_i64());
                        Some((ty, p, cid))
                    })
                    .collect();
                return tx.send(parsed).is_ok();
            }
            true
        });
        (sink, rx)
    }

    #[test]
    fn watch_requests_of_a_session_share_one_lane() {
        let ch = FsChannel::new();
        let arg = |session: &str| Value::Array(vec![Value::String(session.into()), Value::String("r".into())]);
        let lane = ch.lane("watch", &arg("a"));
        assert!(lane.is_some());
        assert_eq!(lane, ch.lane("unwatch", &arg("a")));
        assert_ne!(lane, ch.lane("watch", &arg("b")));
        assert_eq!(ch.lane("stat", &arg("a")), None);
    }

    #[test]
    fn watch_single_root_for_recursive_and_500_subfolders() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let root = tmp.path().join("ws");
        fs::create_dir(&root).unwrap();

        let mut subs = Vec::with_capacity(500);
        for i in 0..500 {
            let sub_dir = root.join(format!("sub_{i:03}"));
            fs::create_dir(&sub_dir).unwrap();
            subs.push(sub_dir);
        }

        let (sink, rx) = watch_sink_with_cid();
        let session_id = "sess-500".to_string();
        let _sub = ch
            .listen(
                "fileChange",
                Value::Array(vec![Value::String(session_id.clone())]),
                sink,
            )
            .unwrap();

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-rec".to_string()),
                uri_for(&root),
                Value::Json(json!({ "recursive": true, "correlationId": 1000 })),
            ]),
        )
        .unwrap();

        for (i, sub_dir) in subs.iter().enumerate() {
            ch.call(
                "watch",
                Value::Array(vec![
                    Value::String(session_id.clone()),
                    Value::String(format!("req-{i}")),
                    uri_for(sub_dir),
                    Value::Json(json!({ "recursive": false, "correlationId": i as i64 })),
                ]),
            )
            .unwrap();
        }
        assert_eq!(ch.session_root_count(&session_id), 1);

        thread::sleep(Duration::from_millis(100));
        fs::write(subs[42].join("one.txt"), b"hi").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_small = false;
        let mut saw_rec = false;
        while Instant::now() < deadline && !(saw_small && saw_rec) {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (ty, p, cid) in batch {
                        if p.to_lowercase().ends_with("/sub_042/one.txt") && ty == FILE_CHANGE_ADDED {
                            if cid == Some(42) {
                                saw_small = true;
                            } else if cid == Some(1000) {
                                saw_rec = true;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_small, "expected event for sub_042 cId");
        assert!(saw_rec, "expected event for recursive cId");

        // Quitar la recursiva mantiene la raiz activa para las 500 pequenas.
        ch.call(
            "unwatch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-rec".to_string()),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 1);

        fs::write(subs[123].join("two.txt"), b"ok").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_after = false;
        let mut saw_removed_rec = false;
        while Instant::now() < deadline && !saw_after {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (_ty, p, cid) in batch {
                        if p.to_lowercase().ends_with("/sub_123/two.txt") {
                            if cid == Some(123) {
                                saw_after = true;
                            } else if cid == Some(1000) {
                                saw_removed_rec = true;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_after, "expected event for sub_123 after unwatching recursive");
        assert!(!saw_removed_rec, "unwatched recursive request must not emit");

        for i in 0..500 {
            ch.call(
                "unwatch",
                Value::Array(vec![
                    Value::String(session_id.clone()),
                    Value::String(format!("req-{i}")),
                ]),
            )
            .unwrap();
        }
        assert_eq!(ch.session_root_count(&session_id), 0);
    }

    #[test]
    fn watch_prefix_respects_directory_boundary() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let dir_a = tmp.path().join("a");
        let dir_ab = tmp.path().join("ab");
        fs::create_dir(&dir_a).unwrap();
        fs::create_dir(&dir_ab).unwrap();

        let (sink, rx) = watch_sink_with_cid();
        let session_id = "sess-boundary".to_string();
        let _sub = ch
            .listen(
                "fileChange",
                Value::Array(vec![Value::String(session_id.clone())]),
                sink,
            )
            .unwrap();

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-a".to_string()),
                uri_for(&dir_a),
                Value::Json(json!({ "recursive": true, "correlationId": 1 })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-ab".to_string()),
                uri_for(&dir_ab),
                Value::Json(json!({ "recursive": false, "correlationId": 2 })),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 2);

        thread::sleep(Duration::from_millis(100));
        fs::write(dir_ab.join("file.txt"), b"x").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_ab = false;
        let mut saw_a = false;
        while Instant::now() < deadline && !saw_ab {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (_ty, p, cid) in batch {
                        if p.to_lowercase().ends_with("/ab/file.txt") {
                            if cid == Some(2) {
                                saw_ab = true;
                            } else if cid == Some(1) {
                                saw_a = true;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_ab, "expected event for ab/file.txt");
        assert!(!saw_a, "dir_a must not match dir_ab");

        ch.call(
            "unwatch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-a".to_string()),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 1);
        ch.call(
            "unwatch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-ab".to_string()),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 0);
    }

    #[test]
    fn watch_recursive_excludes_do_not_hide_nested_sub() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let root = tmp.path().join("ws");
        let ignored = root.join("node_modules");
        fs::create_dir_all(&ignored).unwrap();

        let (sink, rx) = watch_sink_with_cid();
        let session_id = "sess-excl".to_string();
        let _sub = ch
            .listen(
                "fileChange",
                Value::Array(vec![Value::String(session_id.clone())]),
                sink,
            )
            .unwrap();

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-rec".to_string()),
                uri_for(&root),
                Value::Json(json!({
                    "recursive": true,
                    "excludes": ["node_modules"],
                    "correlationId": 1
                })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-small".to_string()),
                uri_for(&ignored),
                Value::Json(json!({ "recursive": false, "correlationId": 2 })),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 1);

        thread::sleep(Duration::from_millis(100));
        fs::write(ignored.join("pkg.js"), b"module").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_small = false;
        let mut saw_rec = false;
        while Instant::now() < deadline && !saw_small {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (_ty, p, cid) in batch {
                        if p.to_lowercase().ends_with("/node_modules/pkg.js") {
                            if cid == Some(2) {
                                saw_small = true;
                            } else if cid == Some(1) {
                                saw_rec = true;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_small, "expected event for nested request inside excluded folder");
        assert!(!saw_rec, "recursive excludes must still filter recursive request");
    }

    #[test]
    fn watch_small_before_large_absorbs_without_loss_or_false_types() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let root = tmp.path().join("ws");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();

        let (sink, rx) = watch_sink_with_cid();
        let session_id = "sess-order".to_string();
        let _sub = ch
            .listen(
                "fileChange",
                Value::Array(vec![Value::String(session_id.clone())]),
                sink,
            )
            .unwrap();

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-small".to_string()),
                uri_for(&sub),
                Value::Json(json!({ "recursive": false, "correlationId": 1 })),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 1);

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-big".to_string()),
                uri_for(&root),
                Value::Json(json!({ "recursive": true, "correlationId": 2 })),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 1);

        thread::sleep(Duration::from_millis(100));

        // Crear y borrar rapido en sub no debe producir un DELETED falso por raices duplicadas.
        let transient = sub.join("transient.txt");
        fs::write(&transient, b"tmp").unwrap();
        fs::remove_file(&transient).unwrap();

        let target = sub.join("kept.txt");
        fs::write(&target, b"hello").unwrap();

        let mut saw_transient_added = false;
        let mut saw_transient_deleted_without_add = false;
        let mut saw_small_add = false;
        let mut saw_big_add = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !(saw_small_add && saw_big_add) {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (ty, p, cid) in batch {
                        let pl = p.to_lowercase();
                        if pl.ends_with("/sub/transient.txt") {
                            if ty == FILE_CHANGE_ADDED {
                                saw_transient_added = true;
                            } else if ty == FILE_CHANGE_DELETED && !saw_transient_added {
                                saw_transient_deleted_without_add = true;
                            }
                        }
                        if pl.ends_with("/sub/kept.txt") && ty == FILE_CHANGE_ADDED {
                            if cid == Some(1) {
                                saw_small_add = true;
                            } else if cid == Some(2) {
                                saw_big_add = true;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(
            !saw_transient_deleted_without_add,
            "unexpected false DELETED from duplicate roots"
        );
        assert!(saw_small_add && saw_big_add, "expected ADDED for both requests");

        fs::remove_file(&target).unwrap();
        let mut saw_small_del = false;
        let mut saw_big_del = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !(saw_small_del && saw_big_del) {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(batch) => {
                    for (ty, p, cid) in batch {
                        if p.to_lowercase().ends_with("/sub/kept.txt") && ty == FILE_CHANGE_DELETED {
                            if cid == Some(1) {
                                saw_small_del = true;
                            } else if cid == Some(2) {
                                saw_big_del = true;
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_small_del && saw_big_del, "expected DELETED for both requests");

        ch.call(
            "unwatch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-big".to_string()),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 1);
        ch.call(
            "unwatch",
            Value::Array(vec![
                Value::String(session_id.clone()),
                Value::String("req-small".to_string()),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count(&session_id), 0);
    }

    fn watch_req(ch: &FsChannel, sess: &str, req: &str, path: &Path, recursive: bool) {
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String(sess.to_string()),
                Value::String(req.to_string()),
                uri_for(path),
                Value::Json(json!({ "recursive": recursive })),
            ]),
        )
        .unwrap();
    }

    fn collect_for(
        rx: &mpsc::Receiver<Vec<(i32, String, Option<i64>)>>,
        suffix: &str,
        total: Duration,
        stop_at: Option<i32>,
    ) -> Vec<i32> {
        let deadline = Instant::now() + total;
        let mut types = Vec::new();
        while Instant::now() < deadline {
            if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                types.extend(
                    batch
                        .into_iter()
                        .filter(|(_, p, _)| p.to_lowercase().ends_with(suffix))
                        .map(|(ty, _, _)| ty),
                );
            }
            if stop_at.is_some_and(|ty| types.contains(&ty)) {
                break;
            }
        }
        types
    }

    #[test]
    fn watch_recreated_root_is_attached_again() {
        for recursive in [true, false] {
            let tmp = TempDir::new().unwrap();
            let ch = FsChannel::new();
            let root = tmp.path().join("ws");
            fs::create_dir(&root).unwrap();
            let (sink, rx) = watch_sink_with_cid();
            let _sub = ch
                .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
                .unwrap();
            watch_req(&ch, "s", "a", &root, recursive);

            fs::remove_dir_all(&root).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while fs::create_dir(&root).is_err() {
                assert!(Instant::now() < deadline, "could not recreate the folder");
                thread::sleep(Duration::from_millis(50));
            }
            thread::sleep(Duration::from_millis(200));
            watch_req(&ch, "s", "b", &root, recursive);
            assert_eq!(ch.session_root_count("s"), 1);

            fs::write(root.join("new.txt"), b"x").unwrap();
            let types = collect_for(&rx, "/ws/new.txt", Duration::from_secs(5), Some(FILE_CHANGE_ADDED));
            assert!(types.contains(&FILE_CHANGE_ADDED), "recursive={recursive}: {types:?}");
        }
    }

    #[test]
    fn watch_overlapping_requests_do_not_invent_changes() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let root = tmp.path().join("ws");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let (sink, rx) = watch_sink_with_cid();
        let _sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();
        watch_req(&ch, "s", "a", &root, true);
        watch_req(&ch, "s", "b", &sub, false);
        thread::sleep(Duration::from_millis(100));

        let file = sub.join("brief.txt");
        fs::write(&file, b"x").unwrap();
        fs::remove_file(&file).unwrap();
        let types = collect_for(&rx, "/sub/brief.txt", Duration::from_secs(1), None);
        let added = types.iter().filter(|t| **t == FILE_CHANGE_ADDED).count();
        let deleted = types.iter().filter(|t| **t == FILE_CHANGE_DELETED).count();
        assert!(deleted <= added, "false DELETED: {types:?}");
    }

    #[test]
    fn watch_file_shares_the_root_of_its_folder() {
        for file_first in [true, false] {
            let tmp = TempDir::new().unwrap();
            let ch = FsChannel::new();
            let dir = tmp.path().join("ws");
            fs::create_dir(&dir).unwrap();
            let file = dir.join("config.json");
            fs::write(&file, b"1").unwrap();
            let (sink, rx) = watch_sink_with_cid();
            let _sub = ch
                .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
                .unwrap();
            if file_first {
                watch_req(&ch, "s", "file", &file, false);
                watch_req(&ch, "s", "dir", &dir, false);
            } else {
                watch_req(&ch, "s", "dir", &dir, false);
                watch_req(&ch, "s", "file", &file, false);
            }
            assert_eq!(ch.session_root_count("s"), 1);

            // Sin la carpeta, el archivo se sigue vigilando y sus vecinos no.
            let unwatch = |req: &str| {
                ch.call(
                    "unwatch",
                    Value::Array(vec![Value::String("s".into()), Value::String(req.into())]),
                )
                .unwrap();
            };
            unwatch("dir");
            assert_eq!(ch.session_root_count("s"), 1);
            thread::sleep(Duration::from_millis(100));
            fs::write(dir.join("other.json"), b"x").unwrap();
            fs::write(&file, b"22").unwrap();
            let types = collect_for(&rx, ".json", Duration::from_secs(1), None);
            assert!(types.contains(&FILE_CHANGE_UPDATED), "{types:?}");
            assert!(!types.contains(&FILE_CHANGE_ADDED), "neighbour reported: {types:?}");
            unwatch("file");
            assert_eq!(ch.session_root_count("s"), 0);
        }
    }

    #[test]
    fn watch_same_folder_can_become_recursive() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let dir = tmp.path().join("ws");
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let (sink, rx) = watch_sink_with_cid();
        let _sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("a".into()),
                uri_for(&dir),
                Value::Json(json!({ "recursive": false, "correlationId": 1 })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("b".into()),
                uri_for(&dir),
                Value::Json(json!({ "recursive": true, "correlationId": 2 })),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count("s"), 1);
        thread::sleep(Duration::from_millis(100));
        fs::write(sub.join("deep.txt"), b"x").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_b = false;
        let mut saw_a = false;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(150)) {
                Ok(batch) => {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_ADDED && p.to_lowercase().ends_with("/sub/deep.txt") {
                            if cid == Some(2) {
                                saw_b = true;
                            } else if cid == Some(1) {
                                saw_a = true;
                            }
                        }
                    }
                    if saw_b {
                        thread::sleep(Duration::from_millis(120));
                        while let Ok(extra) = rx.try_recv() {
                            for (ty, p, cid) in extra {
                                if ty == FILE_CHANGE_ADDED
                                    && p.to_lowercase().ends_with("/sub/deep.txt")
                                    && cid == Some(1)
                                {
                                    saw_a = true;
                                }
                            }
                        }
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_b, "expected recursive request b to emit");
        assert!(!saw_a, "non-recursive request a must not emit deep child");

        for req in ["a", "b"] {
            ch.call(
                "unwatch",
                Value::Array(vec![Value::String("s".into()), Value::String(req.into())]),
            )
            .unwrap();
        }
        assert_eq!(ch.session_root_count("s"), 0);
    }

    #[test]
    fn watch_file_with_recursive_true_ignores_descendants_if_replaced_by_dir() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let dir = tmp.path().join("ws");
        fs::create_dir(&dir).unwrap();
        let item = dir.join("item");
        fs::write(&item, b"file").unwrap();

        let (sink, rx) = watch_sink_with_cid();
        let _sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-file".into()),
                uri_for(&item),
                Value::Json(json!({ "recursive": true, "correlationId": 1 })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-dir".into()),
                uri_for(&dir),
                Value::Json(json!({ "recursive": true, "correlationId": 2 })),
            ]),
        )
        .unwrap();

        thread::sleep(Duration::from_millis(100));
        fs::remove_file(&item).unwrap();
        fs::create_dir(&item).unwrap();
        fs::write(item.join("child.txt"), b"x").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_dir = false;
        let mut saw_file_req = false;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(150)) {
                Ok(batch) => {
                    for (_ty, p, cid) in batch {
                        if p.to_lowercase().ends_with("/item/child.txt") {
                            if cid == Some(2) {
                                saw_dir = true;
                            } else if cid == Some(1) {
                                saw_file_req = true;
                            }
                        }
                    }
                    if saw_dir {
                        thread::sleep(Duration::from_millis(120));
                        while let Ok(extra) = rx.try_recv() {
                            for (_ty, p, cid) in extra {
                                if p.to_lowercase().ends_with("/item/child.txt") && cid == Some(1) {
                                    saw_file_req = true;
                                }
                            }
                        }
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_dir, "expected dir watch to report item/child.txt");
        assert!(!saw_file_req, "file watch must not report item/child.txt");
    }

    #[test]
    fn watch_missing_path_emits_added_and_watches_later() {
        // Carpeta inexistente recursiva y no recursiva
        for recursive in [true, false] {
            let tmp = TempDir::new().unwrap();
            let ch = FsChannel::new();
            let dir = tmp.path().join("future_dir");
            let (sink, rx) = watch_sink_with_cid();
            let _sub = ch
                .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
                .unwrap();

            ch.call(
                "watch",
                Value::Array(vec![
                    Value::String("s".into()),
                    Value::String("req-dir".into()),
                    uri_for(&dir),
                    Value::Json(json!({ "recursive": recursive, "correlationId": 11 })),
                ]),
            )
            .unwrap();
            assert_eq!(ch.session_waiting_count("s"), 1);
            assert_eq!(ch.session_root_count("s"), 0);

            fs::create_dir(&dir).unwrap();
            let mut saw_dir_added = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !saw_dir_added {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_ADDED
                            && p.to_lowercase().ends_with("/future_dir")
                            && cid == Some(11)
                        {
                            saw_dir_added = true;
                        }
                    }
                }
            }
            assert!(saw_dir_added, "recursive={recursive}: expected ADDED for created dir");
            assert_eq!(ch.session_waiting_count("s"), 0);
            assert_eq!(ch.session_root_count("s"), 1);

            thread::sleep(Duration::from_millis(50));
            let target = if recursive {
                let sub = dir.join("nested");
                fs::create_dir(&sub).unwrap();
                sub.join("inside.txt")
            } else {
                dir.join("inside.txt")
            };
            fs::write(&target, b"hello").unwrap();

            let mut saw_inside = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !saw_inside {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_ADDED
                            && p.to_lowercase().ends_with("/inside.txt")
                            && cid == Some(11)
                        {
                            saw_inside = true;
                        }
                    }
                }
            }
            assert!(saw_inside, "recursive={recursive}: expected ADDED for inside.txt");

            ch.call(
                "unwatch",
                Value::Array(vec![Value::String("s".into()), Value::String("req-dir".into())]),
            )
            .unwrap();
            assert_eq!(ch.session_root_count("s"), 0);
            assert_eq!(ch.session_waiting_count("s"), 0);
        }

        // Archivo inexistente
        {
            let tmp = TempDir::new().unwrap();
            let ch = FsChannel::new();
            let file = tmp.path().join("future.txt");
            let (sink, rx) = watch_sink_with_cid();
            let _sub = ch
                .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
                .unwrap();

            ch.call(
                "watch",
                Value::Array(vec![
                    Value::String("s".into()),
                    Value::String("req-file".into()),
                    uri_for(&file),
                    Value::Json(json!({ "recursive": false, "correlationId": 12 })),
                ]),
            )
            .unwrap();
            assert_eq!(ch.session_waiting_count("s"), 1);

            fs::write(&file, b"v1").unwrap();
            let mut saw_added = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !saw_added {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_ADDED
                            && p.to_lowercase().ends_with("/future.txt")
                            && cid == Some(12)
                        {
                            saw_added = true;
                        }
                    }
                }
            }
            assert!(saw_added, "expected ADDED for created file");

            thread::sleep(Duration::from_millis(50));
            fs::write(&file, b"v2").unwrap();
            let mut saw_updated = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !saw_updated {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_UPDATED
                            && p.to_lowercase().ends_with("/future.txt")
                            && cid == Some(12)
                        {
                            saw_updated = true;
                        }
                    }
                }
            }
            assert!(saw_updated, "expected UPDATED after file creation");
        }

        // Ruta inexistente ya cubierta por raiz recursiva no repite ADDED
        {
            let tmp = TempDir::new().unwrap();
            let ch = FsChannel::new();
            let root = tmp.path().join("ws");
            fs::create_dir(&root).unwrap();
            let later = root.join("later");
            let (sink, rx) = watch_sink_with_cid();
            let _sub = ch
                .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
                .unwrap();

            watch_req(&ch, "s", "req-root", &root, true);
            watch_req(&ch, "s", "req-later", &later, false);
            assert_eq!(ch.session_waiting_count("s"), 1);

            thread::sleep(Duration::from_millis(100));
            fs::create_dir(&later).unwrap();

            let mut added_count = 0usize;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(150)) {
                    for (ty, p, _cid) in batch {
                        if ty == FILE_CHANGE_ADDED && p.to_lowercase().ends_with("/later") {
                            added_count += 1;
                        }
                    }
                    if added_count > 0 {
                        thread::sleep(Duration::from_millis(200));
                        while let Ok(extra) = rx.try_recv() {
                            for (ty, p, _cid) in extra {
                                if ty == FILE_CHANGE_ADDED && p.to_lowercase().ends_with("/later") {
                                    added_count += 1;
                                }
                            }
                        }
                        break;
                    }
                }
            }
            assert_eq!(added_count, 1, "expected single ADDED when covered by recursive root");
            let wait_promote = Instant::now() + Duration::from_secs(2);
            while ch.session_waiting_count("s") > 0 && Instant::now() < wait_promote {
                thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(ch.session_waiting_count("s"), 0);
            assert_eq!(ch.session_root_count("s"), 1);
        }
    }

    #[test]
    fn watch_deleted_root_emits_single_deleted_and_recovers_without_rewatch() {
        for recursive in [true, false] {
            let tmp = TempDir::new().unwrap();
            let ch = FsChannel::new();
            let root = tmp.path().join("ws");
            fs::create_dir(&root).unwrap();
            let (sink, rx) = watch_sink_with_cid();
            let _sub = ch
                .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
                .unwrap();
            ch.call(
                "watch",
                Value::Array(vec![
                    Value::String("s".into()),
                    Value::String("req-1".into()),
                    uri_for(&root),
                    Value::Json(json!({ "recursive": recursive, "correlationId": 7 })),
                ]),
            )
            .unwrap();
            thread::sleep(Duration::from_millis(100));

            fs::remove_dir_all(&root).unwrap();
            let mut deleted_count = 0usize;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(150)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_DELETED
                            && p.to_lowercase().ends_with("/ws")
                            && cid == Some(7)
                        {
                            deleted_count += 1;
                        }
                    }
                    if deleted_count > 0 {
                        thread::sleep(Duration::from_millis(200));
                        while let Ok(extra) = rx.try_recv() {
                            for (ty, p, cid) in extra {
                                if ty == FILE_CHANGE_DELETED
                                    && p.to_lowercase().ends_with("/ws")
                                    && cid == Some(7)
                                {
                                    deleted_count += 1;
                                }
                            }
                        }
                        break;
                    }
                }
            }
            assert_eq!(deleted_count, 1, "recursive={recursive}: expected single DELETED");

            let deadline = Instant::now() + Duration::from_secs(2);
            while (ch.session_root_count("s") > 0 || ch.session_waiting_count("s") == 0)
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(ch.session_root_count("s"), 0);
            assert_eq!(ch.session_waiting_count("s"), 1);

            // Recrear sin volver a llamar a watch.
            let recreate_deadline = Instant::now() + Duration::from_secs(5);
            while fs::create_dir(&root).is_err() {
                assert!(
                    Instant::now() < recreate_deadline,
                    "recursive={recursive}: could not recreate folder"
                );
                thread::sleep(Duration::from_millis(50));
            }
            let mut saw_added = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !saw_added {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_ADDED
                            && p.to_lowercase().ends_with("/ws")
                            && cid == Some(7)
                        {
                            saw_added = true;
                        }
                    }
                }
            }
            assert!(saw_added, "recursive={recursive}: expected ADDED on recreation");

            thread::sleep(Duration::from_millis(50));
            fs::write(root.join("after.txt"), b"ok").unwrap();
            let mut saw_child = false;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && !saw_child {
                if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
                    for (ty, p, cid) in batch {
                        if ty == FILE_CHANGE_ADDED
                            && p.to_lowercase().ends_with("/ws/after.txt")
                            && cid == Some(7)
                        {
                            saw_child = true;
                        }
                    }
                }
            }
            assert!(saw_child, "recursive={recursive}: expected events after recreation");

            ch.call(
                "unwatch",
                Value::Array(vec![Value::String("s".into()), Value::String("req-1".into())]),
            )
            .unwrap();
            assert_eq!(ch.session_root_count("s"), 0);
            assert_eq!(ch.session_waiting_count("s"), 0);
        }
    }

    #[test]
    fn watch_unwatch_waiting_request_emits_nothing_and_zeroes_counts() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let missing = tmp.path().join("missing_dir");
        let (sink, rx) = watch_sink_with_cid();
        let _sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();

        watch_req(&ch, "s", "req-wait", &missing, true);
        assert_eq!(ch.session_waiting_count("s"), 1);
        assert_eq!(ch.session_root_count("s"), 0);

        ch.call(
            "unwatch",
            Value::Array(vec![Value::String("s".into()), Value::String("req-wait".into())]),
        )
        .unwrap();
        assert_eq!(ch.session_waiting_count("s"), 0);
        assert_eq!(ch.session_root_count("s"), 0);

        fs::create_dir(&missing).unwrap();
        fs::write(missing.join("child.txt"), b"x").unwrap();
        thread::sleep(Duration::from_millis(250));

        assert!(rx.try_iter().next().is_none(), "unwatched waiting request must not emit");
        assert_eq!(ch.session_waiting_count("s"), 0);
        assert_eq!(ch.session_root_count("s"), 0);
    }

    #[test]
    fn watch_replacing_req_id_stops_events_for_previous_path() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let dir_a = tmp.path().join("dir_a");
        let dir_b = tmp.path().join("dir_b");
        let dir_c = tmp.path().join("dir_c_missing");
        fs::create_dir(&dir_a).unwrap();
        fs::create_dir(&dir_b).unwrap();

        let (sink, rx) = watch_sink_with_cid();
        let _sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-x".into()),
                uri_for(&dir_a),
                Value::Json(json!({ "recursive": false, "correlationId": 10 })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-x".into()),
                uri_for(&dir_b),
                Value::Json(json!({ "recursive": false, "correlationId": 20 })),
            ]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count("s"), 1);

        thread::sleep(Duration::from_millis(100));
        fs::write(dir_a.join("a.txt"), b"a").unwrap();
        fs::write(dir_b.join("b.txt"), b"b").unwrap();

        let mut saw_b = false;
        let mut saw_a = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(batch) = rx.recv_timeout(Duration::from_millis(150)) {
                for (_ty, p, cid) in batch {
                    let pl = p.to_lowercase();
                    if pl.ends_with("/dir_b/b.txt") && cid == Some(20) {
                        saw_b = true;
                    }
                    if pl.contains("dir_a") || cid == Some(10) {
                        saw_a = true;
                    }
                }
                if saw_b {
                    thread::sleep(Duration::from_millis(150));
                    while let Ok(extra) = rx.try_recv() {
                        for (_ty, p, cid) in extra {
                            if p.to_lowercase().contains("dir_a") || cid == Some(10) {
                                saw_a = true;
                            }
                        }
                    }
                    break;
                }
            }
        }
        assert!(saw_b, "expected event for dir_b");
        assert!(!saw_a, "replaced dir_a must stop emitting");

        // Reemplazar activa por inexistente y luego inexistente por activa
        watch_req(&ch, "s", "req-x", &dir_c, false);
        assert_eq!(ch.session_root_count("s"), 0);
        assert_eq!(ch.session_waiting_count("s"), 1);

        watch_req(&ch, "s", "req-x", &dir_a, false);
        assert_eq!(ch.session_root_count("s"), 1);
        assert_eq!(ch.session_waiting_count("s"), 0);

        ch.call(
            "unwatch",
            Value::Array(vec![Value::String("s".into()), Value::String("req-x".into())]),
        )
        .unwrap();
        assert_eq!(ch.session_root_count("s"), 0);
    }

    #[test]
    fn watch_need_rescan_emits_bounded_updated_and_coalesces_burst() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let dir = tmp.path().join("ws");
        let ignored = dir.join("ignored");
        let other = tmp.path().join("other");
        fs::create_dir_all(&ignored).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(ignored.join("skip.txt"), b"x").unwrap();
        for i in 0..205 {
            fs::write(dir.join(format!("kept_{i:03}.txt")), b"x").unwrap();
        }

        let (sink, rx) = watch_sink_with_cid();
        let _sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();

        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-dir".into()),
                uri_for(&dir),
                Value::Json(json!({
                    "recursive": false,
                    "excludes": ["ignored"],
                    "correlationId": 100
                })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-file".into()),
                uri_for(&dir.join("kept_000.txt")),
                Value::Json(json!({ "recursive": false, "correlationId": 200 })),
            ]),
        )
        .unwrap();
        ch.call(
            "watch",
            Value::Array(vec![
                Value::String("s".into()),
                Value::String("req-add-only".into()),
                uri_for(&dir),
                Value::Json(json!({
                    "recursive": false,
                    "filter": FILE_CHANGE_FILTER_ADDED,
                    "correlationId": 300
                })),
            ]),
        )
        .unwrap();

        let sess = ch.session("s").unwrap();
        for _ in 0..5 {
            sess.handle_notify_event(Ok(
                Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)
            ));
        }

        let mut dir_events = Vec::new();
        let mut file_events = Vec::new();
        let mut add_only_events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(batch) = rx.recv_timeout(Duration::from_millis(150)) {
                for (ty, p, cid) in batch {
                    match cid {
                        Some(100) => dir_events.push((ty, p)),
                        Some(200) => file_events.push((ty, p)),
                        Some(300) => add_only_events.push((ty, p)),
                        _ => {}
                    }
                }
                if sess.rescan_pass_count() >= 1 && !dir_events.is_empty() {
                    thread::sleep(Duration::from_millis(150));
                    while let Ok(extra) = rx.try_recv() {
                        for (ty, p, cid) in extra {
                            match cid {
                                Some(100) => dir_events.push((ty, p)),
                                Some(200) => file_events.push((ty, p)),
                                Some(300) => add_only_events.push((ty, p)),
                                _ => {}
                            }
                        }
                    }
                    break;
                }
            }
        }

        assert_eq!(sess.rescan_pass_count(), 1, "burst of rescans must coalesce into 1 pass");
        assert_eq!(dir_events.len(), RESCAN_MAX_PER_REQUEST);
        assert!(dir_events.iter().all(|(ty, _)| *ty == FILE_CHANGE_UPDATED));
        assert!(dir_events.iter().any(|(_, p)| p.to_lowercase().ends_with("/ws")));
        assert!(!dir_events.iter().any(|(_, p)| p.to_lowercase().contains("ignored")));

        assert_eq!(file_events.len(), 1);
        assert_eq!(file_events[0].0, FILE_CHANGE_UPDATED);
        assert!(file_events[0].1.to_lowercase().ends_with("/ws/kept_000.txt"));
        assert!(add_only_events.is_empty(), "event filter must exclude UPDATED");

        // Rescan con ruta fuera de las vigiladas no emite para dir.
        sess.handle_notify_event(Ok(
            Event::new(EventKind::Other)
                .set_flag(notify::event::Flag::Rescan)
                .add_path(other),
        ));
        thread::sleep(Duration::from_millis(200));
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn watch_session_shutdown_with_waiting_requests_is_fast() {
        let tmp = TempDir::new().unwrap();
        let ch = FsChannel::new();
        let (sink, _rx) = watch_sink_with_cid();
        let sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();

        for i in 0..5 {
            watch_req(&ch, "s", &format!("wait-{i}"), &tmp.path().join(format!("m-{i}")), true);
        }
        assert_eq!(ch.session_waiting_count("s"), 5);

        let start = Instant::now();
        drop(sub);
        assert!(start.elapsed() < Duration::from_millis(500));
        assert!(ch.sessions.lock().unwrap().is_empty());
    }

    #[test]
    fn watch_unwatch_concurrent_threads_no_deadlock_and_zero_counts() {
        let tmp = TempDir::new().unwrap();
        let ch = Arc::new(FsChannel::new());
        let existing_dir = tmp.path().join("existing");
        let existing_file = existing_dir.join("f.txt");
        fs::create_dir(&existing_dir).unwrap();
        fs::write(&existing_file, b"0").unwrap();

        let (sink, _rx) = watch_sink_with_cid();
        let sub = ch
            .listen("fileChange", Value::Array(vec![Value::String("s".into())]), sink)
            .unwrap();

        let mut handles = Vec::new();
        for tid in 0..6 {
            let ch = Arc::clone(&ch);
            let dir = existing_dir.clone();
            let file = existing_file.clone();
            let missing = tmp.path().join(format!("missing_{tid}"));
            handles.push(thread::spawn(move || {
                for step in 0..25 {
                    let req = format!("req-{tid}-{}", step % 3);
                    let target = match step % 3 {
                        0 => &dir,
                        1 => &file,
                        _ => &missing,
                    };
                    let _ = ch.call(
                        "watch",
                        Value::Array(vec![
                            Value::String("s".into()),
                            Value::String(req.clone()),
                            uri_for(target),
                            Value::Json(json!({ "recursive": step % 2 == 0 })),
                        ]),
                    );
                    let _ = ch.call(
                        "watch",
                        Value::Array(vec![
                            Value::String("s".into()),
                            Value::String("shared-req".into()),
                            uri_for(target),
                            Value::Json(json!({ "recursive": false })),
                        ]),
                    );
                    if step % 4 == 0 {
                        let _ = ch.call(
                            "unwatch",
                            Value::Array(vec![Value::String("s".into()), Value::String(req)]),
                        );
                    }
                }
            }));
        }

        if let Some(sess) = ch.session("s") {
            for _ in 0..5 {
                let _ = fs::write(&existing_file, b"1");
                sess.handle_notify_event(Ok(
                    Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)
                ));
                thread::sleep(Duration::from_millis(5));
            }
        }

        for h in handles {
            h.join().unwrap();
        }

        for tid in 0..6 {
            for k in 0..3 {
                ch.call(
                    "unwatch",
                    Value::Array(vec![
                        Value::String("s".into()),
                        Value::String(format!("req-{tid}-{k}")),
                    ]),
                )
                .unwrap();
            }
        }
        ch.call(
            "unwatch",
            Value::Array(vec![Value::String("s".into()), Value::String("shared-req".into())]),
        )
        .unwrap();

        assert_eq!(ch.session_root_count("s"), 0);
        assert_eq!(ch.session_waiting_count("s"), 0);

        drop(sub);
        assert!(ch.sessions.lock().unwrap().is_empty());
    }
}
