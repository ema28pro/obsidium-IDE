//! Deteccion y lectura de configuracion y extensiones desde otros editores basados en VS Code.

use serde_json::{Value as Json, json};
use std::collections::HashSet;
use std::io;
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

pub fn copiar_ajustes_sistema(id: &str, destino: &Destino) -> Option<io::Result<bool>> {
    copiar_ajustes(id, raices_sistema().0.as_deref(), destino)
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

/// Las extensiones de otro editor y cuales tenia deshabilitadas.
pub fn leer_editor(id: &str, appdata: Option<&Path>, perfil: Option<&Path>) -> Option<Json> {
    let ed = buscar_editor(id)?;
    let extensiones = perfil
        .map(|root| leer_extensiones(&root.join(ed.perfil).join("extensions").join("extensions.json")))
        .unwrap_or_default();
    let deshabilitadas = appdata
        .map(|root| leer_deshabilitadas(&root.join(ed.appdata).join("User").join("globalStorage").join("state.vscdb")))
        .unwrap_or_default();
    Some(json!({ "extensiones": extensiones, "deshabilitadas": deshabilitadas }))
}

/// Carpetas donde quedan los ajustes, los atajos y los fragmentos: la del perfil o la general, segun lo que comparta.
pub struct Destino {
    pub settings: PathBuf,
    pub keybindings: PathBuf,
    pub snippets: PathBuf,
}

impl Destino {
    /// `perfil` da el perfil de cada cosa; vacio es el general.
    pub fn new<'a>(user: &Path, perfil: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        let carpeta = |que: &str| match perfil(que).unwrap_or_default() {
            "" => Some(user.to_path_buf()),
            id if id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => Some(user.join("profiles").join(id)),
            _ => None,
        };
        Some(Self { settings: carpeta("settings")?, keybindings: carpeta("keybindings")?, snippets: carpeta("snippets")? })
    }
}

/// `None` si no existe el editor; `false` si no habia nada que copiar.
pub fn copiar_ajustes(id: &str, appdata: Option<&Path>, destino: &Destino) -> Option<io::Result<bool>> {
    let origen = appdata?.join(buscar_editor(id)?.appdata).join("User");
    let mut archivos = Vec::new();
    for (nombre, carpeta) in [("settings.json", &destino.settings), ("keybindings.json", &destino.keybindings)] {
        if let Some(texto) = leer_texto(&origen.join(nombre)) {
            archivos.push((carpeta.join(nombre), texto));
        }
    }
    for (nombre, texto) in leer_snippets(&origen.join("snippets")) {
        archivos.push((destino.snippets.join("snippets").join(nombre), texto));
    }
    Some(archivos.iter().try_for_each(|(archivo, texto)| guardar(archivo, texto)).map(|()| !archivos.is_empty()))
}

/// Deja al lado una copia de lo que hubiera. Si la copia falla, no se toca el original.
fn guardar(archivo: &Path, texto: &str) -> io::Result<()> {
    let junto = |sufijo: &str| {
        let mut nombre = archivo.as_os_str().to_owned();
        nombre.push(sufijo);
        PathBuf::from(nombre)
    };
    match std::fs::read(archivo) {
        // Ya importado: repetirlo pisaria la copia del original.
        Ok(actual) if actual == texto.as_bytes() => return Ok(()),
        Ok(actual) if !actual.trim_ascii().is_empty() => {
            std::fs::copy(archivo, junto(".antes-de-importar"))?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::create_dir_all(archivo.parent().unwrap_or(Path::new("")))?,
        Err(error) => return Err(error),
    }
    // La interfaz ignora los `.vsctmp` (userFiles.ts). Con el cambio de nombre no queda nunca a medias.
    let temporal = junto(".vsctmp");
    std::fs::write(&temporal, texto).and_then(|()| std::fs::rename(&temporal, archivo)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporal);
    })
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
    fn copia_los_ajustes_y_lee_extensiones_sin_duplicados() {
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
        assert_eq!(data, json!({ "extensiones": ["a.b", "c.d"], "deshabilitadas": [] }));

        let nuestro = root.path().join("nuestro/User");
        std::fs::create_dir_all(&nuestro).unwrap();
        std::fs::write(nuestro.join("settings.json"), "{\"original\":true}").unwrap();
        // Este perfil comparte los atajos con el general.
        let destino = Destino::new(&nuestro, |que| (que == "snippets").then_some("-1a2b")).unwrap();
        let leer = |archivo: &str| std::fs::read_to_string(nuestro.join(archivo)).unwrap();
        for _ in 0..2 {
            assert!(copiar_ajustes("AntigravityIDE", Some(&appdata), &destino).unwrap().unwrap());
            assert_eq!(leer("settings.json"), "// comentario\n{\"a\":1}");
            // Repetirla no pisa la copia del original.
            assert_eq!(leer("settings.json.antes-de-importar"), "{\"original\":true}");
        }
        assert_eq!(leer("keybindings.json"), "[{\"key\":\"ctrl+k\",\"command\":\"noop\"}]");
        assert_eq!(std::fs::read_dir(nuestro.join("profiles/-1a2b/snippets")).unwrap().count(), 2);
        assert_eq!(std::fs::read_dir(&nuestro).unwrap().count(), 4);

        assert!(!copiar_ajustes("Code", Some(&appdata), &destino).unwrap().unwrap());
        assert!(copiar_ajustes("Desconocido", Some(&appdata), &destino).is_none());
        for malo in ["..", "a/b", "a\\b", "C:"] {
            assert!(Destino::new(&nuestro, |_| Some(malo)).is_none(), "{malo}");
        }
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
