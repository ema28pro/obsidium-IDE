use super::commands::PerformanceSettingsInput;
use super::*;

#[test]
fn valida_url_nueva_ventana() {
    let base: tauri::Url = "http://127.0.0.1:28549/?tkn=secreto".parse().unwrap();
    let origin = base.origin().ascii_serialization();

    let ok = prepare_same_origin_url("http://127.0.0.1:28549/?ew=true", &origin, "secreto").unwrap();
    assert_eq!(ok.as_str(), "http://127.0.0.1:28549/?ew=true&tkn=secreto");

    let with_folder = prepare_same_origin_url(
        "http://127.0.0.1:28549/?folder=%2Fc%3A%2Frepo",
        &origin,
        "secreto",
    )
    .unwrap();
    assert!(with_folder.query_pairs().any(|(k, v)| k == "folder" && v == "/c:/repo"));
    assert!(with_folder.query_pairs().any(|(k, v)| k == "tkn" && v == "secreto"));

    // No duplica token si ya viene presente.
    let already = prepare_same_origin_url("http://127.0.0.1:28549/?tkn=secreto&ew=true", &origin, "secreto").unwrap();
    assert_eq!(already.query_pairs().filter(|(k, _)| k == "tkn").count(), 1);

    // Rechaza otros origenes y otras rutas.
    assert!(prepare_same_origin_url("https://example.com/", &origin, "secreto").is_err());
    assert!(prepare_same_origin_url("http://127.0.0.1:28549/static/x.js", &origin, "secreto").is_err());
    assert!(prepare_same_origin_url("file:///c:/windows/win.ini", &origin, "secreto").is_err());
}

