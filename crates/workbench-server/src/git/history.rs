//! El historial del panel de Git y quien escribio cada linea.

use super::{each_ref, failed, find_file, resolve, text};
use crate::channel::IpcError;
use gix::bstr::ByteSlice;
use gix::diff::Rewrites;
use gix::revision::walk::Sorting;
use gix::{Commit, ObjectId, Repository};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::ops::ControlFlow;

/// Cada commit repite casi todo lo del anterior: sin esto se descomprime una y otra vez.
const OBJECT_CACHE: usize = 32 * 1024 * 1024;

/// Como `git log --topo-order --decorate=full --stdin`, con `refs` en la entrada. Las fechas van en segundos.
pub fn log(repo: &mut Repository, request: &Json) -> Result<Json, IpcError> {
    repo.object_cache_size_if_unset(OBJECT_CACHE);
    let repo = &*repo;
    let config = repo.config_snapshot();
    if config.string("log.excludeDecoration").is_some() || config.string("log.initialDecorationSet").is_some() {
        return Err(failed("log.*Decoration*"));
    }
    let names = request["refs"].as_array().ok_or_else(|| failed("refs"))?;
    let tips = names.iter().filter_map(Json::as_str).map(|name| resolve(repo, &format!("{name}^{{commit}}"))).collect::<Result<Vec<_>, _>>()?;
    let number = |key: &str, default: usize| request[key].as_u64().map_or(default, |value| usize::try_from(value).unwrap_or(usize::MAX));
    let stats = request["stats"] == true;

    let decorations = decorations(repo)?;
    let mailmap = repo.open_mailmap();
    let mut cache = repo.diff_resource_cache_for_tree_diff().map_err(failed)?;
    let mut answer = Vec::new();
    let walk = repo.rev_walk(tips).sorting(Sorting::TopoOrder).all().map_err(failed)?;
    for info in walk.skip(number("skip", 0)).take(number("count", 32)) {
        let info = info.map_err(failed)?;
        let commit = info.object().map_err(failed)?;
        let data = commit.decode().map_err(failed)?;
        if let Some(encoding) = data.encoding.filter(|encoding| !encoding.eq_ignore_ascii_case(b"utf-8")) {
            return Err(failed(encoding));
        }
        let author = data.author().map_err(failed)?;
        let written = author.seconds();
        let author = mailmap.resolve(author);
        let message = data.message.to_str_lossy();
        let parents: Vec<String> = info.parent_ids.iter().map(|parent| parent.to_string()).collect();
        let mut entry = json!({
            "hash": info.id.to_string(),
            "message": message.strip_suffix('\n').unwrap_or(&message),
            "parents": parents,
            "authorName": author.name.to_string(),
            "authorEmail": author.email.to_string(),
            "authorDate": written,
            "commitDate": data.committer().map_err(failed)?.seconds(),
            "refNames": decorations.get(&info.id).cloned().unwrap_or_default(),
        });
        if stats {
            let stats = changed(repo, info.parent_ids.first().copied(), &commit, &mut cache)?;
            if stats.0 > 0 {
                entry["shortStat"] = json!({ "files": stats.0, "insertions": stats.1, "deletions": stats.2 });
            }
        }
        answer.push(entry);
    }
    Ok(Json::Array(answer))
}

/// Los nombres que apuntan a cada commit, escritos como `--decorate=full`.
fn decorations(repo: &Repository) -> Result<HashMap<ObjectId, Vec<String>>, IpcError> {
    let mut names: HashMap<ObjectId, Vec<String>> = HashMap::new();
    let head = repo.head_name().map_err(failed)?.map(|name| name.as_bstr().to_string());
    if head.is_none() {
        names.entry(resolve(repo, "HEAD")?).or_default().push("HEAD".into());
    }
    each_ref(repo, |full, mut reference| {
        let tag = full.starts_with("refs/tags/");
        if !(tag || full == "refs/stash" || full.starts_with("refs/heads/") || full.starts_with("refs/remotes/")) {
            return Ok(());
        }
        if let Ok(id) = reference.peel_to_id() {
            let names = names.entry(id.detach()).or_default();
            if head.as_ref() == Some(&full) {
                names.insert(0, format!("HEAD -> {full}"));
            } else {
                names.push(if tag { format!("tag: {full}") } else { full });
            }
        }
        Ok(())
    })?;
    Ok(names)
}

