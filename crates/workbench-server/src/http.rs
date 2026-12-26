//! Peticiones HTTP/1.1 minimas para servir el workbench en 127.0.0.1.

use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
}

impl Request {
    /// `None` si el cliente cerro la conexion.
    pub fn read(input: &mut impl BufRead) -> io::Result<Option<Self>> {
        let mut head = input.by_ref().take(64 * 1024);
        let mut line = String::new();
        if head.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "peticion HTTP invalida");
        let mut parts = line.split_whitespace();
        let method = parts.next().ok_or_else(bad)?.to_owned();
        let target = parts.next().ok_or_else(bad)?.to_owned();
        let mut headers = Vec::new();
        loop {
            line.clear();
            if head.read_line(&mut line)? == 0 {
                return Err(bad());
            }
            let text = line.trim_end();
            if text.is_empty() {
                break;
            }
            let (name, value) = text.split_once(':').ok_or_else(bad)?;
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let query = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (decode(&key.replace('+', " ")), decode(&value.replace('+', " ")))
            })
            .collect();
        Ok(Some(Self { method, path: decode(path), query, headers }))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .filter(|pair| pair.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Une una ruta de URL a `root` sin dejar salir de ella.
pub fn safe_join(root: &Path, url_path: &str) -> Option<PathBuf> {
    if url_path.contains(['\\', ':', '\0']) {
        return None;
    }
    let relative = Path::new(url_path.trim_start_matches('/'));
    relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then(|| root.join(relative))
}

pub fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "html" => "text/html; charset=utf-8",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "ttf" => "font/ttf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "mp3" => "audio/mpeg",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn respond(out: &mut impl Write, status: &str, headers: &[(&str, &str)], body: &[u8]) -> io::Result<()> {
    respond_head(out, status, headers, body.len() as u64)?;
    out.write_all(body)
}

fn respond_head(out: &mut impl Write, status: &str, headers: &[(&str, &str)], len: u64) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {len}\r\nX-Content-Type-Options: nosniff\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    out.write_all(head.as_bytes())
}

/// Tamano y fecha: cambia al actualizar la aplicacion y evita releer los 27 MB del workbench.
fn etag(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("\"{:x}-{:x}\"", meta.len(), modified.as_nanos()))
}

pub fn respond_file(out: &mut impl Write, request: &Request, path: &Path, headers: &[(&str, &str)]) -> io::Result<()> {
    // Antes de leer: si el archivo cambia entre medias, la siguiente peticion lo detecta.
    let etag = etag(path);
    let mut all = Vec::from(headers);
    if let Some(etag) = &etag {
        all.push(("ETag", etag));
        if request.header("if-none-match") == Some(etag) {
            return respond(out, "304 Not Modified", &all, b"");
        }
    }
    let opened = File::open(path).and_then(|file| file.metadata().map(|meta| (file, meta)));
    let Some((mut file, meta)) = opened.ok().filter(|(_, meta)| meta.is_file()) else {
        return respond(out, "404 Not Found", &[], b"No encontrado");
    };
    all.push(("Content-Type", mime(path)));
    respond_head(out, "200 OK", &all, meta.len())?;
    // Por trozos: el workbench entero son 27 MB, y no hace falta tenerlos en memoria.
    let mut buffer = vec![0; meta.len().min(256 * 1024) as usize];
    let mut left = meta.len();
    while left > 0 {
        let chunk = left.min(buffer.len() as u64) as usize;
        // Si el archivo encoge entre medias falla y se corta la conexion, para no dar por bueno un archivo a medias.
        file.read_exact(&mut buffer[..chunk])?;
        out.write_all(&buffer[..chunk])?;
        left -= chunk as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_sale_de_la_raiz() {
        let root = Path::new("raiz");
        assert_eq!(safe_join(root, "/a/b.js"), Some(root.join("a/b.js")));
        for bad in ["/../x", "/a/../../x", "/c:/x", "/a\\..\\x", "/a\0"] {
            assert_eq!(safe_join(root, bad), None, "{bad}");
        }
    }

    #[test]
    fn archivo_sin_cambios_responde_304() {
        let path = std::env::temp_dir().join(format!("obsidium-etag-{}.js", std::process::id()));
        std::fs::write(&path, "uno").unwrap();
        let get = |tag: &str| {
            let raw = format!("GET /a.js HTTP/1.1\r\nIf-None-Match: {tag}\r\n\r\n");
            let request = Request::read(&mut raw.as_bytes()).unwrap().unwrap();
            let mut out = Vec::new();
            respond_file(&mut out, &request, &path, &[]).unwrap();
            String::from_utf8(out).unwrap()
        };
        let first = get("\"otra\"");
        assert!(first.starts_with("HTTP/1.1 200") && first.ends_with("uno"), "{first}");
        let tag = first.lines().find_map(|line| line.strip_prefix("ETag: ")).unwrap().to_owned();
        let second = get(&tag);
        assert!(second.starts_with("HTTP/1.1 304") && second.ends_with("\r\n\r\n"), "{second}");
        std::fs::write(&path, "distinto").unwrap();
        assert!(get(&tag).ends_with("distinto"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn archivo_mayor_que_el_trozo_llega_entero() {
        let path = std::env::temp_dir().join(format!("obsidium-trozos-{}.js", std::process::id()));
        let body: Vec<u8> = (0..600_001u32).map(|n| b'a' + (n % 23) as u8).collect();
        std::fs::write(&path, &body).unwrap();
        let request = Request::read(&mut &b"GET /a.js HTTP/1.1\r\n\r\n"[..]).unwrap().unwrap();
        let mut out = Vec::new();
        respond_file(&mut out, &request, &path, &[]).unwrap();
        assert!(String::from_utf8_lossy(&out[..200]).contains("Content-Length: 600001\r\n"));
        assert!(out.ends_with(&body) && out[..out.len() - body.len()].ends_with(b"\r\n\r\n"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn peticion() {
        let raw = b"GET /a%20b?folder=%2Fc%3A%2Fx&tkn=1 HTTP/1.1\r\nHost: h\r\nCookie: a=1; b=2\r\n\r\n";
        let request = Request::read(&mut &raw[..]).unwrap().unwrap();
        assert_eq!(request.path, "/a b");
        assert_eq!(request.param("folder"), Some("/c:/x"));
        assert_eq!(request.cookie("b"), Some("2"));
        assert_eq!(decode("100%"), "100%");
    }
}
