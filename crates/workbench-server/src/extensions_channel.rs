//! `remoteExtensionsScanner`: extensiones integradas e instaladas, segun `remoteExtensionsScanner.ts`.

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::environment::remote_uri;
use crate::extension_management::uri_json_to_path;
use crate::value::Value;
use serde_json::{Map, Value as Json, json};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct ExtensionsScanner {
    pub builtin_dir: PathBuf,
    pub user_dir: PathBuf,
    pub authority: String,
}

impl Channel for ExtensionsScanner {
    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        match command {
            "whenExtensionsReady" => Ok(Value::Json(json!({ "failed": [] }))),
            "scanExtensions" => {
                // [idioma, perfil, del area de trabajo, en desarrollo, paquete de idioma]
                let args = arg.as_array().unwrap_or(&[]);
                let language = args.first().and_then(Value::as_str).unwrap_or("en");
                let paths = |index: usize| locations(args.get(index));
                Ok(Value::Json(self.scan(language, &paths(2), &paths(3))))
            }
            _ => Err(IpcError::new("Error", format!("Comando no disponible: {command}"))),
        }
    }

    fn listen(&self, event: &str, _arg: Value, _sink: EventSink) -> Result<Subscription, IpcError> {
        Err(IpcError::new("Error", format!("Evento no disponible: {event}")))
    }
}

impl ExtensionsScanner {
    fn scan(&self, language: &str, workspace: &[PathBuf], development: &[PathBuf]) -> Json {
        let obsolete = read_object(&self.user_dir.join(".obsolete"));
        // Paquete del idioma pedido: traduce los textos de las extensiones (`translations/extensions/*`).
        let pack = crate::nls::locale(language).and_then(|locale| crate::nls::find_pack(&self.user_dir, &locale));
        let mut found: BTreeMap<String, Json> = BTreeMap::new();
        // Las del usuario van despues: a igual version sustituyen a la integrada.
        for (dir, builtin) in [(&self.builtin_dir, true), (&self.user_dir, false)] {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let (path, folder) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
                if folder.starts_with('.') || folder.ends_with(".vsctmp") || folder == "node_modules" || !path.is_dir() || (!builtin && obsolete.get(&folder) == Some(&Json::Bool(true))) {
                    continue;
                }
                let Some((id, extension)) = self.read(&path, builtin, language, pack.as_ref()) else {
                    eprintln!("[workbench] extension ignorada, package.json no valido: {}", path.display());
                    continue;
                };
                let newer = found.get(&id).is_none_or(|old| compare_versions(&extension["version"], &old["version"]).is_ge());
                if newer {
                    found.insert(id, extension);
                }
            }
        }
        for (dirs, developed) in [(workspace, false), (development, true)] {
            for dir in dirs.iter().flat_map(|dir| one_or_multiple(dir)) {
                let Some((id, mut extension)) = self.read(&dir, false, language, pack.as_ref()) else { continue };
                if developed {
                    extension["isUnderDevelopment"] = true.into();
                    // Una integrada en desarrollo sigue siendo integrada.
                    extension["isBuiltin"] = found.get(&id).is_some_and(|old| old["isBuiltin"] == true).into();
                }
                found.insert(id, extension);
            }
        }
        found.into_values().collect()
    }

    fn read(&self, dir: &Path, builtin: bool, language: &str, pack: Option<&crate::nls::Pack>) -> Option<(String, Json)> {
        let mut manifest = read_object(&dir.join("package.json"));
        let text = |key: &str| manifest.get(key)?.as_str().filter(|text| !text.is_empty());
        let id = format!("{}.{}", text("publisher")?, text("name")?);
        text("version")?;
        manifest.get("engines")?.get("vscode")?.as_str()?;

        let mut messages = read_object(&dir.join("package.nls.json"));
        messages.extend(read_object(&dir.join(format!("package.nls.{}.json", language.to_lowercase()))));
        if let Some(pack) = pack {
            messages.extend(pack.package_messages(&id));
        }
        let metadata = manifest.remove("__metadata").unwrap_or_default();
        manifest.values_mut().for_each(|value| localize(value, &messages));
        for (section, nested) in [("menus", true), ("views", true), ("keybindings", false)] {
            match manifest.get_mut("contributes").and_then(|contributes| contributes.get_mut(section)) {
                Some(Json::Object(groups)) if nested => groups.values_mut().for_each(remote_when),
                Some(items) if !nested => remote_when(items),
                _ => {}
            }
        }

        let mut extension = json!({
            "id": id,
            "identifier": { "value": id, "_lower": id.to_lowercase() },
            "isBuiltin": builtin,
            "isUserBuiltin": false,
            "isUnderDevelopment": false,
            "extensionLocation": remote_uri(&self.authority, dir),
            "targetPlatform": metadata["targetPlatform"].as_str().unwrap_or("undefined"),
            "preRelease": metadata["preRelease"] == true,
        });
        for key in ["publisherDisplayName"] {
            if let Some(value) = metadata.get(key) {
                extension[key] = value.clone();
            }
        }
        if let Some(uuid) = metadata.get("id") {
            extension["uuid"] = uuid.clone();
        }
        extension.as_object_mut()?.extend(manifest);
        Some((id.to_lowercase(), extension))
    }
}

