//! Paquetes de idioma: mezcla las traducciones de un paquete instalado sobre los textos en ingles del workbench.
//!
//! El build deja `out/nls.keys.json` (modulo -> claves) y `out/nls.messages.json` (ingles, en el mismo orden).
//! Con la cookie `vscode.nls.locale` se busca el paquete en las extensiones del usuario y se sirve un script
//! con `_VSCODE_NLS_MESSAGES`. Sin cookie, en ingles, sin paquete o con un paquete roto no se sirve nada: ingles.

use crate::extensions_channel::{compare_versions, read_object};
use serde_json::{Map, Value as Json};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

/// Cookie que escribe `localeService.ts` al elegir idioma.
pub const COOKIE: &str = "vscode.nls.locale";

pub struct Script {
    pub body: String,
    pub tag: String,
}

/// Paquete de idioma instalado: sus archivos de traduccion, siempre dentro de su carpeta.
pub struct Pack {
    pub language: String,
    main: Option<PathBuf>,
    extensions: HashMap<String, PathBuf>,
}

pub struct Nls {
    out_dir: PathBuf,
    extensions_dir: PathBuf,
    cache: Mutex<HashMap<String, (String, Option<Arc<Script>>)>>,
}

struct Resolved {
    language: String,
    main: PathBuf,
    tag: String,
}

/// Idioma de la cookie: solo `[a-z0-9-]`, sin rutas. `None` para ingles o cualquier valor raro.
pub fn locale(raw: &str) -> Option<String> {
    let text = raw.trim().to_ascii_lowercase();
    let valid = (2..=16).contains(&text.len())
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && !text.ends_with('-')
        && !text.contains("--")
        && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let english = text == "en" || text.starts_with("en-");
    (valid && !english).then_some(text)
}

/// Ruta de una traduccion del paquete: relativa y sin salir de su carpeta.
fn inside(dir: &Path, relative: &str) -> Option<PathBuf> {
    let relative = Path::new(relative.trim_start_matches("./"));
    let valid = relative.components().next().is_some() && relative.components().all(|part| matches!(part, Component::Normal(_)));
    valid.then(|| dir.join(relative))
}

/// Paquete instalado para `locale` (`es-mx` cae en `es`). Con varias versiones, la mas reciente.
pub fn find_pack(extensions_dir: &Path, locale: &str) -> Option<Pack> {
    let obsolete = read_object(&extensions_dir.join(".obsolete"));
    let mut found: Vec<(Json, PathBuf, Json)> = Vec::new();
    for entry in std::fs::read_dir(extensions_dir).into_iter().flatten().flatten() {
        let (dir, folder) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        if folder.starts_with('.') || obsolete.get(&folder) == Some(&Json::Bool(true)) || !dir.is_dir() {
            continue;
        }
        // Evita interpretar el package.json de las demas extensiones.
        let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else { continue };
        if !text.contains("\"localizations\"") {
            continue;
        }
        let Ok(manifest) = serde_json::from_str::<Json>(text.trim_start_matches('\u{feff}')) else { continue };
        for item in manifest["contributes"]["localizations"].as_array().into_iter().flatten() {
            found.push((manifest["version"].clone(), dir.clone(), item.clone()));
        }
    }
    let mut candidate = locale;
    loop {
        let best = found
            .iter()
            .filter(|(_, _, item)| item["languageId"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(candidate)))
            .max_by(|a, b| compare_versions(&a.0, &b.0));
        if let Some((_, dir, item)) = best {
            return Some(pack(dir, item, candidate));
        }
        candidate = candidate.rsplit_once('-')?.0;
    }
}

fn pack(dir: &Path, item: &Json, language: &str) -> Pack {
    let mut pack = Pack { language: language.to_ascii_lowercase(), main: None, extensions: HashMap::new() };
    for translation in item["translations"].as_array().into_iter().flatten() {
        let (Some(id), Some(path)) = (translation["id"].as_str(), translation["path"].as_str().and_then(|path| inside(dir, path))) else { continue };
        if id == "vscode" {
            pack.main = Some(path);
        } else {
            pack.extensions.insert(id.to_lowercase(), path);
        }
    }
    pack
}

impl Pack {
    /// Textos de `package.nls` de una extension integrada, si el paquete la traduce.
    pub fn package_messages(&self, extension_id: &str) -> Map<String, Json> {
        let path = self.extensions.get(&extension_id.to_lowercase());
        let translations = path.map(|path| read_object(path)).unwrap_or_default();
        translations.get("contents").and_then(|contents| contents.get("package")).and_then(Json::as_object).cloned().unwrap_or_default()
    }
}

/// Textos finales en el orden de `nls.keys.json`; lo que falta (o esta vacio) queda en ingles.
pub fn merge(keys: &[(String, Vec<String>)], english: &[String], translations: &Json) -> Option<Vec<String>> {
    if keys.iter().map(|(_, names)| names.len()).sum::<usize>() != english.len() {
        return None;
    }
    let contents = translations.get("contents")?.as_object()?;
    let mut messages = Vec::with_capacity(english.len());
    let mut index = 0;
    for (module, names) in keys {
        let module = contents.get(module).and_then(Json::as_object);
        for name in names {
            let text = module.and_then(|module| module.get(name)).and_then(Json::as_str).filter(|text| !text.is_empty());
            messages.push(text.map_or_else(|| english[index].clone(), str::to_owned));
            index += 1;
        }
    }
    Some(messages)
}

