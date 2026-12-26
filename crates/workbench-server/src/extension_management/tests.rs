use super::*;
use crate::environment::uri_path;
use std::sync::Mutex as StdMutex;

fn build_vsix(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
    let file = File::create(path).unwrap();
    let mut writer = ZipWriter::new(file);
    for (name, data, unix_mode) in entries {
        // `unix_permissions` descarta el tipo: un enlace hay que crearlo como tal.
        if unix_mode.is_some_and(|mode| mode & 0o170000 == 0o120000) {
            writer.add_symlink(*name, String::from_utf8_lossy(data), SimpleFileOptions::default()).unwrap();
            continue;
        }
        let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        if let Some(mode) = unix_mode {
            opts = opts.unix_permissions(*mode);
        }
        writer.start_file(*name, opts).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap();
}

fn standard_vsix(path: &Path, publisher: &str, name: &str, version: &str) {
    let pkg = json!({
        "name": name,
        "publisher": publisher,
        "version": version,
        "displayName": "%title%",
        "engines": { "vscode": "^1.80.0" }
    })
    .to_string();
    build_vsix(
        path,
        &[
            ("[Content_Types].xml", b"<Types/>", None),
            ("extension/package.json", pkg.as_bytes(), None),
            ("extension/package.nls.json", br#"{"title":"Demo Ext"}"#, None),
            ("extension/README.md", b"# Hello", None),
            ("extension/CHANGELOG.md", b"# Changes", None),
            ("extension/main.js", b"console.log('ok');", None),
        ],
    );
}

fn file_uri(path: &Path) -> Json {
    json!({ "$mid": 1, "scheme": "file", "authority": "", "path": uri_path(path) })
}

fn capture_events(channel: &ExtensionManagement, event: &str) -> (Arc<StdMutex<Vec<Json>>>, Subscription) {
    let log = Arc::new(StdMutex::new(Vec::new()));
    let sink_log = log.clone();
    let sink: EventSink = Arc::new(move |val| {
        sink_log.lock().unwrap().push(val.into_json());
        true
    });
    let sub = channel.listen(event, Value::Undefined, sink).unwrap();
    (log, sub)
}

#[test]
fn install_get_installed_update_and_uninstall() {
    let root = tempfile::tempdir().unwrap();
    let user_dir = root.path().join("user");
    let builtin_dir = root.path().join("builtin");
    fs::create_dir_all(builtin_dir.join("vscode.theme")).unwrap();
    fs::write(
        builtin_dir.join("vscode.theme/package.json"),
        json!({ "name": "theme", "publisher": "vscode", "version": "1.0.0", "engines": { "vscode": "*" } }).to_string(),
    )
    .unwrap();

    let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:4242");
    let (on_install, _s1) = capture_events(&mgr, "onInstallExtension");
    let (on_did_install, _s2) = capture_events(&mgr, "onDidInstallExtensions");
    let (on_uninstall, _s3) = capture_events(&mgr, "onUninstallExtension");
    let (on_did_uninstall, _s4) = capture_events(&mgr, "onDidUninstallExtension");

    // Instala v1 por URI vscode-remote.
    let vsix1 = root.path().join("demo-1.0.0.vsix");
    standard_vsix(&vsix1, "Acme", "Demo", "1.0.0");
    let uri1 = remote_uri("127.0.0.1:4242", &vsix1);
    let manifest = mgr.call("getManifest", Value::Array(vec![Value::Json(uri1.clone())])).unwrap().into_json();
    assert_eq!(manifest["name"], "Demo");

    let installed = mgr
        .call("install", Value::Array(vec![Value::Json(uri1)]))
        .unwrap()
        .into_json();
    assert_eq!(installed["identifier"]["id"], "acme.demo");
    assert_eq!(installed["type"], EXT_TYPE_USER);
    assert_eq!(installed["isBuiltin"], false);
    assert_eq!(installed["source"], "vsix");
    assert_eq!(installed["location"]["scheme"], "vscode-remote");
    assert!(installed["readmeUrl"]["path"].as_str().unwrap().ends_with("README.md"));
    assert!(installed["changelogUrl"]["path"].as_str().unwrap().ends_with("CHANGELOG.md"));
    assert!(installed["size"].as_u64().unwrap() > 0);
    assert!(installed["installedTimestamp"].as_u64().is_some());

    let folder1 = user_dir.join("acme.demo-1.0.0");
    assert!(folder1.is_dir());
    let raw_pkg: Json = serde_json::from_str(&fs::read_to_string(folder1.join("package.json")).unwrap()).unwrap();
    assert_eq!(raw_pkg["__metadata"]["source"], "vsix");
    assert!(raw_pkg["__metadata"]["installedTimestamp"].as_u64().is_some());

    // Filtra getInstalled por tipo.
    let all = mgr.call("getInstalled", Value::Array(vec![])).unwrap().into_json();
    assert_eq!(all.as_array().unwrap().len(), 2);
    let sys_only = mgr.call("getInstalled", Value::Array(vec![Value::Int(0)])).unwrap().into_json();
    assert_eq!(sys_only.as_array().unwrap().len(), 1);
    assert_eq!(sys_only[0]["identifier"]["id"], "vscode.theme");
    assert_eq!(sys_only[0]["isBuiltin"], true);
    let usr_only = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(usr_only.as_array().unwrap().len(), 1);
    assert_eq!(usr_only[0]["manifest"]["displayName"], "Demo Ext");

    // Actualiza a v2 por URI file://.
    let vsix2 = root.path().join("demo-2.0.0.vsix");
    standard_vsix(&vsix2, "Acme", "Demo", "2.0.0");
    let updated = mgr
        .call("install", Value::Array(vec![Value::Json(file_uri(&vsix2))]))
        .unwrap()
        .into_json();
    assert_eq!(updated["manifest"]["version"], "2.0.0");
    assert_eq!(updated["updated"], true);
    assert!(user_dir.join("acme.demo-2.0.0").is_dir());

    let obsolete: Json = serde_json::from_str(&fs::read_to_string(user_dir.join(".obsolete")).unwrap()).unwrap();
    assert_eq!(obsolete["acme.demo-1.0.0"], true);
    assert_eq!(on_install.lock().unwrap().len(), 2);
    assert_eq!(on_did_install.lock().unwrap()[0][0]["operation"], OP_INSTALL);
    assert_eq!(on_did_install.lock().unwrap()[1][0]["operation"], OP_UPDATE);

    // Desinstala v2: marca .obsolete pero no borra la carpeta hasta el siguiente arranque.
    mgr.call("uninstall", Value::Array(vec![Value::Json(updated.clone())])).unwrap();
    assert!(user_dir.join("acme.demo-2.0.0").is_dir());
    let usr_after = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert!(usr_after.as_array().unwrap().is_empty());
    assert_eq!(on_uninstall.lock().unwrap().len(), 1);
    assert_eq!(on_did_uninstall.lock().unwrap().len(), 1);

    // No deja desinstalar una integrada.
    assert!(mgr.call("uninstall", Value::Array(vec![Value::Json(sys_only[0].clone())])).is_err());

    // Siguiente arranque borra las carpetas obsoletas y limpia .obsolete.
    let _mgr2 = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:4242");
    assert!(!user_dir.join("acme.demo-1.0.0").exists());
    assert!(!user_dir.join("acme.demo-2.0.0").exists());
    assert!(!user_dir.join(".obsolete").exists());
}

#[test]
fn metadata_pinned_scope_and_zip_roundtrip() {
    let root = tempfile::tempdir().unwrap();
    let (user_dir, builtin_dir) = (root.path().join("u"), root.path().join("b"));
    let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:9999");
    let (on_meta, _sub) = capture_events(&mgr, "onDidUpdateExtensionMetadata");

    let vsix = root.path().join("ext.vsix");
    standard_vsix(&vsix, "Pub", "Ext", "1.0.0");
    let local = mgr.call("install", Value::Array(vec![Value::Json(file_uri(&vsix))])).unwrap().into_json();

    let local = mgr
        .call(
            "updateMetadata",
            Value::Array(vec![Value::Json(local), Value::Json(json!({ "pinned": true, "isPreReleaseVersion": true }))]),
        )
        .unwrap()
        .into_json();
    assert_eq!(local["pinned"], true);
    assert_eq!(local["preRelease"], true);
    assert_eq!(local["hasPreReleaseVersion"], true);

    let local = mgr
        .call("toggleApplicationScope", Value::Array(vec![Value::Json(local)]))
        .unwrap()
        .into_json();
    assert_eq!(local["isApplicationScoped"], true);

    mgr.call("resetPinnedStateForAllUserExtensions", Value::Array(vec![Value::Json(json!(false))])).unwrap();
    let usr = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(usr[0]["pinned"], false);
    assert_eq!(on_meta.lock().unwrap().len(), 3);

    // zip empaca y getManifest lo lee de vuelta.
    let zipped_uri = mgr.call("zip", Value::Array(vec![Value::Json(usr[0].clone())])).unwrap();
    let manifest = mgr.call("getManifest", Value::Array(vec![zipped_uri])).unwrap().into_json();
    assert_eq!(manifest["publisher"], "Pub");
    assert_eq!(manifest["name"], "Ext");
}

#[test]
fn rejects_malicious_zip_entries_and_limits() {
    let root = tempfile::tempdir().unwrap();
    let (user_dir, builtin_dir) = (root.path().join("u"), root.path().join("b"));
    let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:1");
    let pkg = br#"{"name":"bad","publisher":"pub","version":"1.0.0"}"#;

    let cases: &[(&str, &[(&str, &[u8], Option<u32>)])] = &[
        ("dotdot_inside", &[("extension/package.json", pkg, None), ("extension/../../escape.txt", b"x", None)]),
        ("dotdot_top", &[("extension/package.json", pkg, None), ("../escape.txt", b"x", None)]),
        ("abs_unix", &[("extension/package.json", pkg, None), ("/etc/passwd", b"x", None)]),
        ("abs_win", &[("extension/package.json", pkg, None), ("\\windows\\evil.dll", b"x", None)]),
        ("drive_letter", &[("extension/package.json", pkg, None), ("C:/evil.txt", b"x", None)]),
        ("nested_drive", &[("extension/package.json", pkg, None), ("extension/D:evil.txt", b"x", None)]),
        ("symlink", &[("extension/package.json", pkg, None), ("extension/link", b"/etc/passwd", Some(0o120777))]),
    ];

    for (label, entries) in cases {
        let p = root.path().join(format!("{label}.vsix"));
        build_vsix(&p, entries);
        let res = mgr.call("install", Value::Array(vec![Value::Json(file_uri(&p))]));
        assert!(res.is_err(), "debio rechazar caso malicioso: {label}");
    }
    // No deben quedar carpetas temporales tras los rechazos.
    if user_dir.exists() {
        let leftovers: Vec<_> = fs::read_dir(&user_dir).unwrap().flatten().collect();
        assert!(leftovers.is_empty(), "quedaron restos: {leftovers:?}");
    }

    // Limites de entradas y tamano extraido.
    let small = root.path().join("small.vsix");
    standard_vsix(&small, "pub", "lim", "1.0.0");
    let tmp = root.path().join("out_lim");
    fs::create_dir_all(&tmp).unwrap();
    assert!(extract_vsix_secure(&small, &tmp, 2, MAX_EXTRACTED_BYTES).is_err());
    assert!(extract_vsix_secure(&small, &tmp, MAX_ZIP_ENTRIES, 10).is_err());
}

#[test]
fn rejects_id_mismatch_and_bad_sha256() {
    let root = tempfile::tempdir().unwrap();
    let (user_dir, builtin_dir) = (root.path().join("u"), root.path().join("b"));
    let mgr = ExtensionManagement::new(&user_dir, &builtin_dir, "127.0.0.1:1");

    let vsix = root.path().join("other.vsix");
    standard_vsix(&vsix, "realpub", "realname", "1.0.0");

    let err = mgr
        .install_from_local_vsix(&vsix, Some("other.expected"), "win32-x64", None, None)
        .unwrap_err();
    assert_eq!(err.name, "Invalid");
    assert!(!user_dir.join("realpub.realname-1.0.0-win32-x64").exists());

    // Con el id correcto y plataforma especifica crea carpeta con sufijo de plataforma.
    let (local, _) = mgr
        .install_from_local_vsix(&vsix, Some("RealPub.RealName"), "win32-x64", None, None)
        .unwrap();
    assert_eq!(local["targetPlatform"], "win32-x64");
    assert!(user_dir.join("realpub.realname-1.0.0-win32-x64").is_dir());

    // Verificacion SHA-256 con archivo real y vectores NIST.
    let mut h_empty = Sha256::new();
    h_empty.update(b"");
    assert_eq!(
        hex(h_empty),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let mut h_abc = Sha256::new();
    h_abc.update(b"abc");
    assert_eq!(
        hex(h_abc),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let mut h_file = Sha256::new();
    h_file.update(&fs::read(&vsix).unwrap());
    let good = hex(h_file);
    assert!(verify_file_sha256(&vsix, &good).is_ok());
    assert!(verify_file_sha256(&vsix, &"0".repeat(64)).is_err());
}

#[test]
fn gallery_platform_selection_and_url_security() {
    let multi = json!({
        "identifier": { "id": "pub.ext" },
        "versions": [
            { "targetPlatform": "linux-x64", "assets": { "download": { "uri": "https://open-vsx.org/linux.vsix" } } },
            { "targetPlatform": "universal", "assets": { "download": { "uri": "https://open-vsx.org/univ.vsix" } } },
            { "targetPlatform": "win32-x64", "assets": { "download": { "uri": "https://open-vsx.org/win.vsix" } } }
        ]
    });
    let picked = select_gallery_download(&multi, "win32-x64").unwrap();
    assert_eq!(picked.target_platform, "win32-x64");
    assert_eq!(picked.uri, "https://open-vsx.org/win.vsix");

    let fallback = select_gallery_download(&multi, "darwin-arm64").unwrap();
    assert_eq!(fallback.target_platform, "universal");
    assert_eq!(fallback.uri, "https://open-vsx.org/univ.vsix");

    let linux_only = json!({
        "identifier": { "id": "pub.ext" },
        "properties": { "targetPlatform": "linux-x64" },
        "allTargetPlatforms": ["linux-x64"],
        "assets": { "download": { "uri": "https://open-vsx.org/linux.vsix" } }
    });
    assert!(select_gallery_download(&linux_only, "win32-x64").is_err());

    // Politica de URLs y redirecciones.
    assert!(validate_initial_gallery_url("https://open-vsx.org/vscode/asset/a/b/1/pkg").is_ok());
    assert!(validate_initial_gallery_url("https://cdn.open-vsx.org/a.vsix").is_ok());
    assert!(validate_initial_gallery_url("http://open-vsx.org/a.vsix").is_err());
    assert!(validate_initial_gallery_url("https://evil.com/a.vsix").is_err());
    assert!(validate_initial_gallery_url("https://evil-open-vsx.org/a.vsix").is_err());
    assert!(validate_initial_gallery_url("https://open-vsx.org@evil.com/a.vsix").is_err());
    assert!(validate_initial_gallery_url("https://open-vsx.org.evil.com/a.vsix").is_err());

    assert_eq!(
        resolve_https_redirect("https://open-vsx.org/a/b", "https://cdn.eclipse.org/file.vsix").unwrap(),
        "https://cdn.eclipse.org/file.vsix"
    );
    assert_eq!(
        resolve_https_redirect("https://open-vsx.org/a/b", "/c/file.vsix").unwrap(),
        "https://open-vsx.org/c/file.vsix"
    );
    assert!(resolve_https_redirect("https://open-vsx.org/a/b", "http://cdn.eclipse.org/file.vsix").is_err());
}

#[test]
fn control_manifest_and_target_platform() {
    let root = tempfile::tempdir().unwrap();
    let mgr = ExtensionManagement::new(&root.path().join("u"), &root.path().join("b"), "127.0.0.1:1");
    let tp = mgr.call("getTargetPlatform", Value::Undefined).unwrap();
    assert_eq!(tp.as_str(), Some(current_target_platform()));
    let ctrl = mgr.call("getExtensionsControlManifest", Value::Undefined).unwrap().into_json();
    assert!(ctrl["malicious"].as_array().unwrap().is_empty());
    assert!(ctrl["deprecated"].as_object().unwrap().is_empty());
    assert!(ctrl["search"].as_array().unwrap().is_empty());
}

#[test]
fn la_ficha_de_un_acompanante_trae_todo_lo_que_dibuja_la_lista() {
    let raw = json!({
        "extensionId": "u", "extensionName": "tags", "displayName": "Cell Tags",
        "shortDescription": "Etiquetas", "flags": "public, preview",
        "publisher": { "publisherName": "ms", "displayName": "Microsoft", "publisherId": "p" },
        "categories": ["Notebooks"], "lastUpdated": "2024-02-29T12:00:01.5Z",
        "statistics": [{ "statisticName": "install", "value": 7 }],
        "versions": [{
            "version": "1.0.0", "assetUri": "https://x/a", "fallbackAssetUri": "https://x/b",
            "files": [
                { "assetType": "Microsoft.VisualStudio.Services.Icons.Default", "source": "https://x/i" },
                { "assetType": "Microsoft.VisualStudio.Services.VSIXPackage", "source": "https://x/v" }
            ],
            "properties": [
                { "key": "Microsoft.VisualStudio.Code.Engine", "value": "^1.50.0" },
                { "key": "Microsoft.VisualStudio.Code.ExtensionDependencies", "value": "a.b,c.d" }
            ]
        }]
    });
    let g = resolve_compatible_gallery_version(&raw, "win32-x64", false, "1.100.0", None, &MockGallery::default()).unwrap();
    assert_eq!(g["description"], "Etiquetas");
    assert_eq!(g["categories"], json!(["Notebooks"]));
    assert_eq!(g["tags"], json!([]));
    assert_eq!(g["installCount"], 7);
    assert_eq!(g["preview"], true);
    assert_eq!(g["lastUpdated"], 1_709_208_001_000i64);
    assert_eq!(g["assets"]["icon"]["uri"], "https://x/a/Microsoft.VisualStudio.Services.Icons.Default");
    assert_eq!(g["assets"]["readme"], Json::Null);
    assert_eq!(g["properties"]["dependencies"], json!(["a.b", "c.d"]));
    assert_eq!(g["properties"]["extensionPack"], json!([]));
    assert_eq!(g["isSigned"], false);
}

#[derive(Default)]
struct MockGallery {
    entries: HashMap<String, Json>,
    vsix_files: HashMap<String, PathBuf>,
    manifests: HashMap<String, Json>,
    queried_batches: StdMutex<Vec<Vec<String>>>,
    downloaded_uris: StdMutex<Vec<String>>,
}

impl MockGallery {
    fn add_raw_extension(&mut self, publisher: &str, name: &str, versions: Vec<Json>) {
        let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
        self.entries.insert(
            id.clone(),
            json!({
                "extensionId": format!("uuid-{id}"),
                "extensionName": name,
                "displayName": format!("{publisher}.{name}"),
                "publisher": {
                    "publisherId": format!("pid-{publisher}"),
                    "publisherName": publisher,
                    "displayName": publisher,
                },
                "flags": "validated",
                "versions": versions,
            }),
        );
    }

    fn add_vsix_version(
        &mut self,
        root: &Path,
        publisher: &str,
        name: &str,
        version: &str,
        tp: &str,
        is_pre: bool,
        engine: &str,
        deps: &[&str],
        pack: &[&str],
    ) -> String {
        let uri = format!("https://open-vsx.org/mock/{publisher}.{name}-{version}-{tp}.vsix");
        let file_path = root.join(format!("mock-{publisher}.{name}-{version}-{tp}.vsix"));
        let mut pkg = json!({
            "publisher": publisher,
            "name": name,
            "version": version,
            "engines": { "vscode": engine },
        });
        if !deps.is_empty() {
            pkg["extensionDependencies"] = json!(deps);
        }
        if !pack.is_empty() {
            pkg["extensionPack"] = json!(pack);
        }
        build_vsix(&file_path, &[("extension/package.json", pkg.to_string().as_bytes(), None)]);
        self.vsix_files.insert(uri.clone(), file_path);

        let mut props = vec![json!({ "key": "Microsoft.VisualStudio.Code.Engine", "value": engine })];
        if is_pre {
            props.push(json!({ "key": "Microsoft.VisualStudio.Code.PreRelease", "value": "true" }));
        }
        let ver_json = json!({
            "version": version,
            "targetPlatform": tp,
            "files": [{ "assetType": "Microsoft.VisualStudio.Services.VSIXPackage", "source": uri }],
            "properties": props,
        });
        let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
        if let Some(entry) = self.entries.get_mut(&id) {
            entry["versions"].as_array_mut().unwrap().push(ver_json);
        } else {
            self.add_raw_extension(publisher, name, vec![ver_json]);
        }
        uri
    }
}

impl GalleryProvider for MockGallery {
    fn query_extensions(&self, ids: &[String]) -> Result<Vec<Json>, IpcError> {
        self.queried_batches.lock().unwrap().push(ids.to_vec());
        Ok(ids
            .iter()
            .filter_map(|id| self.entries.get(&id.to_ascii_lowercase()).cloned())
            .collect())
    }

    fn fetch_manifest(&self, url: &str) -> Result<Option<Json>, IpcError> {
        Ok(self.manifests.get(url).cloned())
    }

    fn download_vsix(&self, dl: &GalleryDownload, downloads_dir: &Path) -> Result<(PathBuf, TempFileGuard), IpcError> {
        self.downloaded_uris.lock().unwrap().push(dl.uri.clone());
        let src = self
            .vsix_files
            .get(&dl.uri)
            .ok_or_else(|| IpcError::new("Download", format!("Mock VSIX no encontrado: {}", dl.uri)))?;
        fs::create_dir_all(downloads_dir).unwrap();
        let dest = downloads_dir.join(format!("{}.vsix", random_hex(8)?));
        fs::copy(src, &dest).map_err(|e| IpcError::new("DownloadFailedWriting", e.to_string()))?;
        if let Some(ExpectedSha256::Hex(h)) = &dl.expected_sha256 {
            verify_file_sha256(&dest, h)?;
        }
        Ok((dest.clone(), TempFileGuard(Some(dest))))
    }
}

fn gallery_arg(publisher: &str, name: &str, version: &str, uri: &str) -> Json {
    let id = format!("{}.{}", publisher.to_ascii_lowercase(), name.to_ascii_lowercase());
    json!({
        "type": "gallery",
        "identifier": { "id": id, "uuid": format!("uuid-{id}") },
        "publisher": publisher,
        "name": name,
        "version": version,
        "publisherId": format!("pid-{publisher}"),
        "publisherDisplayName": publisher,
        "properties": { "targetPlatform": "universal", "isPreReleaseVersion": false },
        "allTargetPlatforms": ["universal"],
        "assets": { "download": { "uri": uri } },
    })
}

fn mock_manager(root: &Path, gallery: Arc<MockGallery>) -> ExtensionManagement {
    ExtensionManagement::with_dependencies(
        &root.join("user"),
        &root.join("builtin"),
        "127.0.0.1:4242",
        gallery,
        ProductVersion { version: "1.151.0".into(), date: None },
    )
}

#[test]
fn instala_paquete_y_dependencias_recursivas_en_galeria_y_vsix() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let root_uri = g.add_vsix_version(root.path(), "ms-python", "python", "2025.0.0", "universal", false, "^1.80.0", &["ms-python.vscode-python-envs"], &["ms-python.debugpy"]);
    g.add_vsix_version(root.path(), "ms-python", "debugpy", "2025.1.0", "universal", false, "^1.80.0", &["pub.shared"], &[]);
    g.add_vsix_version(root.path(), "ms-python", "vscode-python-envs", "1.0.0", "universal", false, "^1.80.0", &["pub.shared"], &[]);
    g.add_vsix_version(root.path(), "pub", "shared", "0.9.0", "universal", false, "^1.80.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "shared", "1.0.0-pre", "universal", true, "^1.80.0", &[], &[]);

    let gallery = Arc::new(g);
    let mgr = mock_manager(root.path(), gallery.clone());
    let (on_install, _s1) = capture_events(&mgr, "onInstallExtension");
    let (on_did_install, _s2) = capture_events(&mgr, "onDidInstallExtensions");

    let opts = json!({
        "pinned": true,
        "installGivenVersion": true,
        "isApplicationScoped": true,
        "installPreReleaseVersion": true,
        "context": { "origen": "test" }
    });
    let main = mgr
        .call(
            "installFromGallery",
            Value::Array(vec![Value::Json(gallery_arg("ms-python", "python", "2025.0.0", &root_uri)), Value::Json(opts)]),
        )
        .unwrap()
        .into_json();
    assert_eq!(main["identifier"]["id"], "ms-python.python");

    let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    let arr = installed.as_array().unwrap();
    assert_eq!(arr.len(), 4);
    let by_id: HashMap<&str, &Json> = arr
        .iter()
        .map(|e| (e["identifier"]["id"].as_str().unwrap(), e))
        .collect();
    assert_eq!(by_id["ms-python.python"]["pinned"], true);
    assert_eq!(by_id["ms-python.debugpy"]["pinned"], false);
    assert_eq!(by_id["ms-python.debugpy"]["isApplicationScoped"], true);
    assert_eq!(by_id["ms-python.debugpy"]["preRelease"], true);
    assert_eq!(by_id["pub.shared"]["manifest"]["version"], "1.0.0-pre");
    assert_eq!(by_id["pub.shared"]["isPreReleaseVersion"], true);
    assert_eq!(by_id["pub.shared"]["pinned"], false);

    // Eventos: un onInstallExtension por cada una (principal primero) y un unico onDidInstallExtensions.
    let installs = on_install.lock().unwrap();
    assert_eq!(installs.len(), 4);
    assert_eq!(installs[0]["identifier"]["id"], "ms-python.python");
    let did_batches = on_did_install.lock().unwrap();
    assert_eq!(did_batches.len(), 1);
    let did_list = did_batches[0].as_array().unwrap();
    assert_eq!(did_list.len(), 4);
    assert_eq!(did_list[0]["identifier"]["id"], "ms-python.python");
    assert!(did_list[1..].iter().all(|r| r["context"][DEP_PACK_CONTEXT_KEY] == true && r["context"]["origen"] == "test"));

    // Tambien funciona en install (VSIX) e installGalleryExtensions.
    let root2 = tempfile::tempdir().unwrap();
    let mgr2 = mock_manager(root2.path(), gallery.clone());
    let vsix_path = root2.path().join("local-pack.vsix");
    let pkg = json!({
        "publisher": "acme",
        "name": "pack",
        "version": "1.0.0",
        "engines": { "vscode": "^1.80.0" },
        "extensionPack": ["ms-python.debugpy"],
    });
    build_vsix(&vsix_path, &[("extension/package.json", pkg.to_string().as_bytes(), None)]);
    let local_main = mgr2
        .call("install", Value::Array(vec![Value::Json(file_uri(&vsix_path))]))
        .unwrap()
        .into_json();
    assert_eq!(local_main["identifier"]["id"], "acme.pack");
    let installed2 = mgr2.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(installed2.as_array().unwrap().len(), 3);

    let root3 = tempfile::tempdir().unwrap();
    let mgr3 = mock_manager(root3.path(), gallery);
    let batch_res = mgr3
        .call(
            "installGalleryExtensions",
            Value::Array(vec![Value::Array(vec![Value::Json(json!({
                "extension": gallery_arg("ms-python", "python", "2025.0.0", &root_uri),
                "options": {}
            }))])]),
        )
        .unwrap()
        .into_json();
    assert_eq!(batch_res.as_array().unwrap().len(), 4);
}

#[test]
fn importa_varias_extensiones_a_la_vez() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    for name in ["uno", "dos", "tres", "cuatro", "cinco", "seis"] {
        g.add_vsix_version(root.path(), "pub", name, "1.0.0", "universal", false, "^1.80.0", &[], &[]);
    }
    g.add_vsix_version(root.path(), "pub", "pack", "1.0.0", "universal", false, "^1.80.0", &[], &["pub.uno"]);
    let pack = g.entries.get_mut("pub.pack").unwrap();
    pack["versions"][0]["properties"].as_array_mut().unwrap().push(json!({ "key": "Microsoft.VisualStudio.Code.ExtensionPack", "value": "pub.uno" }));
    g.add_vsix_version(root.path(), "pub", "vieja", "1.0.0", "universal", false, "^99.0.0", &[], &[]);
    let gallery = Arc::new(g);
    let mgr = mock_manager(root.path(), gallery.clone());
    let (on_did_install, _sub) = capture_events(&mgr, "onDidInstallExtensions");

    let ids = json!(["Pub.Uno", "pub.dos", "pub.tres", "pub.vieja", "pub.no-esta", "pub.cuatro", "pub.pack", "pub.cinco", "pub.seis"]);
    let import = |id: &str| {
        let options = json!({ "isMachineScoped": false, "context": { "extensionInstallSource": "settingsSync" } });
        mgr.call("obsidiumImport", Value::Array(vec![Value::String(id.into()), Value::Json(ids.clone()), Value::Json(options)])).unwrap().into_json()
    };
    // `uno` llega con el paquete.
    assert_eq!(import("1"), json!({ "installed": 6, "notFound": ["pub.no-esta"], "failed": ["pub.vieja"] }));
    assert_eq!(mgr.get_installed(Some(EXT_TYPE_USER), "en").len(), 7);
    assert_eq!(gallery.downloaded_uris.lock().unwrap().len(), 7);
    let events = on_did_install.lock().unwrap();
    assert!(events.iter().flat_map(|e| e.as_array().unwrap()).all(|r| r["context"]["extensionInstallSource"] == "settingsSync"));

    // Cancelada antes de empezar no pide nada.
    let running = mgr.imports.start("2");
    mgr.call("obsidiumCancelImport", Value::Array(vec![Value::String("2".into())])).unwrap();
    assert_eq!(mgr.import_extensions(&["pub.otra".into()], &json!({}), &running), json!({ "installed": 0, "notFound": [], "failed": [] }));
}

#[test]
fn paquete_con_miembro_y_dependencia_ausentes() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let root_uri = g.add_vsix_version(
        root.path(),
        "ms-python",
        "python",
        "2025.0.0",
        "universal",
        false,
        "^1.80.0",
        &["missing.dep"],
        &["ms-python.debugpy", "ms-python.vscode-pylance"],
    );
    g.add_vsix_version(root.path(), "ms-python", "debugpy", "2025.1.0", "universal", false, "^1.80.0", &[], &[]);
    // Miembro de paquete incompatible se omite sin hacer fallar el paquete.
    g.add_vsix_version(root.path(), "pub", "badpack", "1.0.0", "universal", false, "^99.0.0", &[], &[]);
    let pack_uri = g.add_vsix_version(
        root.path(),
        "pub",
        "withbadpack",
        "1.0.0",
        "universal",
        false,
        "^1.80.0",
        &[],
        &["pub.badpack", "ms-python.debugpy"],
    );
    // Dependencia incompatible en galeria si hace fallar y revierte la principal.
    let bad_dep_parent = g.add_vsix_version(
        root.path(),
        "pub",
        "needsbad",
        "1.0.0",
        "universal",
        false,
        "^1.80.0",
        &["pub.badpack"],
        &[],
    );

    let mgr = mock_manager(root.path(), Arc::new(g));
    let main = mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("ms-python", "python", "2025.0.0", &root_uri))]))
        .unwrap()
        .into_json();
    assert_eq!(main["identifier"]["id"], "ms-python.python");
    let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(installed.as_array().unwrap().len(), 2);

    let ok_pack = mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "withbadpack", "1.0.0", &pack_uri))]))
        .unwrap()
        .into_json();
    assert_eq!(ok_pack["identifier"]["id"], "pub.withbadpack");

    assert!(mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "needsbad", "1.0.0", &bad_dep_parent))]))
        .is_err());
    let after_fail = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert!(!after_fail.as_array().unwrap().iter().any(|e| e["identifier"]["id"] == "pub.needsbad"));
}

