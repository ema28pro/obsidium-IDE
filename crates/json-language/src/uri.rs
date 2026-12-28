//! Direcciones como las trata VS Code: con que se compara una direccion y como se resuelve una relativa.

use std::fmt::Write;

#[derive(Clone, Debug, Default)]
pub struct Uri {
    pub scheme: String,
    pub authority: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// `decodeURIComponent`: `None` si hay un `%` mal puesto o no sale UTF-8.
pub fn decode_component(text: &str) -> Option<String> {
    if !text.contains('%') {
        return Some(text.to_string());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let digits = bytes
            .get(i + 1..i + 3)
            .filter(|digits| digits.iter().all(u8::is_ascii_hexdigit))?;
        out.push(u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?);
        i += 3;
    }
    String::from_utf8(out).ok()
}

/// El trozo tras `#`, tal cual si no se puede descodificar.
pub fn decode_fragment(text: &str) -> String {
    decode_component(text).unwrap_or_else(|| text.to_string())
}

/// Descodifica lo que se pueda y deja lo demas como estaba.
fn decode_gracefully(text: &str) -> String {
    let bytes = text.as_bytes();
    let is_escape = |at: usize| {
        bytes[at] == b'%'
            && bytes
                .get(at + 1..at + 3)
                .is_some_and(|two| two.iter().all(u8::is_ascii_alphanumeric))
    };
    let mut out = String::with_capacity(text.len());
    let (mut i, mut plain) = (0, 0);
    while i < bytes.len() {
        if !is_escape(i) {
            i += 1;
            continue;
        }
        out.push_str(&text[plain..i]);
        let mut end = i;
        while end < bytes.len() && is_escape(end) {
            end += 3;
        }
        while i < end {
            match decode_component(&text[i..end]) {
                Some(decoded) => {
                    out.push_str(&decoded);
                    i = end;
                }
                None => {
                    out.push_str(&text[i..i + 3]);
                    i += 3;
                }
            }
        }
        plain = end;
    }
    out.push_str(&text[plain..]);
    out
}

fn encode_minimal(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            _ => out.push(ch),
        }
    }
}

