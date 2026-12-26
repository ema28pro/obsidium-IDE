//! Paginas y recursos por HTTP.

use super::*;

pub(super) fn encode_component(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub(super) fn html_attribute(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Comparacion que no revela por tiempo cuantos caracteres coinciden.
pub(super) fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Shared {
    /// Devuelve `false` cuando conviene cerrar la conexion TCP tras responder.
    pub(super) fn page(&self, request: &Request, main_host: bool, out: &mut TcpStream) -> io::Result<bool> {
        if request.method == "POST" {
            return self.post(request, main_host, out);
        }
        if !matches!(request.method.as_str(), "GET" | "DELETE") {
            http::respond(out, "405 Method Not Allowed", &[], b"")?;
            return Ok(true);
        }
        if request.method == "GET" {
            if let Some(rest) = request.path.strip_prefix("/static/") {
                match http::safe_join(&self.workbench_dir, rest) {
                    Some(path) => http::respond_file(out, &request, &path, &[("Cache-Control", "no-cache"), ("Access-Control-Allow-Origin", "*")]),
                    None => http::respond(out, "400 Bad Request", &[], b""),
                }?;
                return Ok(true);
            }
        }
        if !main_host || !self.authorized(request) {
            http::respond(out, "403 Forbidden", &[], b"Falta el token de Obsidium")?;
            return Ok(true);
        }
        if request.method == "DELETE" {
            if request.path == "/importar" {
                importar::RegistroWindows.borrar();
                http::respond(out, "204 No Content", &[("Cache-Control", "no-store")], b"")?;
            } else {
                http::respond(out, "405 Method Not Allowed", &[], b"")?;
            }
            return Ok(true);
        }
        match request.path.as_str() {
            "/" => {
                let cookie = format!("{}={}; HttpOnly; SameSite=Strict; Path=/", self.cookie_name(), self.token);
                // `workbench.ts` lee esta cookie desde JS para saber donde pedir la clave.
                let secret_path = format!("{SECRET_KEY_PATH_COOKIE}={SECRET_KEY_PATH}; SameSite=Strict; Path=/");
                let headers = [
                    ("Content-Type", "text/html; charset=utf-8"),
                    ("Cache-Control", "no-store"),
                    ("Set-Cookie", cookie.as_str()),
                    ("Set-Cookie", secret_path.as_str()),
                    ("X-Frame-Options", "SAMEORIGIN"),
                ];
                http::respond(out, "200 OK", &headers, self.html_with(&self.nls_tag(request)).as_bytes())?;
            }
            // Textos del idioma elegido: el script que apunta `html_with`, validado por el ETag.
            "/nls.js" => {
                let language = request.param("l").unwrap_or_default();
                let etag = self.nls.version(language).map(|(_, tag)| format!("\"{tag}\"")).unwrap_or_default();
                let mut headers = vec![("Cache-Control", "no-cache"), ("ETag", etag.as_str())];
                if !etag.is_empty() && request.header("if-none-match") == Some(etag.as_str()) {
                    http::respond(out, "304 Not Modified", &headers, b"")?;
                } else {
                    let Some(script) = self.nls.script(language) else {
                        http::respond(out, "404 Not Found", &[], b"")?;
                        return Ok(true);
                    };
                    headers.push(("Content-Type", "text/javascript"));
                    http::respond(out, "200 OK", &headers, script.body.as_bytes())?;
                }
            }
            // Prefijo `calidad-commit` del producto, ver `getServerRootPath`.
            "/vscode-remote-resource" | "/oss-dev/vscode-remote-resource" => {
                let path = request.param("path").unwrap_or("");
                let native = if cfg!(windows) { path.trim_start_matches('/') } else { path };
                let path = PathBuf::from(native);
                if !path.is_absolute() {
                    http::respond(out, "400 Bad Request", &[], b"")?;
                    return Ok(true);
                }
                http::respond_file(out, &request, &path, &[("Cache-Control", "no-cache")])?;
            }
            "/importar" => {
                let body = importar::estado_sistema(&importar::RegistroWindows).to_string();
                http::respond(
                    out,
                    "200 OK",
                    &[("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")],
                    body.as_bytes(),
                )?;
            }
            SECRET_KEY_PATH => {
                http::respond(out, "405 Method Not Allowed", &[], b"")?;
            }
            _ => {
                if let Some(id) = request.path.strip_prefix("/importar/") {
                    match importar::leer_editor_sistema(id) {
                        Some(data) => {
                            let body = data.to_string();
                            http::respond(
                                out,
                                "200 OK",
                                &[("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")],
                                body.as_bytes(),
                            )?;
                        }
                        None => http::respond(out, "404 Not Found", &[], b"")?,
                    }
                } else {
                    http::respond(out, "404 Not Found", &[], b"")?;
                }
            }
        }
        Ok(true)
    }

    fn post(&self, request: &Request, main_host: bool, out: &mut TcpStream) -> io::Result<bool> {
        let has_body = request.header("transfer-encoding").is_some()
            || request.header("content-length").is_some_and(|v| v.trim() != "0");
        if has_body {
            http::respond(out, "400 Bad Request", &[("Connection", "close")], b"")?;
            return Ok(false);
        }
        let import = request.path.strip_prefix("/importar/");
        if request.path != SECRET_KEY_PATH && import.is_none() {
            http::respond(out, "405 Method Not Allowed", &[], b"")?;
            return Ok(true);
        }
        let expected_origin = format!("http://{}", self.authority());
        let origin_ok = request.header("origin") == Some(expected_origin.as_str());
        let fetch_site_bad = request
            .header("sec-fetch-site")
            .is_some_and(|s| s == "cross-site" || s == "same-site");
        if !main_host || !origin_ok || fetch_site_bad || !self.authorized(request) {
            http::respond(out, "403 Forbidden", &[("Connection", "close")], b"Origen o token no permitido")?;
            return Ok(false);
        }
        if let Some(id) = import {
            let copied = importar::Destino::new(&self.data_dir.join("User"), |name| request.param(name))
                .and_then(|to| importar::copiar_ajustes_sistema(id, &to));
            match copied {
                Some(Ok(copied)) => {
                    let headers = [("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store")];
                    http::respond(out, "200 OK", &headers, json!({ "copiados": copied }).to_string().as_bytes())?;
                }
                Some(Err(error)) => {
                    eprintln!("[workbench] no se pudieron copiar los ajustes de {id}: {error}");
                    http::respond(out, "500 Internal Server Error", &[], b"")?;
                }
                None => http::respond(out, "404 Not Found", &[], b"")?,
            }
            return Ok(true);
        }
        let headers = [
            ("Content-Type", "application/octet-stream"),
            ("Cache-Control", "no-store"),
        ];
        http::respond(out, "200 OK", &headers, self.secret_key.as_bytes())?;
        Ok(true)
    }

    /// Etiqueta `<script>` del idioma de la cookie si hay un paquete instalado; vacia (ingles) en cualquier otro caso.
    pub(super) fn nls_tag(&self, request: &Request) -> String {
        let Some((language, tag)) = request.cookie(nls::COOKIE).and_then(|raw| self.nls.version(raw)) else { return String::new() };
        format!("<script src=\"/nls.js?l={language}&v={tag}\"></script>\n")
    }

    #[cfg(test)]
    pub(super) fn html(&self) -> String {
        self.html_with("")
    }

    pub(super) fn html_with(&self, nls: &str) -> String {
        let authority = self.authority();
        let has_copilot = self.workbench_dir.join("extensions/copilot/package.json").is_file();
        let mut config = json!({
            "remoteAuthority": authority,
            "connectionToken": self.token,
            "serverBasePath": "/",
            "callbackRoute": "/callback",
            "webviewEndpoint": format!("http://{{{{uuid}}}}.localhost:{}/static/out/vs/workbench/contrib/webview/browser/pre/", self.port),
            "enableWorkspaceTrust": self.enable_workspace_trust,
            "windowIndicator": { "label": "Obsidium", "tooltip": "Obsidium" },
            "configurationDefaults": {
                "telemetry.telemetryLevel": "off",
                "workbench.enableExperiments": false,
                "extensions.autoCheckUpdates": false,
                "workbench.startupEditor": "none",
                "window.menuBarVisibility": "classic",
                // Sin el segundo proceso de TypeScript, solo para la sintaxis mientras carga el proyecto: unos 220 MB.
                "typescript.tsserver.useSyntaxServer": "never",
                "js/ts.tsserver.useSyntaxServer": "never"
            },
        });
        if !has_copilot {
            config["productConfiguration"] = json!({
                "defaultChatAgent": null,
                "builtInExtensionsEnabledWithAutoUpdates": []
            });
        }
        format!(
            r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, minimum-scale=1.0, user-scalable=no">
<meta id="vscode-workbench-web-configuration" data-settings="{config}">
<link rel="stylesheet" href="/static/out/vs/code/browser/workbench/workbench.css">
<title>Obsidium</title>
</head>
<body aria-label="">
<script>performance.mark('code/didStartRenderer'); globalThis._VSCODE_FILE_ROOT = location.origin + '/static/out/';</script>
{nls}<script type="module" src="/static/out/vs/code/browser/workbench/workbench.js"></script>
</body>
</html>
"#,
            config = html_attribute(&config.to_string())
        )
    }
}
