//! Numera los textos traducibles de la interfaz al empaquetarla: `localize('clave', 'texto')` pasa a `localize(<indice>, 'texto')`.
//! Lo lanza `port/tools/build/nls-plugin.mjs` y habla con el por lineas JSON: una peticion por archivo y otra para terminar.
//! El texto en ingles se queda en la llamada: el servidor solo manda la tabla cuando hay otro idioma.

mod extract;

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

const WORKERS: usize = 4;
/// El analizador es recursivo y algun archivo de VS Code anida mucho.
const STACK_SIZE: usize = 64 * 1024 * 1024;

/// (modulo, clave) -> texto en ingles. El orden es el de los indices.
type Texts = BTreeMap<(String, String), String>;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    /// Cambia las claves de un archivo por marcadores: los indices no se saben hasta verlos todos.
    Extract { id: u64, module: String, text: String },
    /// Cambia los marcadores por indices en los archivos ya empaquetados y escribe las tablas en `out`.
    Finish { id: u64, out: PathBuf, files: Vec<PathBuf> },
}

#[derive(Default, Serialize)]
struct Response {
    id: u64,
    /// El codigo cambiado o el resumen final. Sin el, el archivo se queda como esta.
    text: Option<String>,
    error: Option<String>,
}

fn answer(request: Request, texts: &Mutex<Texts>) -> Response {
    let (id, result) = match request {
        Request::Extract { id, module, text } => {
            let result = extract::extract(&module, &text).map(|found| {
                let found = found?;
                let entries = found.texts.into_iter().map(|(key, message)| ((module.clone(), key), message));
                texts.lock().unwrap().extend(entries);
                Some(found.code)
            });
            (id, result.map_err(|error| format!("{module}: {error}")))
        }
        Request::Finish { id, out, files } => (id, finish(&texts.lock().unwrap(), &out, &files).map(Some).map_err(|error| error.to_string())),
    };
    match result {
        Ok(text) => Response { id, text, error: None },
        Err(error) => Response { id, text: None, error: Some(error) },
    }
}

fn finish(texts: &Texts, out: &Path, files: &[PathBuf]) -> Result<String, Box<dyn Error>> {
    let indexes: HashMap<String, usize> = texts.keys().enumerate().map(|(index, (module, key))| (format!("{module}#{key}"), index)).collect();
    let placeholder = Regex::new(r#"["'`]%%NLS:([^%]+)%%["'`]"#)?;
    let (mut replaced, mut before, mut after) = (0, 0, 0);
    for file in files {
        let code = std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))?;
        let indexed = placeholder.replace_all(&code, |found: &Captures| match indexes.get(&found[1]) {
            Some(index) => {
                replaced += 1;
                index.to_string()
            }
            None => found[0].to_string(),
        });
        if indexed != code {
            before += code.len();
            after += indexed.len();
            std::fs::write(file, indexed.as_bytes())?;
        }
    }

    let mut keys: Vec<(&str, Vec<&str>)> = Vec::new();
    for (module, key) in texts.keys().map(|(module, key)| (module.as_str(), key.as_str())) {
        match keys.last_mut() {
            Some((last, list)) if *last == module => list.push(key),
            _ => keys.push((module, vec![key])),
        }
    }
    let messages = serde_json::to_vec(&texts.values().collect::<Vec<_>>())?;
    std::fs::write(out.join("nls.keys.json"), serde_json::to_vec(&keys)?)?;
    std::fs::write(out.join("nls.messages.json"), &messages)?;
    Ok(format!(
        "nls: {} textos en {} modulos, {replaced} llamadas indexadas, bundle {} KB, nls.messages.json {:.2} MB (solo servidor)",
        texts.len(),
        keys.len(),
        (after as i64 - before as i64) / 1024,
        messages.len() as f64 / 1_048_576.0,
    ))
}

fn main() -> Result<(), Box<dyn Error>> {
    // Si un hilo cae, su archivo se queda sin respuesta: mejor terminar que dejar el empaquetado esperando.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::exit(101);
    }));

    let texts = Mutex::new(Texts::new());
    let (sender, receiver) = mpsc::channel::<Request>();
    let receiver = Mutex::new(receiver);
    std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
        for _ in 0..WORKERS {
            std::thread::Builder::new().stack_size(STACK_SIZE).spawn_scoped(scope, || {
                loop {
                    let next = receiver.lock().unwrap().recv();
                    let Ok(request) = next else { return };
                    let mut line = serde_json::to_vec(&answer(request, &texts)).unwrap();
                    line.push(b'\n');
                    let mut stdout = std::io::stdout().lock();
                    stdout.write_all(&line).and_then(|()| stdout.flush()).unwrap();
                }
            })?;
        }
        // Al cerrarse la entrada se suelta `sender` y los hilos terminan.
        let sender = sender;
        for line in std::io::stdin().lock().lines() {
            sender.send(serde_json::from_str(&line?)?)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numera_por_modulo_y_clave_y_escribe_las_tablas() {
        let dir = std::env::temp_dir().join(format!("obsidium-nls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let texts = Mutex::new(Texts::new());
        for (id, module, key) in [(1, "vs/b", "uno"), (2, "vs/a", "dos"), (3, "vs/a", "Dos")] {
            let text = format!("import {{ localize }} from 'vs/nls.js'; localize('{key}', \"{module} ñ\");");
            let response = answer(Request::Extract { id, module: module.into(), text }, &texts);
            assert!(response.text.unwrap().contains(&format!("\"%%NLS:{module}#{key}%%\"")));
        }
        let bundle = dir.join("bundle.js");
        std::fs::write(&bundle, "a(`%%NLS:vs/b#uno%%`,1);a(\"%%NLS:vs/a#dos%%\");a('%%NLS:vs/a#Dos%%');a(\"%%NLS:vs/z#no%%\")").unwrap();
        let response = answer(Request::Finish { id: 4, out: dir.clone(), files: vec![bundle.clone()] }, &texts);
        assert!(response.text.unwrap().starts_with("nls: 3 textos en 2 modulos, 3 llamadas indexadas"));

        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("bundle.js"), "a(2,1);a(1);a(0);a(\"%%NLS:vs/z#no%%\")");
        assert_eq!(read("nls.keys.json"), r#"[["vs/a",["Dos","dos"]],["vs/b",["uno"]]]"#);
        assert_eq!(read("nls.messages.json"), r#"["vs/a ñ","vs/a ñ","vs/b ñ"]"#);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
