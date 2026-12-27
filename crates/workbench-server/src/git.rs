//! Lo que la extension de Git consulta a cada momento (cambios, ramas, historial y contenido de archivos), leido aqui en vez
//! de con `git.exe`: en Windows solo arrancarlo cuesta mas que la consulta. Escribir y descargar siguen siendo de `git.exe`.
//! Un error significa "preguntaselo a Git": la extension repite la consulta con el programa (port/extensions/git/readGit.ts).

mod history;
mod remote;
mod status;

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::value::Value;
use gix::bstr::ByteSlice;
use gix::index::entry::Stage;
use gix::objs::Kind;
use gix::remote::{Direction, Name};
use gix::{ObjectId, Reference, Repository};
use serde_json::{Value as Json, json};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::fmt::Debug;
use std::path::Path;
use std::sync::Mutex;

/// `RefType` de la extension.
const HEAD: u8 = 0;
const REMOTE_HEAD: u8 = 1;
const TAG: u8 = 2;

/// Git para Windows trae de fabrica un conversor a texto para estos.
const CONVERTED_BY_DEFAULT: &[&str] = &["doc", "docx", "dot", "pdf", "rtf"];

fn failed(error: impl Debug) -> IpcError {
    IpcError::new("Git", format!("{error:?}"))
}

/// Canal `obsidiumGit`.
#[derive(Default)]
pub struct Git {
    /// Direcciones de remotos que no responden sin contrasena.
    needs_login: Mutex<HashSet<String>>,
}

impl Channel for Git {
    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        let arg = arg.into_json();
        let request = &arg[0];
        let mut repo = open(Path::new(text(request, "root")?))?;
        let answer = match command {
            "branch" => branch(&repo, text(request, "name")?)?,
            "refs" => refs(&repo, request)?,
            "resolve" => json!(resolve(&repo, text(request, "ref")?)?.to_string()),
            "mergeBase" => merge_base(&repo, text(request, "one")?, text(request, "two")?)?,
            "status" => status::status(&repo, request)?,
            "ignored" => status::ignored(&repo, request)?,
            "log" => history::log(&mut repo, request)?,
            "blame" => history::blame(&mut repo, request)?,
            "upToDate" => json!(remote::up_to_date(&repo, request, &self.needs_login)?),
            "commitTemplate" => json!(repo.config_snapshot().string("commit.template").map(|path| path.to_string())),
            "details" => {
                let (mode, id) = find_file(&repo, text(request, "ref")?, text(request, "path")?)?;
                json!({ "mode": format!("{mode:06o}"), "object": id.to_string(), "size": repo.find_header(id).map_err(failed)?.size() })
            }
            "content" => return content(&repo, text(request, "ref")?, text(request, "path")?).map(Value::VsBuffer),
            _ => return Err(failed(command)),
        };
        Ok(Value::Json(answer))
    }

    /// Al abrir los cambios de un commit grande llegan cientos de archivos a la vez: se leen en cuatro colas.
    fn lane(&self, command: &str, arg: &Value) -> Option<i64> {
        if command == "blame" {
            return None;
        }
        let path = arg.as_array()?.first()?.as_json()?["path"].as_str()?;
        Some(path.bytes().fold(0, |sum, byte| sum + i64::from(byte)) % 4)
    }

    fn listen(&self, event: &str, _arg: Value, _sink: EventSink) -> Result<Subscription, IpcError> {
        Err(failed(event))
    }
}

fn text<'a>(request: &'a Json, key: &str) -> Result<&'a str, IpcError> {
    request[key].as_str().ok_or_else(|| failed(key))
}

/// Se abre en cada consulta: asi nunca se responde con una configuracion vieja.
fn open(root: &Path) -> Result<Repository, IpcError> {
    let repo = gix::open::Options::default().bail_if_untrusted(true).open(root).map_err(failed)?;
    let storage = repo.config_snapshot().string("extensions.refStorage");
    match storage {
        Some(storage) if !storage.eq_ignore_ascii_case(b"files") => Err(failed(storage)),
        _ => Ok(repo),
    }
}

