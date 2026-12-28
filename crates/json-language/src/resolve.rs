//! Resuelve las referencias de un esquema (`$ref`, `$dynamicRef`...) metiendo en cada sitio lo que se
//! referencia, como hace VS Code. Se trabaja sobre una copia, que se va modificando.

use crate::draft::{Draft, Vocabularies};
use crate::l10n::{t, tf};
use crate::schema::{
    draft_of, Handle, Resolved, SchemaError, Schemas, Unresolved, RESOLVE_ERROR, UNSUPPORTED,
};
use crate::uri;
use crate::validate::as_schema;
use crate::value::{copy_schema, AnchorMaps, DynamicRef, Obj, Str, Val};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

type Step<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;
type Anchors = HashMap<Str, Rc<Obj>>;

/// Copia de un esquema para esta pasada.
struct Local {
    schema: Val,
    errors: Vec<SchemaError>,
}

/// Desde donde se miran las referencias: el documento y su direccion.
#[derive(Clone)]
struct Base {
    schema: Val,
    handle: Rc<Handle>,
}

impl Base {
    fn is(&self, schema: &Rc<Obj>) -> bool {
        self.schema
            .as_obj()
            .is_some_and(|base| Rc::ptr_eq(base, schema))
    }
}

struct Pass<'a> {
    schemas: &'a Rc<Schemas>,
    handle: &'a Rc<Handle>,
    draft: Option<Draft>,
    errors: RefCell<Vec<SchemaError>>,
    locals: RefCell<HashMap<*const Handle, (Rc<Handle>, Rc<Local>)>>,
    anchors: RefCell<HashMap<*const Obj, Rc<Anchors>>>,
    /// Documentos cuyos esquemas interiores con direccion propia ya se apuntaron, y esas direcciones.
    registered_for: RefCell<HashSet<String>>,
    embedded: RefCell<HashSet<String>>,
}

/// Direccion que declara un esquema.
fn schema_id(schema: &Obj) -> Option<Str> {
    match schema.truthy("$id").or_else(|| schema.truthy("id")) {
        Some(id) => id.into_str(),
        None => schema.original_id(),
    }
}

/// La direccion, si no es un simple `#nombre`.
fn resource_id(schema: &Obj) -> Option<Str> {
    schema_id(schema).filter(|id| !id.starts_with('#'))
}

fn split_reference(reference: &str) -> (&str, Option<&str>) {
    let mut parts = reference.split('#');
    (parts.next().unwrap_or(""), parts.next())
}

