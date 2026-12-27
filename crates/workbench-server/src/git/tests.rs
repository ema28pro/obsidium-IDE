//! Todo se compara con lo que responde `git.exe` en el mismo repositorio.

use super::*;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

/// `date` separa los commits, para que ordenar por fecha no dependa de lo rapido que vaya la prueba.
fn run(root: &Path, date: u32, args: &[&str]) -> Output {
    let date = format!("{} +0200", 1_700_000_000 + date);
    Command::new("git")
        .args(["-c", "user.name=José Pérez", "-c", "user.email=test@example.com", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .unwrap()
}

fn git_at(root: &Path, date: u32, args: &[&str]) -> Vec<u8> {
    let output = run(root, date, args);
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

fn git(root: &Path, args: &[&str]) -> String {
    String::from_utf8(git_at(root, 0, args)).unwrap().trim().to_owned()
}

fn commit(root: &Path, date: u32, file: &str, content: &str, message: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    git_at(root, date, &["add", "-A"]);
    git_at(root, date, &["commit", "-m", message]);
}

/// `main` lleva dos commits sin subir y le faltan tres; `borrada` sigue a una rama que ya no esta en el remoto.
fn repository() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "main", "remoto"]);
    let remote = dir.path().join("remoto");
    commit(&remote, 1, "src/a.txt", "uno\r\ndos\n", "primero");
    commit(&remote, 2, "ñandú.txt", "acentos\n", "segundo\ncon el título en dos líneas\n\ny un cuerpo");
    git(&remote, &["branch", "otra/con-barra"]);
    git(&remote, &["branch", "borrada"]);
    git(dir.path(), &["clone", "remoto", "copia"]);
    let root = dir.path().join("copia");
    git(&root, &["branch", "borrada", "origin/borrada"]);
    git(&root, &["branch", "local", "--no-track"]);
    for i in 0..3 {
        commit(&remote, 10 + i, "remoto.txt", &i.to_string(), "en el remoto");
    }
    git(&remote, &["branch", "-D", "borrada"]);
    for i in 0..2 {
        commit(&root, 20 + i, "local.txt", &i.to_string(), "en local");
    }
    git(&root, &["fetch", "--prune"]);
    git(&root, &["tag", "ligera", "HEAD~1"]);
    git_at(&root, 30, &["tag", "-a", "v1", "-m", "con mensaje"]);
    // Unas empaquetadas y otras sueltas.
    git(&root, &["pack-refs", "--all"]);
    git(&root, &["branch", "suelta"]);
    (dir, root)
}

/// La salida de Git, por entradas acabadas en NUL.
fn entries(root: &Path, args: &[&str]) -> Vec<String> {
    let output = String::from_utf8(git_at(root, 0, args)).unwrap();
    output.split_terminator('\0').map(str::to_owned).collect()
}

/// Con los cambios de linea como estan: en Windows, Git trae activado convertirlos.
fn plain_repository() -> (tempfile::TempDir, PathBuf) {
    let (dir, root) = repository();
    git(&root, &["config", "core.autocrlf", "false"]);
    (dir, root)
}

fn call(root: &Path, command: &str, mut request: Json) -> Result<Json, IpcError> {
    request["root"] = json!(root);
    Git::default().call(command, Value::Array(vec![Value::Json(request)])).map(Value::into_json)
}

fn read(root: &Path, reference: &str, path: &str) -> Result<Vec<u8>, IpcError> {
    let request = json!({ "root": root, "ref": reference, "path": path });
    match Git::default().call("content", Value::Array(vec![Value::Json(request)]))? {
        Value::VsBuffer(content) => Ok(content),
        other => panic!("{other:?}"),
    }
}

