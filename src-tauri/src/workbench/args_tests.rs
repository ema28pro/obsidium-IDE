use super::{Target, parse_args};
use std::path::Path;

#[test]
fn la_carpeta_se_pasa_con_o_sin_workbench() {
    let folder = std::env::temp_dir();
    let parse = |args: &[&str]| parse_args(args.iter().map(Into::into), Path::new(""));
    let path = folder.to_str().unwrap();
    let expected = std::path::absolute(&folder).ok();
    assert_eq!(parse(&[]), None);
    assert_eq!(parse(&["--workbench"]), None);
    assert_eq!(parse(&[path]), expected);
    assert_eq!(parse(&["--workbench", path]), expected);
    assert_eq!(parse_args(["src".into()].into_iter(), &folder), std::path::absolute(folder.join("src")).ok());
}

#[test]
fn distingue_carpeta_area_de_trabajo_y_archivo() {
    let dir = std::env::temp_dir().join(format!("obsidium-target-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let [file, workspace] = ["a b.txt", "x.code-workspace"].map(|name| dir.join(name));
    std::fs::write(&file, "").unwrap();
    std::fs::write(&workspace, "").unwrap();
    assert!(matches!(Target::of(&dir), Target::Window(key) if !key.starts_with("ws:")));
    assert!(matches!(Target::of(&workspace), Target::Window(key) if key.starts_with("ws:")));
    assert!(matches!(Target::of(&file), Target::File(path) if path.ends_with("/a b.txt")));
    let _ = std::fs::remove_dir_all(&dir);
}
