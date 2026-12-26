use super::*;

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
    let excluded = |rel: &str, patterns: &[&str]| Excludes::new(patterns.iter().copied()).matches(rel, &format!("/w/{rel}"));
    assert!(excluded("ignored/a.txt", &["**/ignored/**"]));
    assert!(excluded("x/y/ignored/z/a.txt", &["**/ignored/**"]));
    assert!(excluded("a/node_modules/pkg/index.js", &["node_modules"]));
    assert!(!excluded("a/not_ignored/file.txt", &["**/ignored/**", "node_modules"]));
    // Una carpeta excluida incluye lo que tiene dentro.
    assert!(excluded("a/ignored/b/c.txt", &["**/ignored"]));
    assert!(excluded("build/out/x.js", &["build/*"]));
    assert!(!excluded("src/build/x.js", &["build/**"]));
    assert!(excluded("logs/hoy.log", &["*.log"]));
    assert!(!excluded("logs/hoy.txt", &["*.log", "", "/"]));
    // Rutas completas.
    assert!(excluded("a/b.txt", &["/w/a"]) && excluded("a/b.txt", &["/w/a/"]) && excluded("a/b.txt", &["/w/*/b.txt"]));
    assert!(!excluded("ab/c.txt", &["/w/a"]));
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
