//! Pregunta al remoto si hay algo nuevo, sin descargarlo. Casi siempre no lo hay, y asi no se arranca `git fetch`.
//! Solo con repositorios publicos por https: de las contrasenas y de descargar se encarga Git.

use super::{each_ref, failed};
use crate::channel::IpcError;
use gix::Repository;
use gix::bstr::ByteSlice;
use gix::remote::Direction;
use serde_json::Value as Json;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ANSWER: u64 = 64 * 1024 * 1024;
/// Lo que Git para Windows trae puesto y no cambia la respuesta.
const HARMLESS_HTTP: &[&str] = &["sslbackend", "sslcainfo", "postbuffer", "schannelusesslcainfo"];

/// `true` si `git fetch` no traeria nada. `needs_login` guarda los que piden contrasena, para no volver a preguntarles.
pub fn up_to_date(repo: &Repository, request: &Json, needs_login: &Mutex<HashSet<String>>) -> Result<bool, IpcError> {
    let remote = remote_name(repo, request["remote"].as_str())?;
    let url = plain_https_url(repo, &remote)?;
    if needs_login.lock().unwrap_or_else(|e| e.into_inner()).contains(&url) {
        return Err(failed("pide contrasena"));
    }
    let answer = match list_refs(&url) {
        Err(ureq::Error::Status(401 | 403 | 404, _)) => {
            needs_login.lock().unwrap_or_else(|e| e.into_inner()).insert(url);
            return Err(failed("pide contrasena"));
        }
        answer => answer.map_err(|error| failed(error.to_string()))?,
    };
    let mut bytes = Vec::new();
    answer.into_reader().take(MAX_ANSWER).read_to_end(&mut bytes).map_err(failed)?;
    let theirs = parse_refs(&bytes)?;

    let tracking = format!("refs/remotes/{remote}/");
    let mut ours = HashMap::new();
    each_ref(repo, |full, mut reference| {
        if full.starts_with("refs/tags/") || full.starts_with(&tracking) && !full.ends_with("/HEAD") {
            // Sin seguir las etiquetas: el remoto tambien da el identificador de la propia etiqueta.
            ours.insert(full, reference.follow_to_object().map_err(failed)?.to_string());
        }
        Ok(())
    })?;
    for (name, id) in &theirs {
        let known = match name.strip_prefix("refs/heads/") {
            Some(branch) => ours.get(&format!("{tracking}{branch}")) == Some(id),
            None => ours.contains_key(name),
        };
        if !known {
            return Ok(false);
        }
    }
    let config = repo.config_snapshot();
    let prune = request["prune"] == true || config.boolean("fetch.prune") == Some(true) || config.boolean(format!("remote.{remote}.prune").as_str()) == Some(true);
    let gone = |name: &String| name.strip_prefix(&tracking).is_some_and(|branch| !theirs.contains_key(&format!("refs/heads/{branch}")));
    Ok(!(prune && ours.keys().any(gone)))
}

/// El que usaria `git fetch` sin decirle ninguno: el de la rama actual u `origin`.
fn remote_name(repo: &Repository, asked: Option<&str>) -> Result<String, IpcError> {
    if let Some(asked) = asked {
        return Ok(asked.to_owned());
    }
    let head = repo.head_name().map_err(failed)?;
    let configured = head.as_ref().and_then(|head| repo.branch_remote_name(head.shorten(), Direction::Fetch));
    match configured {
        Some(name) => Ok(name.as_symbol().filter(|name| *name != ".").ok_or_else(|| failed(&name))?.to_owned()),
        None => Ok("origin".into()),
    }
}

/// Su direccion, si es https y nada en la configuracion cambia como conectarse o que se descarga.
fn plain_https_url(repo: &Repository, remote: &str) -> Result<String, IpcError> {
    let config = repo.config_snapshot();
    let file = config.plumbing();
    if file.sections_by_name("url").is_some_and(|mut sections| sections.next().is_some()) {
        return Err(failed("url.*.insteadOf"));
    }
    let custom_http = file.sections_by_name("http").is_some_and(|mut sections| {
        sections.any(|section| section.value_names().any(|name| !HARMLESS_HTTP.iter().any(|known| known.eq_ignore_ascii_case(&name))))
    });
    let proxy = ["HTTPS_PROXY", "ALL_PROXY"].iter().any(|name| std::env::var_os(name).is_some());
    if custom_http || proxy {
        return Err(failed("conexion configurada"));
    }
    let mut settings = HashMap::new();
    for section in file.sections_by_name("remote").into_iter().flatten().filter(|section| section.header().subsection_name().is_some_and(|name| name == remote)) {
        for name in section.value_names() {
            let values: Vec<String> = section.values(&name).iter().map(|value| value.to_string()).collect();
            settings.entry(name.to_ascii_lowercase()).or_insert_with(Vec::new).extend(values);
        }
    }
    let normal = settings.keys().all(|name| matches!(name.as_str(), "url" | "fetch" | "pushurl" | "prune" | "gh-resolved"));
    let all_branches = settings.get("fetch").is_some_and(|specs| *specs == [format!("+refs/heads/*:refs/remotes/{remote}/*")]);
    match settings.get("url").map(Vec::as_slice) {
        Some([url]) if normal && all_branches && url.starts_with("https://") && !url.contains(['@', '?', '#']) => Ok(url.trim_end_matches('/').to_owned()),
        _ => Err(failed("remoto con ajustes propios")),
    }
}

fn packet(line: &str) -> String {
    format!("{:04x}{line}", line.len() + 4)
}

/// `ls-refs` de la version 2 del protocolo de Git.
fn list_refs(url: &str) -> Result<ureq::Response, ureq::Error> {
    let body = [&packet("command=ls-refs\n"), "0001", &packet("ref-prefix refs/heads/\n"), &packet("ref-prefix refs/tags/\n"), "0000"].concat();
    ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .redirects(0)
        .https_only(true)
        .build()
        .post(&format!("{url}/git-upload-pack"))
        .set("User-Agent", "git/obsidium")
        .set("Git-Protocol", "version=2")
        .set("Content-Type", "application/x-git-upload-pack-request")
        .set("Accept", "application/x-git-upload-pack-result")
        .send_string(&body)
}

/// Nombre e identificador. Falla si no termina como debe o no trae ninguna rama.
pub(super) fn parse_refs(mut bytes: &[u8]) -> Result<HashMap<String, String>, IpcError> {
    let mut refs = HashMap::new();
    loop {
        let size = bytes.get(..4).and_then(|size| size.to_str().ok()).and_then(|size| usize::from_str_radix(size, 16).ok()).ok_or_else(|| failed("respuesta cortada"))?;
        if size == 0 {
            break;
        }
        let line = bytes.get(4..size).and_then(|line| line.to_str().ok()).ok_or_else(|| failed("respuesta cortada"))?;
        let mut words = line.trim_end().split(' ');
        let (Some(id), Some(name)) = (words.next(), words.next()) else { return Err(failed(line)) };
        if id.len() != 40 || !name.starts_with("refs/") {
            return Err(failed(line));
        }
        refs.insert(name.to_owned(), id.to_owned());
        bytes = &bytes[size..];
    }
    if refs.keys().any(|name| name.starts_with("refs/heads/")) { Ok(refs) } else { Err(failed("sin ramas")) }
}
