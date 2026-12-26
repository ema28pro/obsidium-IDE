use super::*;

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