fn names(refs: &Json) -> Vec<String> {
    refs.as_array().unwrap().iter().map(|entry| entry["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn la_rama_dice_cuanto_se_separa_del_remoto() {
    let (_dir, root) = repository();
    let head = git(&root, &["rev-parse", "HEAD"]);
    let main = json!({ "type": 0, "name": "main", "commit": head, "ahead": 2, "behind": 3, "upstream": { "remote": "origin", "name": "main" } });
    assert_eq!(call(&root, "branch", json!({ "name": "main" })).unwrap(), main);
    if cfg!(windows) {
        assert_eq!(call(&root, "branch", json!({ "name": "MAIN" })).unwrap(), main);
    }
    let gone = call(&root, "branch", json!({ "name": "borrada" })).unwrap();
    assert_eq!((&gone["upstream"], &gone["ahead"]), (&Json::Null, &json!(0)));
    assert_eq!(call(&root, "branch", json!({ "name": "local" })).unwrap()["upstream"], Json::Null);
    let remote = call(&root, "branch", json!({ "name": "origin/otra/con-barra" })).unwrap();
    assert_eq!((&remote["remote"], &remote["name"]), (&json!("origin"), &json!("otra/con-barra")));
    assert!(call(&root, "branch", json!({ "name": "no-existe" })).is_err());
}

#[test]
fn una_rama_que_sigue_a_otra_local_se_deja_a_git() {
    let (_dir, root) = repository();
    git(&root, &["branch", "--track", "hija", "main"]);
    assert!(call(&root, "branch", json!({ "name": "hija" })).is_err());
}

#[test]
fn las_listas_de_ramas_salen_como_en_git() {
    let (_dir, root) = repository();
    let expected = |args: &[&str]| -> Vec<String> {
        let output = git(&root, &[&["for-each-ref", "--format=%(refname)"][..], args].concat());
        output.lines().filter_map(|name| ["refs/heads/", "refs/remotes/", "refs/tags/"].iter().find_map(|kind| name.strip_prefix(kind))).map(str::to_owned).collect()
    };
    assert_eq!(names(&call(&root, "refs", json!({})).unwrap()), expected(&[]));
    for sort in ["committerdate", "creatordate"] {
        assert_eq!(names(&call(&root, "refs", json!({ "sort": sort })).unwrap()), expected(&[&format!("--sort=-{sort}")]), "{sort}");
    }
    let some = json!({ "patterns": ["refs/heads", "refs/remotes/origin/"], "count": 4 });
    assert_eq!(names(&call(&root, "refs", some).unwrap()), expected(&["--count=4", "refs/heads", "refs/remotes/origin/"]));
    assert_eq!(names(&call(&root, "refs", json!({ "patterns": ["refs/heads/ma"] })).unwrap()), Vec::<String>::new());
    assert!(call(&root, "refs", json!({ "patterns": ["refs/heads/m*"] })).is_err());
}

#[test]
fn los_detalles_de_cada_rama_salen_como_en_git() {
    let (_dir, root) = repository();
    let refs = call(&root, "refs", json!({ "details": true })).unwrap();
    let entry = |name: &str| refs.as_array().unwrap().iter().find(|entry| entry["name"] == name).unwrap();
    for (name, full) in [("main", "refs/heads/main"), ("origin/otra/con-barra", "refs/remotes/origin/otra/con-barra"), ("v1", "refs/tags/v1"), ("ligera", "refs/tags/ligera")] {
        let shown = git(&root, &["log", "-1", "--format=%P%n%s%n%an%n%ct%n%H", full]);
        let shown: Vec<&str> = shown.lines().collect();
        let details = &entry(name)["commitDetails"];
        assert_eq!(details["parents"], json!([shown[0]]), "{name}");
        assert_eq!((&details["message"], &details["authorName"]), (&json!(shown[1]), &json!(shown[2])), "{name}");
        assert_eq!(details["commitDate"].to_string(), shown[3], "{name}");
        assert_eq!(entry(name)["commit"], json!(shown[4]), "{name}");
        assert_eq!(details["hash"], json!(git(&root, &["rev-parse", full])), "{name}");
    }
    assert_eq!((&entry("main")["ahead"], &entry("main")["behind"]), (&json!(2), &json!(3)));
    assert_eq!(entry("borrada")["ahead"], json!(0));
    assert_eq!(entry("local")["ahead"], Json::Null);
}

#[test]
fn los_archivos_se_leen_igual_que_con_git_show() {
    let (_dir, root) = repository();
    fs::write(root.join("src/a.txt"), "preparado\n").unwrap();
    git(&root, &["add", "."]);
    fs::write(root.join("src/a.txt"), "sin preparar\n").unwrap();
    for reference in ["", "HEAD", "HEAD~1", "v1", "origin/main"] {
        for path in ["src/a.txt", "ñandú.txt"] {
            let spec = format!("{reference}:{path}");
            assert_eq!(read(&root, reference, path).unwrap(), git_at(&root, 0, &["show", &spec]), "{spec}");
            let details = call(&root, "details", json!({ "ref": reference, "path": path })).unwrap();
            assert_eq!(details["object"], json!(git(&root, &["rev-parse", &spec])), "{spec}");
            assert_eq!(details["size"].to_string(), git(&root, &["cat-file", "-s", &spec]), "{spec}");
            assert_eq!(details["mode"], "100644");
        }
        assert!(read(&root, reference, "no-esta.txt").is_err());
        assert!(read(&root, reference, "src").is_err());
    }
}

#[test]
fn en_un_conflicto_se_lee_cada_version() {
    let (_dir, root) = repository();
    git(&root, &["switch", "-c", "suya", "local"]);
    commit(&root, 40, "src/a.txt", "suya\n", "suya");
    git(&root, &["switch", "main"]);
    commit(&root, 41, "src/a.txt", "nuestra\n", "nuestra");
    assert!(!run(&root, 42, &["merge", "suya"]).status.success());
    assert_eq!(read(&root, ":1", "src/a.txt").unwrap(), b"uno\r\ndos\n");
    assert_eq!(read(&root, ":2", "src/a.txt").unwrap(), b"nuestra\n");
    assert_eq!(read(&root, ":3", "src/a.txt").unwrap(), b"suya\n");
    assert!(read(&root, "", "src/a.txt").is_err());
}

#[test]
fn lo_que_git_convierte_a_texto_se_deja_a_git() {
    let (_dir, root) = repository();
    git(&root, &["config", "diff.astextplain.textconv", "astextplain"]);
    commit(&root, 50, "informe.PDF", "%PDF", "informe");
    assert!(read(&root, "HEAD", "informe.PDF").is_err());
    assert!(read(&root, "HEAD", "src/a.txt").is_ok());
    git(&root, &["config", "diff.propio.textconv", "cat"]);
    assert!(read(&root, "HEAD", "src/a.txt").is_err());
}

#[test]
fn commits_en_comun_y_plantilla() {
    let (_dir, root) = repository();
    let base = |one: &str, two: &str| call(&root, "mergeBase", json!({ "one": one, "two": two })).unwrap();
    assert_eq!(base("main", "origin/main"), json!(git(&root, &["merge-base", "main", "origin/main"])));
    assert_eq!(base("v1", "main"), json!(git(&root, &["rev-parse", "main"])));
    git(&root, &["switch", "--orphan", "huerfana"]);
    commit(&root, 60, "b.txt", "b", "sin relacion");
    assert_eq!(base("huerfana", "main"), Json::Null);
    assert_eq!(call(&root, "resolve", json!({ "ref": "refs/tags/v1" })).unwrap(), json!(git(&root, &["rev-parse", "v1"])));

    git(&root, &["config", "commit.template", "~/plantilla.txt"]);
    assert_eq!(call(&root, "commitTemplate", json!({})).unwrap(), json!("~/plantilla.txt"));
}

#[test]
fn funciona_desde_un_worktree_y_ve_los_cambios_al_momento() {
    let (dir, root) = repository();
    git(&root, &["worktree", "add", "-b", "arreglo", "../arbol"]);
    let tree = dir.path().join("arbol");
    commit(&tree, 70, "nuevo.txt", "nuevo", "en el worktree");
    let head = git(&tree, &["rev-parse", "HEAD"]);
    assert_eq!(call(&tree, "branch", json!({ "name": "arreglo" })).unwrap()["commit"], json!(head));
    assert_eq!(call(&root, "resolve", json!({ "ref": "arreglo" })).unwrap(), json!(head));
    assert_eq!(read(&tree, "", "nuevo.txt").unwrap(), b"nuevo");
    assert!(read(&root, "", "nuevo.txt").is_err());
}

/// Lo que dice `git status`, escrito como `status -z`.
fn assert_same_status(root: &Path, request: Json, args: &[&str]) {
    let ours = call(root, "status", request).unwrap();
    let mut written = Vec::new();
    for entry in ours["status"].as_array().unwrap() {
        let field = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
        written.push(format!("{}{} {}", field("x"), field("y"), entry["rename"].as_str().unwrap_or(&field("path"))));
        if entry["rename"].is_string() {
            written.push(field("path"));
        }
    }
    // Lo que acaba en `/` es otro repositorio: la extension lo salta.
    let theirs: Vec<String> = entries(root, &[&["status", "-z"][..], args].concat()).into_iter().filter(|line| !line.ends_with('/')).collect();
    assert_eq!(written, theirs);
}

#[test]
fn los_cambios_salen_como_en_git_status() {
    let (_dir, root) = plain_repository();
    let all = &["-uall"][..];
    assert_same_status(&root, json!({}), all);

    for name in ["borrado-preparado", "borrado", "movido", "tocado", "dos-veces"] {
        fs::write(root.join(name), format!("{name}\n").repeat(30)).unwrap();
    }
    fs::write(root.join(".gitignore"), "*.log\nsalida/\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "base"]);
    git(&root, &["rm", "-q", "borrado-preparado"]);
    git(&root, &["mv", "movido", "movido a otro.txt"]);
    fs::write(root.join("dos-veces"), "uno\n").unwrap();
    fs::write(root.join("agregado.txt"), "nuevo y preparado\n").unwrap();
    git(&root, &["add", "dos-veces", "agregado.txt"]);
    fs::write(root.join("dos-veces"), "dos\n").unwrap();
    fs::write(root.join("tocado"), "cambiado\n").unwrap();
    fs::remove_file(root.join("borrado")).unwrap();
    fs::create_dir_all(root.join("carpeta/honda")).unwrap();
    fs::create_dir_all(root.join("salida")).unwrap();
    for name in ["carpeta/honda/ñu.txt", "carpeta/suelto.txt", "error.log", "salida/x.txt", "prometido.txt"] {
        fs::write(root.join(name), "sin seguir\n").unwrap();
    }
    git(&root, &["add", "-N", "prometido.txt"]);
    git(&root, &["init", "-q", "otro-repo"]);
    fs::write(root.join("otro-repo/dentro.txt"), "de otro\n").unwrap();
    assert_same_status(&root, json!({}), all);
    assert_same_status(&root, json!({ "untracked": "hidden" }), &["-uno"]);
    assert_same_status(&root, json!({ "similarity": 90 }), &["-uall", "--find-renames=90%"]);

    let cut = call(&root, "status", json!({ "limit": 2 })).unwrap();
    assert_eq!((cut["status"].as_array().unwrap().len(), &cut["didHitLimit"]), (2, &json!(true)));
}

#[test]
fn convertir_los_cambios_de_linea_no_cuenta_como_cambio() {
    let (_dir, root) = repository();
    git(&root, &["config", "core.autocrlf", "true"]);
    fs::write(root.join("ñandú.txt"), "acentos\r\n").unwrap();
    assert_eq!(call(&root, "status", json!({})).unwrap()["status"], json!([]));
    fs::write(root.join("ñandú.txt"), "acentos\r\ny mas\r\n").unwrap();
    assert_eq!(call(&root, "status", json!({})).unwrap()["status"], json!([{ "x": " ", "y": "M", "path": "ñandú.txt" }]));
}

#[test]
fn los_conflictos_salen_como_en_git_status() {
    let (_dir, root) = plain_repository();
    commit(&root, 40, "c.txt", "base\n", "base");
    git(&root, &["switch", "-c", "suya"]);
    commit(&root, 41, "src/a.txt", "suya\n", "suya");
    commit(&root, 42, "d.txt", "suyo\n", "tambien");
    git(&root, &["rm", "-q", "c.txt"]);
    git(&root, &["commit", "-m", "sin c"]);
    git(&root, &["switch", "main"]);
    commit(&root, 43, "src/a.txt", "nuestra\n", "nuestra");
    commit(&root, 44, "d.txt", "nuestro\n", "tambien");
    commit(&root, 45, "c.txt", "cambiada\n", "con c");
    assert!(!run(&root, 46, &["merge", "suya"]).status.success());
    assert_same_status(&root, json!({}), &["-uall"]);
}

#[test]
fn lo_que_git_hace_mejor_se_le_deja() {
    let (_dir, root) = plain_repository();
    for key in ["core.fsmonitor", "core.untrackedCache"] {
        git(&root, &["config", key, "true"]);
        assert!(call(&root, "status", json!({})).is_err(), "{key}");
        git(&root, &["config", "--unset", key]);
    }
    git(&root, &["-c", "protocol.file.allow=always", "submodule", "add", "../remoto", "modulo"]);
    assert!(call(&root, "status", json!({})).is_err());
    assert!(call(&root, "ignored", json!({ "paths": ["modulo/a.log"] })).is_err());
}

#[test]
fn se_sabe_que_archivos_se_ignoran() {
    let (_dir, root) = plain_repository();
    commit(&root, 50, "seguido.log", "", "antes de ignorarlos");
    fs::write(root.join(".gitignore"), "*.log\n!importante.log\nsalida/\nsrc/\n").unwrap();
    fs::create_dir_all(root.join("salida/dentro")).unwrap();
    fs::write(root.join("salida/dentro/x.txt"), "").unwrap();
    let paths = ["a.log", "importante.log", "seguido.log", "salida", "salida/dentro/x.txt", "src", "src/a.txt", "src/nuevo.txt", "ñandú.txt", "no-existe/b.log"];
    let ours = call(&root, "ignored", json!({ "paths": paths })).unwrap();
    let ours: Vec<&str> = ours.as_array().unwrap().iter().map(|position| paths[position.as_u64().unwrap() as usize]).collect();
    // Cuatro campos por ruta; el tercero es la regla.
    let theirs = entries(&root, &[&["check-ignore", "-v", "-z", "--"][..], &paths[..]].concat());
    assert_eq!(theirs.len() % 4, 0);
    let theirs: Vec<&str> = theirs.chunks(4).filter(|entry| !entry[2].starts_with('!')).map(|entry| entry[3].as_str()).collect();
    assert_eq!(ours, theirs);
}

/// Con fusiones, renombrados, binarios y nombres corregidos con `.mailmap`.
fn repository_with_history() -> (tempfile::TempDir, PathBuf) {
    let (dir, root) = plain_repository();
    commit(&root, 100, "codigo.rs", &(0..40).map(|i| format!("linea {i}\n")).collect::<String>(), "codigo");
    git(&root, &["switch", "-c", "rama"]);
    commit(&root, 101, "rama.txt", "a\n", "en la rama");
    git(&root, &["mv", "codigo.rs", "src/codigo.rs"]);
    git_at(&root, 103, &["commit", "-m", "movido"]);
    git(&root, &["switch", "main"]);
    commit(&root, 102, "principal.txt", "b\n", "en main");
    git_at(&root, 104, &["merge", "--no-ff", "-m", "fusion", "rama"]);
    fs::write(root.join("imagen.bin"), [0, 1, 2, 0]).unwrap();
    let edited: String = (0..40).map(|i| if i % 9 == 4 { format!("cambiada {i}\n") } else { format!("linea {i}\n") }).collect();
    commit(&root, 105, "src/codigo.rs", &edited, "cambios\n\nCo-authored-by: Ana <ana@example.com>");
    commit(&root, 106, ".mailmap", "Pepe Pérez <pepe@example.com> <test@example.com>\n", "nombres");
    (dir, root)
}

#[test]
fn el_historial_sale_como_en_git_log() {
    let (_dir, root) = repository_with_history();
    let refs = ["refs/heads/main", "refs/remotes/origin/main", "v1"];
    for (skip, count) in [(0, 50), (2, 3)] {
        let ours = call(&root, "log", json!({ "refs": refs, "count": count, "skip": skip, "stats": true })).unwrap();
        let (skip, count) = (format!("--skip={skip}"), format!("-n{count}"));
        let theirs = entries(&root, &[&["log", "-z", "--format=%H%n%aN%n%aE%n%at%n%ct%n%P%n%s", "--topo-order", &skip, &count][..], &refs[..]].concat());
        let written: Vec<String> = ours.as_array().unwrap().iter().map(|commit| {
            let field = |key: &str| commit[key].as_str().unwrap().to_owned();
            let parents: Vec<&str> = commit["parents"].as_array().unwrap().iter().filter_map(Json::as_str).collect();
            let subject = field("message").split("\n\n").next().unwrap().replace('\n', " ");
            [field("hash"), field("authorName"), field("authorEmail"), commit["authorDate"].to_string(), commit["commitDate"].to_string(), parents.join(" "), subject].join("\n")
        }).collect();
        assert_eq!(written, theirs);
    }

    let ours = call(&root, "log", json!({ "refs": ["main"], "stats": true })).unwrap();
    for commit in ours.as_array().unwrap() {
        let hash = commit["hash"].as_str().unwrap();
        let shown = git(&root, &["show", "--format=", "--shortstat", "--diff-merges=first-parent", hash]);
        let number = |word: &str| shown.split(", ").find(|part| part.contains(word)).map_or(0, |part| part.trim().split(' ').next().unwrap().parse::<u64>().unwrap());
        assert_eq!(commit["shortStat"], json!({ "files": number("file"), "insertions": number("insertion"), "deletions": number("deletion") }), "{}: {shown}", commit["message"]);
        let mut names: Vec<&str> = commit["refNames"].as_array().unwrap().iter().filter_map(Json::as_str).collect();
        let decorated = git(&root, &["log", "-1", "--decorate=full", "--format=%D", hash]);
        let mut theirs: Vec<&str> = decorated.split(", ").filter(|name| !name.is_empty()).collect();
        names.sort_unstable();
        theirs.sort_unstable();
        assert_eq!(names, theirs, "{}", commit["message"]);
    }
}

#[test]
fn cada_linea_se_atribuye_como_en_git_blame() {
    let (_dir, root) = repository_with_history();
    let head = git(&root, &["rev-parse", "HEAD"]);
    let ours = call(&root, "blame", json!({ "ref": head, "path": "src/codigo.rs" })).unwrap();
    let mut lines = vec![String::new(); 40];
    for entry in ours.as_array().unwrap() {
        for range in entry["ranges"].as_array().unwrap() {
            for line in range["startLineNumber"].as_u64().unwrap()..=range["endLineNumber"].as_u64().unwrap() {
                lines[line as usize - 1] = entry["hash"].as_str().unwrap().to_owned();
            }
        }
        assert_eq!((&entry["authorName"], &entry["authorEmail"]), (&json!("Pepe Pérez"), &json!("pepe@example.com")));
        let subject = git(&root, &["log", "-1", "--format=%s", entry["hash"].as_str().unwrap()]);
        assert_eq!(entry["subject"], json!(subject));
    }
    let shown = git(&root, &["blame", "--root", "--line-porcelain", &head, "--", "src/codigo.rs"]);
    let is_id = |word: &str| word.len() == 40 && word.bytes().all(|byte| byte.is_ascii_hexdigit());
    let theirs: Vec<String> = shown.lines().filter_map(|line| line.split(' ').next()).filter(|word| is_id(word)).map(str::to_owned).collect();
    assert_eq!(lines, theirs);
    assert!(call(&root, "blame", json!({ "ref": head, "path": "no-esta" })).is_err());
}

#[test]
fn la_respuesta_del_remoto_se_lee_o_se_descarta() {
    let id = "0123456789abcdef0123456789abcdef01234567";
    let packet = |line: String| format!("{:04x}{line}", line.len() + 4);
    let good = format!("{}{}0000", packet(format!("{id} refs/heads/main\n")), packet(format!("{id} refs/tags/v1\n")));
    let refs = remote::parse_refs(good.as_bytes()).unwrap();
    assert_eq!((refs.len(), refs["refs/heads/main"].as_str()), (2, id));
    let bad = [good[..good.len() - 4].to_owned(), good[..60].to_owned(), "0000".into(), "<html>".into(), String::new(), packet("ERR no\n".into()), "0003".into()];
    for answer in bad {
        assert!(remote::parse_refs(answer.as_bytes()).is_err(), "{answer}");
    }
}

#[test]
fn solo_se_pregunta_a_remotos_por_https_sin_ajustes() {
    let (_dir, root) = repository();
    let ask = || call(&root, "upToDate", json!({})).unwrap_err().message;
    assert!(ask().contains("remoto con ajustes propios"), "{}", ask());
    git(&root, &["remote", "set-url", "origin", "https://localhost:1/x.git"]);
    assert!(!ask().contains("ajustes"), "{}", ask());
    git(&root, &["config", "http.proxy", "http://localhost:1"]);
    assert!(ask().contains("conexion configurada"));
    git(&root, &["config", "--unset", "http.proxy"]);
    git(&root, &["config", "url.git@example.com:.insteadOf", "https://localhost"]);
    assert!(ask().contains("insteadOf"));
}
