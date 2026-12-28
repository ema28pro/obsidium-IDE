//! Textos en el idioma del editor. El catalogo es el del paquete de idioma: del ingles al traducido.

use crate::uri::Uri;
use crate::value::parse;
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static BUNDLE: RefCell<HashMap<String, String>> = RefCell::default();
}

/// Carga el catalogo de esa direccion `file:`. Si no se puede, los textos salen en ingles.
pub fn load(location: &str) {
    let Some(path) = Uri::parse(location).map(|uri| uri.fs_path()) else {
        return;
    };
    let Some(root) = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| parse(&text).value)
    else {
        return;
    };
    let bundle = root
        .get("contents")
        .and_then(|contents| contents.get("bundle"))
        .unwrap_or(root);
    let Some(bundle) = bundle.into_obj() else {
        return;
    };
    let texts = bundle
        .entries()
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_string(), value.into_str()?.to_string())));
    BUNDLE.with_borrow_mut(|all| *all = texts.collect());
}

pub fn t(message: &str) -> String {
    BUNDLE
        .with_borrow(|all| all.get(message).cloned())
        .unwrap_or_else(|| message.to_string())
}

/// Con `{0}`, `{1}`... cambiados por los argumentos.
pub fn tf(message: &str, args: &[&str]) -> String {
    let text = t(message);
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let arg = rest
            .find('}')
            .and_then(|close| Some((close, args.get(rest[1..close].parse::<usize>().ok()?)?)));
        match arg {
            Some((close, arg)) => {
                out.push_str(arg);
                rest = &rest[close + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}
