//! `editor-core` — semilla del núcleo del editor en Rust.
//!
//! Hoy el texto se edita con CodeMirror en la vista web y Rust guarda los
//! buffers en disco. Este crate crece hacia el futuro "Zed-like": buffers
//! con ropes, historial/deshacer y sincronización de cambios hacia la UI.

use ropey::Rope;
use std::collections::HashMap;
use std::path::PathBuf;

/// Un buffer de texto respaldado por una rope (misma técnica que Zed).
#[derive(Debug)]
pub struct Buffer {
    pub id: u64,
    pub path: Option<PathBuf>,
    rope: Rope,
    pub dirty: bool,
    pub version: u64,
}

impl Buffer {
    pub fn from_text(id: u64, path: Option<PathBuf>, text: &str) -> Self {
        Buffer {
            id,
            path,
            rope: Rope::from_str(text),
            dirty: false,
            version: 0,
        }
    }

    pub fn insert(&mut self, byte_idx: usize, text: &str) {
        let len = self.rope.len_bytes();
        let idx = self.rope.byte_to_char(byte_idx.min(len));
        self.rope.insert(idx, text);
        self.dirty = true;
        self.version += 1;
    }

    pub fn delete(&mut self, start_byte: usize, end_byte: usize) {
        let len = self.rope.len_bytes();
        let s = start_byte.min(len);
        let e = end_byte.min(len).max(s);
        if e > s {
            let start = self.rope.byte_to_char(s);
            let end = self.rope.byte_to_char(e);
            self.rope.remove(start..end);
            self.dirty = true;
            self.version += 1;
        }
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// Línea 0-index como texto (incluye el salto de línea final si existe).
    pub fn line(&self, idx: usize) -> String {
        if idx >= self.rope.len_lines() {
            String::new()
        } else {
            self.rope.line(idx).chars().collect()
        }
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }
}

/// Conjunto de buffers abiertos.
#[derive(Debug, Default)]
pub struct BufferStore {
    buffers: HashMap<u64, Buffer>,
    next_id: u64,
}

impl BufferStore {
    pub fn new() -> Self {
        Self {
            buffers: HashMap::new(),
            next_id: 1,
        }
    }

    pub fn open(&mut self, path: Option<PathBuf>, text: &str) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.buffers.insert(id, Buffer::from_text(id, path, text));
        id
    }

    pub fn get(&self, id: u64) -> Option<&Buffer> {
        self.buffers.get(&id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Buffer> {
        self.buffers.get_mut(&id)
    }

    /// Reemplaza el rango `[start, end)` por `text` (edición estilo LSP).
    pub fn edit(&mut self, id: u64, start: usize, end: usize, text: &str) -> bool {
        match self.buffers.get_mut(&id) {
            Some(b) => {
                if end > start {
                    b.delete(start, end);
                }
                if !text.is_empty() {
                    b.insert(start, text);
                }
                true
            }
            None => false,
        }
    }

    pub fn snapshot(&self, id: u64) -> Option<String> {
        self.buffers.get(&id).map(|b| b.text())
    }

    pub fn close(&mut self, id: u64) -> bool {
        self.buffers.remove(&id).is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Buffer> {
        self.buffers.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_snapshot() {
        let mut store = BufferStore::new();
        let id = store.open(Some(PathBuf::from("notas/a.md")), "hola");
        assert!(store.edit(id, 4, 4, " mundo"));
        assert_eq!(store.snapshot(id).unwrap(), "hola mundo");
        let b = store.get(id).unwrap();
        assert!(b.dirty);
        assert_eq!(b.version, 1);
    }

    #[test]
    fn delete_range() {
        let mut store = BufferStore::new();
        let id = store.open(None, "abcdef");
        assert!(store.edit(id, 1, 4, "X"));
        assert_eq!(store.snapshot(id).unwrap(), "aXef");
    }

    #[test]
    fn lines() {
        let mut store = BufferStore::new();
        let id = store.open(None, "primera\nsegunda");
        let b = store.get(id).unwrap();
        assert_eq!(b.line_count(), 2);
        assert_eq!(b.line(0), "primera\n");
        assert_eq!(b.line(1), "segunda");
        assert_eq!(b.line(99), "");
    }
}