/// JSON solo ASCII (`\uXXXX`): el script llega igual sea cual sea su codificacion.
fn ascii_json(value: &Json) -> String {
    let mut out = String::new();
    let mut buffer = [0u16; 2];
    for ch in value.to_string().chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            for unit in ch.encode_utf16(&mut buffer).iter() {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

fn stamp(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{:x}-{:x}", meta.len(), modified.as_nanos()))
}

impl Nls {
    pub fn new(out_dir: PathBuf, extensions_dir: PathBuf) -> Self {
        Self { out_dir, extensions_dir, cache: Mutex::default() }
    }

    /// Idioma y version del script que toca servir, sin construirlo: solo mira el disco.
    pub fn version(&self, raw: &str) -> Option<(String, String)> {
        let resolved = self.resolve(raw)?;
        Some((resolved.language, resolved.tag))
    }

    fn resolve(&self, raw: &str) -> Option<Resolved> {
        let pack = find_pack(&self.extensions_dir, &locale(raw)?)?;
        let main = pack.main?;
        let tag = format!("{}-{}-{}", stamp(&main)?, stamp(&self.out_dir.join("nls.keys.json"))?, stamp(&self.out_dir.join("nls.messages.json"))?);
        Some(Resolved { language: pack.language, main, tag })
    }

    /// Script con los textos del idioma, o `None` (ingles). Se guarda en memoria mientras el paquete no cambie.
    pub fn script(&self, raw: &str) -> Option<Arc<Script>> {
        let resolved = self.resolve(raw)?;
        let cached = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&resolved.language).cloned();
        if let Some((_, script)) = cached.filter(|(tag, _)| *tag == resolved.tag) {
            return script;
        }
        let script = self.build(&resolved).map(Arc::new);
        if script.is_none() {
            eprintln!("[workbench] paquete de idioma {} no valido: se usa ingles", resolved.language);
        }
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(resolved.language, (resolved.tag, script.clone()));
        script
    }

    fn build(&self, resolved: &Resolved) -> Option<Script> {
        let read = |path: &Path| std::fs::read_to_string(path).ok();
        let keys: Vec<(String, Vec<String>)> = serde_json::from_str(&read(&self.out_dir.join("nls.keys.json"))?).ok()?;
        let english: Vec<String> = serde_json::from_str(&read(&self.out_dir.join("nls.messages.json"))?).ok()?;
        let translations: Json = serde_json::from_str(read(&resolved.main)?.trim_start_matches('\u{feff}')).ok()?;
        let messages = merge(&keys, &english, &translations)?;
        let body = format!(
            "globalThis._VSCODE_NLS_MESSAGES={};globalThis._VSCODE_NLS_LANGUAGE={};",
            ascii_json(&Json::from(messages)),
            ascii_json(&Json::from(resolved.language.as_str()))
        );
        Some(Script { body, tag: resolved.tag.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Entorno con un workbench de 3 textos y, si se pide, un paquete `es` con la traduccion indicada.
    fn setup(main: Option<&str>) -> (tempfile::TempDir, Nls) {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("nls.keys.json"), r#"[["vs/a",["uno","dos"]],["vs/b",["tres"]]]"#).unwrap();
        std::fs::write(out.join("nls.messages.json"), r#"["One","Two","Three"]"#).unwrap();
        let pack = root.path().join("extensions/ms-ceintl.vscode-language-pack-es-1.0.0");
        std::fs::create_dir_all(pack.join("translations")).unwrap();
        let manifest = json!({
            "name": "vscode-language-pack-es", "publisher": "MS-CEINTL", "version": "1.0.0", "engines": { "vscode": "*" },
            "contributes": { "localizations": [{ "languageId": "es", "translations": [
                { "id": "vscode", "path": "./translations/main.i18n.json" },
                { "id": "vscode.git", "path": "./translations/git.i18n.json" },
            ] }] },
        });
        std::fs::write(pack.join("package.json"), manifest.to_string()).unwrap();
        if let Some(main) = main {
            std::fs::write(pack.join("translations/main.i18n.json"), main).unwrap();
        }
        let nls = Nls::new(out, root.path().join("extensions"));
        (root, nls)
    }

    fn messages(script: &Script) -> Vec<String> {
        let list = script.body.strip_prefix("globalThis._VSCODE_NLS_MESSAGES=").unwrap().split_once(";globalThis").unwrap().0;
        serde_json::from_str(list).unwrap()
    }

    #[test]
    fn traduce_con_acentos() {
        let main = r#"{"contents":{"vs/a":{"uno":"Cerrar sesión","dos":"¿Añadir… 日本 😀?"},"vs/b":{"tres":"Tres"}}}"#;
        let (_root, nls) = setup(Some(main));
        let script = nls.script("es").unwrap();
        assert!(script.body.is_ascii(), "el script solo lleva ASCII");
        assert!(script.body.ends_with(";globalThis._VSCODE_NLS_LANGUAGE=\"es\";"));
        assert_eq!(messages(&script), ["Cerrar sesión", "¿Añadir… 日本 😀?", "Tres"]);
        assert_eq!(nls.version("ES-MX").unwrap(), ("es".to_owned(), script.tag.clone()));
    }

    #[test]
    fn clave_ausente_o_vacia_queda_en_ingles() {
        let (_root, nls) = setup(Some(r#"{"contents":{"vs/a":{"uno":"Uno","dos":""}}}"#));
        assert_eq!(messages(&nls.script("es").unwrap()), ["Uno", "Two", "Three"]);
    }

    #[test]
    fn idioma_desconocido_o_ingles() {
        let (_root, nls) = setup(Some(r#"{"contents":{}}"#));
        for raw in ["xx", "fr", "en", "en-gb", "EN-US", "pseudo", ""] {
            assert!(nls.script(raw).is_none(), "{raw}");
        }
        assert!(nls.script("es").is_some());
    }

    #[test]
    fn idioma_malicioso() {
        let (root, nls) = setup(Some(r#"{"contents":{}}"#));
        std::fs::write(root.path().join("secreto.json"), r#"{"contents":{}}"#).unwrap();
        let long = "a".repeat(100);
        for raw in ["../secreto", "es/../x", "es\\x", "..", "es%2f", "es;x", "es\0", "es-", "-es", "es--mx", "e s", "ñ", "es\r\nSet-Cookie: a=b", long.as_str()] {
            assert_eq!(locale(raw), None, "{raw:?}");
            assert!(nls.script(raw).is_none(), "{raw:?}");
        }
        assert_eq!(locale(" ES-mx "), Some("es-mx".into()));
    }

    #[test]
    fn paquete_corrupto_no_rompe() {
        for main in ["{ esto no es json", "[]", r#"{"contents":[]}"#, ""] {
            let (_root, nls) = setup(Some(main));
            assert!(nls.script("es").is_none(), "{main}");
        }
        // Sin el archivo principal, o con las tablas del build rotas o ausentes.
        let (_root, nls) = setup(None);
        assert!(nls.script("es").is_none());
        let (root, nls) = setup(Some(r#"{"contents":{}}"#));
        std::fs::write(root.path().join("out/nls.messages.json"), r#"["Solo uno"]"#).unwrap();
        assert!(nls.script("es").is_none());
        std::fs::remove_file(root.path().join("out/nls.keys.json")).unwrap();
        assert!(nls.script("es").is_none() && nls.version("es").is_none());
    }

    #[test]
    fn otras_extensiones_rotas_no_ocultan_el_paquete() {
        let (root, nls) = setup(Some(r#"{"contents":{}}"#));
        let broken = root.path().join("extensions/rota-1.0.0");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("package.json"), r#"{"localizations": ["#).unwrap();
        assert!(nls.script("es").is_some());
    }

    #[test]
    fn la_traduccion_no_sale_de_la_carpeta_del_paquete() {
        let (root, nls) = setup(None);
        std::fs::write(root.path().join("extensions/fuera.json"), r#"{"contents":{}}"#).unwrap();
        let manifest = root.path().join("extensions/ms-ceintl.vscode-language-pack-es-1.0.0/package.json");
        let text = std::fs::read_to_string(&manifest).unwrap().replace("./translations/main.i18n.json", "../fuera.json");
        std::fs::write(manifest, text).unwrap();
        assert!(nls.script("es").is_none());
        assert!(inside(Path::new("p"), "/etc/x").is_none() && inside(Path::new("p"), "").is_none());
    }

    #[test]
    fn se_guarda_y_se_renueva_si_el_paquete_cambia() {
        let (root, nls) = setup(Some(r#"{"contents":{"vs/a":{"uno":"Uno"}}}"#));
        let (first, again) = (nls.script("es").unwrap(), nls.script("es").unwrap());
        assert!(Arc::ptr_eq(&first, &again));
        let main = root.path().join("extensions/ms-ceintl.vscode-language-pack-es-1.0.0/translations/main.i18n.json");
        std::fs::write(main, r#"{"contents":{"vs/a":{"uno":"Uno cambiado"}}}"#).unwrap();
        let changed = nls.script("es").unwrap();
        assert_eq!(messages(&changed)[0], "Uno cambiado");
        assert_ne!(first.tag, changed.tag);
    }

    #[test]
    fn extensiones_integradas_leen_su_traduccion() {
        let (root, _nls) = setup(Some(r#"{"contents":{}}"#));
        let dir = root.path().join("extensions/ms-ceintl.vscode-language-pack-es-1.0.0/translations");
        std::fs::write(dir.join("git.i18n.json"), r#"{"contents":{"package":{"displayName":"Git en español"},"bundle":{}}}"#).unwrap();
        let pack = find_pack(&root.path().join("extensions"), "es").unwrap();
        assert_eq!(pack.package_messages("vscode.GIT")["displayName"], "Git en español");
        assert!(pack.package_messages("vscode.otra").is_empty());
    }
}
