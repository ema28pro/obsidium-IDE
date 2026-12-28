//! Lo que queda de RSCode para el extension host: elegir Node o Bun y arrancarlo, que se cierre con la app y el pipe con el
//! que habla. El protocolo y los servicios los pone el workbench de VS Code.

#[cfg(windows)]
mod job;
#[cfg(windows)]
pub mod pipe;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;

/// Stops a console child of the GUI-subsystem app from opening a console window on Windows: it gets a console with no
/// window, and its own console children share it. For a child that starts console programs (the extension host:
/// git, language servers) or reads its console (chcp). Windows starts a conhost.exe for each such console.
pub fn hide_console(command: &mut Command) {
    // CREATE_NO_WINDOW
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    #[cfg(not(windows))]
    let _ = command;
}

/// Keep this guard until the child finishes. Windows closes the job on task drop or process exit,
/// even if the child is stuck and the parent never runs its destructors.
#[must_use]
pub struct BackgroundJob {
    #[cfg(windows)]
    _handle: std::os::windows::io::OwnedHandle,
}

impl BackgroundJob {
    /// A console program that starts others (the extension host): they share its hidden console.
    pub fn spawn_host(command: &mut Command) -> std::io::Result<(Child, Self)> {
        hide_console(command);
        Self::spawn(command)
    }

    fn spawn(command: &mut Command) -> std::io::Result<(Child, Self)> {
        #[cfg(windows)]
        {
            let (child, handle) = job::spawn(command)?;
            Ok((child, Self { _handle: handle }))
        }
        #[cfg(not(windows))]
        Ok((command.spawn()?, Self {}))
    }
}

/// El programa de JavaScript que ejecuta las extensiones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Bun,
    Node,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Engine {
    pub runtime: Runtime,
    pub path: PathBuf,
}

impl Runtime {
    fn of(path: &Path) -> Self {
        let bun = path.file_stem().is_some_and(|name| name.eq_ignore_ascii_case("bun"));
        if bun { Runtime::Bun } else { Runtime::Node }
    }

    fn file(self) -> String {
        let name = if self == Runtime::Bun { "bun" } else { "node" };
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    }

    pub fn runtime_args(self) -> &'static [&'static str] {
        match self {
            // Git needs the "module-sync" export of file-type. Bun 1.4.5 needs the flag to resolve it.
            // Bun loads `.env` from its working directory, which is wherever the app was started: a project's
            // ANTHROPIC_*/OPENAI_*/AWS_* keys would reach every extension's process.env. Node and VS Code load none.
            Runtime::Bun => &["--conditions=module-sync", "--no-env-file"],
            Runtime::Node => &[],
        }
    }

    /// Lo ejecuta una vez, sin ventana de consola: x64 y con la version minima. Las mismas que en `motores.ps1`.
    /// Node 22.12 enables `require(esm)` by default, which Git needs for `file-type` (see `runtime_args`).
    fn supported(self, exe: &Path) -> bool {
        let (name, min) = if self == Runtime::Bun { ("bun", (1, 5, 0)) } else { ("node", (22, 12, 0)) };
        let mut command = Command::new(exe);
        command.args(["-p", &format!("process.arch+' '+process.versions.{name}")]);
        hide_console(&mut command);
        command.output().is_ok_and(|output| {
            let text = String::from_utf8_lossy(&output.stdout);
            let version = text.trim().strip_prefix("x64 ").and_then(parse_version);
            output.status.success() && version.is_some_and(|version| version >= min)
        })
    }
}

/// La ruta que dejo el instalador en `motor.txt`, en UTF-16 con BOM.
fn chosen(exe: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(exe.with_file_name("motor.txt")).ok()?;
    let units: Vec<u16> = bytes.strip_prefix(&[0xFF, 0xFE])?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    Some(PathBuf::from(String::from_utf16(&units).ok()?.trim())).filter(|path| path.is_absolute())
}

