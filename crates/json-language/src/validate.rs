//! Comprueba un documento contra un esquema y, de paso, apunta que esquema toca a cada nodo: de ahi
//! salen las sugerencias y la ayuda al pasar el raton.

use crate::ast::{Code, Document, Kind, NodeId, WARNING};
use crate::draft::{self, Draft, Vocabularies};
use crate::jsregex::{compile, schema_regex};
use crate::l10n::{t, tf};
use crate::schema::Resolved;
use crate::value::{equals, join, number_text, Obj, Str, Val};
use std::collections::HashSet;
use std::rc::Rc;

pub struct Problem {
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub code: Option<Code>,
    /// Si no lleva, la que digan los ajustes.
    pub severity: Option<u8>,
}

#[derive(Clone)]
pub struct Match {
    pub node: NodeId,
    pub schema: Rc<Obj>,
    pub inverted: bool,
}

/// Una propiedad o la posicion de un elemento.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Member {
    Name(Str),
    Index(usize),
}

#[derive(Default)]
struct Outcome {
    problems: Vec<Problem>,
    property_matches: usize,
    property_value_matches: usize,
    primary_value_matches: usize,
    processed: HashSet<Member>,
    enum_match: bool,
    enum_values: Option<Rc<Vec<Val>>>,
}

impl Outcome {
    /// Un aviso de obsoleto no cuenta como fallo: si contara, ganaria la alternativa que no encaja.
    fn has_problems(&self) -> bool {
        self.problems
            .iter()
            .any(|problem| problem.code != Some(Code::Deprecated))
    }

    fn merge(&mut self, other: Outcome) {
        self.problems.extend(other.problems);
        self.property_matches += other.property_matches;
        self.property_value_matches += other.property_value_matches;
        self.processed.extend(other.processed);
    }

    fn merge_property(&mut self, other: Outcome) -> HashSet<Member> {
        self.property_matches += 1;
        if other.enum_match || (!other.has_problems() && other.property_matches > 0) {
            self.property_value_matches += 1;
        }
        if other.enum_match && other.enum_values.is_some_and(|values| values.len() == 1) {
            self.primary_value_matches += 1;
        }
        self.problems.extend(other.problems);
        other.processed
    }

    fn accept_member(&mut self) {
        self.property_matches += 1;
        self.property_value_matches += 1;
    }

    /// Junta los valores admitidos por dos alternativas igual de malas.
    fn merge_enum_values(&mut self, other: &Outcome) {
        if self.enum_match || other.enum_match {
            return;
        }
        if let (Some(mine), Some(theirs)) = (&self.enum_values, &other.enum_values) {
            self.enum_values = Some(Rc::new(mine.iter().chain(theirs.iter()).cloned().collect()));
        }
    }

    fn update_enum_messages(&mut self) {
        let Some(values) = self.enum_values.as_ref().filter(|_| !self.enum_match) else {
            return;
        };
        let message = enum_message(values);
        for problem in self
            .problems
            .iter_mut()
            .filter(|problem| problem.code == Some(Code::EnumValueMismatch))
        {
            problem.message.clone_from(&message);
        }
    }

    fn rank(&self) -> (bool, bool, usize, usize, usize) {
        let matches = (
            self.primary_value_matches,
            self.property_value_matches,
            self.property_matches,
        );
        (
            !self.has_problems(),
            self.enum_match,
            matches.0,
            matches.1,
            matches.2,
        )
    }
}

fn enum_message(values: &[Val]) -> String {
    let values: Vec<String> = values.iter().map(Val::json).collect();
    tf(
        "Value is not accepted. Valid values: {0}.",
        &[&values.join(", ")],
    )
}

/// Donde se apuntan los esquemas de cada nodo, si a alguien le interesan.
struct Collector {
    on: bool,
    focus: Option<usize>,
    exclude: Option<NodeId>,
    matches: Vec<Match>,
}

impl Collector {
    fn off() -> Self {
        Collector {
            on: false,
            focus: None,
            exclude: None,
            matches: Vec::new(),
        }
    }

    fn sub(&self) -> Self {
        Collector {
            on: self.on,
            focus: None,
            exclude: self.exclude,
            matches: Vec::new(),
        }
    }

    fn merge(&mut self, other: Collector) {
        self.matches.extend(other.matches);
    }
}

#[derive(Clone, Copy)]
struct Context<'a> {
    draft: Draft,
    declared: Option<Draft>,
    vocabularies: Option<&'a Vocabularies>,
}

impl Context<'_> {
    fn enabled(&self, keyword: &str) -> bool {
        draft::is_enabled(keyword, self.draft, self.vocabularies)
    }
}

/// Esquema de un valor: `true` lo admite todo y `false`, nada.
pub fn as_schema(value: &Val) -> Option<Rc<Obj>> {
    match value {
        Val::Bool(true) => Some(Obj::new()),
        Val::Bool(false) => Some(Obj::from([("not", Val::Obj(Obj::new()))])),
        Val::Obj(schema) => Some(schema.clone()),
        _ => None,
    }
}

fn sub_schema(schema: &Obj, keyword: &str) -> Option<Rc<Obj>> {
    as_schema(&schema.get(keyword)?)
}

fn declared_draft(schema: &Obj) -> Option<Draft> {
    draft::from_id(&schema.str("$schema")?)
}

