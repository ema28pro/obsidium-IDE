//! Instala de una vez las extensiones de otro editor, con varias consultas y descargas a la vez.

use super::*;
use crate::channel::Running;
use std::sync::atomic::{AtomicUsize, Ordering};

const PARALLEL: usize = 4;

enum Outcome {
    Installed,
    NotFound,
    Failed,
    Skipped,
}

impl ExtensionManagement {
    /// `{ installed, notFound, failed }`. Una extension que ya llego con un paquete no se repite ni se cuenta.
    pub(super) fn import_extensions(&self, ids: &[String], options: &Json, running: &Running) -> Json {
        let failed = |id: &str, error: IpcError| {
            eprintln!("[workbench] no se pudo importar {id}: {}", error.message);
            Outcome::Failed
        };
        let (version, date) = self.effective_product_version(Some(options));
        let found = parallel(ids, |id| -> Result<Json, Outcome> {
            if running.cancelled() {
                return Err(Outcome::Skipped);
            }
            let raw = self.gallery.query_extensions(std::slice::from_ref(id)).map_err(|error| failed(id, error))?;
            let raw = raw
                .iter()
                .find(|raw| gallery_extension_id(raw).is_some_and(|found| found.eq_ignore_ascii_case(id)))
                .ok_or(Outcome::NotFound)?;
            resolve_compatible_gallery_version(raw, current_target_platform(), false, &version, date.as_deref(), &*self.gallery)
                .map_err(|error| failed(id, error))
        });

        let install = |id: &str, gallery: &Json| {
            if running.cancelled() {
                return Outcome::Skipped;
            }
            match self.install_from_gallery(gallery, Some(options)) {
                Ok(_) => Outcome::Installed,
                Err(error) => failed(id, error),
            }
        };
        let brings_others = |gallery: &Json| {
            ["extensionPack", "dependencies"].iter().any(|key| gallery["properties"][key].as_array().is_some_and(|list| !list.is_empty()))
        };
        let mut outcomes = Vec::with_capacity(ids.len());
        let mut alone = Vec::new();
        for (id, gallery) in ids.iter().zip(found) {
            match gallery {
                Err(outcome) => outcomes.push((id, outcome)),
                // Las que traen otras, antes y de una en una: a la vez podrian instalar dos veces la misma.
                Ok(gallery) if brings_others(&gallery) => {
                    let arrived = self.installed_ids().contains(&id.to_ascii_lowercase());
                    outcomes.push((id, if arrived { Outcome::Skipped } else { install(id, &gallery) }));
                }
                Ok(gallery) => alone.push((id, gallery)),
            }
        }
        let arrived = self.installed_ids();
        alone.retain(|(id, _)| !arrived.contains(&id.to_ascii_lowercase()));
        let installed = parallel(&alone, |(id, gallery)| install(id, gallery));
        outcomes.extend(alone.iter().map(|(id, _)| *id).zip(installed));

        let mut installed = 0;
        let (mut not_found, mut failed) = (Vec::new(), Vec::new());
        for (id, outcome) in outcomes {
            match outcome {
                Outcome::Installed => installed += 1,
                Outcome::NotFound => not_found.push(id),
                Outcome::Failed => failed.push(id),
                Outcome::Skipped => {}
            }
        }
        json!({ "installed": installed, "notFound": not_found, "failed": failed })
    }
}

/// Los resultados salen en el orden de `items`.
fn parallel<T: Sync, R: Send>(items: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let work = || {
            let mut done = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { return done };
                done.push((index, run(item)));
            }
        };
        let workers: Vec<_> = (0..PARALLEL.min(items.len())).map(|_| scope.spawn(work)).collect();
        workers.into_iter().flat_map(|worker| worker.join().expect("fallo al importar")).collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}
