//! JSON serialiser for the extracted [`Module`] — the structured form
//! the Svelte docs site consumes.
//!
//! Entry: an extracted [`Module`] (the same value `decl`/Markdown
//! rendering reads). Exit: one `{slug}.json` per module plus an
//! `index.json`, carrying the description, the `@param`/`@return`/
//! `@throws` tags (parsed once by [`DocBlock`], never re-parsed in
//! JS), the plain-text signatures (split by [`SignatureParts`]), and
//! the folded generic instantiations (recovered by [`group`]).
//!
//! The same single source of truth backs both outputs: the model is
//! decided here by the lexer walk, the front-end only transcribes it.

use serde::Serialize;

use super::doc_block::DocBlock;
use super::group::{classify_free_functions, FactoryCtor};
use super::util::{inline_md_html, SignatureParts};
use crate::extract::{Class, Function, Interface, Module, Visibility};
use crate::IndexEntry;

/// Schema marker so the consumer can gate on shape changes.
const SCHEMA_VERSION: u32 = 1;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModuleJson {
    schema_version: u32,
    slug: String,
    label: String,
    description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    free_functions: Vec<MemberJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    classes: Vec<ClassJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    interfaces: Vec<InterfaceJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClassJson {
    name: String,
    generics: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    header: String,
    description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    instantiations: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fields: Vec<FieldJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    constructors: Vec<MemberJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    methods: Vec<MemberJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InterfaceJson {
    name: String,
    generics: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    header: String,
    description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    methods: Vec<MemberJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FieldJson {
    name: String,
    ty: String,
    description: String,
}

/// One function / method / constructor in the shape the Svelte
/// `MethodSummary` / `MethodDetail` components read.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberJson {
    name: String,
    ret: String,
    sig: String,
    native: bool,
    desc: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    params: Vec<ParamJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    returns: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    throws: Vec<ThrowsJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deprecated: Option<String>,
}

#[derive(Serialize)]
struct ParamJson {
    name: String,
    desc: String,
}

#[derive(Serialize)]
struct ThrowsJson {
    #[serde(rename = "type")]
    ty: String,
    desc: String,
}

/// Serialise one module to pretty JSON.
pub fn render_module_json(module: &Module, slug: &str) -> Result<String, String> {
    let doc = DocBlock::parse(&module.doc);
    let (plain_fns, factories) = classify_free_functions(&module.free_functions, &module.classes);

    let model = ModuleJson {
        schema_version: SCHEMA_VERSION,
        slug: slug.to_string(),
        label: module.label.clone(),
        description: inline_md_html(&doc.description),
        free_functions: plain_fns.into_iter().map(member_from_fn).collect(),
        classes: module
            .classes
            .iter()
            .map(|c| class_json(c, factories.get(&c.name)))
            .collect(),
        interfaces: module.interfaces.iter().map(interface_json).collect(),
    };
    serde_json::to_string_pretty(&model).map_err(|e| format!("serialising {slug}: {e}"))
}

/// Serialise the module index (slug + label per module).
pub fn render_index_json(entries: &[IndexEntry]) -> Result<String, String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry<'a> {
        slug: &'a str,
        label: &'a str,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Index<'a> {
        schema_version: u32,
        modules: Vec<Entry<'a>>,
    }
    let index = Index {
        schema_version: SCHEMA_VERSION,
        modules: entries
            .iter()
            .map(|e| Entry {
                slug: &e.slug,
                label: &e.label,
            })
            .collect(),
    };
    serde_json::to_string_pretty(&index).map_err(|e| format!("serialising index: {e}"))
}

fn class_json(class: &Class, factory: Option<&FactoryCtor>) -> ClassJson {
    // A generic container ships its constructors as folded factory
    // shims; surface them as one synthetic `new C<…>()` constructor
    // carrying the family's prose, alongside any body constructors.
    let mut constructors: Vec<MemberJson> = factory
        .map(|f| synthetic_ctor(class, f))
        .into_iter()
        .collect();
    constructors.extend(class.constructors.iter().map(member_from_fn));

    ClassJson {
        name: class.name.clone(),
        generics: class.generics.clone(),
        header: class.header.clone(),
        description: inline_md_html(&DocBlock::parse(&class.doc).description),
        instantiations: factory
            .map(|f| f.instantiations.clone())
            .unwrap_or_default(),
        fields: class
            .fields
            .iter()
            .filter(|f| f.visibility == Visibility::Public)
            .map(field_json)
            .collect(),
        constructors,
        methods: class.methods.iter().map(member_from_fn).collect(),
    }
}

fn interface_json(iface: &Interface) -> InterfaceJson {
    InterfaceJson {
        name: iface.name.clone(),
        generics: iface.generics.clone(),
        header: iface.header.clone(),
        description: inline_md_html(&DocBlock::parse(&iface.doc).description),
        methods: iface.methods.iter().map(member_from_fn).collect(),
    }
}

fn field_json(field: &crate::extract::Field) -> FieldJson {
    FieldJson {
        name: field.name.clone(),
        ty: field.ty.clone(),
        description: inline_md_html(&DocBlock::parse(&field.doc).description),
    }
}

fn member_from_fn(f: &Function) -> MemberJson {
    let parts = SignatureParts::parse(&f.signature, f.native);
    let doc = DocBlock::parse(&f.doc);
    member(
        parts.name().to_string(),
        parts.ret_ty().to_string(),
        parts.plain_sig(),
        parts.native(),
        doc,
    )
}

/// Build the one constructor representing a generic container's folded
/// factory family — `new ArrayList<T>()` with the shared family doc.
fn synthetic_ctor(class: &Class, factory: &FactoryCtor) -> MemberJson {
    let ret = format!("{}{}", class.name, class.generics);
    let sig = format!("new {ret}()");
    let doc = DocBlock::parse(factory.doc);
    member("new".to_string(), ret, sig, false, doc)
}

fn member(name: String, ret: String, sig: String, native: bool, doc: DocBlock) -> MemberJson {
    MemberJson {
        name,
        ret,
        sig,
        native,
        desc: inline_md_html(&doc.description),
        params: doc
            .params
            .into_iter()
            .map(|(name, desc)| ParamJson {
                name,
                desc: inline_md_html(&desc),
            })
            .collect(),
        returns: doc.returns.as_deref().map(inline_md_html),
        throws: doc
            .throws
            .into_iter()
            .map(|(ty, desc)| ThrowsJson {
                ty,
                desc: inline_md_html(&desc),
            })
            .collect(),
        since: doc.since,
        deprecated: doc.deprecated,
    }
}

#[cfg(test)]
mod tests {
    use super::render_module_json;
    use crate::extract::extract_module;

    #[test]
    fn test_render_module_json_renders_inline_code_as_html() {
        let src = "/** Header. */\n\
                   /** Returns a `Bar` from the `x` seed.\n\
                   \x20* @param x the `x` value */\n\
                   fn make(x : i32) : i32 { return x; }";
        let module = extract_module("std/test", src).expect("extract");
        let json = render_module_json(&module, "test").expect("render");
        assert!(
            json.contains("\"name\": \"make\""),
            "the function is serialised, got:\n{json}"
        );
        assert!(
            json.contains("<code>Bar</code>") && json.contains("<code>x</code>"),
            "inline `code` spans render to <code> in desc and params, got:\n{json}"
        );
        assert!(
            !json.contains('`'),
            "no literal backtick survives into the JSON, got:\n{json}"
        );
    }

    #[test]
    fn test_render_index_json_lists_modules() {
        let json = super::render_index_json(&[]).expect("render index");
        assert!(
            json.contains("\"schemaVersion\""),
            "index carries a schema version"
        );
        assert!(
            json.contains("\"modules\""),
            "index carries a modules array"
        );
    }
}