/// Tope de profundidad, para que un esquema que se llama a si mismo sin fin no agote la pila.
const MAX_DEPTH: usize = 4000;

struct Validator<'a> {
    doc: &'a Document,
    stack: Vec<Rc<Obj>>,
    roots: Vec<Rc<Obj>>,
}

fn run(doc: &Document, schema: &Resolved, collector: &mut Collector) -> Outcome {
    let mut outcome = Outcome::default();
    if let Some(root) = doc.root {
        let declared = declared_draft(&schema.schema);
        let context = Context {
            draft: declared.unwrap_or(Draft::V2020),
            declared,
            vocabularies: schema.vocabularies.as_deref(),
        };
        let mut validator = Validator {
            doc,
            stack: Vec::new(),
            roots: vec![schema.schema.clone()],
        };
        validator.validate(root, &schema.schema, &mut outcome, collector, context);
    }
    outcome
}

pub fn problems(doc: &Document, schema: &Resolved) -> Vec<Problem> {
    run(doc, schema, &mut Collector::off()).problems
}

/// Esquemas de cada nodo; con `focus`, solo de los que estan en ese sitio.
pub fn matching(
    doc: &Document,
    schema: &Resolved,
    focus: Option<usize>,
    exclude: Option<NodeId>,
) -> Vec<Match> {
    let mut collector = Collector {
        on: true,
        focus,
        exclude,
        matches: Vec::new(),
    };
    run(doc, schema, &mut collector);
    collector.matches
}

fn is_resource_root(schema: &Obj) -> bool {
    schema.truthy("$id").is_some()
        || schema.truthy("id").is_some()
        || schema.original_id().is_some()
}

impl<'a> Validator<'a> {
    fn problem(&self, out: &mut Outcome, node: NodeId, message: String) {
        let node = self.doc.node(node);
        out.problems.push(Problem {
            start: node.start,
            end: node.end,
            message,
            code: None,
            severity: None,
        });
    }

    /// Con el mensaje del esquema, si trae uno.
    fn custom(
        &self,
        out: &mut Outcome,
        node: NodeId,
        schema: &Obj,
        keys: &[&str],
        message: impl FnOnce() -> String,
    ) {
        let custom = keys
            .iter()
            .find_map(|key| schema.truthy(key))
            .map(|text| text.display());
        self.problem(out, node, custom.unwrap_or_else(message));
    }

    fn fresh(
        &mut self,
        node: NodeId,
        schema: &Rc<Obj>,
        collector: &mut Collector,
        context: Context<'a>,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        self.validate(node, schema, &mut outcome, collector, context);
        outcome
    }

    fn validate(
        &mut self,
        node: NodeId,
        schema: &Rc<Obj>,
        out: &mut Outcome,
        collector: &mut Collector,
        mut context: Context<'a>,
    ) {
        let excluded = collector.on
            && (collector.exclude == Some(node)
                || collector
                    .focus
                    .is_some_and(|at| !self.doc.contains(node, at, false)));
        if excluded || self.stack.len() >= MAX_DEPTH {
            return;
        }
        if let Kind::Property { value, .. } = self.doc.node(node).kind {
            if let Some(value) = value {
                self.validate(value, schema, out, collector, context);
            }
            return;
        }
        // Un esquema al que se llego por referencia puede ser de otra version.
        if !self.stack.is_empty() {
            if let Some(draft) = declared_draft(schema) {
                context = Context {
                    draft,
                    declared: Some(draft),
                    vocabularies: None,
                };
            }
        }
        if schema.truthy("$recursiveRef").is_some() {
            let is_anchor = |schema: &&Rc<Obj>| schema.bool("$recursiveAnchor") == Some(true);
            let current = self
                .stack
                .iter()
                .rev()
                .find(|schema| is_resource_root(schema));
            let target = match current {
                Some(root) if is_anchor(&root) => self.stack.iter().find(is_anchor).cloned(),
                Some(root) => Some(root.clone()),
                None => self.roots.first().cloned(),
            };
            if let Some(target) = target.filter(|target| !Rc::ptr_eq(target, schema)) {
                self.validate(node, &target, out, collector, context);
            }
        }
        let is_new_root =
            is_resource_root(schema) && !self.roots.iter().any(|root| Rc::ptr_eq(root, schema));
        if is_new_root {
            self.roots.push(schema.clone());
        }
        self.stack.push(schema.clone());
        if let Some(target) = self
            .dynamic_target(schema)
            .filter(|target| !Rc::ptr_eq(target, schema))
        {
            self.validate(node, &target, out, collector, context);
        }

        self.any_node(node, schema, out, collector, context);
        let doc = self.doc;
        match &doc.node(node).kind {
            Kind::Object(_) => self.object(node, schema, out, collector, context),
            Kind::Array(items) => self.array(node, items, schema, out, collector, context),
            Kind::Str(text) => self.string(node, text, schema, out, context),
            Kind::Number { value, .. } => self.number(node, *value, schema, out, context),
            _ => {}
        }
        if collector.on {
            collector.matches.push(Match {
                node,
                schema: schema.clone(),
                inverted: false,
            });
        }
        self.stack.pop();
        if is_new_root {
            self.roots.pop();
        }
    }