#[test]
fn si_una_falla_la_siguiente_conserva_la_dependencia_comun() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let mut add = |name: &str, deps: &[&str]| g.add_vsix_version(root.path(), "pub", name, "1.0.0", "universal", false, "^1.80.0", deps, &[]);
    let uri_a = add("a", &["pub.comun", "pub.rota"]);
    let uri_b = add("b", &["pub.comun"]);
    add("comun", &[]);
    let broken = add("rota", &[]);
    g.vsix_files.remove(&broken);
    let mgr = mock_manager(root.path(), Arc::new(g));

    let items = [("a", &uri_a), ("b", &uri_b)].map(|(name, uri)| json!({ "extension": gallery_arg("pub", name, "1.0.0", uri) }));
    mgr.install_gallery_extensions(&items).unwrap();
    assert_eq!(mgr.installed_ids(), HashSet::from(["pub.b".to_owned(), "pub.comun".to_owned()]));
}

#[test]
fn ciclo_entre_dependencias_y_paquetes() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let uri_a = g.add_vsix_version(root.path(), "Pub", "A", "1.0.0", "universal", false, "^1.80.0", &["Pub.B"], &[]);
    g.add_vsix_version(root.path(), "Pub", "B", "1.0.0", "universal", false, "^1.80.0", &[], &["pub.a"]);

    let gallery = Arc::new(g);
    let mgr = mock_manager(root.path(), gallery.clone());
    mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("Pub", "A", "1.0.0", &uri_a))]))
        .unwrap();

    let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(installed.as_array().unwrap().len(), 2);
    // Solo consulto `pub.b` una vez; nunca reconsulto `pub.a`.
    let queries = gallery.queried_batches.lock().unwrap();
    assert_eq!(queries.as_slice(), &[vec!["pub.b".to_owned()]]);
}

