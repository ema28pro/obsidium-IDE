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

fn call(root: &Path, command: &str, mut request: Json) -> Result<Json, IpcError> {
    request["root"] = json!(root);
    Git.call(command, Value::Array(vec![Value::Json(request)])).map(Value::into_json)
}

fn read(root: &Path, reference: &str, path: &str) -> Result<Vec<u8>, IpcError> {
    let request = json!({ "root": root, "ref": reference, "path": path });
    match Git.call("content", Value::Array(vec![Value::Json(request)]))? {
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