/// Rutas de una lista de URI que llega por el protocolo.
fn locations(uris: Option<&Value>) -> Vec<PathBuf> {
    let uris = uris.cloned().map(Value::into_json).unwrap_or_default();
    uris.as_array().into_iter().flatten().filter_map(|uri| uri_json_to_path(uri).ok()).collect()
}

/// `scanOneOrMultipleExtensions`: la propia carpeta, o las extensiones que contiene.
fn one_or_multiple(dir: &Path) -> Vec<PathBuf> {
    if dir.join("package.json").is_file() {
        return vec![dir.to_path_buf()];
    }
    let children = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    children.filter(|path| path.join("package.json").is_file()).collect()
}

/// Objeto JSON del archivo, o vacio si falta o no es valido. Algunos llevan BOM.
pub(crate) fn read_object(path: &Path) -> Map<String, Json> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
}

/// Sustituye `%clave%` por su texto, que puede ser `{ message, comment }`.
pub(crate) fn localize(value: &mut Json, messages: &Map<String, Json>) {
    match value {
        Json::String(text) => {
            let key = text.strip_prefix('%').and_then(|rest| rest.strip_suffix('%'));
            let message = key.and_then(|key| messages.get(key));
            if let Some(message) = message.and_then(|m| m.as_str().or_else(|| m["message"].as_str())) {
                *text = message.to_owned();
            }
        }
        Json::Array(items) => items.iter_mut().for_each(|item| localize(item, messages)),
        Json::Object(fields) => fields.values_mut().for_each(|field| localize(field, messages)),
        _ => {}
    }
}

/// `_massageWhenConditions`: aqui los archivos locales tienen el esquema `vscode-remote`.
fn remote_when(items: &mut Json) {
    let items = match items {
        Json::Array(items) => items.as_mut_slice(),
        item => std::slice::from_mut(item),
    };
    for item in items {
        if let Some(Json::String(when)) = item.get_mut("when") {
            *when = remote_scheme(when);
        }
    }
}

fn remote_scheme(when: &str) -> String {
    const KEY: &str = "resourceScheme";
    let mut parts = when.split(KEY);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(KEY);
        let trimmed = part.trim_start();
        let is_comparison = ["==", "!=", "=~"].iter().any(|operator| trimmed.starts_with(operator));
        // El valor llega hasta el siguiente operador logico; dentro de una regex `|` es sencillo.
        let end = ["&&", "||"].iter().filter_map(|operator| part.find(operator)).min().unwrap_or(part.len());
        let (value, rest) = part.split_at(if is_comparison { end } else { 0 });
        out.push_str(&value.replace("file", "vscode-remote"));
        out.push_str(rest);
    }
    out
}

