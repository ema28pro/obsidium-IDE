//! Shells que hay en el equipo y como se elige cada uno.

use super::*;

pub(super) fn resolve_executable(executable: &str, env: &HashMap<String, String>) -> String {
    let path = Path::new(executable);
    if path.components().count() > 1 || path.is_absolute() {
        return path.to_string_lossy().into_owned();
    }
    let search = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.as_str()).unwrap_or("");
    std::env::split_paths(search).map(|dir| dir.join(executable)).find(|candidate| candidate.is_file())
        .map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|| executable.to_owned())
}

/// Tipo de shell segun `windowsShellHelper.ts` y `terminal.ts`.
pub(crate) fn shell_type_for(executable: &str) -> Option<&'static str> {
    let name = Path::new(executable).file_name()?.to_string_lossy().to_ascii_lowercase();
    match name.as_str() {
        "cmd.exe" => Some("cmd"),
        "powershell.exe" | "pwsh.exe" | "pwsh" => Some("pwsh"),
        "bash.exe" | "git-cmd.exe" => Some("gitbash"),
        "bash" => Some("bash"),
        "zsh" => Some("zsh"),
        "fish" => Some("fish"),
        "sh" => Some("sh"),
        "csh" => Some("csh"),
        "ksh" => Some("ksh"),
        "wsl.exe" | "ubuntu.exe" | "ubuntu1804.exe" | "kali.exe" | "debian.exe" | "opensuse-42.exe" | "sles-12.exe" => Some("wsl"),
        "node" | "node.exe" => Some("node"),
        "nu" | "nu.exe" => Some("nu"),
        "julia" | "julia.exe" => Some("julia"),
        "xonsh" | "xonsh.exe" => Some("xonsh"),
        other if other.starts_with("python") => Some("python"),
        _ => None,
    }
}

pub(super) fn default_shell() -> String {
    #[cfg(windows)]
    {
        for shell in ["pwsh.exe", "powershell.exe", "cmd.exe"] {
            if let Some(found) = find_executable(shell) { return found; }
        }
        "cmd.exe".to_owned()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file()).unwrap_or_else(|| "/bin/sh".to_owned())
    }
}

fn find_executable(name: &str) -> Option<String> {
    let env: HashMap<String, String> = std::env::vars().collect();
    find_executable_in(name, &env, &|p| p.is_file())
}

fn find_executable_in(name: &str, env: &HashMap<String, String>, exists: &dyn Fn(&Path) -> bool) -> Option<String> {
    let search = env_get(env, "PATH")?;
    std::env::split_paths(search)
        .map(|dir| dir.join(name))
        .find(|path| exists(path))
        .map(|path| path.to_string_lossy().into_owned())
}

fn env_get<'a>(env: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    if cfg!(windows) {
        env.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    } else {
        env.get(key).map(String::as_str)
    }
}

/// Expande `${env:VAR}` en rutas de perfiles (p. ej. `${env:windir}\System32\cmd.exe`).
fn expand_env_vars(text: &str, env: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${env:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = &after[..end];
        if let Some(value) = env_get(env, key) {
            out.push_str(value);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn validate_icon(icon: Option<&Json>) -> Option<Json> {
    match icon? {
        Json::String(id) if !id.is_empty() => Some(json!({ "id": id })),
        obj @ Json::Object(_) => Some(obj.clone()),
        _ => None,
    }
}

fn find_pwsh_in_dir(base: &Path, preview: bool) -> Option<String> {
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = if preview {
            name.strip_suffix("-preview").and_then(|n| n.parse::<u32>().ok())
        } else {
            name.parse::<u32>().ok()
        };
        let Some(version) = version else { continue };
        let exe = entry.path().join("pwsh.exe");
        if exe.is_file() && best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, exe));
        }
    }
    best.map(|(_, path)| path.to_string_lossy().into_owned())
}

