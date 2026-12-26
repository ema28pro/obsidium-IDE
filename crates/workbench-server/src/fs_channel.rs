#![forbid(unsafe_code)]

//! Implementación del canal `remoteFilesystem` de VS Code (`DiskFileSystemProviderServer`).

mod args;
mod commands;
mod disk;
mod errors;
mod handles;
mod locks;
mod paths;
mod watch;
mod watch_changes;
mod watch_filter;
mod watch_roots;
mod watch_session;

use crate::channel::{Channel, EventSink, IpcError, Subscription};
use crate::path_identity::{PathProbe, path_identity, probe_path_identity};
use crate::value::Value;
use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use args::*;
use disk::*;
use errors::*;
use handles::*;
use locks::*;
use paths::*;
use watch_changes::*;
use watch_filter::*;
use watch_roots::*;
use watch_session::*;
pub(crate) use paths::raw_uri_parts_to_path;

const FILE_TYPE_UNKNOWN: i32 = 0;
const FILE_TYPE_FILE: i32 = 1;
const FILE_TYPE_DIRECTORY: i32 = 2;

const FILE_CHANGE_UPDATED: i32 = 0;
const FILE_CHANGE_ADDED: i32 = 1;
const FILE_CHANGE_DELETED: i32 = 2;

/// Servidor IPC para el canal `remoteFilesystem`.
pub struct FsChannel {
    /// Autoridad remota con la que el workbench nombra los archivos en los avisos de cambios.
    authority: Option<String>,
    locks: Arc<ResourceLocks>,
    handles: OpenHandles,
    next_fd: AtomicI32,
    sessions: Arc<Mutex<HashMap<String, Arc<WatchSession>>>>,
}

impl Default for FsChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl FsChannel {
    pub fn new() -> Self {
        Self {
            authority: None,
            locks: Arc::new(ResourceLocks::default()),
            handles: OpenHandles::default(),
            next_fd: AtomicI32::new(1),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Avisa de los cambios con URIs `vscode-remote://autoridad`, como `transformOutgoingURIs`.
    pub fn with_authority(authority: &str) -> Self {
        Self { authority: Some(authority.to_owned()), ..Self::new() }
    }
}

fn remote_uris(sink: EventSink, authority: String) -> EventSink {
    Arc::new(move |mut value| {
        if let Value::Json(JsonValue::Array(events)) = &mut value {
            for event in events {
                event["resource"]["scheme"] = json!("vscode-remote");
                event["resource"]["authority"] = json!(authority);
            }
        }
        sink(value)
    })
}

impl Channel for FsChannel {
    fn held(&self, command: &str, reply: &Value) -> Option<Subscription> {
        match (command, reply) {
            ("open", Value::Int(fd)) => Some(Box::new(HeldHandle(self.handles.clone(), *fd))),
            _ => None,
        }
    }

    fn call(&self, command: &str, arg: Value) -> Result<Value, IpcError> {
        let args = as_args(&arg)?;
        match command {
            "stat" => self.cmd_stat(args),
            "realpath" => self.cmd_realpath(args),
            "readdir" => self.cmd_readdir(args),
            "readFile" => self.cmd_read_file(args),
            "writeFile" => self.cmd_write_file(args),
            "open" => self.cmd_open(args),
            "close" => self.cmd_close(args),
            "read" => self.cmd_read(args),
            "write" => self.cmd_write(args),
            "mkdir" => self.cmd_mkdir(args),
            "delete" => self.cmd_delete(args),
            "rename" => self.cmd_rename(args, false),
            "renameFileAtomic" => self.cmd_rename(args, true),
            "copy" => self.cmd_copy(args),
            "cloneFile" => self.cmd_clone_file(args),
            "watch" => self.cmd_watch(args),
            "unwatch" => self.cmd_unwatch(args),
            _ => Err(IpcError::new(
                "Error",
                format!("IPC Command {command} not found"),
            )),
        }
    }

    fn lane(&self, command: &str, arg: &Value) -> Option<i64> {
        // TypeScript vigila miles de archivos uno por uno: en fila, sin un hilo por cada uno, y `unwatch` nunca antes que su `watch`.
        if !matches!(command, "watch" | "unwatch") {
            return None;
        }
        let Value::Array(args) = arg else { return Some(0) };
        let session = args.first().and_then(Value::as_str).unwrap_or_default();
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(session, &mut hasher);
        Some(std::hash::Hasher::finish(&hasher) as i64)
    }

    fn listen(&self, event: &str, arg: Value, sink: EventSink) -> Result<Subscription, IpcError> {
        let args = as_args(&arg)?;
        match event {
            "readFileStream" => self.listen_read_file_stream(args, sink),
            "fileChange" => self.listen_file_change(args, sink),
            _ => Err(IpcError::new("Error", format!("Unknown event {event}"))),
        }
    }
}

#[cfg(test)]
mod tests;