fn encode(out: &mut String, text: &str, plain: impl Fn(char) -> bool) {
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || plain(ch) {
            out.push(ch);
        } else {
            for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
}

/// `encodeURIComponent`.
pub fn encode_component(text: &str) -> String {
    let mut out = String::new();
    encode(&mut out, text, |ch| "-_.!~*'()".contains(ch));
    out
}

impl Uri {
    /// `None` si no es una direccion que VS Code acepte.
    pub fn parse(text: &str) -> Option<Uri> {
        let mut rest = text;
        let mut scheme = "";
        if let Some(end) = rest.find([':', '/', '?', '#']) {
            if end > 0 && rest.as_bytes()[end] == b':' {
                scheme = &rest[..end];
                rest = &rest[end + 1..];
            }
        }
        // El fragmento no pasa de un salto de linea.
        let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
        let fragment = fragment.split(['\n', '\r']).next().unwrap_or("");
        let (mut path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut authority = "";
        if let Some(after) = path.strip_prefix("//") {
            let end = after.find('/').unwrap_or(after.len());
            (authority, path) = after.split_at(end);
        }
        let mut uri = Uri {
            scheme: if scheme.is_empty() {
                "file".into()
            } else {
                scheme.into()
            },
            authority: decode_gracefully(authority),
            path: decode_gracefully(path),
            query: decode_gracefully(query),
            fragment: decode_gracefully(fragment),
        };
        uri.fix_path();
        let mut chars = uri.scheme.chars();
        let valid =
            chars.next().is_some_and(is_word) && chars.all(|ch| is_word(ch) || "+.-".contains(ch));
        let path_fits = if uri.authority.is_empty() {
            !uri.path.starts_with("//")
        } else {
            uri.path.is_empty() || uri.path.starts_with('/')
        };
        (valid && path_fits).then_some(uri)
    }

    fn fix_path(&mut self) {
        if matches!(self.scheme.as_str(), "https" | "http" | "file") && !self.path.starts_with('/')
        {
            self.path.insert(0, '/');
        }
    }

    /// Como texto. Con `skip_encoding` solo se escapan `#` y `?`, que es como se comparan.
    pub fn format(&self, skip_encoding: bool) -> String {
        let write = |out: &mut String, text: &str, is_path: bool, is_authority: bool| {
            if skip_encoding {
                encode_minimal(out, text);
            } else {
                encode(out, text, |ch| {
                    "-._~".contains(ch)
                        || (is_path && ch == '/')
                        || (is_authority && "[]:".contains(ch))
                });
            }
        };
        let mut out = format!("{}:", self.scheme);
        if !self.authority.is_empty() || self.scheme == "file" {
            out.push_str("//");
        }
        if !self.authority.is_empty() {
            let mut host = self.authority.as_str();
            if let Some((user, rest)) = host.split_once('@') {
                match user.rsplit_once(':') {
                    None => write(&mut out, user, false, false),
                    Some((name, password)) => {
                        write(&mut out, name, false, false);
                        out.push(':');
                        write(&mut out, password, false, true);
                    }
                }
                out.push('@');
                host = rest;
            }
            let host = host.to_lowercase();
            match host.rfind(':') {
                None => write(&mut out, &host, false, true),
                Some(port) => {
                    write(&mut out, &host[..port], false, true);
                    out.push_str(&host[port..]);
                }
            }
        }
        write(&mut out, &lower_drive(&self.path), true, false);
        if !self.query.is_empty() {
            out.push('?');
            write(&mut out, &self.query, false, false);
        }
        if !self.fragment.is_empty() {
            out.push('#');
            if skip_encoding {
                out.push_str(&self.fragment);
            } else {
                write(&mut out, &self.fragment, false, false);
            }
        }
        out
    }

    /// Ruta en el disco.
    pub fn fs_path(&self) -> String {
        let path = if !self.authority.is_empty() && self.path.len() > 1 && self.scheme == "file" {
            format!("//{}{}", self.authority, self.path)
        } else if has_drive(&self.path, 1) {
            lower_drive(&self.path)[1..].to_string()
        } else {
            self.path.clone()
        };
        if cfg!(windows) {
            path.replace('/', "\\")
        } else {
            path
        }
    }

    /// La direccion de `relative` vista desde esta carpeta.
    pub fn resolve_path(&self, relative: &str) -> String {
        let added = !self.path.starts_with('/');
        let full = if relative.starts_with('/') {
            relative.to_string()
        } else {
            format!("/{}/{relative}", self.path)
        };
        let mut parts: Vec<&str> = Vec::new();
        for part in full.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        let mut path = format!("/{}", parts.join("/"));
        if added && self.authority.is_empty() {
            path.remove(0);
        }
        let mut uri = Uri {
            path,
            ..self.clone()
        };
        uri.fix_path();
        uri.format(false)
    }
}

fn has_drive(path: &str, at: usize) -> bool {
    let bytes = path.as_bytes();
    bytes.len() > at + 1
        && bytes[at].is_ascii_alphabetic()
        && bytes[at + 1] == b':'
        && (at == 0 || bytes[0] == b'/')
}

fn lower_drive(path: &str) -> String {
    let mut path = path.to_string();
    for at in [1, 0] {
        if has_drive(&path, at) {
            path[at..=at].make_ascii_lowercase();
            break;
        }
    }
    path
}

/// Forma con la que se compara la direccion de un esquema.
pub fn normalize(id: &str) -> String {
    let id = match id.strip_prefix("http://json-schema.org/") {
        Some(rest) => format!("https://json-schema.org/{rest}"),
        None => id.to_string(),
    };
    Uri::parse(&id).map_or(id, |uri| uri.format(true))
}

/// Forma con la que se compara la direccion de un documento: sin consulta ni fragmento.
pub fn normalize_resource(resource: &str) -> String {
    match Uri::parse(resource) {
        Some(uri) => Uri {
            query: String::new(),
            fragment: String::new(),
            ..uri
        }
        .format(true),
        None => resource.to_string(),
    }
}

/// Para ensenar: la ruta si es un archivo.
pub fn display(url: &str) -> String {
    match Uri::parse(url) {
        Some(uri) if uri.scheme == "file" => uri.fs_path(),
        _ => url.to_string(),
    }
}

/// Empieza por `esquema:/`.
pub fn is_absolute(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once(':') else {
        return false;
    };
    scheme.starts_with(|ch: char| ch.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "+-.".contains(ch))
        && rest.starts_with('/')
}

/// Empieza por `esquema:`, como se exige a `$schema`.
pub fn has_scheme(uri: &str) -> bool {
    let Some((scheme, _)) = uri.split_once(':') else {
        return false;
    };
    scheme.starts_with(is_word) && scheme.chars().all(|ch| is_word(ch) || "+.-".contains(ch))
}

/// `relative` vista desde el documento `resource`.
pub fn resolve_relative(relative: &str, resource: &str) -> String {
    let base = &resource[..resource.rfind('/').map_or(0, |at| at + 1)];
    Uri::parse(base).map_or_else(|| relative.to_string(), |uri| uri.resolve_path(relative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formas_de_vs_code() {
        assert_eq!(
            normalize("http://json-schema.org/draft-07/schema#"),
            "https://json-schema.org/draft-07/schema"
        );
        assert_eq!(
            normalize("file:///C%3A/un%20sitio/a.json"),
            "file:///c:/un sitio/a.json"
        );
        assert_eq!(normalize("HTTPS://Ejemplo.ORG"), "HTTPS://ejemplo.org");
        assert_eq!(normalize("https://Ejemplo.org"), "https://ejemplo.org/");
        assert_eq!(
            normalize("vscode://schemas/settings"),
            "vscode://schemas/settings"
        );
        assert_eq!(
            resolve_relative("./otro.json", "file:///c%3A/x/a.json"),
            "file:///c%3A/x/otro.json"
        );
        assert_eq!(
            resolve_relative("../b.json", "https://a.org/x/y/z.json"),
            "https://a.org/x/b.json"
        );
        assert_eq!(
            Uri::parse("file:///c%3A/%ZZ/%C3%B1").unwrap().path,
            "/c:/%ZZ/ñ"
        );
    }
}
