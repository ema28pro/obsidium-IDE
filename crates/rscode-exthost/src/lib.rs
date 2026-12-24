//! Lo que queda de RSCode para el extension host: arrancarlo en Bun o Node, que se cierre con la app y el pipe con el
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

/// The JavaScript runtime the extension host runs on. Node is the control for Bun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Bun,
    Node,
}

/// Where a bundled runtime may live, in priority order. On macOS `Contents/Resources` comes before the
/// executable's own folder: `Contents/MacOS/bun` makes LaunchServices give the extension host its own app
/// registration and a second Dock icon. The second candidate reads bundles made before this change.
fn bundled_runtime_paths(exe: &Path, file: &str) -> Vec<PathBuf> {
    let dir = exe.parent();
    let mut paths = Vec::new();
    if cfg!(target_os = "macos")
        && exe.ends_with("Contents/MacOS/rscode")
        && let Some(contents) = dir.and_then(Path::parent)
    {
        paths.push(contents.join("Resources").join(file));
    }
    if let Some(dir) = dir {
        paths.push(dir.join(file));
    }
    paths
}

struct Selected {
    runtime: Runtime,
    node: Option<PathBuf>,
    warning: Option<String>,
}

fn legacy_bundled_for(exe: &Path) -> Runtime {
    let has = |name: &str| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        bundled_runtime_paths(exe, &file).into_iter().any(|path| path.is_file())
    };
    if has("node") && !has("bun") { Runtime::Node } else { Runtime::Bun }
}

fn read_team_node(exe: &Path) -> Result<Option<PathBuf>, String> {
    let file = exe.parent().unwrap_or(Path::new("")).join("node-del-equipo.txt");
    if !file.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&file).map_err(|error| format!("no se pudo leer {}: {error}", file.display()))?;
    let decode_utf16 = |bytes: &[u8]| {
        if bytes.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        String::from_utf16(&units).ok()
    };
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16(rest)
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8(rest.to_vec()).ok()
    } else if bytes.len() >= 2 && bytes.len() % 2 == 0 && bytes.chunks_exact(2).any(|c| c[1] == 0) {
        decode_utf16(&bytes)
    } else {
        String::from_utf8(bytes.to_vec()).ok()
    };
    let text = text.ok_or_else(|| format!("codificacion no valida en {}", file.display()))?;
    let text = text.trim_start_matches('\u{feff}').trim();
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(format!("ruta no absoluta: {text}"));
    }
    if !path.is_file() {
        return Err(format!("no existe: {}", path.display()));
    }
    Ok(Some(path))
}

/// Ejecuta el Node una vez con `-e`: x64 y version >= MIN_NODE_VERSION, sin ventana de consola.
fn node_supported(exe: &Path) -> bool {
    let mut command = Command::new(exe);
    command.args(["-e", "process.stdout.write(process.arch+' '+process.versions.node)"]);
    hide_console(&mut command);
    command.output().is_ok_and(|output| {
        if !output.status.success() {
            return false;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut parts = text.split_whitespace();
        parts.next() == Some("x64") && parts.next().and_then(parse_version).is_some_and(|version| version >= MIN_NODE_VERSION)
    })
}

fn find_node_in_path(node_ok: &dyn Fn(&Path) -> bool, path_env: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let file = format!("node{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path_env?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file() && node_ok(candidate))
}

fn resolve_selection(exe: &Path, node_ok: &dyn Fn(&Path) -> bool, path_env: Option<&std::ffi::OsStr>) -> Selected {
    let reason = match read_team_node(exe) {
        Ok(None) => return Selected { runtime: legacy_bundled_for(exe), node: None, warning: None },
        Ok(Some(path)) if node_ok(&path) => return Selected { runtime: Runtime::Node, node: Some(path), warning: None },
        Ok(Some(path)) => format!("no es compatible (x64, Node 22.12+): {}", path.display()),
        Err(reason) => reason,
    };
    if let Some(path) = find_node_in_path(node_ok, path_env) {
        return Selected { runtime: Runtime::Node, node: Some(path), warning: None };
    }
    Selected {
        runtime: Runtime::Bun,
        node: None,
        warning: Some(format!("node-del-equipo.txt no sirve ({reason}); no hay Node compatible en PATH; se usara Bun")),
    }
}

fn current_selection() -> Option<&'static Selected> {
    static SELECTED: OnceLock<Option<Selected>> = OnceLock::new();
    SELECTED
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            let selected = resolve_selection(&exe, &node_supported, std::env::var_os("PATH").as_deref());
            if let Some(warning) = &selected.warning {
                eprintln!("[Extension Host] {warning}");
            }
            Some(selected)
        })
        .as_ref()
}

impl Runtime {
    /// Node si junto al ejecutable hay `node.exe` y no `bun.exe`; si no, Bun.
    pub fn bundled() -> Self {
        current_selection().map_or(Runtime::Bun, |selected| selected.runtime)
    }

    pub fn bundled_for(exe: &Path) -> Self {
        let selected = resolve_selection(exe, &node_supported, std::env::var_os("PATH").as_deref());
        if let Some(warning) = &selected.warning {
            eprintln!("[Extension Host] {warning}");
        }
        selected.runtime
    }

