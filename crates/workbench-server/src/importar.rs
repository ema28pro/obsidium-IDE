//! Deteccion y lectura de configuracion y extensiones desde otros editores basados en VS Code.

use serde_json::{Value as Json, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct EditorDef {
    pub id: &'static str,
    pub nombre: &'static str,
    pub appdata: &'static str,
    pub perfil: &'static str,
}

pub const EDITORES: &[EditorDef] = &[
    EditorDef { id: "Code", nombre: "VS Code", appdata: "Code", perfil: ".vscode" },
    EditorDef { id: "Insiders", nombre: "VS Code Insiders", appdata: "Code - Insiders", perfil: ".vscode-insiders" },
    EditorDef { id: "VSCodium", nombre: "VSCodium", appdata: "VSCodium", perfil: ".vscode-oss" },
    EditorDef { id: "Cursor", nombre: "Cursor", appdata: "Cursor", perfil: ".cursor" },
    EditorDef { id: "Windsurf", nombre: "Windsurf", appdata: "Windsurf", perfil: ".windsurf" },
    EditorDef { id: "Antigravity", nombre: "Antigravity", appdata: "Antigravity", perfil: ".antigravity" },
    EditorDef { id: "AntigravityIDE", nombre: "Antigravity IDE", appdata: "Antigravity IDE", perfil: ".antigravity-ide" },
    EditorDef { id: "Trae", nombre: "Trae", appdata: "Trae", perfil: ".trae" },
    EditorDef { id: "Kiro", nombre: "Kiro", appdata: "Kiro", perfil: ".kiro" },
    EditorDef { id: "Positron", nombre: "Positron", appdata: "Positron", perfil: ".positron" },
];

pub trait RegistroImportar: Send + Sync {
    fn leer(&self) -> Option<String>;
    fn borrar(&self);
}

pub struct RegistroWindows;

#[cfg(windows)]
const CLAVE_INSTALADOR: &str = r"Software\Obsidium\Instalador";
#[cfg(windows)]
const VALOR_IMPORTAR: &str = "Importar";

impl RegistroImportar for RegistroWindows {
    fn leer(&self) -> Option<String> {
        #[cfg(windows)]
        {
            use winreg::RegKey;
            use winreg::enums::HKEY_CURRENT_USER;
            RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey(CLAVE_INSTALADOR)
                .ok()?
                .get_value::<String, _>(VALOR_IMPORTAR)
                .ok()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn borrar(&self) {
        #[cfg(windows)]
        {
            use winreg::RegKey;
            use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
            if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(CLAVE_INSTALADOR, KEY_SET_VALUE) {
                let _ = key.delete_value(VALOR_IMPORTAR);
            }
        }
    }
}

pub fn buscar_editor(id: &str) -> Option<&'static EditorDef> {
    EDITORES.iter().find(|editor| editor.id == id)
}

pub fn parse_pendiente(raw: &str) -> Option<Json> {
    let mut parts = raw.trim().split('|');
    let id = parts.next()?;
    let ajustes = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let extensiones = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    let editor = buscar_editor(id)?;
    Some(json!({
        "id": editor.id,
        "ajustes": ajustes,
        "extensiones": extensiones,
    }))
}

pub fn raices_sistema() -> (Option<PathBuf>, Option<PathBuf>) {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let perfil = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    (appdata, perfil)
}

pub fn estado_sistema(reg: &dyn RegistroImportar) -> Json {
    let (appdata, perfil) = raices_sistema();
    estado(reg, appdata.as_deref(), perfil.as_deref())
}

pub fn leer_editor_sistema(id: &str) -> Option<Json> {
    let (appdata, perfil) = raices_sistema();
    leer_editor(id, appdata.as_deref(), perfil.as_deref())
}

pub fn estado(reg: &dyn RegistroImportar, appdata: Option<&Path>, perfil: Option<&Path>) -> Json {
    let mut editores = Vec::new();
    for ed in EDITORES {
        let user_dir = appdata.map(|root| root.join(ed.appdata).join("User"));
        let settings_ok = user_dir.as_ref().is_some_and(|u| u.join("settings.json").is_file());
        let ext_path = perfil.map(|root| root.join(ed.perfil).join("extensions").join("extensions.json"));
        let ext_ok = ext_path.as_ref().is_some_and(|p| p.is_file());
        if !settings_ok && !ext_ok {
            continue;
        }
        let keybindings_ok = user_dir.as_ref().is_some_and(|u| u.join("keybindings.json").is_file());
        let snippets_ok = user_dir.as_ref().is_some_and(|u| !leer_snippets(&u.join("snippets")).is_empty());
        let extensiones = ext_path.as_deref().map(leer_extensiones).unwrap_or_default().len();
        editores.push(json!({
            "id": ed.id,
            "nombre": ed.nombre,
            "ajustes": settings_ok || keybindings_ok || snippets_ok,
            "extensiones": extensiones,
        }));
    }
    let pendiente = reg.leer().and_then(|raw| parse_pendiente(&raw)).unwrap_or(Json::Null);
    json!({
        "editores": editores,
        "pendiente": pendiente,
    })
}

pub fn leer_editor(id: &str, appdata: Option<&Path>, perfil: Option<&Path>) -> Option<Json> {
    let ed = buscar_editor(id)?;
    let user_dir = appdata.map(|root| root.join(ed.appdata).join("User"));
    let settings = user_dir.as_ref().and_then(|u| leer_texto(&u.join("settings.json")));
    let keybindings = user_dir.as_ref().and_then(|u| leer_texto(&u.join("keybindings.json")));
    let snippets: Vec<Json> = user_dir
        .as_ref()
        .map(|u| leer_snippets(&u.join("snippets")))
        .unwrap_or_default()
        .into_iter()
        .map(|(nombre, texto)| json!({ "nombre": nombre, "texto": texto }))
        .collect();
    let extensiones = perfil
        .map(|root| leer_extensiones(&root.join(ed.perfil).join("extensions").join("extensions.json")))
        .unwrap_or_default();
    let deshabilitadas = user_dir
        .as_ref()
        .map(|u| leer_deshabilitadas(&u.join("globalStorage").join("state.vscdb")))
        .unwrap_or_default();
    Some(json!({
        "settings": settings,
        "keybindings": keybindings,
        "snippets": snippets,
        "extensiones": extensiones,
        "deshabilitadas": deshabilitadas,
    }))
}

fn leer_texto(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn leer_extensiones(path: &Path) -> Vec<String> {
    let Some(raw) = leer_texto(path) else {
        return Vec::new();
    };
    let Ok(Json::Array(items)) = serde_json::from_str::<Json>(&raw) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for item in items {
        let Some(id) = item
            .get("identifier")
            .and_then(|v| v.get("id"))
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if seen.insert(id.to_ascii_lowercase()) {
            ids.push(id.to_owned());
        }
    }
    ids
}

fn leer_deshabilitadas(db_path: &Path) -> Vec<String> {
    if !db_path.is_file() {
        return Vec::new();
    }
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Vec::new();
    };
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?1",
            ["extensionsIdentifiers/disabled"],
            |row| {
                let text = match row.get_ref(0)? {
                    rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => {
                        String::from_utf8_lossy(b).into_owned()
                    }
                    _ => String::new(),
                };
                Ok(text)
            },
        )
        .ok();
    let Some(raw) = raw else {
        return Vec::new();
    };
    let Ok(Json::Array(items)) = serde_json::from_str::<Json>(&raw) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for item in items {
        let Some(id) = item
            .get("id")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if seen.insert(id.to_ascii_lowercase()) {
            ids.push(id.to_owned());
        }
    }
    ids
}

fn leer_snippets(snippets_dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(snippets_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !ext.eq_ignore_ascii_case("json") && !ext.eq_ignore_ascii_case("code-snippets") {
            continue;
        }
        let nombre = entry.file_name().to_string_lossy().into_owned();
        if let Some(texto) = leer_texto(&path) {
            out.push((nombre, texto));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct MockReg(Mutex<Option<String>>);

    impl RegistroImportar for MockReg {
        fn leer(&self) -> Option<String> {
            self.0.lock().unwrap().clone()
        }

        fn borrar(&self) {
            *self.0.lock().unwrap() = None;
        }
    }

    #[test]
    fn detecta_por_settings_o_extensions() {
        let root = tempfile::tempdir().unwrap();
        let appdata = root.path().join("appdata");
        let perfil = root.path().join("perfil");

        std::fs::create_dir_all(appdata.join("Code/User")).unwrap();
        std::fs::write(appdata.join("Code/User/settings.json"), r#"{"editor.tabSize": 2}"#).unwrap();

        std::fs::create_dir_all(perfil.join(".vscode-oss/extensions")).unwrap();
        std::fs::write(
            perfil.join(".vscode-oss/extensions/extensions.json"),
            r#"[{"identifier":{"id":"mechatroner.rainbow-csv"}}]"#,
        )
        .unwrap();

        // Carpeta sin settings.json ni extensions.json no cuenta como detectada.
        std::fs::create_dir_all(appdata.join("Cursor/User")).unwrap();
        std::fs::write(appdata.join("Cursor/User/keybindings.json"), "[]").unwrap();

        let reg = MockReg(Mutex::new(Some("VSCodium|1|1".into())));
        let res = estado(&reg, Some(&appdata), Some(&perfil));
        let editores = res["editores"].as_array().unwrap();
        assert_eq!(editores.len(), 2);
        assert_eq!(editores[0], json!({ "id": "Code", "nombre": "VS Code", "ajustes": true, "extensiones": 0 }));
        assert_eq!(editores[1], json!({ "id": "VSCodium", "nombre": "VSCodium", "ajustes": false, "extensiones": 1 }));
        assert_eq!(res["pendiente"], json!({ "id": "VSCodium", "ajustes": true, "extensiones": true }));
    }

    #[test]
    fn lee_extensiones_sin_duplicados_y_snippets() {
        let root = tempfile::tempdir().unwrap();
        let appdata = root.path().join("appdata");
        let perfil = root.path().join("perfil");

        let user = appdata.join("Antigravity IDE/User");
        std::fs::create_dir_all(user.join("snippets")).unwrap();
        std::fs::write(user.join("settings.json"), "\u{feff}// comentario\n{\"a\":1}").unwrap();
        std::fs::write(user.join("keybindings.json"), "[{\"key\":\"ctrl+k\",\"command\":\"noop\"}]").unwrap();
        std::fs::write(user.join("snippets/rust.json"), "{}").unwrap();
        std::fs::write(user.join("snippets/global.code-snippets"), "{}").unwrap();
        std::fs::write(user.join("snippets/ignorar.txt"), "no").unwrap();

        let ext_dir = perfil.join(".antigravity-ide/extensions");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("extensions.json"),
            "\u{feff}[{\"identifier\":{\"id\":\"a.b\"}},{\"identifier\":{\"id\":\"A.B\"}},{\"identifier\":{\"id\":\"c.d\"}},{\"identifier\":{}}]",
        )
        .unwrap();

        let data = leer_editor("AntigravityIDE", Some(&appdata), Some(&perfil)).unwrap();
        assert_eq!(data["settings"], "// comentario\n{\"a\":1}");
        assert_eq!(data["keybindings"], "[{\"key\":\"ctrl+k\",\"command\":\"noop\"}]");
        assert_eq!(
            data["snippets"],
            json!([
                { "nombre": "global.code-snippets", "texto": "{}" },
                { "nombre": "rust.json", "texto": "{}" },
            ])
        );
        assert_eq!(data["extensiones"], json!(["a.b", "c.d"]));
        assert_eq!(data["deshabilitadas"], json!([]));
    }

    #[test]
    fn lee_deshabilitadas_desde_state_vscdb() {
        let root = tempfile::tempdir().unwrap();
        let appdata = root.path().join("appdata");
        let perfil = root.path().join("perfil");
        let global = appdata.join("Code/User/globalStorage");
        std::fs::create_dir_all(&global).unwrap();

        let db_path = global.join("state.vscdb");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);").unwrap();
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            ["extensionsIdentifiers/disabled", r#"[{"id":"a.b"},{"id":"A.B"},{"id":"c.d"},{"id":""}]"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            ["secret.token", "no-debe-leerse"],
        )
        .unwrap();
        drop(conn);

        let data = leer_editor("Code", Some(&appdata), Some(&perfil)).unwrap();
        assert_eq!(data["deshabilitadas"], json!(["a.b", "c.d"]));
    }

    #[test]
    fn rechaza_id_desconocido_y_registro_invalido() {
        let root = tempfile::tempdir().unwrap();
        for bad in ["", "Desconocido", "../Code", "Code/..", "code"] {
            assert!(leer_editor(bad, Some(root.path()), Some(root.path())).is_none(), "{bad}");
        }
        assert_eq!(parse_pendiente("Code|1|0"), Some(json!({ "id": "Code", "ajustes": true, "extensiones": false })));
        for bad in ["", "Desconocido|1|1", "Code|2|1", "Code|1", "Code|1|1|1"] {
            assert_eq!(parse_pendiente(bad), None, "{bad}");
        }
    }
}
