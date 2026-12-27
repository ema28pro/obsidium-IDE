//! `git status` y `git check-ignore`.

use super::failed;
use crate::channel::IpcError;
use gix::Repository;
use gix::bstr::{BString, ByteSlice};
use gix::diff::Rewrites;
use gix::diff::index::ChangeRef;
use gix::dir::entry::Kind;
use gix::index::entry::Mode;
use gix::status::index_worktree::Item as WorktreeItem;
use gix::status::plumbing::index_as_worktree::{Conflict, EntryStatus};
use gix::status::plumbing::index_as_worktree_with_renames::Summary;
use gix::status::tree_index::TrackRenames;
use gix::status::{Item, UntrackedFiles};
use gix::worktree::stack::state::ignore::Source;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Las dos letras de Git y, si se movio, su nombre anterior.
struct Entry {
    x: char,
    y: char,
    source: Option<String>,
}

/// Como `git status -z`: lo que ya se sigue y despues lo nuevo, por orden.
pub fn status(repo: &Repository, request: &Json) -> Result<Json, IpcError> {
    let config = repo.config_snapshot();
    // Con esto activado, Git no recorre el disco: es mas rapido que cualquiera que si lo haga.
    for key in ["core.fsmonitor", "core.untrackedCache"] {
        if config.string(key).is_some_and(|value| !matches!(value.as_bytes(), b"" | b"false" | b"0" | b"no" | b"off" | b"keep")) {
            return Err(failed(key));
        }
    }
    let hidden = request["untracked"] == "hidden";
    if !hidden && config.string("status.showUntrackedFiles").is_some_and(|value| matches!(value.as_bytes(), b"no" | b"false")) {
        return Err(failed("status.showUntrackedFiles"));
    }
    let index = repo.index_or_empty().map_err(failed)?;
    if index.is_sparse() || index.entries().iter().any(|entry| entry.mode == Mode::COMMIT) {
        return Err(failed("submodulos o indice parcial"));
    }
    drop(index);

    let mut platform = repo
        .status(gix::progress::Discard)
        .map_err(failed)?
        .untracked_files(if hidden { UntrackedFiles::None } else { UntrackedFiles::Files });
    if let Some(similarity) = request["similarity"].as_u64().filter(|similarity| *similarity != 50) {
        let percentage = Some(similarity.min(100) as f32 / 100.0);
        platform = platform.tree_index_track_renames(TrackRenames::Given(Rewrites { percentage, ..Default::default() }));
    }
    let limit = request["limit"].as_u64().and_then(|limit| usize::try_from(limit).ok()).filter(|limit| *limit > 0).unwrap_or(usize::MAX);

    let mut tracked: BTreeMap<BString, Entry> = BTreeMap::new();
    let mut conflicts = BTreeMap::new();
    let mut untracked = BTreeSet::new();
    for item in platform.into_iter(Vec::<BString>::new()).map_err(failed)? {
        match item.map_err(failed)? {
            Item::TreeIndex(change) => {
                let (path, x, source) = match change {
                    ChangeRef::Addition { location, .. } => (location, 'A', None),
                    ChangeRef::Deletion { location, .. } => (location, 'D', None),
                    ChangeRef::Modification { location, previous_entry_mode, entry_mode, .. } => {
                        let same_type = previous_entry_mode.bits() & 0o170000 == entry_mode.bits() & 0o170000;
                        (location, if same_type { 'M' } else { 'T' }, None)
                    }
                    ChangeRef::Rewrite { source_location, location, copy, .. } => (location, if copy { 'C' } else { 'R' }, Some(source_location.to_string())),
                };
                let entry = tracked.entry(path.into_owned()).or_insert(Entry { x, y: ' ', source: None });
                entry.x = x;
                entry.source = source;
            }
            Item::IndexWorktree(WorktreeItem::Modification { rela_path, status: EntryStatus::Conflict { summary, .. }, .. }) => {
                let (x, y) = match summary {
                    Conflict::BothDeleted => ('D', 'D'),
                    Conflict::AddedByUs => ('A', 'U'),
                    Conflict::DeletedByThem => ('U', 'D'),
                    Conflict::AddedByThem => ('U', 'A'),
                    Conflict::DeletedByUs => ('D', 'U'),
                    Conflict::BothAdded => ('A', 'A'),
                    Conflict::BothModified => ('U', 'U'),
                };
                conflicts.insert(rela_path, Entry { x, y, source: None });
            }
            Item::IndexWorktree(WorktreeItem::DirectoryContents { entry, .. }) => {
                // Una carpeta aqui es otro repositorio: la extension no la ensena.
                if entry.status == gix::dir::entry::Status::Untracked && matches!(entry.disk_kind, Some(Kind::File | Kind::Symlink)) {
                    untracked.insert(entry.rela_path);
                }
            }
            Item::IndexWorktree(item) => {
                let y = match item.summary() {
                    None => continue,
                    Some(Summary::Removed) => 'D',
                    Some(Summary::Modified) => 'M',
                    Some(Summary::TypeChange) => 'T',
                    Some(Summary::IntentToAdd) => 'A',
                    Some(other) => return Err(failed(other)),
                };
                tracked.entry(item.rela_path().to_owned()).or_insert(Entry { x: ' ', y, source: None }).y = y;
            }
        }
        if tracked.len().max(conflicts.len()) + untracked.len() > limit {
            break;
        }
    }
    // Lo que esta en conflicto tambien difiere del commit, pero Git solo dice lo primero.
    tracked.extend(conflicts);

    let total = tracked.len() + untracked.len();
    // En la extension, `path` es el nombre anterior y `rename` el nuevo.
    let tracked = tracked.into_iter().map(|(path, Entry { x, y, source })| match source {
        Some(source) => json!({ "x": x, "y": y, "path": source, "rename": path.to_string() }),
        None => json!({ "x": x, "y": y, "path": path.to_string() }),
    });
    let untracked = untracked.into_iter().map(|path| json!({ "x": '?', "y": '?', "path": path.to_string() }));
    let status: Vec<Json> = tracked.chain(untracked).take(limit).collect();
    Ok(json!({ "status": status, "statusLength": total, "didHitLimit": total > limit }))
}