fn resolve(repo: &Repository, spec: &str) -> Result<ObjectId, IpcError> {
    Ok(repo.rev_parse_single(spec).map_err(failed)?.detach())
}

/// `null` si no tienen ningun commit en comun.
fn merge_base(repo: &Repository, one: &str, two: &str) -> Result<Json, IpcError> {
    let commit = |name: &str| resolve(repo, &format!("{name}^{{commit}}"));
    let bases = repo.merge_bases_many(commit(one)?, &[commit(two)?]).map_err(failed)?;
    match &bases[..] {
        [] => Ok(Json::Null),
        [base] => Ok(json!(base.detach().to_string())),
        _ => Err(failed("varias bases: cual va primero lo decide Git")),
    }
}

/// Las referencias que se pueden leer. Git tambien se salta las rotas.
fn each_ref<'a>(repo: &'a Repository, mut use_ref: impl FnMut(String, Reference<'a>) -> Result<(), IpcError>) -> Result<(), IpcError> {
    let platform = repo.references().map_err(failed)?;
    for reference in platform.all().map_err(failed)?.flatten() {
        use_ref(reference.name().as_bstr().to_string(), reference)?;
    }
    Ok(())
}

fn branch(repo: &Repository, name: &str) -> Result<Json, IpcError> {
    let wanted = if name.starts_with("refs/heads/") || name.starts_with("refs/remotes/") {
        vec![name.to_owned()]
    } else {
        vec![format!("refs/heads/{name}"), format!("refs/remotes/{name}")]
    };
    // En Windows el usuario puede haber cambiado de rama escribiendola con otras mayusculas.
    let ignore_case = cfg!(any(windows, target_os = "macos"));
    let mut found: Option<(String, Reference)> = None;
    each_ref(repo, |full, reference| {
        let matches = wanted.iter().any(|name| if ignore_case { name.eq_ignore_ascii_case(&full) } else { *name == full });
        if matches && found.as_ref().is_none_or(|(first, _)| full < *first) {
            found = Some((full, reference));
        }
        Ok(())
    })?;
    let (full, mut reference) = found.ok_or_else(|| failed(name))?;
    if let Some(remote_branch) = full.strip_prefix("refs/remotes/") {
        let (remote, name) = remote_branch.split_once('/').ok_or_else(|| failed(&full))?;
        let commit = reference.follow_to_object().map_err(failed)?.detach();
        return Ok(json!({ "type": REMOTE_HEAD, "name": name, "remote": remote, "commit": commit.to_string() }));
    }
    let upstream = Upstream::of(repo, &reference)?;
    let commit = reference.follow_to_object().map_err(failed)?.detach();
    let mut branch = json!({ "type": HEAD, "name": full.strip_prefix("refs/heads/"), "commit": commit.to_string(), "ahead": 0, "behind": 0 });
    if let Upstream::Found { commit: theirs, remote, name } = upstream {
        branch["ahead"] = json!(only_in(repo, commit, theirs)?);
        branch["behind"] = json!(only_in(repo, theirs, commit)?);
        branch["upstream"] = json!({ "remote": remote, "name": name });
    }
    Ok(branch)
}

enum Upstream {
    None,
    /// Esta configurada, pero ya no existe.
    Gone,
    Found { commit: ObjectId, remote: String, name: String },
}

impl Upstream {
    fn of(repo: &Repository, branch: &Reference) -> Result<Self, IpcError> {
        let remote = match branch.remote_name(Direction::Fetch) {
            None => return Ok(Self::None),
            Some(Name::Symbol(name)) if name != "." => name.into_owned(),
            Some(other) => return Err(failed(other)),
        };
        let (Some(on_remote), Some(tracking)) = (branch.remote_ref_name(Direction::Fetch), branch.remote_tracking_ref_name(Direction::Fetch)) else {
            return Ok(Self::None);
        };
        let on_remote = on_remote.map_err(failed)?.as_bstr().to_string();
        let name = on_remote.strip_prefix("refs/heads/").ok_or_else(|| failed(&on_remote))?.to_owned();
        let tracking = tracking.map_err(failed)?.as_bstr().to_string();
        match repo.try_find_reference(tracking.as_str()).map_err(failed)? {
            None => Ok(Self::Gone),
            Some(mut found) => Ok(Self::Found { commit: found.peel_to_id().map_err(failed)?.detach(), remote, name }),
        }
    }
}