    /// El runtime elegido, o el del PATH si no hay uno incluido.
    pub fn executable(self) -> PathBuf {
        if self == Runtime::Node
            && let Some(node) = current_selection().and_then(|selected| selected.node.as_ref())
        {
            return node.clone();
        }
        let name = match self {
            Runtime::Bun => "bun",
            Runtime::Node => "node",
        };
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let bundled = std::env::current_exe().ok().and_then(|exe| bundled_runtime_paths(&exe, &file).into_iter().find(|path| path.is_file()));
        bundled.unwrap_or_else(|| PathBuf::from(name))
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
}

/// The number at the start of a version ("22.12.0", with any suffix ignored).
fn parse_version(output: &str) -> Option<(u32, u32, u32)> {
    let start = output.find(|c: char| c.is_ascii_digit())?;
    let number: String = output[start..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut numbers = number.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
    Some((numbers.next()?, numbers.next().unwrap_or(0), numbers.next().unwrap_or(0)))
}

/// Node 22.12 enables `require(esm)` by default, which Git needs for `file-type` (see `runtime_args`).
const MIN_NODE_VERSION: (u32, u32, u32) = (22, 12, 0);

#[cfg(test)]
mod tests {
    use super::*;

    fn unique() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    /// A Mach-O in Contents/MacOS makes LaunchServices register bun as a second GUI app of the bundle and paint
    /// a second, bouncing Dock icon. The runtime must be found in Contents/Resources first; an older bundle that
    /// still keeps bun beside rscode must keep working.
    #[test]
    fn a_bundled_runtime_is_found_in_resources_before_macos() {
        let exe = Path::new("/Applications/RSCode.app/Contents/MacOS/rscode");
        let paths = bundled_runtime_paths(exe, "bun");
        if cfg!(target_os = "macos") {
            assert_eq!(paths, vec![
                PathBuf::from("/Applications/RSCode.app/Contents/Resources/bun"),
                PathBuf::from("/Applications/RSCode.app/Contents/MacOS/bun"),
            ]);
        } else {
            assert_eq!(paths, vec![PathBuf::from("/Applications/RSCode.app/Contents/MacOS/bun")]);
        }
    }

    #[test]
    fn lee_node_del_equipo_con_bom_y_tildes_y_ausente() {
        let dir = std::env::temp_dir().join(format!("rscode-equipo-{}-{}", std::process::id(), unique()));
        std::fs::create_dir_all(dir.join("José")).unwrap();
        let exe = dir.join(format!("obsidium{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(read_team_node(&exe).unwrap(), None);
        let node = dir.join("José").join(format!("node{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&node, b"").unwrap();
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(node.to_string_lossy().encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(dir.join("node-del-equipo.txt"), &bytes).unwrap();
        assert_eq!(read_team_node(&exe).unwrap(), Some(node.clone()));
        std::fs::write(dir.join("node-del-equipo.txt"), format!("\u{feff}{}\r\n", node.display())).unwrap();
        assert_eq!(read_team_node(&exe).unwrap(), Some(node));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rechaza_ruta_relativa_y_elige_entre_equipo_path_y_bun() {
        let dir = std::env::temp_dir().join(format!("rscode-eleccion-{}-{}", std::process::id(), unique()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("obsidium.exe");
        std::fs::write(dir.join("node-del-equipo.txt"), "node.exe").unwrap();
        assert!(read_team_node(&exe).unwrap_err().contains("no absoluta"));

        let team = dir.join("team-node.exe");
        std::fs::write(&team, b"").unwrap();
        std::fs::write(dir.join("node-del-equipo.txt"), team.to_string_lossy().as_bytes()).unwrap();
        let by_team = resolve_selection(&exe, &|p| p == team.as_path(), None);
        assert_eq!(by_team.runtime, Runtime::Node);
        assert_eq!(by_team.node.as_deref(), Some(team.as_path()));
        assert!(by_team.warning.is_none());

        let pathdir = dir.join("path");
        std::fs::create_dir_all(&pathdir).unwrap();
        let pathnode = pathdir.join(format!("node{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&pathnode, b"").unwrap();
        let path_env = std::env::join_paths([&pathdir]).unwrap();
        let by_path = resolve_selection(&exe, &|p| p == pathnode.as_path(), Some(path_env.as_os_str()));
        assert_eq!(by_path.runtime, Runtime::Node);
        assert_eq!(by_path.node.as_deref(), Some(pathnode.as_path()));

        let bun = resolve_selection(&exe, &|_| false, Some(path_env.as_os_str()));
        assert_eq!(bun.runtime, Runtime::Bun);
        assert!(bun.node.is_none());
        assert!(bun.warning.unwrap().contains("no es compatible"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bundled_selects_node_only_when_node_exists_without_bun() {
        let dir = std::env::temp_dir().join(format!("rscode-bundled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(format!("obsidium{}", std::env::consts::EXE_SUFFIX));
        let bun = dir.join(format!("bun{}", std::env::consts::EXE_SUFFIX));
        let node = dir.join(format!("node{}", std::env::consts::EXE_SUFFIX));

        assert_eq!(Runtime::bundled_for(&exe), Runtime::Bun);
        std::fs::write(&node, b"").unwrap();
        assert_eq!(Runtime::bundled_for(&exe), Runtime::Node);
        std::fs::write(&bun, b"").unwrap();
        assert_eq!(Runtime::bundled_for(&exe), Runtime::Bun);
        std::fs::remove_file(&node).unwrap();
        assert_eq!(Runtime::bundled_for(&exe), Runtime::Bun);
        assert_eq!(Runtime::Node.runtime_args(), &[] as &[&str]);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