    /// A donde lleva `$dynamicRef`: al ancla con ese nombre mas exterior de las que estan a la vista.
    fn dynamic_target(&self, schema: &Obj) -> Option<Rc<Obj>> {
        let info = schema.dynamic_ref()?;
        let target = info.target.borrow().clone()?;
        let Some(name) = info.name.borrow().clone() else {
            return Some(target);
        };
        if target.str("$dynamicAnchor").as_deref() != Some(&*name) {
            return Some(target);
        }
        let outermost = self
            .roots
            .iter()
            .find_map(|root| root.anchors()?.dynamic.borrow().get(&name).cloned());
        Some(outermost.unwrap_or(target))
    }

    fn matches_type(&self, node: NodeId, wanted: &Val, context: Context<'a>) -> bool {
        let Some(wanted) = wanted.as_str() else {
            return false;
        };
        match &self.doc.node(node).kind {
            Kind::Null => wanted == "null",
            Kind::Bool(_) => wanted == "boolean",
            Kind::Str(_) => wanted == "string",
            Kind::Array(_) => wanted == "array",
            Kind::Object(_) => wanted == "object",
            Kind::Property { .. } => false,
            Kind::Number { value, integer } => {
                wanted == "number"
                    || (wanted == "integer"
                        && (*integer || (context.draft >= Draft::V6 && value.fract() == 0.0)))
            }
        }
    }

    fn any_node(
        &mut self,
        node: NodeId,
        schema: &Rc<Obj>,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        match schema.truthy("type").filter(|_| context.enabled("type")) {
            Some(Val::Arr(types))
                if !types
                    .iter()
                    .any(|wanted| self.matches_type(node, wanted, context)) =>
            {
                self.custom(out, node, schema, &["errorMessage"], || {
                    tf(
                        "Incorrect type. Expected one of {0}.",
                        &[&join(&types, ", ")],
                    )
                });
            }
            Some(Val::Arr(_)) | None => {}
            Some(wanted) if self.matches_type(node, &wanted, context) => {}
            Some(wanted) => self.custom(out, node, schema, &["errorMessage"], || {
                tf("Incorrect type. Expected \"{0}\".", &[&wanted.display()])
            }),
        }
        if let Some(all) = schema.arr("allOf").filter(|_| context.enabled("allOf")) {
            for sub in all.iter().filter_map(as_schema) {
                self.branch(node, &sub, out, collector, context);
            }
        }
        if let Some(not) = sub_schema(schema, "not").filter(|_| context.enabled("not")) {
            let mut sub = collector.sub();
            if !self.fresh(node, &not, &mut sub, context).has_problems() {
                self.custom(out, node, schema, &["errorMessage"], || {
                    t("Matches a schema that is not allowed.")
                });
            }
            for found in &mut sub.matches {
                found.inverted = !found.inverted;
            }
            collector.merge(sub);
        }
        for (keyword, only_one) in [("anyOf", false), ("oneOf", true)] {
            if let Some(alternatives) = schema.arr(keyword).filter(|_| context.enabled(keyword)) {
                self.alternatives(node, &alternatives, only_one, out, collector, context);
            }
        }
        if let Some(condition) = sub_schema(schema, "if").filter(|_| context.enabled("if")) {
            let mut sub = collector.sub();
            let outcome = self.fresh(node, &condition, &mut sub, context);
            collector.merge(sub);
            let passed = !outcome.has_problems();
            if passed {
                out.processed.extend(outcome.processed);
            }
            if let Some(next) = sub_schema(schema, if passed { "then" } else { "else" }) {
                self.branch(node, &next, out, collector, context);
            }
        }
        self.fixed_values(node, schema, out, context);

        let deprecation = schema
            .truthy("deprecationMessage")
            .map(|text| text.display());
        if deprecation.is_some() || schema.truthy("deprecated").is_some() {
            let parent = self
                .doc
                .node(node)
                .parent
                .filter(|&parent| self.doc.property(parent).is_some());
            self.problem(
                out,
                parent.unwrap_or(node),
                deprecation.unwrap_or_else(|| t("Value is deprecated")),
            );
            if let Some(problem) = out.problems.last_mut() {
                problem.code = Some(Code::Deprecated);
                problem.severity = Some(WARNING);
            }
        }
    }

    fn branch(
        &mut self,
        node: NodeId,
        schema: &Rc<Obj>,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        let mut sub = collector.sub();
        out.merge(self.fresh(node, schema, &mut sub, context));
        collector.merge(sub);
    }

    fn fixed_values(&self, node: NodeId, schema: &Obj, out: &mut Outcome, context: Context<'a>) {
        let mismatch = |out: &mut Outcome, message: String| {
            self.custom(out, node, schema, &["errorMessage"], || message);
            if let Some(problem) = out.problems.last_mut() {
                problem.code = Some(Code::EnumValueMismatch);
            }
        };
        if let Some(values) = schema.arr("enum").filter(|_| context.enabled("enum")) {
            let value = self.doc.value(node);
            out.enum_match = values.iter().any(|allowed| equals(&value, allowed));
            if !out.enum_match {
                mismatch(out, enum_message(&values));
            }
            out.enum_values = Some(values);
        }
        if let Some(constant) = schema.get("const").filter(|_| context.enabled("const")) {
            out.enum_match = equals(&self.doc.value(node), &constant);
            if !out.enum_match {
                mismatch(out, tf("Value must be {0}.", &[&constant.json()]));
            }
            out.enum_values = Some(Rc::new(vec![constant]));
        }
    }