/// Cuantos commits de `tip` no estan en `other`.
fn only_in(repo: &Repository, tip: ObjectId, other: ObjectId) -> Result<usize, IpcError> {
    if tip == other {
        return Ok(0);
    }
    let mut count = 0;
    for commit in repo.rev_walk([tip]).with_hidden([other]).all().map_err(failed)? {
        commit.map_err(failed)?;
        count += 1;
    }
    Ok(count)
}

/// Como `git for-each-ref`. En `details` va lo que solo piden las listas de ramas: ultimo commit y distancia con el remoto.
fn refs(repo: &Repository, request: &Json) -> Result<Json, IpcError> {
    let patterns = request["patterns"].as_array().map(Vec::as_slice).unwrap_or_default();
    let patterns: Vec<&str> = patterns.iter().filter_map(Json::as_str).collect();
    if let Some(glob) = patterns.iter().find(|pattern| pattern.contains(['*', '?', '[', '\\'])) {
        return Err(failed(glob));
    }
    let sort = request["sort"].as_str().unwrap_or("alphabetically");
    if !matches!(sort, "alphabetically" | "committerdate" | "creatordate") {
        return Err(failed(sort));
    }
    let details = request["details"] == true;

    let mut found = Vec::new();
    each_ref(repo, |full, reference| {
        let matches = |pattern: &&str| full.strip_prefix(pattern).is_some_and(|rest| pattern.ends_with('/') || rest.is_empty() || rest.starts_with('/'));
        if patterns.is_empty() || patterns.iter().any(matches) {
            found.push((full, reference));
        }
        Ok(())
    })?;
    found.sort_by(|(a, _), (b, _)| a.cmp(b));
    if sort != "alphabetically" {
        let mut dated = Vec::with_capacity(found.len());
        for (full, mut reference) in found {
            let date = date_of(&mut reference, sort == "creatordate")?;
            dated.push((date, full, reference));
        }
        dated.sort_by_key(|(date, ..)| Reverse(*date));
        found = dated.into_iter().map(|(_, full, reference)| (full, reference)).collect();
    }
    if let Some(count) = request["count"].as_u64().filter(|count| *count > 0) {
        found.truncate(usize::try_from(count).unwrap_or(usize::MAX));
    }

    let mut answer = Vec::with_capacity(found.len());
    for (full, mut reference) in found {
        // Una referencia que apunta a otra que ya no existe: Git la salta.
        let Ok(id) = reference.follow_to_object() else { continue };
        let id = id.detach();
        let mut entry = if let Some(name) = full.strip_prefix("refs/heads/") {
            let mut entry = json!({ "type": HEAD, "name": name, "commit": id.to_string() });
            if details {
                let distance = match Upstream::of(repo, &reference)? {
                    Upstream::None => None,
                    Upstream::Gone => Some((0, 0)),
                    Upstream::Found { commit, .. } => Some((only_in(repo, id, commit)?, only_in(repo, commit, id)?)).filter(|distance| *distance != (0, 0)),
                };
                if let Some((ahead, behind)) = distance {
                    entry["ahead"] = json!(ahead);
                    entry["behind"] = json!(behind);
                }
            }
            entry
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            let Some((remote, _)) = name.split_once('/') else { continue };
            json!({ "type": REMOTE_HEAD, "name": name, "remote": remote, "commit": id.to_string() })
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            json!({ "type": TAG, "name": name })
        } else {
            continue;
        };
        let peeled = reference.peel_to_id().map_err(failed)?.detach();
        if full.starts_with("refs/tags/") {
            entry["commit"] = json!(peeled.to_string());
        }
        if details && let Some(commit) = commit_details(repo, id, peeled)? {
            entry["commitDetails"] = commit;
        }
        answer.push(entry);
    }
    Ok(Json::Array(answer))
}

