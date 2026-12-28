//! `workbench-server [--port N] [--workbench DIR] [--exthost JS] [--data DIR] [carpeta]`: imprime la URL y sirve.

use std::path::PathBuf;
use workbench_server::environment::uri_path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if workbench_server::serve_json() {
        return Ok(());
    }
    let (mut port, mut folder) = (0u16, None);
    let mut workbench = PathBuf::from("out-workbench");
    let mut exthost = PathBuf::from("out-exthost/bootstrap-exthost.js");
    let mut data = std::env::temp_dir().join("obsidium-workbench");
    let mut enable_workspace_trust = true;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("falta el valor de {arg}"));
        match arg.as_str() {
            "--port" => port = value()?.parse()?,
            "--workbench" => workbench = value()?.into(),
            "--exthost" => exthost = value()?.into(),
            "--data" => data = value()?.into(),
            "--disable-workspace-trust" => enable_workspace_trust = false,
            _ => folder = Some(std::path::absolute(&arg)?),
        }
    }
    let server = workbench_server::bind_with_trust(
        std::path::absolute(workbench)?,
        std::path::absolute(exthost)?,
        std::path::absolute(data)?,
        port,
        enable_workspace_trust,
    )?;
    println!("{}", server.url(folder.as_deref().map(uri_path).as_deref()));
    server.run()?;
    Ok(())
}
