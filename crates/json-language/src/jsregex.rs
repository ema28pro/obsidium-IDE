//! Expresiones regulares de JavaScript, que son las que usan los esquemas.

use regress::Regex;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    static CACHE: RefCell<HashMap<String, Option<Rc<Regex>>>> = RefCell::default();
}

/// Con reglas de Unicode si se puede y, si no, con las antiguas. `None` si no es una expresion valida.
pub fn compile(pattern: &str, flags: &str) -> Option<Regex> {
    Regex::with_flags(pattern, format!("{flags}u").as_str())
        .or_else(|_| Regex::with_flags(pattern, flags))
        .ok()
}

/// La expresion de un esquema, que admite `(?i)` delante para no distinguir mayusculas.
pub fn schema_regex(pattern: &str) -> Option<Rc<Regex>> {
    if let Some(known) = CACHE.with_borrow(|cache| cache.get(pattern).cloned()) {
        return known;
    }
    let regex = match pattern.strip_prefix("(?i)") {
        Some(rest) => compile(rest, "i"),
        None => compile(pattern, ""),
    }
    .map(Rc::new);
    CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 2000 {
            cache.clear();
        }
        cache.insert(pattern.to_string(), regex.clone());
    });
    regex
}
