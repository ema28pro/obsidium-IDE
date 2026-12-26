use super::*;

#[test]
fn secretos_y_urls() {
    assert!(same_secret("abc", "abc"));
    assert!(!same_secret("abc", "abd"));
    assert!(!same_secret("abc", "ab"));
    assert_eq!(encode_component("/c:/mi carpeta"), "/c%3A/mi%20carpeta");
    assert_eq!(html_attribute("\"<&"), "&quot;&lt;&amp;");
}

#[test]
fn nls_solo_con_paquete_instalado() {
    let dir = tempfile::tempdir().unwrap();
    let server = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("datos"), 0).unwrap();
    let get = |cookie: &str| {
        let raw = format!("GET / HTTP/1.1\r\nCookie: {cookie}\r\n\r\n");
        Request::read(&mut raw.as_bytes()).unwrap().unwrap()
    };
    let english = server.shared.html();
    assert_eq!(server.shared.nls_tag(&get("vscode.nls.locale=es")), "");
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    std::fs::write(dir.path().join("out/nls.keys.json"), r#"[["vs/a",["uno"]]]"#).unwrap();
    std::fs::write(dir.path().join("out/nls.messages.json"), r#"["One"]"#).unwrap();
    let pack = dir.path().join("datos/extensions/pack-es");
    std::fs::create_dir_all(pack.join("t")).unwrap();
    std::fs::write(pack.join("t/main.json"), r#"{"contents":{"vs/a":{"uno":"Uno"}}}"#).unwrap();
    let manifest = r#"{"version":"1.0.0","contributes":{"localizations":[{"languageId":"es","translations":[{"id":"vscode","path":"./t/main.json"}]}]}}"#;
    std::fs::write(pack.join("package.json"), manifest).unwrap();
    let tag = server.shared.nls_tag(&get("a=b; vscode.nls.locale=es"));
    assert!(tag.starts_with("<script src=\"/nls.js?l=es&v="), "{tag}");
    let html = server.shared.html_with(&tag);
    assert!(html.find("/nls.js").unwrap() < html.find("workbench.js").unwrap());
    assert_eq!(server.shared.html_with(&server.shared.nls_tag(&get("vscode.nls.locale=en"))), english);
    assert_eq!(server.shared.html_with(&server.shared.nls_tag(&get("vscode.nls.locale=../es"))), english);
}

#[test]
fn workspace_trust_activo_por_defecto_y_configurable() {
    let dir = tempfile::tempdir().unwrap();
    let on = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("d1"), 0).unwrap();
    assert!(on.shared.html().contains("&quot;enableWorkspaceTrust&quot;:true"));
    let off = crate::bind_with_trust(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("d2"), 0, false).unwrap();
    assert!(off.shared.html().contains("&quot;enableWorkspaceTrust&quot;:false"));
}

#[test]
fn sin_copilot_desactiva_chat_en_product_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let server = crate::bind(dir.path().to_path_buf(), dir.path().join("b.js"), dir.path().join("datos"), 0).unwrap();
    assert!(server.shared.html().contains("&quot;defaultChatAgent&quot;:null"));

    let copilot_dir = dir.path().join("extensions/copilot");
    std::fs::create_dir_all(&copilot_dir).unwrap();
    std::fs::write(copilot_dir.join("package.json"), "{}").unwrap();
    assert!(!server.shared.html().contains("defaultChatAgent"));
}