#[test]
fn no_reinstala_hija_ya_instalada_ni_integrada() {
    let root = tempfile::tempdir().unwrap();
    let builtin_dir = root.path().join("builtin");
    fs::create_dir_all(builtin_dir.join("vscode.base")).unwrap();
    fs::write(
        builtin_dir.join("vscode.base/package.json"),
        json!({ "publisher": "vscode", "name": "base", "version": "1.0.0", "engines": { "vscode": "*" } }).to_string(),
    )
    .unwrap();

    let mut g = MockGallery::default();
    g.add_vsix_version(root.path(), "vscode", "base", "2.0.0", "universal", false, "^1.80.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "already", "2.0.0", "universal", false, "^1.80.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "fresh", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
    let parent_uri = g.add_vsix_version(
        root.path(),
        "pub",
        "parent",
        "1.0.0",
        "universal",
        false,
        "^1.80.0",
        &["vscode.base", "PUB.ALREADY"],
        &["pub.fresh"],
    );

    let gallery = Arc::new(g);
    let mgr = mock_manager(root.path(), gallery.clone());
    // Preinstala `pub.already` v1.0.0 por VSIX.
    let pre_vsix = root.path().join("already-1.0.0.vsix");
    standard_vsix(&pre_vsix, "pub", "already", "1.0.0");
    mgr.call("install", Value::Array(vec![Value::Json(file_uri(&pre_vsix))])).unwrap();

    mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "parent", "1.0.0", &parent_uri))]))
        .unwrap();

    let user_exts = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    let versions: HashMap<&str, &str> = user_exts
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["identifier"]["id"].as_str().unwrap(), e["manifest"]["version"].as_str().unwrap()))
        .collect();
    assert_eq!(versions.get("pub.already"), Some(&"1.0.0"));
    assert_eq!(versions.get("pub.fresh"), Some(&"1.0.0"));
    assert!(!versions.contains_key("vscode.base"));

    let queries = gallery.queried_batches.lock().unwrap();
    assert_eq!(queries.as_slice(), &[vec!["pub.fresh".to_owned()]]);
    let downloads = gallery.downloaded_uris.lock().unwrap();
    assert!(!downloads.iter().any(|u| u.contains("already") || u.contains("base")));
}