    /// `anyOf` y `oneOf`: de todas las alternativas se queda con los errores de la que mas se acerca.
    fn alternatives(
        &mut self,
        node: NodeId,
        alternatives: &[Val],
        only_one: bool,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        let candidates = self.by_discriminator(node, alternatives);
        let mut matches = 0;
        let mut best: Option<(Outcome, Collector)> = None;
        for schema in candidates
            .as_deref()
            .unwrap_or(alternatives)
            .iter()
            .filter_map(as_schema)
        {
            let mut sub = collector.sub();
            let outcome = self.fresh(node, &schema, &mut sub, context);
            let valid = !outcome.has_problems();
            matches += usize::from(valid);
            let Some((best_outcome, best_matches)) = &mut best else {
                best = Some((outcome, sub));
                continue;
            };
            if !only_one && valid && !best_outcome.has_problems() {
                best_matches.merge(sub);
                best_outcome.property_matches += outcome.property_matches;
                best_outcome.property_value_matches += outcome.property_value_matches;
                best_outcome.processed.extend(outcome.processed);
                continue;
            }
            match outcome.rank().cmp(&best_outcome.rank()) {
                std::cmp::Ordering::Greater => best = Some((outcome, sub)),
                std::cmp::Ordering::Equal => {
                    best_matches.merge(sub);
                    best_outcome.merge_enum_values(&outcome);
                }
                std::cmp::Ordering::Less => {}
            }
        }
        if matches > 1 && only_one {
            self.problem(
                out,
                node,
                t("Matches multiple schemas when only one must validate."),
            );
            if let Some(problem) = out.problems.last_mut() {
                problem.end = problem.start + 1;
            }
        }
        if let Some((mut outcome, matches)) = best {
            outcome.update_enum_messages();
            out.merge(outcome);
            collector.merge(matches);
        }
    }