/// De `paths`, relativas a la raiz, las posiciones de las que Git ignora.
pub fn ignored(repo: &Repository, request: &Json) -> Result<Json, IpcError> {
    let root = repo.workdir().ok_or_else(|| failed("sin carpeta de trabajo"))?;
    let index = repo.index_or_empty().map_err(failed)?;
    if index.is_sparse() {
        return Err(failed("indice parcial"));
    }
    let mut rules = repo.excludes(&index, None, Source::WorktreeThenIdMappingIfNotSkipped).map_err(failed)?;
    let mut answer = Vec::new();
    for (position, path) in request["paths"].as_array().into_iter().flatten().enumerate() {
        let path = path.as_str().filter(|path| !path.is_empty()).ok_or_else(|| failed("ruta"))?;
        let in_submodule = path.match_indices('/').any(|(end, _)| index.entry_by_path(path.as_bytes()[..end].as_bstr()).is_some_and(|entry| entry.mode == Mode::COMMIT));
        if in_submodule {
            return Err(failed(path));
        }
        let name = path.as_bytes().as_bstr();
        // Lo que ya se sigue no se ignora, aunque lo diga una regla.
        if index.entry_by_path(name).is_some() || index.path_is_directory(name) {
            continue;
        }
        let is_dir = root.join(path).symlink_metadata().is_ok_and(|metadata| metadata.is_dir());
        if rules.at_path(Path::new(path), is_dir.then_some(Mode::DIR)).map_err(failed)?.is_excluded() {
            answer.push(json!(position));
        }
    }
    Ok(Json::Array(answer))
}