/// El elegido al instalar; si ya no esta, el que venga al lado del ejecutable y luego cualquiera del equipo, antes los
/// del mismo tipo.
fn choose(exe: &Path, dirs: &[PathBuf], supported: &dyn Fn(Runtime, &Path) -> bool) -> Option<Engine> {
    let own = chosen(exe);
    let order = match own.as_deref().map(Runtime::of) {
        Some(Runtime::Bun) => [Runtime::Bun, Runtime::Node],
        _ => [Runtime::Node, Runtime::Bun],
    };
    let installed = order.iter().flat_map(|runtime| dirs.iter().filter(|dir| dir.is_absolute()).map(move |dir| dir.join(runtime.file())));
    own.into_iter()
        .chain([exe.with_file_name(Runtime::Node.file())])
        .chain(installed)
        .map(|path| Engine { runtime: Runtime::of(&path), path })
        .find(|engine| engine.path.is_file() && supported(engine.runtime, &engine.path))
}

/// Se busca una vez por ejecucion. `None`: no hay ni Node ni Bun que sirvan.
pub fn engine() -> Option<&'static Engine> {
    static ENGINE: OnceLock<Option<Engine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            // Recien instalados no estan en el PATH de lo que ya estaba abierto: tambien se mira donde se instalan.
            let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
            dirs.extend(std::env::var_os("ProgramFiles").map(|dir| Path::new(&dir).join("nodejs")));
            dirs.extend(std::env::var_os("USERPROFILE").map(|dir| Path::new(&dir).join(".bun").join("bin")));
            choose(&std::env::current_exe().ok()?, &dirs, &Runtime::supported)
        })
        .as_ref()
}

/// The number at the start of a version ("22.12.0", with any suffix ignored).
fn parse_version(output: &str) -> Option<(u32, u32, u32)> {
    let start = output.find(|c: char| c.is_ascii_digit())?;
    let number: String = output[start..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut numbers = number.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
    Some((numbers.next()?, numbers.next().unwrap_or(0), numbers.next().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elige_el_del_instalador_y_si_falta_otro() {
        let root = std::env::temp_dir().join(format!("obsidium-motor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let create = |dir: &str, file: String| {
            let path = root.join(dir).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"").unwrap();
            path
        };
        let exe = create("app", "obsidium.exe".into());
        let choose_path = {
            let dirs = [PathBuf::from("relativa"), root.join("sistema")];
            move |exe: &Path, old: &Path| choose(exe, &dirs, &|_, path| path != old).map(|engine| (engine.runtime, engine.path))
        };
        let none = Path::new("");
        let write_choice = |path: &Path| {
            let text = format!("\u{feff}{}\r\n", path.display());
            std::fs::write(root.join("app").join("motor.txt"), text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>()).unwrap();
        };
        assert_eq!(choose_path(&exe, none), None);

        let bun = create("sistema", Runtime::Bun.file());
        assert_eq!(choose_path(&exe, none), Some((Runtime::Bun, bun.clone())));
        let node = create("sistema", Runtime::Node.file());
        assert_eq!(choose_path(&exe, none), Some((Runtime::Node, node.clone())));
        // Uno demasiado viejo no cuenta.
        assert_eq!(choose_path(&exe, &node), Some((Runtime::Bun, bun.clone())));

        let own = create("José", Runtime::Bun.file());
        write_choice(&own);
        assert_eq!(choose_path(&exe, none), Some((Runtime::Bun, own.clone())));
        // Si desaparece, antes otro del mismo tipo.
        std::fs::remove_file(&own).unwrap();
        assert_eq!(choose_path(&exe, none), Some((Runtime::Bun, bun)));
        write_choice(Path::new("node.exe"));
        assert_eq!(choose_path(&exe, none), Some((Runtime::Node, node)));

        let beside = create("app", Runtime::Node.file());
        assert_eq!(choose_path(&exe, none), Some((Runtime::Node, beside)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn compara_versiones() {
        assert_eq!(parse_version("22.12.0"), Some((22, 12, 0)));
        assert_eq!(parse_version("1.5.1-canary.3"), Some((1, 5, 1)));
        assert!(parse_version("1.10.0") > parse_version("1.5.0"));
        assert_eq!(parse_version(""), None);
    }
}
