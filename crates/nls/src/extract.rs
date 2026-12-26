//! Encuentra las llamadas a `localize` y `localize2` de un archivo de TypeScript.

use std::collections::HashSet;

use oxc_allocator::Allocator;
use oxc_ast::ast::{CallExpression, Expression, ImportDeclarationSpecifier, ObjectPropertyKind, Program, PropertyKey, Statement};
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

pub struct Extracted {
    pub code: String,
    /// Clave y texto, en el orden del archivo.
    pub texts: Vec<(String, String)>,
}

/// `None` si no hay nada que traducir.
pub fn extract(module: &str, source: &str) -> Result<Option<Extracted>, String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return Err(parsed.diagnostics.errors().map(ToString::to_string).collect::<Vec<_>>().join("; "));
    }
    let mut finder = Finder { module, ..Finder::default() };
    finder.read_imports(&parsed.program);
    if finder.functions.is_empty() && finder.namespaces.is_empty() {
        return Ok(None);
    }
    finder.visit_program(&parsed.program);
    if finder.edits.is_empty() {
        return Ok(None);
    }

    finder.edits.sort_unstable_by_key(|edit| edit.start);
    let mut code = String::with_capacity(source.len() + finder.edits.len() * 64);
    let mut copied = 0;
    for edit in &finder.edits {
        code.push_str(&source[copied..edit.start]);
        code.push_str(&edit.text);
        copied = edit.end;
    }
    code.push_str(&source[copied..]);
    Ok(Some(Extracted { code, texts: finder.texts }))
}

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

#[derive(Default)]
struct Finder<'s> {
    module: &'s str,
    /// Nombres con los que el archivo importa `localize` y `localize2`.
    functions: HashSet<String>,
    /// `nls` en `import * as nls`.
    namespaces: HashSet<String>,
    texts: Vec<(String, String)>,
    edits: Vec<Edit>,
}

fn is_localize(name: &str) -> bool {
    matches!(name, "localize" | "localize2")
}

impl Finder<'_> {
    fn read_imports(&mut self, program: &Program) {
        for statement in &program.body {
            let Statement::ImportDeclaration(import) = statement else { continue };
            let file = import.source.value.as_str().and_then(|path| path.rsplit('/').next());
            if !matches!(file, Some("nls" | "nls.js")) {
                continue;
            }
            for specifier in import.specifiers.iter().flatten() {
                match specifier {
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(all) => {
                        self.namespaces.insert(all.local.name.to_string());
                    }
                    ImportDeclarationSpecifier::ImportSpecifier(one) if is_localize(one.imported.name().as_str()) => {
                        self.functions.insert(one.local.name.to_string());
                    }
                    _ => {}
                }
            }
        }
    }

    fn calls_localize(&self, callee: &Expression) -> bool {
        match callee {
            Expression::Identifier(function) => self.functions.contains(function.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                is_localize(member.property.name.as_str())
                    && matches!(&member.object, Expression::Identifier(object) if self.namespaces.contains(object.name.as_str()))
            }
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.calls_localize(&call.callee) {
            if let [first, second, ..] = &call.arguments[..] {
                let key = first.as_expression().and_then(key_of).filter(|key| is_safe_key(key));
                if let (Some(key), Some(message)) = (key, second.as_expression().and_then(literal)) {
                    let span = first.span();
                    self.edits.push(Edit { start: span.start as usize, end: span.end as usize, text: format!("\"%%NLS:{}#{key}%%\"", self.module) });
                    self.texts.push((key, message));
                }
            }
        }
        walk::walk_call_expression(self, call);
    }
}

/// El valor de un texto fijo, aunque este partido con `+`.
fn literal(expression: &Expression) -> Option<String> {
    match expression {
        Expression::StringLiteral(text) => text.value.as_str().map(str::to_owned),
        Expression::TemplateLiteral(template) => template.single_quasi()?.as_str().map(str::to_owned),
        Expression::ParenthesizedExpression(inner) => literal(&inner.expression),
        Expression::BinaryExpression(sum) if sum.operator.as_str() == "+" => Some(literal(&sum.left)? + &literal(&sum.right)?),
        _ => None,
    }
}

/// La clave es un texto o `{ key: 'clave', comment: [...] }`.
fn key_of(expression: &Expression) -> Option<String> {
    let Expression::ObjectExpression(object) = expression else {
        return literal(expression);
    };
    object.properties.iter().find_map(|property| {
        let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
        let is_key = match &property.key {
            PropertyKey::StaticIdentifier(name) => name.name == "key",
            PropertyKey::StaticStringLiteral(name) => name.value == "key",
            _ => false,
        };
        is_key.then(|| literal(&property.value)).flatten()
    })
}

/// La clave viaja dentro de un marcador entre comillas.
fn is_safe_key(key: &str) -> bool {
    key.bytes().all(|byte| matches!(byte, b' '..=b'~') && !matches!(byte, b'%' | b'"' | b'\'' | b'`' | b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(source: &str) -> Vec<(String, String)> {
        extract("vs/m", source).unwrap().map(|found| found.texts).unwrap_or_default()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected.iter().map(|(key, message)| ((*key).to_owned(), (*message).to_owned())).collect()
    }

    #[test]
    fn cambia_solo_la_clave() {
        let source = "import { localize } from '../../nls.js';\nconst ñ = localize('a.b', \"Hola {0}\", localize('c', 'Ñu')); // localize('no', 'no')";
        let found = extract("vs/m", source).unwrap().unwrap();
        assert_eq!(found.code, source.replace("'a.b'", "\"%%NLS:vs/m#a.b%%\"").replace("'c'", "\"%%NLS:vs/m#c%%\""));
        assert_eq!(found.texts, pairs(&[("a.b", "Hola {0}"), ("c", "Ñu")]));
    }

    #[test]
    fn reconoce_las_formas_de_importar_y_de_escribir() {
        let source = r#"
            import * as nls from 'vs/nls';
            import { localize as t, localize2 } from './nls.js';
            nls.localize({ comment: ['x'], key: 'objeto' }, 'uno');
            nls.localize2({ 'key': 'comillas' }, `dos`);
            t('suma', 'tres ' + ('y ' + "medio"));
            localize2('escapes', 'l\u00ednea\n"');
        "#;
        assert_eq!(texts(source), pairs(&[("objeto", "uno"), ("comillas", "dos"), ("suma", "tres y medio"), ("escapes", "línea\n\"")]));
    }

    #[test]
    fn deja_lo_que_no_es_un_texto_fijo() {
        for source in [
            "import { localize } from 'vs/nls.js'; localize(clave, 'x'); localize('k', `a${b}`); localize('k'); localize('100%', 'x'); otro.localize('k', 'x');",
            "import { localize } from './otro.js'; localize('k', 'x');",
            "import { otra } from 'vs/nls.js'; localize('k', 'x');",
        ] {
            assert!(extract("vs/m", source).unwrap().is_none(), "{source}");
        }
    }

    #[test]
    fn un_archivo_roto_es_un_error() {
        assert!(extract("vs/m", "import { localize } from 'vs/nls.js'; localize('k', ").is_err());
    }
}