/// Esquemas que cuelgan directamente de otro. Las definiciones van delante: tienen que estar resueltas
/// antes de que alguien las copie.
fn children(schema: &Obj) -> Vec<Rc<Obj>> {
    fn visit(value: &Val, out: &mut Vec<Rc<Obj>>) {
        match value {
            Val::Arr(items) => items.iter().for_each(|item| visit(item, out)),
            Val::Obj(schema) => out.push(schema.clone()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for keyword in [
        "definitions",
        "$defs",
        "properties",
        "patternProperties",
        "dependencies",
        "dependentSchemas",
    ] {
        match schema.get(keyword) {
            Some(Val::Obj(map)) => map
                .entries()
                .iter()
                .for_each(|(_, value)| visit(value, &mut out)),
            Some(list @ Val::Arr(_)) => visit(&list, &mut out),
            _ => {}
        }
    }
    for keyword in [
        "additionalItems",
        "additionalProperties",
        "not",
        "contains",
        "propertyNames",
        "if",
        "then",
        "else",
        "unevaluatedItems",
        "unevaluatedProperties",
        "items",
        "anyOf",
        "allOf",
        "oneOf",
        "prefixItems",
    ] {
        if let Some(value) = schema.get(keyword) {
            visit(&value, &mut out);
        }
    }
    out
}

/// Lo que puede ir junto a `$ref` sin cambiar lo que significa.
fn has_siblings(schema: &Obj) -> bool {
    schema.any_key(|key| !matches!(key, "$ref" | "$schema" | "$id" | "id" | "$comment"))
}

fn has_any(schema: &Obj, keywords: &[&str]) -> bool {
    keywords.iter().any(|keyword| schema.has(keyword))
}

/// Suma a un esquema las anclas dinamicas de otro. Las que ya tenia mandan.
fn add_anchors(target: &Obj, source: Option<Rc<AnchorMaps>>) {
    let Some(source) = source else { return };
    let mine = target.anchors().unwrap_or_else(|| {
        let maps = Rc::new(AnchorMaps::default());
        target.hide(|hidden| hidden.anchors = Some(maps.clone()));
        maps
    });
    if Rc::ptr_eq(&mine, &source) {
        return;
    }
    let mut dynamic = mine.dynamic.borrow_mut();
    for (name, schema) in source.dynamic.borrow().iter() {
        dynamic
            .entry(name.clone())
            .or_insert_with(|| schema.clone());
    }
}

/// Copia en `target` lo que dice `section`.
fn merge(target: &Obj, section: &Obj) {
    let siblings = has_siblings(target);
    for (key, value) in section.entries() {
        if matches!(&*key, "id" | "$id") {
            continue;
        }
        let combined = match (&*key, target.obj(&key), &value) {
            ("properties" | "patternProperties", Some(mine), Val::Obj(theirs)) => {
                let all = mine.spread();
                theirs
                    .entries()
                    .into_iter()
                    .for_each(|(key, value)| all.set(key, value));
                Val::Obj(all)
            }
            _ => value,
        };
        target.set(key, combined);
    }
    // La direccion se conserva sin que se vea, para `$recursiveRef`.
    if let Some(id) = schema_id(section).filter(|_| !siblings && schema_id(target).is_none()) {
        target.hide(|hidden| hidden.original_id = Some(id));
    }
    if let Some(info) = section
        .dynamic_ref()
        .filter(|_| target.dynamic_ref().is_none())
    {
        target.hide(|hidden| hidden.dynamic_ref = Some(info));
    }
    add_anchors(target, section.anchors());
}

pub async fn resolve(
    schemas: &Rc<Schemas>,
    unresolved: &Unresolved,
    handle: &Rc<Handle>,
) -> Resolved {
    let copy = unresolved.copy();
    let schema = as_schema(&copy).unwrap_or_else(Obj::tracked);
    let draft = draft_of(&schema);
    if draft == Some(Draft::V3) {
        let message = t("Draft-03 schemas are not supported.");
        let errors = vec![SchemaError {
            message,
            code: UNSUPPORTED,
            url: None,
        }];
        return Resolved {
            schema: Obj::tracked(),
            errors,
            vocabularies: None,
        };
    }
    let local = Local {
        schema: Val::Obj(schema.clone()),
        errors: unresolved.errors.clone(),
    };
    let pass = Pass {
        schemas,
        handle,
        draft,
        errors: RefCell::new(unresolved.errors.clone()),
        locals: RefCell::new(HashMap::from([(
            Rc::as_ptr(handle),
            (handle.clone(), Rc::new(local)),
        )])),
        anchors: RefCell::default(),
        registered_for: RefCell::default(),
        embedded: RefCell::default(),
    };
    pass.register_embedded(&schema, &handle.uri);
    // Las anclas, antes de resolver nada: despues ya no se sabe de que documento era cada trozo.
    let anchors = Rc::new(pass.collect_anchors(&schema));
    pass.anchors
        .borrow_mut()
        .insert(Rc::as_ptr(&schema), anchors);
    pass.collect_dynamic_anchors(&schema);
    let vocabularies = pass.vocabularies(&schema).await;
    let base = Base {
        schema: Val::Obj(schema.clone()),
        handle: handle.clone(),
    };
    pass.resolve_all(&schema, base).await;
    let errors = pass.errors.take();
    Resolved {
        schema,
        errors,
        vocabularies,
    }
}

impl<'a> Pass<'a> {
    fn error(&self, message: String, code: i64, url: Option<String>) {
        self.errors
            .borrow_mut()
            .push(SchemaError { message, code, url });
    }

    fn uses(&self, at_least: Draft) -> bool {
        self.draft.is_none_or(|draft| draft >= at_least)
    }

    fn absolute(id: &str, base: &str) -> String {
        let resolved = if uri::is_absolute(id) {
            id.to_string()
        } else {
            uri::resolve_relative(id, base)
        };
        uri::normalize(&resolved)
    }

    fn external(&self, uri: &str, parent: &Handle) -> Rc<Handle> {
        self.schemas.handle(&Self::absolute(uri, &parent.uri))
    }

    async fn local(&self, handle: &Rc<Handle>) -> Rc<Local> {
        let key = Rc::as_ptr(handle);
        if let Some((_, local)) = self.locals.borrow().get(&key) {
            return local.clone();
        }
        let unresolved = self.schemas.load(handle).wait().await;
        let local = Rc::new(Local {
            schema: unresolved.copy(),
            errors: unresolved.errors.clone(),
        });
        self.locals
            .borrow_mut()
            .insert(key, (handle.clone(), local.clone()));
        local
    }

    /// Vocabularios que activa el metaesquema del que dice ser.
    async fn vocabularies(&self, schema: &Obj) -> Option<Rc<Vocabularies>> {
        let declared = schema.str("$schema").filter(|id| !id.is_empty())?;
        let handle = self.external(&declared, self.handle);
        let meta = self.schemas.load(&handle).wait().await.copy().into_obj()?;
        let listed = meta.obj("$vocabulary")?.entries();
        let all: Vocabularies = listed
            .into_iter()
            .map(|(uri, required)| (uri, matches!(required, Val::Bool(true))))
            .collect();
        (!all.is_empty()).then(|| Rc::new(all))
    }

    /// Apunta los esquemas interiores con direccion propia, para que se encuentren al referenciarlos.
    fn register_embedded(&self, root: &Rc<Obj>, base: &str) {
        self.registered_for.borrow_mut().insert(base.to_string());
        let mut seen = HashSet::new();
        let mut pending = vec![(root.clone(), base.to_string())];
        while let Some((node, mut base)) = pending.pop() {
            if !seen.insert(Rc::as_ptr(&node)) {
                continue;
            }
            if let Some(id) = resource_id(&node) {
                base = Self::absolute(&id, &base);
                self.registered_for.borrow_mut().insert(base.clone());
                if !Rc::ptr_eq(&node, root) {
                    self.embedded.borrow_mut().insert(base.clone());
                }
                let handle = match self.schemas.known(&base) {
                    Some(known) if Rc::ptr_eq(&known, self.handle) => None,
                    Some(known) => {
                        known.set_content(copy_schema(&Val::Obj(node.clone())));
                        Some(known)
                    }
                    None => Some(
                        self.schemas
                            .add(&base, copy_schema(&Val::Obj(node.clone()))),
                    ),
                };
                if let Some(handle) = handle {
                    let local = Rc::new(Local {
                        schema: Val::Obj(node.clone()),
                        errors: Vec::new(),
                    });
                    self.locals
                        .borrow_mut()
                        .insert(Rc::as_ptr(&handle), (handle, local));
                }
            }
            pending.extend(
                children(&node)
                    .into_iter()
                    .rev()
                    .map(|child| (child, base.clone())),
            );
        }
    }

    /// Nombres que se pueden usar tras `#` dentro de un documento.
    fn collect_anchors(&self, root: &Rc<Obj>) -> Anchors {
        let draft = if root.truthy("$schema").is_some() {
            draft_of(root)
        } else {
            self.draft
        };
        let from = |at_least: Draft| draft.is_none_or(|draft| draft >= at_least);
        let mut found = Anchors::new();
        let mut seen = HashSet::new();
        let mut pending = vec![root.clone()];
        while let Some(node) = pending.pop() {
            if !seen.insert(Rc::as_ptr(&node))
                || (!Rc::ptr_eq(&node, root) && resource_id(&node).is_some())
            {
                continue;
            }
            // Antes de 2019-09 los nombres se ponian como direccion: `"$id": "#nombre"`.
            let old = schema_id(&node)
                .filter(|_| draft.is_none_or(|draft| draft < Draft::V2019))
                .and_then(|id| id.strip_prefix('#').map(Str::from));
            let plain = old.or_else(|| node.str("$anchor").filter(|_| from(Draft::V2019)));
            let dynamic = node.str("$dynamicAnchor").filter(|_| from(Draft::V2020));
            for name in [plain, dynamic]
                .into_iter()
                .flatten()
                .filter(|name| !name.is_empty())
            {
                if found
                    .get(&name)
                    .is_some_and(|other| !Rc::ptr_eq(other, &node))
                {
                    self.error(
                        tf("Duplicate anchor declaration: '{0}'", &[&name]),
                        RESOLVE_ERROR,
                        None,
                    );
                } else {
                    found.insert(name, node.clone());
                }
            }
            pending.extend(children(&node).into_iter().rev());
        }
        found
    }

    /// Anclas de cada documento interior, y a que documento pertenece cada `$dynamicRef`.
    fn collect_dynamic_anchors(&self, root: &Rc<Obj>) {
        let draft = if root.truthy("$schema").is_some() {
            draft_of(root)
        } else {
            self.draft
        };
        if draft.is_some_and(|draft| draft < Draft::V2020) {
            return;
        }
        let mut seen = HashSet::new();
        let mut pending = vec![(root.clone(), root.clone())];
        while let Some((node, mut resource)) = pending.pop() {
            if !seen.insert(Rc::as_ptr(&node)) {
                continue;
            }
            if Rc::ptr_eq(&node, root) || resource_id(&node).is_some() {
                resource = node.clone();
                if resource.anchors().is_none() {
                    resource.hide(|hidden| hidden.anchors = Some(Rc::default()));
                }
            }
            if let Some(maps) = resource.anchors() {
                let add = |map: &RefCell<Anchors>, name: Str| {
                    map.borrow_mut().entry(name).or_insert_with(|| node.clone());
                };
                if let Some(name) = node.str("$dynamicAnchor") {
                    add(&maps.dynamic, name.clone());
                    add(&maps.local, name);
                }
                if let Some(name) = node.str("$anchor") {
                    add(&maps.local, name);
                }
            }
            if node.str("$dynamicRef").is_some() {
                dynamic_info(&node).scope.replace(Some(resource.clone()));
            }
            pending.extend(
                children(&node)
                    .into_iter()
                    .rev()
                    .map(|child| (child, resource.clone())),
            );
        }
    }

    fn find_anchor(&self, root: &Val, name: &str) -> Option<Val> {
        let root = root.as_obj()?;
        let known = self.anchors.borrow().get(&Rc::as_ptr(root)).cloned();
        let anchors = known.unwrap_or_else(|| {
            let found = Rc::new(self.collect_anchors(root));
            self.anchors
                .borrow_mut()
                .insert(Rc::as_ptr(root), found.clone());
            found
        });
        anchors.get(name).cloned().map(Val::Obj)
    }

    /// Lo que hay en `/ruta/dentro` y la direccion que rige alli.
    fn find_section(&self, base: &Base, path: &str) -> (Option<Val>, Rc<Handle>) {
        let mut current = base.schema.clone();
        let mut handle = base.handle.clone();
        for part in path.strip_prefix('/').unwrap_or(path).split('/') {
            let part = part.replace("~1", "/").replace("~0", "~");
            let next = match &current {
                Val::Obj(object) => object.get(&part),
                Val::Arr(items) => part
                    .parse::<usize>()
                    .ok()
                    .and_then(|at| items.get(at).cloned()),
                _ => None,
            };
            match next {
                None | Some(Val::Null) => return (None, handle),
                Some(next) => current = next,
            }
            if let Some(id) = current.as_obj().and_then(|schema| resource_id(schema)) {
                handle = self.external(&id, &handle);
            }
        }
        (Some(current), handle)
    }

    /// Hay palabras que solo se entienden con las que tienen al lado: si se mezclaran las de los dos
    /// esquemas, cambiarian de significado.
    fn must_isolate(&self, referenced: &Obj, referencing: &Obj) -> bool {
        const OBJECT: &[&str] = &[
            "properties",
            "patternProperties",
            "additionalProperties",
            "dependentSchemas",
            "allOf",
            "anyOf",
            "oneOf",
            "if",
            "then",
            "else",
        ];
        const ARRAY: &[&str] = &[
            "items",
            "additionalItems",
            "prefixItems",
            "allOf",
            "anyOf",
            "oneOf",
            "if",
            "then",
            "else",
        ];
        const BOUNDS: &[&str] = &["minContains", "maxContains"];
        const BRANCHES: &[&str] = &["then", "else"];
        let modern = self.uses(Draft::V2020);
        let has_tuple = |schema: &Obj| schema.arr("items").is_some();
        (referenced.has("additionalProperties") && has_any(referencing, &OBJECT[..2]))
            || (referenced.has("additionalItems") && has_tuple(referencing))
            || (referenced.has("unevaluatedProperties") && has_any(referencing, OBJECT))
            || (referenced.has("unevaluatedItems")
                && (has_any(referencing, ARRAY) || (modern && referencing.has("contains"))))
            || (referencing.has("unevaluatedItems") && has_any(referenced, &ARRAY[..3]))
            || (referenced.has("contains") && has_any(referencing, BOUNDS))
            || (has_tuple(referenced) && has_tuple(referencing))
            || (has_any(referenced, BOUNDS) && referencing.has("contains"))
            || (referenced.has("if") && has_any(referencing, BRANCHES))
            || (has_any(referenced, BRANCHES) && referencing.has("if"))
            || (modern && referenced.has("items") && referencing.has("prefixItems"))
    }

    /// Mete en `target` lo que hay en `fragment` del documento `source`.
    fn merge_reference(&self, target: &Obj, source: &Base, fragment: Option<&str>, isolate: bool) {
        let decoded = fragment.map(uri::decode_fragment).unwrap_or_default();
        let (section, handle) = if decoded.is_empty() {
            (Some(source.schema.clone()), source.handle.clone())
        } else if decoded.starts_with('/') {
            self.find_section(source, &decoded)
        } else {
            (
                self.find_anchor(&source.schema, &decoded),
                source.handle.clone(),
            )
        };
        let Some(mut section) = section.as_ref().and_then(as_schema) else {
            let message = tf(
                "$ref '{0}' in '{1}' can not be resolved.",
                &[fragment.unwrap_or(""), &source.handle.uri],
            );
            self.error(message, RESOLVE_ERROR, None);
            return;
        };
        // Si lo encontrado es a su vez una referencia relativa, se deja ya completa: fuera de su sitio
        // apuntaria a otra parte.
        let moved = !Rc::ptr_eq(&handle, &source.handle) || has_siblings(target);
        if let Some(inner) = section.str("$ref").filter(|_| moved) {
            let (path, rest) = split_reference(&inner);
            if !path.is_empty() && !uri::is_absolute(path) {
                let rest = rest.map(|rest| format!("#{rest}")).unwrap_or_default();
                section = section.spread();
                section.set(
                    "$ref",
                    Val::from(uri::resolve_relative(path, &handle.uri) + &rest),
                );
            }
        }
        let is_reserved = |key: &str| {
            matches!(
                key,
                "$ref" | "$defs" | "definitions" | "$schema" | "$id" | "id"
            )
        };
        if !self.uses(Draft::V2019) {
            // Hasta draft-07, lo que acompana a `$ref` no cuenta.
            for key in target.keys().iter().filter(|key| !is_reserved(key)) {
                target.remove(key);
            }
            merge(target, &section);
            return;
        }
        if !isolate
            && !(draft_of(&section).is_some() && has_siblings(target))
            && !self.must_isolate(&section, target)
        {
            merge(target, &section);
            return;
        }
        let referenced = section.spread();
        if isolate {
            let own = section
                .truthy("$id")
                .or_else(|| section.truthy("id"))
                .and_then(Val::into_str);
            let id = match own.filter(|id| !id.starts_with('#')) {
                Some(id) => Self::absolute(&id, &handle.uri),
                None => uri::normalize(&handle.uri),
            };
            referenced.remove("$id");
            referenced.remove("id");
            referenced.hide(|hidden| hidden.original_id = Some(id.into()));
        }
        // Estas se quedan fuera: tienen que ver el resultado de los dos.
        let stays = |key: &str| {
            matches!(
                key,
                "$recursiveAnchor"
                    | "$dynamicAnchor"
                    | "unevaluatedItems"
                    | "unevaluatedProperties"
            )
        };
        let sibling = Obj::tracked();
        for key in target
            .keys()
            .into_iter()
            .filter(|key| !is_reserved(key) && !stays(key))
        {
            if let Some(value) = target.remove(&key) {
                sibling.set(key, value);
            }
        }
        target.set(
            "allOf",
            Val::from(vec![Val::Obj(referenced), Val::Obj(sibling)]),
        );
    }

    /// Referencia a otro documento. `after` es desde donde se sigue mirando, si no es desde el otro.
    fn follow(
        &'a self,
        node: Rc<Obj>,
        path: String,
        fragment: Option<String>,
        parent: Rc<Handle>,
        after: Option<Base>,
    ) -> Step<'a> {
        Box::pin(async move {
            let (mut path, mut parent) = (path, parent);
            let mut followed: HashSet<String> = HashSet::new();
            let (handle, local) = loop {
                let handle = self.external(&path, &parent);
                let local = self.local(&handle).await;
                parent.dependencies.borrow_mut().insert(handle.uri.clone());
                // Un documento que solo dice "mira en este otro".
                let redirect = local
                    .schema
                    .as_obj()
                    .filter(|schema| fragment.is_some() && schema.len() == 1)
                    .and_then(|schema| schema.str("$ref"))
                    .filter(|_| followed.insert(handle.uri.clone()));
                match redirect.as_deref().map(split_reference) {
                    Some((next, None)) if !next.is_empty() => {
                        path = next.to_string();
                        parent = handle;
                    }
                    _ => break (handle, local),
                }
            };
            if let Some(error) = local.errors.first() {
                let message = match fragment.as_deref().filter(|fragment| !fragment.is_empty()) {
                    Some(fragment) => tf(
                        "Problems loading reference '{0}': {1}",
                        &[fragment, &error.message],
                    ),
                    None => error.message.clone(),
                };
                self.error(message, error.code, Some(handle.uri.clone()));
            }
            if let Some(schema) = local.schema.as_obj() {
                if self.registered_for.borrow_mut().insert(handle.uri.clone()) {
                    self.register_embedded(schema, &handle.uri);
                }
                if schema.anchors().is_none() {
                    self.collect_dynamic_anchors(schema);
                }
            }
            let source = Base {
                schema: local.schema.clone(),
                handle: handle.clone(),
            };
            let isolate = after.is_some() && !self.embedded.borrow().contains(&handle.uri);
            self.merge_reference(&node, &source, fragment.as_deref(), isolate);
            // Aunque se use solo un trozo, se ha entrado en ese documento: sus anclas tambien cuentan.
            add_anchors(
                &node,
                source.schema.as_obj().and_then(|schema| schema.anchors()),
            );
            self.resolve_all(&node, after.unwrap_or(source)).await;
        })
    }

    async fn resolve_all(&'a self, node: &Rc<Obj>, base: Base) {
        self.prefetch(node, &base);
        self.visit(node.clone(), base, Rc::default()).await;
    }

    /// Pide ya todos los documentos que se ven, para no esperarlos de uno en uno.
    fn prefetch(&self, node: &Rc<Obj>, base: &Base) {
        let mut seen = HashSet::new();
        let mut pending = vec![(node.clone(), base.clone())];
        while let Some((schema, base)) = pending.pop() {
            if !seen.insert(Rc::as_ptr(&schema)) {
                continue;
            }
            let inner = self.enter(&schema, &base);
            let from = if inner.is(&schema) {
                &base.handle
            } else {
                &inner.handle
            };
            let request = |keyword: &str| {
                let reference = schema
                    .str(keyword)
                    .filter(|reference| !reference.is_empty())?;
                let (path, _) = split_reference(&reference);
                if !path.is_empty() {
                    self.schemas.load(&self.external(path, from));
                }
                Some(())
            };
            if request("$ref").is_some() && !self.uses(Draft::V2019) {
                continue;
            }
            if self.uses(Draft::V2020) {
                request("$dynamicRef");
            }
            pending.extend(
                children(&schema)
                    .into_iter()
                    .rev()
                    .map(|child| (child, inner.clone())),
            );
        }
    }

    /// La base que rige dentro de un esquema: el mismo, si tiene direccion propia.
    fn enter(&self, schema: &Rc<Obj>, base: &Base) -> Base {
        match resource_id(schema) {
            Some(id) => Base {
                schema: Val::Obj(schema.clone()),
                handle: self.external(&id, &base.handle),
            },
            None => base.clone(),
        }
    }

    fn visit(
        &'a self,
        schema: Rc<Obj>,
        base: Base,
        seen: Rc<RefCell<HashSet<*const Obj>>>,
    ) -> Step<'a> {
        Box::pin(async move {
            if !seen.borrow_mut().insert(Rc::as_ptr(&schema)) {
                return;
            }
            let inner = self.enter(&schema, &base);
            let is_resource = inner.is(&schema);
            let old = !self.uses(Draft::V2019);
            let mut done: HashSet<Str> = HashSet::new();
            while let Some(reference) = schema.truthy("$ref") {
                let siblings = !old && has_siblings(&schema);
                schema.remove("$ref");
                let Some(reference) = reference.into_str() else {
                    break;
                };
                let (path, fragment) = split_reference(&reference);
                if !path.is_empty() {
                    let from = if old && is_resource {
                        &base.handle
                    } else {
                        &inner.handle
                    };
                    // Con mas palabras al lado, estas se siguen mirando desde aqui y no desde el otro.
                    let after = (siblings && (is_resource || self.draft.is_some())).then(|| Base {
                        schema: inner.schema.clone(),
                        handle: if is_resource {
                            base.handle.clone()
                        } else {
                            inner.handle.clone()
                        },
                    });
                    self.follow(
                        schema.clone(),
                        path.into(),
                        fragment.map(Into::into),
                        from.clone(),
                        after,
                    )
                    .await;
                    return;
                }
                if done.insert(reference.clone()) {
                    self.merge_reference(&schema, &inner, fragment, false);
                }
            }
            if let Some(reference) = schema
                .str("$dynamicRef")
                .filter(|text| !text.is_empty() && self.uses(Draft::V2020))
            {
                let from = if is_resource {
                    base.handle.clone()
                } else {
                    inner.handle.clone()
                };
                self.dynamic(&schema, &reference, &inner, from).await;
            }
            for child in children(&schema) {
                self.visit(child, inner.clone(), seen.clone()).await;
            }
        })
    }

    /// `$dynamicRef`: se apunta a donde lleva en principio y se decide al validar, segun por donde se llegue.
    async fn dynamic(&'a self, schema: &Rc<Obj>, reference: &str, inner: &Base, from: Rc<Handle>) {
        let info = dynamic_info(schema);
        schema.remove("$dynamicRef");
        let (path, fragment) = split_reference(reference);
        let name = fragment
            .map(uri::decode_fragment)
            .filter(|name| !name.is_empty() && !name.starts_with('/'));
        if let Some(name) = &name {
            info.name.replace(Some(name.as_str().into()));
        }
        if !path.is_empty() {
            let target = Obj::tracked();
            info.target.replace(Some(target.clone()));
            self.follow(target, path.into(), fragment.map(Into::into), from, None)
                .await;
            return;
        }
        let scope = info
            .scope
            .borrow()
            .as_ref()
            .and_then(|scope| scope.anchors());
        let known = name.and_then(|name| scope?.local.borrow().get(name.as_str()).cloned());
        let target = known.unwrap_or_else(|| {
            let target = Obj::tracked();
            self.merge_reference(&target, inner, fragment, false);
            target
        });
        info.target.replace(Some(target));
    }
}

fn dynamic_info(schema: &Obj) -> Rc<DynamicRef> {
    schema.dynamic_ref().unwrap_or_else(|| {
        let info = Rc::new(DynamicRef::default());
        schema.hide(|hidden| hidden.dynamic_ref = Some(info.clone()));
        info
    })
}