#[test]
fn argumentos_webview2_cubren_los_cuatro_casos() {
    let base = build_webview2_browser_args(StartupFlags {
        software_rasterization: false,
        compact_js_memory: false,
    });
    assert_eq!(base, WEBVIEW2_BROWSER_ARGS);
    assert!(base.contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
    assert!(base.contains("--disk-cache-size=1073741824"));
    assert!(!base.contains("--disable-gpu-rasterization"));
    assert!(!base.contains("--js-flags"));
    assert!(!base.contains("--expose-gc"));

    let sw = build_webview2_browser_args(StartupFlags {
        software_rasterization: true,
        compact_js_memory: false,
    });
    assert!(sw.starts_with(WEBVIEW2_BROWSER_ARGS));
    assert!(sw.contains("--disable-gpu-rasterization"));
    assert!(!sw.contains("--js-flags"));
    assert!(!sw.contains("--expose-gc"));

    let compact = build_webview2_browser_args(StartupFlags {
        software_rasterization: false,
        compact_js_memory: true,
    });
    assert!(compact.starts_with(WEBVIEW2_BROWSER_ARGS));
    assert!(!compact.contains("--disable-gpu-rasterization"));
    assert!(compact.contains("--js-flags=--max-semi-space-size=1"));
    assert!(!compact.contains("--expose-gc"));

    let both = build_webview2_browser_args(StartupFlags {
        software_rasterization: true,
        compact_js_memory: true,
    });
    assert!(both.starts_with(WEBVIEW2_BROWSER_ARGS));
    assert!(both.contains("--disable-gpu-rasterization"));
    assert!(both.contains("--js-flags=--max-semi-space-size=1"));
    assert!(!both.contains("--expose-gc"));
}

#[test]
fn ajustes_de_rendimiento_usan_los_nombres_de_la_pagina() {
    let raw = r#"{"reduceMemoryWhenMinimized":false,"reduceMemoryWhenInactive":false,"inactiveMinutes":15,"softwareRasterization":true,"compactJavaScriptMemory":true}"#;
    let input: PerformanceSettingsInput = serde_json::from_str(raw).unwrap();
    assert!(
        !input.reduce_memory_when_minimized
            && !input.reduce_memory_when_inactive
            && input.inactive_minutes == 15
            && input.software_rasterization
            && input.compact_js_memory
    );
    let ts = std::fs::read_to_string(Path::new(env!("VSCODE_SRC")).join("src/vs/obsidium/performanceSettings.ts")).expect("falta obsidium-vscode en VSCODE_SRC");
    let obj: serde_json::Value = serde_json::from_str(raw).unwrap();
    for key in obj.as_object().unwrap().keys() {
        assert!(ts.contains(&format!("{key}:")), "falta {key} en performanceSettings.ts");
    }
}

#[test]
fn decide_memoria_baja_por_minimizado_o_inactividad() {
    let all_on = PerformanceSettings {
        reduce_memory_when_minimized: true,
        reduce_memory_when_inactive: true,
        inactive_minutes: 5,
        software_rasterization: false,
        compact_js_memory: false,
    };
    // Con foco (`None`): nunca se considera inactiva.
    assert!(!should_use_low_memory(false, None, all_on));
    assert!(should_use_low_memory(true, None, all_on));

    // Sin foco pero antes del umbral: sigue en NORMAL salvo que este minimizada.
    assert!(!should_use_low_memory(false, Some(Duration::from_secs(299)), all_on));
    assert!(should_use_low_memory(false, Some(Duration::from_secs(300)), all_on));
    assert!(should_use_low_memory(true, Some(Duration::from_secs(10)), all_on));

    // Con foco no es inactiva aunque el ajuste de minimizado este apagado.
    let only_inactive = PerformanceSettings {
        reduce_memory_when_minimized: false,
        ..all_on
    };
    assert!(!should_use_low_memory(true, None, only_inactive));
    assert!(!should_use_low_memory(true, Some(Duration::from_secs(60)), only_inactive));
    assert!(should_use_low_memory(true, Some(Duration::from_secs(300)), only_inactive));

    let only_minimized = PerformanceSettings {
        reduce_memory_when_inactive: false,
        ..all_on
    };
    assert!(!should_use_low_memory(false, Some(Duration::from_secs(600)), only_minimized));
    assert!(should_use_low_memory(true, Some(Duration::from_secs(600)), only_minimized));

    let both_off = PerformanceSettings {
        reduce_memory_when_minimized: false,
        reduce_memory_when_inactive: false,
        ..all_on
    };
    assert!(!should_use_low_memory(true, Some(Duration::from_secs(3600)), both_off));
}

#[test]
fn recalcula_espera_de_inactividad_y_olvida_ventanas_cerradas() {
    let t0 = Instant::now();
    let mut state = MemoryState {
        settings: PerformanceSettings::default(),
        windows: HashMap::new(),
    };
    assert_eq!(state.next_inactive_deadline(), None);

    state.windows.insert(
        "workbench".into(),
        WindowMemoryState {
            unfocused_since: Some(t0 + Duration::from_secs(60)),
            ..WindowMemoryState::default()
        },
    );
    state.windows.insert(
        "workbench-2".into(),
        WindowMemoryState {
            unfocused_since: Some(t0),
            ..WindowMemoryState::default()
        },
    );
    assert_eq!(state.next_inactive_deadline(), Some(t0 + Duration::from_secs(300)));

    // Cambiar los minutos o desactivar el ajuste recalcula la espera al momento.
    state.settings.inactive_minutes = 2;
    assert_eq!(state.next_inactive_deadline(), Some(t0 + Duration::from_secs(120)));
    state.settings.reduce_memory_when_inactive = false;
    assert_eq!(state.next_inactive_deadline(), None);
    state.settings.reduce_memory_when_inactive = true;

    // Vence la primera ventana: cambia una sola vez y la espera pasa a la siguiente.
    let changes = state.collect_due_changes(t0 + Duration::from_secs(120));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].0, "workbench-2");
    assert!(state.collect_due_changes(t0 + Duration::from_secs(120)).is_empty());
    assert_eq!(state.next_inactive_deadline(), Some(t0 + Duration::from_secs(180)));

    // Al cerrar la ventana pendiente se olvida su estado y no queda espera activa.
    state.windows.remove("workbench");
    assert_eq!(state.next_inactive_deadline(), None);
}

#[test]
fn segunda_instancia_conserva_argumentos_webview2_activos() {
    let dir = std::env::temp_dir().join(format!("obsidium-args-second-inst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("window-state.json");

    let first = StateStore::load(path.clone());
    let first_args = build_webview2_browser_args(first.resolve_startup_flags(true));

    first.set_performance(PerformanceSettings {
        reduce_memory_when_minimized: false,
        reduce_memory_when_inactive: false,
        inactive_minutes: 10,
        software_rasterization: true,
        compact_js_memory: true,
    });

    let second = StateStore::load(path);
    let second_args = build_webview2_browser_args(second.resolve_startup_flags(false));
    assert_eq!(second_args, first_args);
    let _ = std::fs::remove_dir_all(&dir);
}