#[test]
fn respeta_donot_include_pack_and_dependencies() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let uri = g.add_vsix_version(root.path(), "pub", "pack", "1.0.0", "universal", false, "^1.80.0", &["pub.dep"], &["pub.mem"]);
    g.add_vsix_version(root.path(), "pub", "dep", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "mem", "1.0.0", "universal", false, "^1.80.0", &[], &[]);

    let gallery = Arc::new(g);
    let mgr = mock_manager(root.path(), gallery.clone());
    let opts = json!({ "donotIncludePackAndDependencies": true });
    mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &uri)), Value::Json(opts.clone())]))
        .unwrap();

    let installed = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(installed.as_array().unwrap().len(), 1);
    assert!(gallery.queried_batches.lock().unwrap().is_empty());

    // Tambien en install (VSIX).
    let vsix = root.path().join("pack-vsix.vsix");
    let pkg = json!({ "publisher": "pub", "name": "vsixpack", "version": "1.0.0", "engines": { "vscode": "^1.80.0" }, "extensionDependencies": ["pub.dep"] });
    build_vsix(&vsix, &[("extension/package.json", pkg.to_string().as_bytes(), None)]);
    mgr.call("install", Value::Array(vec![Value::Json(file_uri(&vsix)), Value::Json(opts)])).unwrap();
    let installed_after = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(installed_after.as_array().unwrap().len(), 2);
    assert!(gallery.queried_batches.lock().unwrap().is_empty());
}

