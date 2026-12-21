//! Vista SOURCE CONTROL: envoltorio fino del CLI de git.
//!
//! Sin librerías de git: `std::process::Command` con cwd = vault_root, args
//! seguros (nada pasa por shell) y captura de stdout/stderr. Si git no está
//! instalado se devuelve un error claro ("Git no está disponible").
//!
//! Comandos expuestos (registrados en lib.rs):
//! - `git_status(vaultRoot)` → `git status --porcelain=v1 -b` parseado.
//! - `git_stage(vaultRoot, paths)` / `git_unstage(vaultRoot, paths)`.
//! - `git_commit(vaultRoot, message)` → `git commit -m` (autor del git config).
//! - `git_diff(vaultRoot, path, staged)` → diff unificado.
//! - `git_show_head(vaultRoot, path)` → contenido en HEAD (original del diff).

use serde::Serialize;

/// Un cambio de `git status`: M | A | D | R | ? (U para conflictos).
#[derive(Serialize)]
pub struct GitChange {
    /// Ruta relativa al vault (separador "/", como la emite git).
    pub path: String,
    pub status: String,
    /// true si el cambio ya está en el índice (columna X de porcelain).
    pub staged: bool,
}

/// Ejecuta git con args seguros y devuelve stdout; error con stderr si falla.
fn run_git(vault_root: &str, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .current_dir(vault_root)
        .args(args)
        .output()
        .map_err(|_| {
            "Git no está disponible: instala git o añádelo al PATH del sistema".to_string()
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!(
                "git {} falló (código {:?})",
                args.first().unwrap_or(&"git"),
                output.status.code()
            )
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `git status --porcelain=v1 -b` → [{ path, status, staged }].
#[tauri::command]
pub fn git_status(vault_root: String) -> Result<Vec<GitChange>, String> {
    let out = run_git(&vault_root, &["status", "--porcelain=v1", "-b"])?;
    Ok(parse_porcelain(&out))
}

pub(crate) fn parse_porcelain(text: &str) -> Vec<GitChange> {
    let mut changes = Vec::new();
    for line in text.lines() {
        // Cabecera de rama ("## main...origin/main") y líneas vacías.
        if line.starts_with("## ") || line.trim().is_empty() {
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let x = line.as_bytes()[0] as char;
        let y = line.as_bytes()[1] as char;
        let mut path = line[3..].to_string();
        // Renombres/copias: "R  viejo -> nuevo"; mostramos el destino.
        if let Some(pos) = path.rfind(" -> ") {
            path = path[pos + 4..].to_string();
        }
        // git cita las rutas con espacios/caracteres especiales.
        path = unquote_git_path(&path);

        let (status, staged) = if x == '?' {
            ('?', false) // sin seguimiento ("??")
        } else if x == ' ' {
            (y, false) // solo en el worktree
        } else {
            (x, true) // en el índice
        };
        changes.push(GitChange {
            path,
            status: status.to_string(),
            staged,
        });
    }
    changes
}

/// Quita las comillas que git pone a las rutas con caracteres especiales.
fn unquote_git_path(path: &str) -> String {
    let path = path.trim();
    if !(path.starts_with('"') && path.ends_with('"') && path.len() >= 2) {
        return path.to_string();
    }
    let inner = &path[1..path.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Prepara archivos (git add -- paths).
#[tauri::command]
pub fn git_stage(vault_root: String, paths: Vec<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args: Vec<&str> = vec!["add", "--"];
    args.extend(paths.iter().map(String::as_str));
    run_git(&vault_root, &args).map(|_| ())
}

/// Saca archivos del índice (git reset -- paths; queda HEAD por defecto).
#[tauri::command]
pub fn git_unstage(vault_root: String, paths: Vec<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args: Vec<&str> = vec!["reset", "--"];
    args.extend(paths.iter().map(String::as_str));
    run_git(&vault_root, &args).map(|_| ())
}

/// Commit con el mensaje dado. El autor sale del git config del sistema; si
/// falta, git falla y traducimos el error a algo accionable.
#[tauri::command]
pub fn git_commit(vault_root: String, message: String) -> Result<serde_json::Value, String> {
    if message.trim().is_empty() {
        return Err("el mensaje de commit está vacío".into());
    }
    match run_git(&vault_root, &["commit", "-m", message.trim()]) {
        Ok(stdout) => Ok(serde_json::json!({ "ok": true, "output": stdout.trim() })),
        Err(e) => {
            let lower = e.to_lowercase();
            if lower.contains("nothing to commit") || lower.contains("no changes added") {
                Err("No hay cambios preparados: usa + para preparar archivos antes de commitear".into())
            } else if lower.contains("identity unknown")
                || lower.contains("please tell me who you are")
                || lower.contains("user.name")
            {
                Err(
                    "Falta el autor de git: configura `git config --global user.name` y `user.email`"
                        .into(),
                )
            } else {
                Err(e)
            }
        }
    }
}

/// Diff unificado de un archivo (worktree, o índice con `staged`).
#[tauri::command]
pub fn git_diff(vault_root: String, path: String, staged: bool) -> Result<String, String> {
    let args: Vec<&str> = if staged {
        vec!["diff", "--cached", "--", &path]
    } else {
        vec!["diff", "--", &path]
    };
    run_git(&vault_root, &args)
}

/// Contenido de un archivo en HEAD (original para el diff de Monaco).
/// Falla (stderr de git) si el archivo no existe en HEAD o no hay commits.
#[tauri::command]
pub fn git_show_head(vault_root: String, path: String) -> Result<String, String> {
    let path = path.replace('\\', "/");
    run_git(&vault_root, &["show", &format!("HEAD:{path}")])
}
