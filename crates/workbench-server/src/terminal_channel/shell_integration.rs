//! Guion que VS Code carga en PowerShell y Bash para saber donde empieza y acaba cada comando
//! (`terminalEnvironment.ts`), y variables que ponen las extensiones (`environmentVariableCollection.ts`).

use super::*;

const SCRIPTS: [(&str, &str); 2] = [
    ("shellIntegration.ps1", include_str!("scripts/shellIntegration.ps1")),
    ("shellIntegration-bash.sh", include_str!("scripts/shellIntegration-bash.sh")),
];

/// Escribe los guiones junto a los datos, si faltan o son de otra version.
pub(super) fn write_scripts(data_dir: &Path) -> std::io::Result<PathBuf> {
    let folder = std::path::absolute(data_dir.join("shell-integration"))?;
    std::fs::create_dir_all(&folder)?;
    for (name, text) in SCRIPTS {
        let path = folder.join(name);
        if std::fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            std::fs::write(&path, text)?;
        }
    }
    Ok(folder)
}

/// Argumentos con los que se carga el guion, o por que no se puede. Anade a `env` lo que necesita.
pub(super) fn inject(
    executable: &str,
    args: &[String],
    launch: &Map<String, Json>,
    options: &Json,
    scripts: Option<&Path>,
    env: &mut HashMap<String, String>,
) -> Result<Vec<String>, &'static str> {
    let integration = &options["shellIntegration"];
    if let Some(nonce) = integration["nonce"].as_str().filter(|nonce| !nonce.is_empty()) {
        env.insert("VSCODE_NONCE".into(), nonce.into());
    }
    let is_true = |name: &str| launch.get(name).and_then(Json::as_bool).unwrap_or(false);
    if integration["enabled"] != true {
        return Err("injectionSettingDisabled");
    }
    if is_true("isFeatureTerminal") && !is_true("forceShellIntegration") {
        return Err("featureTerminal");
    }
    if is_true("ignoreShellIntegration") {
        return Err("ignoreShellIntegrationFlag");
    }
    let shell = Path::new(executable).file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let scripts = scripts.ok_or("failedToCreateTmpDir")?;
    let lower: Vec<String> = args.iter().map(|arg| arg.to_ascii_lowercase()).collect();
    let injected = match shell.as_str() {
        "pwsh" | "powershell" => {
            let is_login = |arg: &String| arg == "-l" || arg == "-login";
            let login = lower.iter().any(is_login);
            let rest: Vec<_> = lower.iter().filter(|arg| !is_login(arg)).collect();
            if lower.len() > 1 + usize::from(login) || rest.iter().any(|arg| *arg != "-nol" && *arg != "-nologo") {
                return Err("unsupportedArgs");
            }
            let script = scripts.join("shellIntegration.ps1").to_string_lossy().replace('`', "``").replace('$', "`$");
            let mut injected = if login { vec!["-l".to_owned()] } else { Vec::new() };
            // El `try` calla el error de las politicas que no dejan cargar guiones.
            injected.extend(["-noexit".to_owned(), "-command".to_owned(), format!("try {{ . \"{script}\" }} catch {{}}")]);
            env.insert("VSCODE_A11Y_MODE".into(), "0".into());
            injected
        }
        "bash" => {
            let rest: Vec<_> = lower.iter().filter(|arg| *arg != "-i" && *arg != "--interactive").collect();
            match rest.as_slice() {
                [] if lower.is_empty() => {}
                [arg] if *arg == "-l" || *arg == "--login" => {
                    env.insert("VSCODE_SHELL_LOGIN".into(), "1".into());
                }
                _ => return Err("unsupportedArgs"),
            }
            let script = scripts.join("shellIntegration-bash.sh").to_string_lossy().into_owned();
            vec!["--init-file".to_owned(), if cfg!(windows) { script.replace('\\', "/") } else { script }]
        }
        _ => return Err("unsupportedShell"),
    };
    env.insert("VSCODE_INJECTION".into(), "1".into());
    env.insert("VSCODE_STABLE".into(), "1".into());
    Ok(injected)
}

/// Lo que las extensiones anaden a las variables del terminal, como el entorno de Python activo.
pub(super) fn apply_collections(env: &mut HashMap<String, String>, collections: &Json, folder: &Json) {
    let entries = |value: &Json| value.as_array().cloned().unwrap_or_default();
    // Se aplican en orden inverso al de llegada.
    for collection in entries(collections).iter().rev() {
        for entry in entries(&collection[1]) {
            let change = &entry[1];
            let Some(variable) = change["variable"].as_str().or_else(|| entry[0].as_str()) else { continue };
            let scope = &change["scope"]["workspaceFolder"];
            if scope.is_object() && scope["index"] != folder["index"] {
                continue;
            }
            // Solo la extension de entornos de Python puede activar uno al abrir el terminal.
            if variable.starts_with("VSCODE_PYTHON_") && variable.ends_with("_ACTIVATE") && collection[0] != "ms-python.vscode-python-envs" {
                continue;
            }
            let value = change["value"].as_str().unwrap_or_default();
            let label = match change["type"].as_i64() {
                Some(1) => "REPLACE",
                Some(2) => "APPEND",
                Some(3) => "PREPEND",
                _ => continue,
            };
            if change["options"]["applyAtProcessCreation"].as_bool().unwrap_or(true) {
                let name = env.keys().find(|name| if cfg!(windows) { name.eq_ignore_ascii_case(variable) } else { *name == variable })
                    .cloned().unwrap_or_else(|| variable.to_owned());
                let current = env.remove(&name).unwrap_or_default();
                env.insert(name, match label {
                    "REPLACE" => value.to_owned(),
                    "APPEND" => current + value,
                    _ => value.to_owned() + &current,
                });
            }
            if change["options"]["applyAtShellIntegration"].as_bool().unwrap_or(false) {
                let all = env.entry(format!("VSCODE_ENV_{label}")).or_default();
                if !all.is_empty() {
                    all.push(':');
                }
                all.push_str(&format!("{variable}={}", value.replace(':', "\\x3a")));
            }
        }
    }
}