#[test]
fn seleccion_de_version_por_plataforma_engines_prerelease_y_config() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let tp = current_target_platform();
    g.add_vsix_version(root.path(), "pub", "ext", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
    let u_exact = g.add_vsix_version(root.path(), "pub", "ext", "1.2.0", tp, false, "^1.90.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "ext", "1.2.0", "universal", false, "^1.90.0", &[], &[]);
    let u_pre = g.add_vsix_version(root.path(), "pub", "ext", "1.3.0-pre", tp, true, "^1.90.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "ext", "2.0.0", tp, false, "^1.200.0", &[], &[]);

    let raw = g.entries.get("pub.ext").unwrap();
    let release = resolve_compatible_gallery_version(raw, tp, false, "1.151.0", None, &g).unwrap();
    assert_eq!(release["version"], "1.2.0");
    assert_eq!(release["properties"]["targetPlatform"], tp);
    assert_eq!(release["assets"]["download"]["uri"], u_exact);

    let pre = resolve_compatible_gallery_version(raw, tp, true, "1.151.0", None, &g).unwrap();
    assert_eq!(pre["version"], "1.3.0-pre");
    assert_eq!(pre["properties"]["isPreReleaseVersion"], true);
    assert_eq!(pre["assets"]["download"]["uri"], u_pre);

    // Reglas de engines.vscode.
    assert!(is_engine_valid("*", "1.151.0", None));
    assert!(is_engine_valid("^1.80.0", "1.151.0", None));
    assert!(is_engine_valid(">=1.151.0", "1.151.0", None));
    assert!(is_engine_valid("1.151.x", "1.151.4", None));
    assert!(!is_engine_valid("^1.152.0", "1.151.0", None));
    assert!(!is_engine_valid("^2.0.0", "1.151.0", None));
    assert!(!is_engine_valid("1.150.x", "1.151.0", None));

    // Configuracion desde product.json junto a builtin_dir y respaldo port/product.json.
    let wb_dir = root.path().join("wb");
    let builtin_dir = wb_dir.join("extensions");
    fs::create_dir_all(&builtin_dir).unwrap();
    let (port_url, _) = load_product_config(&builtin_dir);
    assert_eq!(port_url, "https://open-vsx.org/vscode/gallery");

    fs::write(
        wb_dir.join("product.json"),
        json!({
            "version": "1.160.0",
            "extensionsGallery": { "serviceUrl": "https://sub.open-vsx.org/vscode/gallery/" }
        })
        .to_string(),
    )
    .unwrap();
    let (cfg_url, cfg_pv) = load_product_config(&builtin_dir);
    assert_eq!(cfg_url, "https://sub.open-vsx.org/vscode/gallery");
    assert_eq!(cfg_pv.version, "1.160.0");
}

#[test]
fn desinstalar_paquete_conserva_hija_con_dependiente() {
    let root = tempfile::tempdir().unwrap();
    let mut g = MockGallery::default();
    let pack_uri = g.add_vsix_version(root.path(), "pub", "pack", "1.0.0", "universal", false, "^1.80.0", &[], &["pub.c1", "pub.c2"]);
    g.add_vsix_version(root.path(), "pub", "c1", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
    g.add_vsix_version(root.path(), "pub", "c2", "1.0.0", "universal", false, "^1.80.0", &[], &[]);
    let other_uri = g.add_vsix_version(root.path(), "pub", "other", "1.0.0", "universal", false, "^1.80.0", &["pub.c1"], &[]);

    let mgr = mock_manager(root.path(), Arc::new(g));
    let pack_local = mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &pack_uri))]))
        .unwrap()
        .into_json();
    let other_local = mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "other", "1.0.0", &other_uri))]))
        .unwrap()
        .into_json();

    // Como `pub.other` depende de `pub.c1`, desinstalar `pub.pack` falla y conserva la hija.
    assert!(mgr.call("uninstall", Value::Array(vec![Value::Json(pack_local.clone())])).is_err());
    let after_blocked = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(after_blocked.as_array().unwrap().len(), 4);

    // Con `donotIncludePack: true` desinstala solo el paquete y deja las hijas intactas.
    mgr.call(
        "uninstall",
        Value::Array(vec![Value::Json(pack_local.clone()), Value::Json(json!({ "donotIncludePack": true }))]),
    )
    .unwrap();
    let after_no_pack = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    let ids_no_pack: HashSet<&str> = after_no_pack
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["identifier"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids_no_pack, HashSet::from(["pub.c1", "pub.c2", "pub.other"]));

    // Reinstala el paquete y desinstala junto al dependiente en `uninstallExtensions`: quita todo el paquete y `other`.
    let pack_local2 = mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &pack_uri))]))
        .unwrap()
        .into_json();
    mgr.call(
        "uninstallExtensions",
        Value::Array(vec![Value::Array(vec![
            Value::Json(json!({ "extension": pack_local2 })),
            Value::Json(json!({ "extension": other_local })),
        ])]),
    )
    .unwrap();
    let after_all = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert!(after_all.as_array().unwrap().is_empty());

    // Con `donotCheckDependents: true` permite desinstalar aunque exista dependiente.
    let pack_local3 = mgr
        .call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "pack", "1.0.0", &pack_uri))]))
        .unwrap()
        .into_json();
    mgr.call("installFromGallery", Value::Array(vec![Value::Json(gallery_arg("pub", "other", "1.0.0", &other_uri))])).unwrap();
    mgr.call(
        "uninstall",
        Value::Array(vec![Value::Json(pack_local3), Value::Json(json!({ "donotCheckDependents": true }))]),
    )
    .unwrap();
    let after_force = mgr.call("getInstalled", Value::Array(vec![Value::Int(1)])).unwrap().into_json();
    assert_eq!(after_force.as_array().unwrap().len(), 1);
    assert_eq!(after_force[0]["identifier"]["id"], "pub.other");
}
