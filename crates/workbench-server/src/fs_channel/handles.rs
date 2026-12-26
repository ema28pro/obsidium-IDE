//! Archivos abiertos por partes y lectura en trozos.

use super::*;

/// Tope de memoria por lectura. VS Code pide 256 KB y sigue pidiendo hasta el final del archivo.
const MAX_READ: u64 = 16 * 1024 * 1024;

const STREAM_CHUNK_SIZE: usize = 256 * 1024;

pub(super) struct OpenHandle {
    file: File,
    pub(super) path: PathBuf,
    pos: u64,
    is_write: bool,
    is_append: bool,
    _lock: Option<ResourceLockGuard>,
}

pub(super) type OpenHandles = Arc<Mutex<HashMap<i32, OpenHandle>>>;

/// Cierra el archivo si sigue abierto: uno a medio escribir impediria volver a guardarlo.
pub(super) struct HeldHandle(pub(super) OpenHandles, pub(super) i32);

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

impl FsChannel {
    pub(super) fn cmd_open(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_close(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_read(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_write(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn listen_read_file_stream(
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
}
