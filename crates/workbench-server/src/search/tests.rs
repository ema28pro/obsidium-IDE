use super::*;

/// Los resultados esperados los da `RipgrepParser` de VS Code 1.151 con los mismos mensajes de ripgrep.
#[test]
fn los_resultados_son_los_de_vs_code() {
    let cases: Vec<Json> = serde_json::from_str(include_str!("text_tests.json")).unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let stop = AtomicBool::new(false);
        let limit = Limit { left: Mutex::new(case["limit"].as_u64().unwrap() as usize), stop: &stop };
        assert_eq!(found(&case["data"], &limit, Preview::new(&case["preview"])).unwrap(), case["expected"]);
    }
}

fn search(messages: &[Json], left: usize, seen: &[(&str, usize)]) -> (Vec<Json>, bool) {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let sink: EventSink = {
        let sent = sent.clone();
        Arc::new(move |value| {
            sent.lock().unwrap().extend(value.into_json()["files"].as_array().unwrap().iter().cloned());
            true
        })
    };
    let stop = AtomicBool::new(false);
    let limit = Limit { left: Mutex::new(left), stop: &stop };
    let seen = seen.iter().map(|(path, count)| ((*path).to_owned(), *count)).collect();
    let mut files = Files { folder: 0, sink: &sink, stop: &stop, batch: Vec::new(), size: 0, sent: None, seen, current: None };
    for message in messages {
        files.read(message, &limit, None);
    }
    files.close();
    files.flush();
    let sent = sent.lock().unwrap().clone();
    (sent, stop.load(Ordering::Relaxed))
}

fn begin(path: &str) -> Json {
    json!({ "type": "begin", "data": { "path": { "text": path } } })
}

fn line(kind: &str, number: u64) -> Json {
    let submatches = if kind == "match" { json!([{ "match": { "text": "a" }, "start": 0, "end": 1 }]) } else { json!([]) };
    json!({ "type": kind, "data": { "lines": { "text": "a\r\n" }, "line_number": number, "submatches": submatches } })
}

#[test]
fn agrupa_por_archivo_y_para_en_el_tope() {
    let messages = [begin("./a/b.txt"), line("context", 1), line("match", 2), begin("c.txt"), line("match", 1), line("match", 2)];
    let (files, stopped) = search(&messages, 10, &[]);
    assert!(!stopped);
    assert_eq!(files.iter().map(|file| (file["path"].as_str().unwrap(), file["results"].as_array().unwrap().len())).collect::<Vec<_>>(), [("a/b.txt", 2), ("c.txt", 2)]);
    assert_eq!(files[0]["results"][0], json!({ "text": "a", "lineNumber": 1 }));

    let (files, stopped) = search(&messages, 2, &[]);
    assert!(stopped);
    assert_eq!(files[1]["results"].as_array().unwrap().len(), 1);
}

#[test]
fn al_repetir_la_busqueda_no_repite_lo_ya_enviado() {
    let (files, _) = search(&[begin("a.txt"), line("match", 1), line("match", 2), begin("b.txt"), line("match", 1)], 10, &[("a.txt", 1), ("b.txt", 1)]);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["results"][0]["rangeLocations"][0]["source"]["startLineNumber"], 1);
}

#[test]
fn ctrl_p_reutiliza_la_lista_y_olvida_las_viejas() {
    let search = Search::new(Path::new("no-existe"));
    let request = |pattern: &str, limit: usize| json!({ "cacheKey": "k", "pattern": pattern, "limit": limit, "extra": ["fuera.txt"], "folders": [{ "path": ".", "args": [] }] });
    // Sin ripgrep falla, y el fallo no se guarda.
    assert!(search.files(&request("a", 5)).is_err());
    assert!(search.lists.lock().unwrap().is_empty());

    let separator = std::path::MAIN_SEPARATOR;
    search.list("k").set(Ok(vec![format!("src{separator}alfa.rs\nbeta.rs\nLEEME.md\n")])).unwrap();
    assert_eq!(search.files(&request("alfa", 5)).unwrap(), json!({ "files": [[0, "src/alfa.rs"]], "limitHit": false }));
    assert_eq!(search.files(&request("fuera", 5)).unwrap()["files"], json!([[-1, "fuera.txt"]]));
    let all = search.files(&request("", 2)).unwrap();
    assert_eq!((all["files"].as_array().unwrap().len(), &all["limitHit"]), (2, &json!(true)));

    for other in 0..MAX_LISTS {
        search.list(&other.to_string());
    }
    assert!(search.lists.lock().unwrap().iter().all(|(key, _)| key != "k"));
}

#[test]
fn ctrl_p_usa_la_lista_que_filtra_la_ventana() {
    let search = Search::new(Path::new("no-existe"));
    let request = json!([{ "cacheKey": "k", "pattern": "a", "prepared": true, "folders": [{ "path": "." }, { "path": "x" }] }]);
    let files = || search.call("files", Value::Json(request.clone())).unwrap().into_json();
    assert!(files().is_null());
    search.call("keep", Value::Json(json!(["k", ["a.txt\nb.txt", "ba.txt"]]))).unwrap();
    assert_eq!(files()["files"], json!([[0, "a.txt"], [1, "ba.txt"]]));
    search.call("clear", Value::Json(json!(["k"]))).unwrap();
    assert!(files().is_null());
}

#[test]
fn la_salida_se_envia_por_lineas_enteras() {
    let text = "uno\nañ\nfin";
    for size in 1..text.len() + 1 {
        let mut sent = Vec::new();
        send_lines(&mut BufReader::with_capacity(size, text.as_bytes()), |lines| {
            sent.push(lines.to_owned());
            true
        });
        assert_eq!(sent.concat(), text);
        assert!(sent.iter().rev().skip(1).all(|lines| lines.ends_with('\n')));
    }
    let mut calls = 0;
    send_lines(&mut BufReader::with_capacity(4, text.as_bytes()), |_| {
        calls += 1;
        false
    });
    assert_eq!(calls, 1);
}
