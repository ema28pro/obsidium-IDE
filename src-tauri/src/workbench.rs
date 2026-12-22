//! `obsidium --workbench [carpeta]`: ventana con el workbench de VS Code servido por
//! `workbench-server`. Sustituira a la interfaz actual (docs/PLAN.md, fase 5).

use std::path::{Path, PathBuf};
use tauri::webview::NewWindowResponse;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

/// Fijo porque los ajustes y la confianza se guardan por origen, y el puerto forma parte de el.
const PORT: u16 = 28549;

/// Los argumentos tras `--workbench`, o `None` si se abre la interfaz actual.
pub fn requested() -> Option<Option<PathBuf>> {
    let mut args = std::env::args_os().skip(1);
    (args.next()? == "--workbench").then(|| args.next().and_then(|folder| std::path::absolute(folder).ok()))
}

pub fn run(folder: Option<PathBuf>) {
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .setup(move |app| {
            let root = root();
            let data = app.path().app_data_dir()?.join("workbench");
            let bind = |port| workbench_server::bind(root.join("out-workbench"), root.join("out-exthost/bootstrap-exthost.js"), data.clone(), port);
            // Con otra instancia abierta el puerto esta ocupado: vale uno libre.
            let server = bind(PORT).or_else(|_| bind(0))?;
            let url: tauri::Url = server.url(folder.as_deref().map(workbench_server::environment::uri_path).as_deref()).parse()?;
            let origin = url.origin();
            std::thread::Builder::new().name("workbench-server".into()).spawn(move || server.run())?;

            // capabilities/workbench.json solo le permite minimizar, maximizar y cerrar su ventana.
            WebviewWindowBuilder::new(app, "workbench", WebviewUrl::External(url))
                .title("Obsidium")
                .inner_size(1280.0, 820.0)
                .min_inner_size(700.0, 500.0)
                .decorations(false)
                .initialization_script(include_str!("titlebar.js"))
                // Arrastrar archivos lo gestiona el propio workbench.
                .disable_drag_drop_handler()
                .on_new_window(move |url, _| {
                    if url.origin() == origin {
                        return NewWindowResponse::Allow;
                    }
                    open_external(&url);
                    NewWindowResponse::Deny
                })
                .build()?;
            Ok(())
        })
        .run(context)
        .expect("error al iniciar Obsidium");
}

/// En desarrollo, la raiz del repo; instalado, la carpeta del ejecutable.
fn root() -> PathBuf {
    let installed = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    installed
        .filter(|dir| dir.join("out-workbench").is_dir())
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
}

/// Enlaces e inicios de sesion van al navegador del usuario, sin pasar por una consola.
fn open_external(url: &tauri::Url) {
    if !matches!(url.scheme(), "http" | "https" | "mailto") {
        return;
    }
    #[cfg(windows)]
    let (program, args) = ("rundll32.exe", vec!["url.dll,FileProtocolHandler"]);
    #[cfg(target_os = "macos")]
    let (program, args) = ("open", Vec::<&str>::new());
    #[cfg(all(unix, not(target_os = "macos")))]
    let (program, args) = ("xdg-open", Vec::<&str>::new());
    if let Err(error) = std::process::Command::new(program).args(args).arg(url.as_str()).spawn() {
        eprintln!("[workbench] no se pudo abrir el navegador: {error}");
    }
}
