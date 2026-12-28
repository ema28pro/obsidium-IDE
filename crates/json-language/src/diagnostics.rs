//! Errores y avisos de un documento: los del texto, los del esquema y los de no poder cargarlo.

use crate::ast::{Code, Document};
use crate::l10n::t;
use crate::schema::{Resolved, SchemaError};
use crate::text::{Position, Range, Text};
use crate::validate::problems;
use crate::value::{Obj, Val};
use std::collections::HashSet;

/// Gravedad de cada tipo de problema; `None` si no hay que avisar.
#[derive(Clone, Copy)]
pub struct Severities {
    pub comments: Option<u8>,
    pub trailing_commas: Option<u8>,
    pub validation: Option<u8>,
    pub request: Option<u8>,
}

struct Report {
    items: Vec<Val>,
    /// Donde empieza cada aviso y que dice, para no repetirlo.
    seen: HashSet<(Position, String)>,
}

impl Report {
    fn add(
        &mut self,
        range: Range,
        message: &str,
        severity: u8,
        code: Option<i64>,
        source: Option<&str>,
    ) -> Option<&Obj> {
        if !self.seen.insert((range.start, message.to_string())) {
            return None;
        }
        let item = Obj::from([
            ("range", range.json()),
            ("message", Val::from(message)),
            ("severity", Val::from(usize::from(severity))),
        ]);
        item.set_some("code", code.map(|code| Val::Num(code as f64)));
        item.set_some("source", source.map(Val::from));
        self.items.push(Val::Obj(item));
        self.items.last()?.as_obj().map(|item| &**item)
    }
}

/// Si el esquema dice que se admiten comentarios o comas al final. Vale lo primero que diga algo.
fn allows(schema: &Obj, keys: &[&str], depth: usize) -> Option<bool> {
    let own = keys.iter().find_map(|key| schema.bool(key));
    own.or_else(|| {
        let parts = schema.arr("allOf").filter(|_| depth < 100)?;
        parts
            .iter()
            .find_map(|part| allows(part.as_obj()?, keys, depth + 1))
    })
}

/// Donde se avisa de un problema con el propio esquema: en `$schema` o al principio.
fn schema_range(text: &Text, doc: &Document) -> Option<Range> {
    let root = doc.root?;
    let start = doc.node(root).start;
    let first = doc
        .properties(root)
        .next()
        .filter(|(_, key, _)| doc.text(*key) == "$schema");
    Some(match first {
        Some((property, _, value)) => {
            let node = doc.node(value.unwrap_or(property));
            text.range(node.start, node.end)
        }
        None => text.range(start, start + 1),
    })
}

fn related(error: &SchemaError) -> Option<Val> {
    let location = Val::from([
        ("uri", Val::from(error.url.as_deref()?)),
        ("range", Range::default().json()),
    ]);
    Some(Val::from(vec![Val::from([
        ("location", location),
        ("message", Val::from(error.message.as_str())),
    ])]))
}

pub fn diagnose(
    text: &Text,
    language: &str,
    doc: &Document,
    schema: Option<&Resolved>,
    mut severities: Severities,
) -> Val {
    let mut report = Report {
        items: Vec::new(),
        seen: HashSet::new(),
    };
    if let Some(schema) = schema {
        if let Some(error) = schema.errors.first() {
            if let (Some(range), Some(severity)) = (schema_range(text, doc), severities.request) {
                if let Some(item) = report.add(
                    range,
                    &error.message,
                    severity,
                    Some(error.code),
                    Some("json"),
                ) {
                    item.set_some("relatedInformation", related(error));
                }
            }
        } else if let Some(severity) = severities.validation {
            for problem in problems(doc, schema) {
                let range = text.range(problem.start, problem.end);
                let severity = problem.severity.unwrap_or(severity);
                report.add(
                    range,
                    &problem.message,
                    severity,
                    problem.code.map(|code| code as i64),
                    None,
                );
            }
        }
        if allows(&schema.schema, &["allowComments"], 0) == Some(true) {
            severities.comments = None;
        }
        if allows(
            &schema.schema,
            &["allowTrailingCommas", "allowsTrailingCommas"],
            0,
        ) == Some(true)
        {
            severities.trailing_commas = None;
        }
    }
    for error in &doc.errors {
        let severity = match error.code {
            Code::TrailingComma => severities.trailing_commas,
            _ => Some(error.severity),
        };
        if let Some(severity) = severity {
            report.add(
                error.range,
                &error.message,
                severity,
                Some(error.code as i64),
                Some(language),
            );
        }
    }
    if let Some(severity) = severities.comments {
        let message = t("Comments are not permitted in JSON.");
        for &range in &doc.comments {
            report.add(
                range,
                &message,
                severity,
                Some(Code::CommentNotPermitted as i64),
                None,
            );
        }
    }
    Val::from(report.items)
}