/// Archivos y lineas (anadidas y quitadas) que cambia un commit respecto a su primer padre.
fn changed(repo: &Repository, parent: Option<ObjectId>, commit: &Commit, cache: &mut gix::diff::blob::Platform) -> Result<(u64, u64, u64), IpcError> {
    let before = match parent {
        Some(parent) => repo.find_object(parent).map_err(failed)?.try_into_commit().map_err(failed)?.tree().map_err(failed)?,
        None => repo.empty_tree(),
    };
    let after = commit.tree().map_err(failed)?;
    let (mut files, mut insertions, mut deletions) = (0, 0, 0);
    before
        .changes()
        .map_err(failed)?
        .for_each_to_obtain_tree(&after, |change| {
            if !change.entry_mode().is_tree() {
                files += 1;
                let lines = change.diff(cache).ok().and_then(|mut diff| diff.line_counts().ok()).flatten();
                if let Some(lines) = lines {
                    insertions += u64::from(lines.insertions);
                    deletions += u64::from(lines.removals);
                }
                cache.clear_resource_cache_keep_allocation();
            }
            Ok(ControlFlow::Continue(()))
        })
        .map_err(failed)?;
    Ok((files, insertions, deletions))
}

/// Como `git blame`, agrupado por commit. Las lineas empiezan en 1 y la fecha va en milisegundos.
pub fn blame(repo: &mut Repository, request: &Json) -> Result<Json, IpcError> {
    repo.object_cache_size_if_unset(OBJECT_CACHE);
    let repo = &*repo;
    if repo.config_snapshot().string("blame.ignoreRevsFile").is_some() {
        return Err(failed("blame.ignoreRevsFile"));
    }
    let (reference, path) = (text(request, "ref")?, text(request, "path")?);
    find_file(repo, reference, path)?;
    let commit = resolve(repo, &format!("{reference}^{{commit}}"))?;
    let options = gix::repository::blame_file::Options { rewrites: Some(Rewrites::default()), ..Default::default() };
    let outcome = repo.blame_file(path.as_bytes().as_bstr(), commit, options).map_err(failed)?;

    let mut order = Vec::new();
    let mut ranges: HashMap<ObjectId, Vec<Json>> = HashMap::new();
    for entry in outcome.entries {
        let start = entry.start_in_blamed_file + 1;
        let ranges = ranges.entry(entry.commit_id).or_insert_with(|| {
            order.push(entry.commit_id);
            Vec::new()
        });
        ranges.push(json!({ "startLineNumber": start, "endLineNumber": start + entry.len.get() - 1 }));
    }
    let mailmap = repo.open_mailmap();
    let mut answer = Vec::with_capacity(order.len());
    for id in order {
        let commit = repo.find_object(id).map_err(failed)?.try_into_commit().map_err(failed)?;
        let data = commit.decode().map_err(failed)?;
        if let Some(encoding) = data.encoding.filter(|encoding| !encoding.eq_ignore_ascii_case(b"utf-8")) {
            return Err(failed(encoding));
        }
        let author = data.author().map_err(failed)?;
        let date = author.seconds() * 1000;
        let author = mailmap.resolve(author);
        let subject = data.message.lines().find(|line| !line.trim_ascii().is_empty()).unwrap_or_default();
        answer.push(json!({
            "hash": id.to_string(),
            "subject": subject.to_str_lossy(),
            "authorName": author.name.to_string(),
            "authorEmail": author.email.to_string(),
            "authorDate": date,
            "ranges": ranges.remove(&id),
        }));
    }
    Ok(Json::Array(answer))
}