fn find_pwsh_msix(env: &HashMap<String, String>, preview: bool) -> Option<String> {
    let local = env_get(env, "LOCALAPPDATA")?;
    let apps = Path::new(local).join("Microsoft\\WindowsApps");
    let prefix = if preview { "Microsoft.PowerShellPreview_" } else { "Microsoft.PowerShell_" };
    for entry in std::fs::read_dir(apps).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(prefix) {
            let exe = entry.path().join("pwsh.exe");
            if exe.is_file() {
                return Some(exe.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn windows_system32(env: &HashMap<String, String>) -> String {
    let root = env_get(env, "windir")
        .or_else(|| env_get(env, "SystemRoot"))
        .unwrap_or(r"C:\Windows");
    let sub = if env_get(env, "PROCESSOR_ARCHITEW6432").is_some() { "Sysnative" } else { "System32" };
    format!(r"{root}\{sub}")
}

fn powershell_source_paths(env: &HashMap<String, String>) -> Vec<String> {
    let mut paths = Vec::new();
    let alt = env_get(env, "ProgramFiles(x86)").or_else(|| env_get(env, "ProgramW6432"));
    if let Some(pf) = env_get(env, "ProgramFiles") {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), false) { paths.push(p); }
    }
    if let Some(pf) = alt {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), false) { paths.push(p); }
    }
    if let Some(p) = find_pwsh_msix(env, false) { paths.push(p); }
    if let Some(home) = env_get(env, "USERPROFILE") {
        paths.push(format!(r"{home}\.dotnet\tools\pwsh.exe"));
    }
    if let Some(pf) = env_get(env, "ProgramFiles") {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), true) { paths.push(p); }
    }
    if let Some(p) = find_pwsh_msix(env, true) { paths.push(p); }
    if let Some(pf) = alt {
        if let Some(p) = find_pwsh_in_dir(&Path::new(pf).join("PowerShell"), true) { paths.push(p); }
    }
    if let Some(home) = env_get(env, "USERPROFILE") {
        paths.push(format!(r"{home}\scoop\apps\pwsh\current\pwsh.exe"));
    }
    paths.push(format!(r"{}\WindowsPowerShell\v1.0\powershell.exe", windows_system32(env)));
    paths
}

fn git_bash_source_paths(env: &HashMap<String, String>, exists: &dyn Fn(&Path) -> bool) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut add_dir = |dir: String| {
        if !dir.is_empty() && !dirs.iter().any(|d: &String| d.eq_ignore_ascii_case(&dir)) {
            dirs.push(dir);
        }
    };
    let mut paths = Vec::new();
    if let Some(git_exe) = find_executable_in("git.exe", env, exists) {
        if let Some(git_root) = Path::new(&git_exe).parent().and_then(Path::parent) {
            paths.push(git_root.join(r"bin\bash.exe").to_string_lossy().into_owned());
            if let Some(parent) = git_root.parent() {
                add_dir(parent.to_string_lossy().into_owned());
            }
        }
    }
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = env_get(env, key) { add_dir(dir.to_owned()); }
    }
    if let Some(local) = env_get(env, "LocalAppData") {
        add_dir(format!(r"{local}\Program"));
    }
    for dir in dirs {
        paths.push(format!(r"{dir}\Git\bin\bash.exe"));
        paths.push(format!(r"{dir}\Git\usr\bin\bash.exe"));
        paths.push(format!(r"{dir}\usr\bin\bash.exe"));
    }
    if let Some(home) = env_get(env, "UserProfile") {
        paths.push(format!(r"{home}\scoop\apps\git\current\bin\bash.exe"));
        paths.push(format!(r"{home}\scoop\apps\git-with-openssh\current\bin\bash.exe"));
    }
    paths
}

struct ProfileSources {
    powershell: Vec<String>,
    git_bash: Vec<String>,
}