    /// Si todas las alternativas fijan el valor de una misma propiedad, basta con probar las que piden el
    /// que hay escrito.
    fn by_discriminator(&self, node: NodeId, alternatives: &[Val]) -> Option<Vec<Val>> {
        if alternatives.len() < 2 {
            return None;
        }
        let doc = self.doc;
        let kind = &doc.node(node).kind;
        let is_object = match kind {
            Kind::Object(items) if !items.is_empty() => true,
            Kind::Array(items) if !items.is_empty() => false,
            _ => return None,
        };
        // Por cada propiedad, que valores fija cada alternativa.
        let mut fixed: Vec<(Member, Vec<(Val, usize)>)> = Vec::new();
        for (at, alternative) in alternatives.iter().enumerate() {
            let schema = as_schema(alternative)?;
            let members: Vec<(Member, Val)> = if is_object {
                let properties = schema.truthy("properties")?;
                properties
                    .into_obj()?
                    .entries()
                    .into_iter()
                    .map(|(key, value)| (Member::Name(key), value))
                    .collect()
            } else {
                let items = schema
                    .truthy("prefixItems")
                    .or_else(|| schema.get("items"))?
                    .into_arr()?;
                items
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(index, item)| (Member::Index(index), item))
                    .collect()
            };
            for (member, value) in members {
                let Some(schema) = value.as_obj() else {
                    continue;
                };
                let values = match (schema.get("const"), schema.arr("enum")) {
                    (Some(value), _) => vec![value],
                    (None, Some(values)) => values.to_vec(),
                    (None, None) => continue,
                };
                let found = values.into_iter().map(|value| (value, at));
                match fixed.iter_mut().find(|(known, _)| *known == member) {
                    Some((_, all)) => all.extend(found),
                    None => fixed.push((member, found.collect())),
                }
            }
        }
        let covers_all = |values: &[(Val, usize)]| {
            let mut covered = vec![false; alternatives.len()];
            values.iter().for_each(|(_, at)| covered[*at] = true);
            covered.into_iter().all(|covered| covered)
        };
        let (member, values) = fixed.iter().find(|(_, values)| covers_all(values))?;
        let written = match (member, kind) {
            (Member::Name(name), _) => {
                doc.properties(node)
                    .find(|(_, key, _)| doc.text(*key) == &**name)?
                    .2?
            }
            (Member::Index(index), Kind::Array(items)) => *items.get(*index)?,
            _ => return None,
        };
        let Kind::Str(written) = &doc.node(written).kind else {
            return None;
        };
        let found: Vec<Val> = values
            .iter()
            .filter(|(value, _)| value.as_str() == Some(&**written))
            .map(|(_, at)| alternatives[*at].clone())
            .collect();
        (!found.is_empty()).then_some(found)
    }

    fn number(
        &self,
        node: NodeId,
        value: f64,
        schema: &Obj,
        out: &mut Outcome,
        context: Context<'a>,
    ) {
        if let Some(divisor) = schema
            .num("multipleOf")
            .filter(|_| context.enabled("multipleOf"))
        {
            if remainder(value, divisor) != Some(0.0) {
                self.problem(
                    out,
                    node,
                    tf("Value is not divisible by {0}.", &[&number_text(divisor)]),
                );
            }
        }
        // En las versiones antiguas, `exclusiveMinimum: true` cambia lo que significa `minimum`.
        let limits = |limit: &str, exclusive: &str| match schema.get(exclusive) {
            Some(Val::Num(number)) => (Some(number), schema.num(limit)),
            Some(Val::Bool(true)) => (schema.num(limit), None),
            _ => (None, schema.num(limit)),
        };
        let (above, minimum) = limits("minimum", "exclusiveMinimum");
        let (below, maximum) = limits("maximum", "exclusiveMaximum");
        let checks = [
            (
                above.filter(|&limit| value <= limit),
                "exclusiveMinimum",
                "Value is below the exclusive minimum of {0}.",
            ),
            (
                below.filter(|&limit| value >= limit),
                "exclusiveMaximum",
                "Value is above the exclusive maximum of {0}.",
            ),
            (
                minimum.filter(|&limit| value < limit),
                "minimum",
                "Value is below the minimum of {0}.",
            ),
            (
                maximum.filter(|&limit| value > limit),
                "maximum",
                "Value is above the maximum of {0}.",
            ),
        ];
        for (broken, keyword, message) in checks {
            if let Some(limit) = broken.filter(|_| context.enabled(keyword)) {
                self.problem(out, node, tf(message, &[&number_text(limit)]));
            }
        }
    }

    fn string(
        &self,
        node: NodeId,
        text: &str,
        schema: &Obj,
        out: &mut Outcome,
        context: Context<'a>,
    ) {
        let checks = [
            (
                "minLength",
                "String is shorter than the minimum length of {0}.",
            ),
            (
                "maxLength",
                "String is longer than the maximum length of {0}.",
            ),
        ];
        for (keyword, message) in checks {
            let Some(limit) = schema.num(keyword) else {
                continue;
            };
            let length = text.chars().count() as f64;
            let broken = if keyword == "minLength" {
                length < limit
            } else {
                length > limit
            };
            if broken && context.enabled(keyword) {
                self.problem(out, node, tf(message, &[&number_text(limit)]));
            }
        }
        const CUSTOM: &[&str] = &["patternErrorMessage", "errorMessage"];
        if let Some(pattern) = schema.str("pattern").filter(|_| context.enabled("pattern")) {
            if schema_regex(&pattern).is_some_and(|regex| regex.find(text).is_none()) {
                self.custom(out, node, schema, CUSTOM, || {
                    tf("String does not match the pattern of \"{0}\".", &[&pattern])
                });
            }
        }
        let Some(format) = schema.str("format").filter(|_| context.enabled("format")) else {
            return;
        };
        if !draft::asserts_format(context.vocabularies, context.declared) {
            return;
        }
        if let Some(message) = format_error(&format, text) {
            self.custom(out, node, schema, CUSTOM, || message);
        }
    }

    fn array(
        &mut self,
        node: NodeId,
        items: &[NodeId],
        schema: &Rc<Obj>,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        let listed = schema.arr("items");
        let (prefix, rest) = if context.draft >= Draft::V2020 {
            (
                schema.arr("prefixItems"),
                schema.get("items").filter(|_| listed.is_none()),
            )
        } else if listed.is_some() {
            (listed, schema.get("additionalItems"))
        } else {
            (None, schema.get("items"))
        };
        let mut index = 0;
        for (sub, &item) in prefix.iter().flat_map(|prefix| prefix.iter()).zip(items) {
            if let Some(sub) = as_schema(sub) {
                let outcome = self.fresh(item, &sub, collector, context);
                out.merge_property(outcome);
            }
            out.processed.insert(Member::Index(index));
            index += 1;
        }
        if index < items.len() {
            match &rest {
                Some(Val::Bool(allowed)) => {
                    if !allowed {
                        let message =
                            "Array has too many items according to schema. Expected {0} or fewer.";
                        self.problem(out, node, tf(message, &[&index.to_string()]));
                    }
                    for index in index..items.len() {
                        out.processed.insert(Member::Index(index));
                        out.property_value_matches += 1;
                    }
                }
                Some(Val::Obj(sub)) => {
                    for (index, &item) in items.iter().enumerate().skip(index) {
                        let outcome = self.fresh(item, sub, collector, context);
                        out.merge_property(outcome);
                        out.processed.insert(Member::Index(index));
                    }
                }
                _ => {}
            }
        }
        if let Some(wanted) = sub_schema(schema, "contains").filter(|_| context.enabled("contains"))
        {
            self.contains(node, items, &wanted, schema, out, context);
        }
        if let Some(rest) = schema
            .get("unevaluatedItems")
            .filter(|_| context.enabled("unevaluatedItems"))
        {
            for (index, &item) in items.iter().enumerate() {
                if !out.processed.contains(&Member::Index(index)) {
                    if let Val::Bool(false) = rest {
                        self.problem(
                            out,
                            node,
                            t("Item does not match any validation rule from the array."),
                        );
                    } else if let Some(sub) = as_schema(&rest) {
                        let outcome = self.fresh(item, &sub, collector, context);
                        out.merge_property(outcome);
                    }
                }
                out.processed.insert(Member::Index(index));
                out.property_value_matches += 1;
            }
        }
        let count = items.len() as f64;
        let limit = |keyword: &str| schema.num(keyword).filter(|_| context.enabled(keyword));
        if let Some(limit) = limit("minItems").filter(|&limit| count < limit) {
            self.problem(
                out,
                node,
                tf(
                    "Array has too few items. Expected {0} or more.",
                    &[&number_text(limit)],
                ),
            );
        }
        if let Some(limit) = limit("maxItems").filter(|&limit| count > limit) {
            self.problem(
                out,
                node,
                tf(
                    "Array has too many items. Expected {0} or fewer.",
                    &[&number_text(limit)],
                ),
            );
        }
        if schema.bool("uniqueItems") == Some(true)
            && context.enabled("uniqueItems")
            && self.has_duplicates(items)
        {
            self.problem(out, node, t("Array has duplicate items."));
        }
    }

    fn has_duplicates(&self, items: &[NodeId]) -> bool {
        // Las cadenas, que son casi siempre todo, se miran de una pasada.
        let mut texts = HashSet::new();
        let mut others: Vec<Val> = Vec::new();
        items.iter().any(|&item| match &self.doc.node(item).kind {
            Kind::Str(text) => !texts.insert(text.clone()),
            _ => {
                let value = self.doc.value(item);
                let repeated = others.iter().any(|other| equals(other, &value));
                others.push(value);
                repeated
            }
        })
    }

    fn contains(
        &mut self,
        node: NodeId,
        items: &[NodeId],
        wanted: &Rc<Obj>,
        schema: &Obj,
        out: &mut Outcome,
        context: Context<'a>,
    ) {
        let mut count = 0;
        for (index, &item) in items.iter().enumerate() {
            if !self
                .fresh(item, wanted, &mut Collector::off(), context)
                .has_problems()
            {
                count += 1;
                if context.draft >= Draft::V2020 {
                    out.processed.insert(Member::Index(index));
                }
            }
        }
        let (minimum, maximum) = (schema.num("minContains"), schema.num("maxContains"));
        if count == 0 && minimum.is_none() {
            self.custom(out, node, schema, &["errorMessage"], || {
                t("Array does not contain required item.")
            });
        }
        if let Some(limit) =
            minimum.filter(|&limit| f64::from(count) < limit && context.enabled("minContains"))
        {
            self.custom(out, node, schema, &["errorMessage"], || {
                let message = "Array has too few items that match the contains contraint. Expected {0} or more.";
                tf(message, &[&number_text(limit)])
            });
        }
        if let Some(limit) =
            maximum.filter(|&limit| f64::from(count) > limit && context.enabled("maxContains"))
        {
            self.custom(out, node, schema, &["errorMessage"], || {
                let message = "Array has too many items that match the contains contraint. Expected {0} or less.";
                tf(message, &[&number_text(limit)])
            });
        }
    }

    /// Una propiedad con el esquema que le toca: `true` y `false` la admiten o la prohiben sin mas.
    fn member(
        &mut self,
        (key, value): (NodeId, NodeId),
        member: &Val,
        schema: &Obj,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        match member {
            Val::Bool(false) => self.not_allowed(key, schema, out),
            Val::Bool(true) => out.accept_member(),
            Val::Obj(sub) => {
                let outcome = self.fresh(value, sub, collector, context);
                out.merge_property(outcome);
            }
            _ => {}
        }
    }

    fn not_allowed(&self, key: NodeId, schema: &Obj, out: &mut Outcome) {
        self.custom(out, key, schema, &["errorMessage"], || {
            tf("Property {0} is not allowed.", &[self.doc.text(key)])
        });
    }

    fn object(
        &mut self,
        node: NodeId,
        schema: &Rc<Obj>,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        let doc = self.doc;
        let mut written = Written::default();
        for (_, key, value) in doc.properties(node) {
            if let Kind::Str(name) = &doc.node(key).kind {
                written.set(name, key, value);
            }
        }
        let count = written.members.len();
        let mut pending = vec![true; count];

        if let Some(required) = schema
            .arr("required")
            .filter(|_| context.enabled("required"))
        {
            for name in required.iter().map(Val::display) {
                if written.get(&name).is_none() {
                    self.problem(out, node, tf("Missing property \"{0}\".", &[&name]));
                }
            }
        }
        if let Some(properties) = schema
            .obj("properties")
            .filter(|_| context.enabled("properties"))
        {
            for (name, sub) in properties.entries() {
                if let Some(at) = written.index.get(&name) {
                    pending[*at] = false;
                }
                if let Some(pair) = written.get(&name) {
                    self.member(pair, &sub, schema, out, collector, context);
                }
                out.processed.insert(Member::Name(name));
            }
        }
        if let Some(patterns) = schema
            .obj("patternProperties")
            .filter(|_| context.enabled("patternProperties"))
        {
            let mut matched = vec![false; count];
            for (pattern, sub) in patterns.entries() {
                let Some(regex) = schema_regex(&pattern) else {
                    continue;
                };
                for at in written.in_order() {
                    let (name, key, value) = &written.members[at];
                    if regex.find(name).is_some() {
                        matched[at] |= pending[at];
                        if let Some(value) = value {
                            self.member((*key, *value), &sub, schema, out, collector, context);
                        }
                    }
                }
            }
            for at in (0..count).filter(|&at| matched[at]) {
                pending[at] = false;
                out.processed
                    .insert(Member::Name(written.members[at].0.clone()));
            }
        }
        if let Some(rest) = schema
            .get("additionalProperties")
            .filter(|_| context.enabled("additionalProperties"))
        {
            for at in (0..count).filter(|&at| std::mem::take(&mut pending[at])) {
                self.leftover(&written.members[at], &rest, schema, out, collector, context);
            }
        }
        for keyword in ["dependentRequired", "dependentSchemas"] {
            let Some(dependent) = schema.obj(keyword).filter(|_| context.enabled(keyword)) else {
                continue;
            };
            for (name, needs) in dependent.entries() {
                if written.get(&name).is_some()
                    && (keyword == "dependentSchemas" || matches!(needs, Val::Arr(_)))
                {
                    self.dependency(node, &name, &needs, &written, out, collector, context);
                }
            }
        }
        if let Some(rest) = schema
            .get("unevaluatedProperties")
            .filter(|_| context.enabled("unevaluatedProperties"))
        {
            let left: Vec<usize> = (0..count)
                .filter(|&at| {
                    pending[at]
                        && !out
                            .processed
                            .contains(&Member::Name(written.members[at].0.clone()))
                })
                .collect();
            for at in left {
                self.leftover(&written.members[at], &rest, schema, out, collector, context);
            }
        }
        let count = match &doc.node(node).kind {
            Kind::Object(items) => items.len() as f64,
            _ => 0.0,
        };
        let limit = |keyword: &str| schema.num(keyword).filter(|_| context.enabled(keyword));
        if let Some(limit) = limit("maxProperties").filter(|&limit| count > limit) {
            self.problem(
                out,
                node,
                tf(
                    "Object has more properties than limit of {0}.",
                    &[&number_text(limit)],
                ),
            );
        }
        if let Some(limit) = limit("minProperties").filter(|&limit| count < limit) {
            let message = "Object has fewer properties than the required number of {0}";
            self.problem(out, node, tf(message, &[&number_text(limit)]));
        }
        if let Some(dependencies) = schema
            .obj("dependencies")
            .filter(|_| context.enabled("dependencies"))
        {
            for (name, needs) in dependencies.entries() {
                if written.get(&name).is_some() {
                    self.dependency(node, &name, &needs, &written, out, collector, context);
                }
            }
        }
        if let Some(names) =
            sub_schema(schema, "propertyNames").filter(|_| context.enabled("propertyNames"))
        {
            for (_, key, _) in doc.properties(node) {
                self.validate(key, &names, out, collector, context);
            }
        }
    }

    /// Una propiedad que no estaba prevista.
    fn leftover(
        &mut self,
        (name, key, value): &(Str, NodeId, Option<NodeId>),
        rest: &Val,
        schema: &Obj,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        if let (Some(value), false) = (value, matches!(rest, Val::Bool(true))) {
            self.member((*key, *value), rest, schema, out, collector, context);
        }
        out.processed.insert(Member::Name(name.clone()));
    }

    #[allow(clippy::too_many_arguments)]
    fn dependency(
        &mut self,
        node: NodeId,
        name: &str,
        needs: &Val,
        written: &Written,
        out: &mut Outcome,
        collector: &mut Collector,
        context: Context<'a>,
    ) {
        if let Val::Arr(needed) = needs {
            for needed in needed.iter().map(Val::display) {
                if written.get(&needed).is_some() {
                    out.property_value_matches += 1;
                } else {
                    let message = "Object is missing property {0} required by property {1}.";
                    self.problem(out, node, tf(message, &[&needed, name]));
                }
            }
        } else if let Some(sub) = as_schema(needs) {
            let outcome = self.fresh(node, &sub, collector, context);
            let processed = out.merge_property(outcome);
            out.processed.extend(processed);
        }
    }
}

