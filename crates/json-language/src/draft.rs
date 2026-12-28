//! Versiones de JSON Schema y vocabularios: que palabras de un esquema cuentan.

use crate::uri::normalize;
use crate::value::Str;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Draft {
    V3,
    V4,
    V6,
    V7,
    V2019,
    V2020,
}

pub fn from_id(id: &str) -> Option<Draft> {
    Some(
        match normalize(id).strip_prefix("https://json-schema.org/")? {
            "draft-03/schema" => Draft::V3,
            "draft-04/schema" => Draft::V4,
            "draft-06/schema" => Draft::V6,
            "draft-07/schema" => Draft::V7,
            "draft/2019-09/schema" => Draft::V2019,
            "draft/2020-12/schema" => Draft::V2020,
            _ => return None,
        },
    )
}

/// Vocabularios que declara un metaesquema, y si son obligatorios.
pub type Vocabularies = Vec<(Str, bool)>;

const V2019: &str = "https://json-schema.org/draft/2019-09/vocab/";
const V2020: &str = "https://json-schema.org/draft/2020-12/vocab/";

/// Vocabularios que definen una palabra. Solo las que mira la validacion.
fn defined_by(keyword: &str) -> &'static [(&'static str, &'static str)] {
    match keyword {
        "prefixItems"
        | "items"
        | "contains"
        | "additionalProperties"
        | "properties"
        | "patternProperties"
        | "dependentSchemas"
        | "propertyNames"
        | "if"
        | "then"
        | "else"
        | "allOf"
        | "anyOf"
        | "oneOf"
        | "not" => &[(V2019, "applicator"), (V2020, "applicator")],
        "unevaluatedItems" | "unevaluatedProperties" => {
            &[(V2019, "applicator"), (V2020, "unevaluated")]
        }
        "type" | "enum" | "const" | "multipleOf" | "maximum" | "exclusiveMaximum" | "minimum"
        | "exclusiveMinimum" | "maxLength" | "minLength" | "pattern" | "maxItems" | "minItems"
        | "uniqueItems" | "maxContains" | "minContains" | "maxProperties" | "minProperties"
        | "required" | "dependentRequired" => &[(V2019, "validation"), (V2020, "validation")],
        "format" => &[
            (V2019, "format"),
            (V2020, "format-annotation"),
            (V2020, "format-assertion"),
        ],
        _ => &[],
    }
}

fn find(active: &Vocabularies, base: &str, name: &str) -> Option<bool> {
    active
        .iter()
        .find(|(uri, _)| uri.strip_prefix(base) == Some(name))
        .map(|(_, required)| *required)
}

pub fn is_enabled(keyword: &str, draft: Draft, active: Option<&Vocabularies>) -> bool {
    match keyword {
        // La sustituyeron `dependentRequired` y `dependentSchemas`.
        "dependencies" => return draft <= Draft::V7,
        "dependentRequired"
        | "dependentSchemas"
        | "unevaluatedProperties"
        | "unevaluatedItems"
        | "minContains"
        | "maxContains"
            if draft < Draft::V2019 =>
        {
            return false;
        }
        _ => {}
    }
    match active {
        Some(active) if draft >= Draft::V2019 => defined_by(keyword)
            .iter()
            .any(|(base, name)| find(active, base, name).is_some()),
        _ => true,
    }
}

/// Si `format` da errores o solo informa. Desde 2019-09, si no se dice nada, solo informa.
pub fn asserts_format(active: Option<&Vocabularies>, declared: Option<Draft>) -> bool {
    match active.filter(|active| !active.is_empty()) {
        Some(active) => {
            find(active, V2020, "format-assertion").is_some()
                || find(active, V2019, "format").unwrap_or(false)
        }
        None => declared.is_none_or(|draft| draft < Draft::V2019),
    }
}