/// Resuelve perfiles segun `terminalProfiles.ts` (fuentes, arrays de rutas y variables `${env:...}`).
pub(crate) fn resolve_profiles(
    configured: Option<&Map<String, Json>>,
    default_name: &str,
    include_detected: bool,
    is_windows: bool,
    env: &HashMap<String, String>,
    sources: Option<(&[String], &[String])>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Json> {
    let mut order: Vec<String> = Vec::new();
    let mut entries: HashMap<String, (Json, bool)> = HashMap::new();
    let insert_entry = |order: &mut Vec<String>, entries: &mut HashMap<String, (Json, bool)>, name: String, entry: Json, auto: bool| {
        if !entries.contains_key(&name) {
            order.push(name.clone());
        }
        entries.insert(name, (entry, auto));
    };

    if include_detected {
        if is_windows {
            let sys32 = windows_system32(env);
            insert_entry(&mut order, &mut entries, "PowerShell".into(), json!({ "source": "PowerShell", "icon": "terminal-powershell" }), true);
            insert_entry(&mut order, &mut entries, "Windows PowerShell".into(), json!({ "path": format!(r"{sys32}\WindowsPowerShell\v1.0\powershell.exe"), "icon": "terminal-powershell" }), true);
            insert_entry(&mut order, &mut entries, "Git Bash".into(), json!({ "source": "Git Bash", "icon": "terminal-git-bash" }), true);
            insert_entry(&mut order, &mut entries, "Command Prompt".into(), json!({ "path": format!(r"{sys32}\cmd.exe"), "icon": "terminal-cmd" }), true);
        } else {
            for path in ["/bin/bash", "/bin/zsh", "/bin/sh", "/usr/bin/fish"] {
                let name = Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path).to_owned();
                insert_entry(&mut order, &mut entries, name, json!({ "path": path }), true);
            }
        }
    }

    if let Some(configured) = configured {
        for (name, value) in configured {
            let Some(obj) = value.as_object() else {
                entries.remove(name);
                continue;
            };
            if !obj.contains_key("path") && !obj.contains_key("source") {
                entries.remove(name);
                continue;
            }
            let mut merged = obj.clone();
            if !merged.contains_key("icon") {
                if let Some(icon) = entries.get(name).and_then(|(old, _)| old.get("icon")).cloned() {
                    merged.insert("icon".into(), icon);
                }
            }
            insert_entry(&mut order, &mut entries, name.clone(), Json::Object(merged), false);
        }
    }

    let computed_sources = if sources.is_none() && is_windows {
        Some(ProfileSources {
            powershell: powershell_source_paths(env),
            git_bash: git_bash_source_paths(env, exists),
        })
    } else {
        None
    };
    let (pwsh_paths, git_bash_paths): (&[String], &[String]) = match (sources, &computed_sources) {
        (Some((p, g)), _) => (p, g),
        (None, Some(s)) => (&s.powershell, &s.git_bash),
        (None, None) => (&[], &[]),
    };

    let mut profiles = Vec::new();
    for name in order {
        let Some((entry, auto)) = entries.get(&name) else { continue };
        let Some(obj) = entry.as_object() else { continue };

        let (raw_paths, default_args, default_icon): (Vec<String>, Option<Json>, Option<Json>) =
            if let Some(source) = obj.get("source").and_then(Json::as_str) {
                match source {
                    "PowerShell" => (pwsh_paths.to_vec(), None, Some(json!({ "id": "terminal-powershell" }))),
                    "Git Bash" => (git_bash_paths.to_vec(), Some(json!(["--login", "-i"])), None),
                    _ => continue,
                }
            } else {
                let paths = match obj.get("path") {
                    Some(Json::String(s)) => vec![s.clone()],
                    Some(Json::Array(items)) => items.iter().filter_map(|item| {
                        item.as_str().or_else(|| item.get("path").and_then(Json::as_str)).map(str::to_owned)
                    }).collect(),
                    _ => Vec::new(),
                };
                (paths, None, None)
            };

        let mut resolved: Option<(String, bool)> = None;
        for raw in raw_paths {
            let expanded = expand_env_vars(&raw, env);
            if expanded.is_empty() {
                continue;
            }
            let is_bare = !expanded.contains('/') && !expanded.contains('\\');
            if is_bare {
                if let Some(found) = find_executable_in(&expanded, env, exists) {
                    resolved = Some((found, true));
                    break;
                }
            } else if exists(Path::new(&expanded)) {
                resolved = Some((expanded, false));
                break;
            }
        }
        let Some((path, is_from_path)) = resolved else { continue };

        let args = match obj.get("args") {
            Some(Json::Array(items)) => {
                let list: Vec<String> = items.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                if list.is_empty() { None } else { Some(json!(list)) }
            }
            Some(Json::String(s)) if is_windows => Some(json!(s)),
            _ => default_args,
        };
        let icon = validate_icon(obj.get("icon")).or(default_icon);

        let mut profile = json!({
            "profileName": name,
            "path": path,
            "isDefault": name == default_name,
            "isAutoDetected": *auto,
        });
        if let Some(args) = args { profile["args"] = args; }
        if let Some(icon) = icon { profile["icon"] = icon; }
        if let Some(color) = obj.get("color").and_then(Json::as_str) { profile["color"] = json!(color); }
        if let Some(env_obj) = obj.get("env").and_then(Json::as_object) { profile["env"] = Json::Object(env_obj.clone()); }
        if let Some(override_name) = obj.get("overrideName").and_then(Json::as_bool) { profile["overrideName"] = json!(override_name); }
        if is_from_path { profile["isFromPath"] = json!(true); }
        profiles.push(profile);
    }
    profiles
}

pub(super) fn get_profiles(args: &[Value]) -> Vec<Json> {
    let configured = args.get(1).and_then(Value::as_json).and_then(Json::as_object);
    let default = args.get(2).and_then(Value::as_str).unwrap_or("");
    let detected = args.get(3).and_then(Value::as_json).and_then(Json::as_bool).unwrap_or(false);
    let env: HashMap<String, String> = std::env::vars().collect();
    resolve_profiles(configured, default, detected, cfg!(windows), &env, None, &|p| p.is_file())
}