/// Propiedades escritas en un objeto. Si una se repite, vale la ultima, en el sitio de la primera.
#[derive(Default)]
struct Written {
    members: Vec<(Str, NodeId, Option<NodeId>)>,
    index: std::collections::HashMap<Str, usize>,
}

impl Written {
    fn set(&mut self, name: &Str, key: NodeId, value: Option<NodeId>) {
        match self.index.get(name) {
            Some(&at) => self.members[at] = (name.clone(), key, value),
            None => {
                self.index.insert(name.clone(), self.members.len());
                self.members.push((name.clone(), key, value));
            }
        }
    }

    /// Clave y valor, si la propiedad tiene valor.
    fn get(&self, name: &str) -> Option<(NodeId, NodeId)> {
        let (_, key, value) = &self.members[*self.index.get(name)?];
        Some((*key, (*value)?))
    }

    /// Como `Object.keys`: antes las que son un numero.
    fn in_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.members.len()).collect();
        order.sort_by_key(|&at| crate::value::array_index(&self.members[at].0).unwrap_or(u32::MAX));
        order
    }
}

/// Resto de la division, sin los errores de redondeo de 0.3 / 0.1. `None` si no se puede calcular.
fn remainder(value: f64, divisor: f64) -> Option<f64> {
    if divisor.fract() == 0.0 {
        let rest = value % divisor;
        return (!rest.is_nan()).then_some(rest);
    }
    // Entero y decimales de cada numero: 1.25 es (125, 2).
    let split = |number: f64| {
        let text = number_text(number);
        let (digits, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let (whole, decimals) = digits.split_once('.').unwrap_or((digits, ""));
        let shift = decimals.len() as i32 - exponent.parse::<i32>().ok()?;
        Some((format!("{whole}{decimals}").parse::<f64>().ok()?, shift))
    };
    let (value, value_shift) = split(value)?;
    let (divisor, divisor_shift) = split(divisor)?;
    let scale = 10f64.powi((value_shift - divisor_shift).abs());
    let rest = if value_shift < divisor_shift {
        (value * scale) % divisor
    } else {
        value % (divisor * scale)
    };
    (!rest.is_nan()).then_some(rest)
}

const DATE: &str = r"(\d{4})-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])";
const TIME: &str = r"([01][0-9]|2[0-3]):([0-5][0-9]):([0-5][0-9]|60)(\.[0-9]+)?(Z|(\+|-)([01][0-9]|2[0-3]):([0-5][0-9]))";
const BYTE: &str = r"(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)";
const HEX: &str = "[0-9a-f]{1,4}";

fn ipv6() -> String {
    let v4 = format!(r"({BYTE}(\.{BYTE}){{3}})");
    let mut forms = vec![
        format!("(({HEX}:){{7}}({HEX}|:))"),
        format!("(({HEX}:){{6}}(:{HEX}|{v4}|:))"),
    ];
    for before in (1..=5).rev() {
        let after = 7 - before;
        let skipped = match after - 2 {
            0 => String::new(),
            1 => format!("(:{HEX})?"),
            most => format!("(:{HEX}){{0,{most}}}"),
        };
        forms.push(format!(
            "(({HEX}:){{{before}}}(((:{HEX}){{1,{after}}})|({skipped}:{v4})|:))"
        ));
    }
    forms.push(format!("(:(((:{HEX}){{1,7}})|((:{HEX}){{0,5}}:{v4})|:))"));
    format!("^({})$", forms.join("|"))
}

/// Por que un texto no cumple un formato. Los formatos que no se conocen se dan por buenos.
fn format_error(format: &str, text: &str) -> Option<String> {
    let (pattern, message) = match format {
        "regex" => return compile(text, "").is_none().then(|| t("String is not a regular expression.")),
        "uri" | "uri-reference" => {
            let has_scheme = text.find([':', '/', '?', '#']).is_some_and(|at| at > 0 && text.as_bytes()[at] == b':');
            let reason = if text.is_empty() {
                "URI expected."
            } else if text.contains(|ch: char| ch == '\\' || ch.is_whitespace() || ch == '\u{FEFF}') {
                "URI must not contain backslashes or whitespace."
            } else if !has_scheme && format == "uri" {
                "URI with a scheme is expected."
            } else {
                return None;
            };
            return Some(tf("String is not a URI: {0}", &[&t(reason)]));
        }
        "color-hex" => (
            r"^#([0-9A-Fa-f]{3,4}|([0-9A-Fa-f]{2}){3,4})$".into(),
            "Invalid color format. Use #RGB, #RGBA, #RRGGBB or #RRGGBBAA.",
        ),
        "date-time" => (format!("(?i)^{DATE}T{TIME}$"), "String is not a RFC3339 date-time."),
        "date" => (format!("(?i)^{DATE}$"), "String is not a RFC3339 date."),
        "time" => (format!("(?i)^{TIME}$"), "String is not a RFC3339 time."),
        "duration" => (
            r"^P(?!$)(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d)(\d+H)?(\d+M)?(\d+(\.\d+)?S)?)?$".into(),
            "String is not an ISO 8601 duration.",
        ),
        "uuid" => (
            "(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$".into(),
            "String is not a valid UUID.",
        ),
        "email" => (
            r#"^(([^<>()\[\]\\.,;:\s@"]+(\.[^<>()\[\]\\.,;:\s@"]+)*)|(".+"))@((\[[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\])|(([a-zA-Z0-9-]+\.)+[a-zA-Z]{2,}))$"#
                .into(),
            "String is not an e-mail address.",
        ),
        "hostname" => (
            r"^(?=.{1,253}\.?$)[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*\.?$"
                .into(),
            "String is not a hostname.",
        ),
        "ipv4" => (format!(r"^({BYTE}\.){{3}}{BYTE}$"), "String is not an IPv4 address."),
        "ipv6" => (format!("(?i){}", ipv6()), "String is not an IPv6 address."),
        _ => return None,
    };
    let found = schema_regex(&pattern)?.find(text);
    let valid = found.is_some_and(|found| {
        let part = |at: usize| {
            found
                .group(at)
                .and_then(|range| text[range].parse::<u32>().ok())
                .unwrap_or(0)
        };
        !format.starts_with("date") || part(3) <= days_in_month(part(1), part(2))
    });
    (!valid).then(|| t(message))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divisiones_con_decimales() {
        assert_eq!(remainder(0.3, 0.1), Some(0.0));
        assert_eq!(remainder(19.99, 0.01), Some(0.0));
        assert_ne!(remainder(0.35, 0.1), Some(0.0));
        assert_eq!(remainder(1e-7, 1e-8), Some(0.0));
    }

    #[test]
    fn formatos() {
        let good = [
            ("ipv6", "::1"),
            ("ipv6", "fe80::1:2"),
            ("ipv6", "::ffff:10.0.0.1"),
            ("ipv6", "1:2:3:4:5:6:7:8"),
            ("date", "2024-02-29"),
            ("duration", "P1DT2H"),
            ("email", "a.b@c.org"),
        ];
        for (format, text) in good {
            assert_eq!(format_error(format, text), None, "{format} {text}");
        }
        let bad = [
            ("ipv6", "1::2::3"),
            ("ipv6", "12345::"),
            ("date", "2023-02-29"),
            ("duration", "P"),
            ("ipv4", "1.2.3.256"),
        ];
        for (format, text) in bad {
            assert!(format_error(format, text).is_some(), "{format} {text}");
        }
    }
}