/// Segundos. Para Git, una etiqueta con mensaje no tiene `committerdate`, y va detras de todo.
fn date_of(reference: &mut Reference, creator: bool) -> Result<i64, IpcError> {
    let Ok(id) = reference.follow_to_object() else { return Ok(0) };
    let object = id.object().map_err(failed)?;
    Ok(match object.kind {
        Kind::Commit => object.try_to_commit_ref().map_err(failed)?.committer().map_err(failed)?.seconds(),
        Kind::Tag if creator => object.try_to_tag_ref().map_err(failed)?.tagger().map_err(failed)?.map_or(0, |tagger| tagger.seconds()),
        _ => 0,
    })
}

/// Como la extension: del primer commit no hay detalles, y `hash` es el de la etiqueta. `commitDate` va en segundos.
fn commit_details(repo: &Repository, id: ObjectId, peeled: ObjectId) -> Result<Option<Json>, IpcError> {
    let object = repo.find_object(peeled).map_err(failed)?;
    if object.kind != Kind::Commit {
        return Ok(None);
    }
    let commit = object.try_to_commit_ref().map_err(failed)?;
    if let Some(encoding) = commit.encoding.filter(|encoding| !encoding.eq_ignore_ascii_case(b"utf-8")) {
        return Err(failed(encoding));
    }
    let parents: Vec<String> = commit.parents().map(|parent| parent.to_string()).collect();
    let author = commit.author().map_err(failed)?.name.to_string();
    let message = commit.message_summary().to_string();
    if parents.is_empty() || author.is_empty() || message.is_empty() {
        return Ok(None);
    }
    let date = commit.committer().map_err(failed)?.seconds();
    Ok(Some(json!({ "hash": id.to_string(), "message": message, "parents": parents, "authorName": author, "commitDate": date })))
}

/// `reference` es un commit, o lo preparado: "" y, en un conflicto, ":1", ":2" o ":3".
fn find_file(repo: &Repository, reference: &str, path: &str) -> Result<(u32, ObjectId), IpcError> {
    let stage = match reference {
        "" => Some(Stage::Unconflicted),
        ":1" => Some(Stage::Base),
        ":2" => Some(Stage::Ours),
        ":3" => Some(Stage::Theirs),
        _ => None,
    };
    let (mode, id) = if let Some(stage) = stage {
        let index = repo.index_or_empty().map_err(failed)?;
        let entry = index.entry_by_path_and_stage(path.as_bytes().as_bstr(), stage).ok_or_else(|| failed(path))?;
        (entry.mode.bits(), entry.id)
    } else {
        let tree = repo.find_object(resolve(repo, &format!("{reference}^{{tree}}"))?).map_err(failed)?.try_into_tree().map_err(failed)?;
        let entry = tree.lookup_entry_by_path(path).map_err(failed)?.ok_or_else(|| failed(path))?;
        (u32::from(entry.mode().value()), entry.object_id())
    };
    // Las carpetas y los submodulos los sabe explicar Git.
    if matches!(mode & 0o170000, 0o100000 | 0o120000) { Ok((mode, id)) } else { Err(failed(path)) }
}

fn content(repo: &Repository, reference: &str, path: &str) -> Result<Vec<u8>, IpcError> {
    if may_be_converted(repo, path) {
        return Err(failed(path));
    }
    let (_, id) = find_file(repo, reference, path)?;
    Ok(repo.find_object(id).map_err(failed)?.detach().data)
}

/// Si algun `diff.<nombre>.textconv` puede cambiar lo que ensena Git de este archivo.
fn may_be_converted(repo: &Repository, path: &str) -> bool {
    let config = repo.config_snapshot();
    let Some(mut sections) = config.plumbing().sections_by_name("diff") else { return false };
    let extension = path.rsplit_once('.').map(|(_, extension)| extension).unwrap_or_default();
    let by_default = CONVERTED_BY_DEFAULT.iter().any(|known| known.eq_ignore_ascii_case(extension));
    sections.any(|section| {
        let from_git = section.header().subsection_name().is_some_and(|name| name == "astextplain");
        section.contains_value_name("textconv") && (by_default || !from_git)
    })
}

#[cfg(test)]
mod tests;