/// Orden de semver: numeros por valor, y una version previa va antes que la final.
pub(crate) fn compare_versions(a: &Json, b: &Json) -> Ordering {
    let parse = |version: &Json| {
        let text = version.as_str().unwrap_or_default().split('+').next().unwrap_or_default().to_owned();
        let (numbers, previous) = text.split_once('-').map_or((text.as_str(), None), |(n, p)| (n, Some(p)));
        let numbers: Vec<u64> = numbers.split('.').map(|part| part.parse().unwrap_or(0)).collect();
        (numbers, previous.is_none(), previous.map(str::to_owned))
    };
    parse(a).cmp(&parse(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_en_desarrollo() {
        let root = std::env::temp_dir().join(format!("obsidium-dev-{}", std::process::id()));
        let write = |dir: &str, version: &str| {
            let dir = root.join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let manifest = json!({ "publisher": "acme", "name": "Demo", "version": version, "engines": { "vscode": "*" } });
            std::fs::write(dir.join("package.json"), manifest.to_string()).unwrap();
            dir
        };
        write("user/acme.demo-2.0.0", "2.0.0");
        let developed = write("dev/demo", "1.0.0");
        let scanner = ExtensionsScanner { builtin_dir: root.join("builtin"), user_dir: root.join("user"), authority: "a".into() };
        // Sustituye a la instalada aunque sea mas antigua, y vale indicar la carpeta que la contiene.
        for dir in [developed, root.join("dev")] {
            let uris = Value::Array(vec![Value::Json(remote_uri("a", &dir))]);
            let arg = Value::Array(vec![Value::String("en".into()), Value::Undefined, Value::Undefined, uris]);
            let found = scanner.call("scanExtensions", arg).unwrap().into_json();
            assert_eq!(found.as_array().unwrap().len(), 1);
            assert_eq!((&found[0]["version"], &found[0]["isUnderDevelopment"]), (&json!("1.0.0"), &json!(true)));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    fn write(dir: &Path, folder: &str, manifest: Json) {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("package.json"), manifest.to_string()).unwrap();
    }

    fn manifest(name: &str, version: &str) -> Json {
        json!({ "name": name, "publisher": "Pub", "version": version, "engines": { "vscode": "*" } })
    }

    #[test]
    fn combina_integradas_y_del_usuario() {
        let root = tempfile::tempdir().unwrap();
        let (builtin, user) = (root.path().join("b"), root.path().join("u"));
        write(&builtin, "a", manifest("A", "1.9.0"));
        write(&builtin, "c", manifest("c", "2.0.0"));
        write(&user, "a-1.10.0", manifest("a", "1.10.0"));
        write(&user, "a-1.2.0", manifest("a", "1.2.0"));
        write(&user, "c-1.0.0", manifest("c", "1.0.0"));
        write(&user, "vieja", manifest("vieja", "1.0.0"));
        write(&user, "rota", json!({ "name": "x" }));
        // Lo que queda de una reinstalacion que no pudo borrar la carpeta anterior.
        write(&user, "a-1.10.0.0a1b2c.vsctmp", manifest("a", "9.0.0"));
        std::fs::write(user.join(".obsolete"), r#"{"vieja":true}"#).unwrap();
        let scanner = ExtensionsScanner { builtin_dir: builtin, user_dir: user, authority: "127.0.0.1:1".into() };
        let found = scanner.scan("es", &[], &[]);
        let summary: Vec<_> = found.as_array().unwrap().iter().map(|e| (e["version"].as_str().unwrap(), e["isBuiltin"] == true)).collect();
        assert_eq!(summary, [("1.10.0", false), ("2.0.0", true)]);
        assert_eq!(found[0]["extensionLocation"]["scheme"], "vscode-remote");
        assert_eq!(found[0]["identifier"]["_lower"], "pub.a");
    }

    #[test]
    fn traduce_y_adapta_condiciones() {
        let root = tempfile::tempdir().unwrap();
        let mut value = manifest("a", "1.0.0");
        value["displayName"] = json!("%nombre%");
        value["description"] = json!("%falta%");
        value["contributes"] = json!({ "menus": { "x": [{ "when": "resourceScheme == file && viewItem == file" }] } });
        write(root.path(), "a", value);
        std::fs::write(root.path().join("a/package.nls.json"), r#"{"nombre":"Name"}"#).unwrap();
        std::fs::write(root.path().join("a/package.nls.es.json"), r#"{"nombre":{"message":"Nombre"}}"#).unwrap();
        let scanner = ExtensionsScanner { builtin_dir: root.path().into(), user_dir: root.path().join("no"), authority: "h".into() };
        let found = scanner.scan("es", &[], &[]);
        assert_eq!(found[0]["displayName"], "Nombre");
        assert_eq!(found[0]["description"], "%falta%");
        assert_eq!(found[0]["contributes"]["menus"]["x"][0]["when"], "resourceScheme == vscode-remote && viewItem == file");
    }

    #[test]
    fn esquema_en_condiciones() {
        assert_eq!(remote_scheme("resourceScheme =~ /^file$|^git$/ || a"), "resourceScheme =~ /^vscode-remote$|^git$/ || a");
        assert_eq!(remote_scheme("resourceScheme in files"), "resourceScheme in files");
        assert_eq!(remote_scheme("profile"), "profile");
    }

    #[test]
    fn versiones() {
        let order = |a: &str, b: &str| compare_versions(&json!(a), &json!(b));
        assert_eq!(order("1.10.0", "1.9.9"), Ordering::Greater);
        assert_eq!(order("1.0.0-beta", "1.0.0"), Ordering::Less);
        assert_eq!(order("1.0.0+x", "1.0.0"), Ordering::Equal);
    }
}
