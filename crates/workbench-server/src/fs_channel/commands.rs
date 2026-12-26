//! Llamadas que leen y cambian archivos y carpetas.

use super::*;

impl FsChannel {
    pub(super) fn cmd_stat(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, true)?;
        let stat = stat_path(&path)?;
        Ok(Value::Json(stat.to_json()))
    }

    pub(super) fn cmd_realpath(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_readdir(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_read_file(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_write_file(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_mkdir(&self, args: &[Value]) -> Result<Value, IpcError> {
        let path = uri_to_fs_path(arg_at(args, 0)?, false)?;
        fs::create_dir(&path).map_err(to_fs_error)?;
        Ok(Value::Undefined)
    }

    pub(super) fn cmd_delete(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_rename(&self, args: &[Value], atomic: bool) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_copy(&self, args: &[Value]) -> Result<Value, IpcError> {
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

    pub(super) fn cmd_clone_file(&self, args: &[Value]) -> Result<Value, IpcError> {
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
}
