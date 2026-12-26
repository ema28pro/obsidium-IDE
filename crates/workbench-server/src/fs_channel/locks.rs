//! Un bloqueo por ruta, para que dos escrituras no se mezclen.

use super::*;

/// Bloqueo por ruta (`Send + Sync`) para serializar escrituras/lecturas atómicas en este proceso.
#[derive(Default)]
pub(super) struct ResourceLocks {
    locked: Mutex<HashSet<String>>,
    cvar: Condvar,
}

pub(super) struct ResourceLockGuard {
    pub(super) locks: Arc<ResourceLocks>,
    pub(super) key: String,
}

impl Drop for ResourceLockGuard {
    fn drop(&mut self) {
        let mut locked = self.locks.locked.lock().unwrap_or_else(|e| e.into_inner());
        locked.remove(&self.key);
        self.locks.cvar.notify_all();
    }
}

impl ResourceLocks {
    pub(super) fn acquire(self: &Arc<Self>, path: &Path) -> ResourceLockGuard {
        let key = path_lock_key(path);
        let mut locked = self.locked.lock().unwrap_or_else(|e| e.into_inner());
        while locked.contains(&key) {
            locked = self.cvar.wait(locked).unwrap_or_else(|e| e.into_inner());
        }
        locked.insert(key.clone());
        ResourceLockGuard {
            locks: Arc::clone(self),
            key,
        }
    }

    pub(super) fn acquire_pair(self: &Arc<Self>, a: &Path, b: &Path) -> Vec<ResourceLockGuard> {
        let ka = path_lock_key(a);
        let kb = path_lock_key(b);
        if ka == kb {
            return vec![self.acquire(a)];
        }
        if ka < kb {
            vec![self.acquire(a), self.acquire(b)]
        } else {
            vec![self.acquire(b), self.acquire(a)]
        }
    }
}
