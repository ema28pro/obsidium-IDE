mod watch;
mod watch_lost;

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
