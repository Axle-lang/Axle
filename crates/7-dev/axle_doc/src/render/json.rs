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
use crate::extract::Field;
use crate::extract::{Class, Function, Module, Trait, Visibility};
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
    traits: Vec<TraitJson>,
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
struct TraitJson {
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
        traits: module.traits.iter().map(trait_json).collect(),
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
        methods: class
            .methods
            .iter()
            .filter(|f| is_published(f))
            .map(member_from_fn)
            .collect(),
    }
}

fn trait_json(iface: &Trait) -> TraitJson {
    TraitJson {
        name: iface.name.clone(),
        generics: iface.generics.clone(),
        header: iface.header.clone(),
        description: inline_md_html(&DocBlock::parse(&iface.doc).description),
        methods: iface
            .methods
            .iter()
            .filter(|f| is_published(f))
            .map(member_from_fn)
            .collect(),
    }
}

fn field_json(field: &Field) -> FieldJson {
    FieldJson {
        name: field.name.clone(),
        ty: field.ty.clone(),
        description: inline_md_html(&DocBlock::parse(&field.doc).description),
    }
}

/// Whether a method belongs on the published surface.
///
/// Axle spells method privacy as a leading `__` — the same convention the
/// compiler materialises into `HirFunction::visibility` at build time. Fields
/// are already filtered on their declared [`Visibility`]; methods carry no
/// modifier to read, so the name is the declaration.
///
/// Without this, a container's internals ship as public API: `__insertRaw`,
/// `__rehashInto` and `__growTo` were rendered into the site's reference
/// alongside `get` and `put`, inviting callers onto helpers whose preconditions
/// only the class itself maintains.
fn is_published(f: &Function) -> bool {
    !SignatureParts::parse(&f.signature, f.native)
        .name()
        .starts_with("__")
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

    #[test]
    fn test_render_module_json_carries_full_doc_tags_exactly() {
        // Every `@`-tag DocBlock recognises must survive into the JSON
        // model with the exact text — a dropped tag (params/returns/
        // throws/since/deprecated) would silently empty a docs-site field.
        let src = "/** A util module. */\n\
                   /** Divides a by b.\n\
                   \x20* @param a the dividend\n\
                   \x20* @param b the divisor\n\
                   \x20* @return the quotient\n\
                   \x20* @throws DivByZero when b is zero\n\
                   \x20* @since 1.2\n\
                   \x20* @deprecated use div2 instead */\n\
                   fn div(a : i32, b : i32) : i32 ! DivByZero { return a / b; }";
        let module = extract_module("std/test", src).expect("extract");
        let json = render_module_json(&module, "test").expect("render");
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");

        assert_eq!(value["description"], "A util module.");
        let f = &value["freeFunctions"][0];
        assert_eq!(f["name"], "div");
        assert_eq!(f["ret"], "i32");
        assert_eq!(f["sig"], "div(a : i32, b : i32) : i32 ! DivByZero");
        assert_eq!(f["native"], false);
        assert_eq!(f["desc"], "Divides a by b.");
        assert_eq!(f["params"][0]["name"], "a");
        assert_eq!(f["params"][0]["desc"], "the dividend");
        assert_eq!(f["params"][1]["name"], "b");
        assert_eq!(f["params"][1]["desc"], "the divisor");
        assert_eq!(f["returns"], "the quotient");
        assert_eq!(f["throws"][0]["type"], "DivByZero");
        assert_eq!(f["throws"][0]["desc"], "when b is zero");
        assert_eq!(f["since"], "1.2");
        assert_eq!(f["deprecated"], "use div2 instead");
    }

    #[test]
    fn test_render_module_json_excludes_private_fields() {
        // Only `pub` fields belong in the public reference; a private
        // implementation-detail field slipping through would leak
        // internals (e.g. stdlib FFI `handle : i64`) into the docs site.
        let src = "class Point {\n\
                   pub x : i32,\n\
                   y : i32,\n\
                   }";
        let module = extract_module("std/test", src).expect("extract");
        let json = render_module_json(&module, "test").expect("render");
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");

        let fields = value["classes"][0]["fields"].as_array().expect("fields");
        assert_eq!(fields.len(), 1, "the private field must not be rendered");
        assert_eq!(fields[0]["name"], "x");
        assert_eq!(fields[0]["ty"], "i32");
    }

    #[test]
    fn test_render_module_json_folds_generic_factory_functions_into_constructor() {
        // Free functions returning `Box<…>` for a generic `Box<T>` class
        // are construction factories: they must NOT appear under
        // `freeFunctions`, and must fold into one synthetic `new`
        // constructor carrying every instantiation.
        let src = "/** Header. */\n\
                   class Box<T> {\n}\n\
                   /** Creates an empty box. */\n\
                   fn box_new_i32() : Box<i32> { return null; }\n\
                   fn box_new_string() : Box<string> { return null; }\n";
        let module = extract_module("std/test", src).expect("extract");
        let json = render_module_json(&module, "test").expect("render");
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");

        assert!(
            value.get("freeFunctions").is_none(),
            "both factory shims must be folded away, got: {value}"
        );
        let ctors = value["classes"][0]["constructors"]
            .as_array()
            .expect("constructors");
        assert_eq!(ctors.len(), 1, "one synthetic constructor for the family");
        assert_eq!(ctors[0]["name"], "new");
        assert_eq!(ctors[0]["ret"], "Box<T>");
        assert_eq!(ctors[0]["sig"], "new Box<T>()");
        assert_eq!(ctors[0]["desc"], "Creates an empty box.");
        let instantiations = value["classes"][0]["instantiations"]
            .as_array()
            .expect("instantiations");
        assert_eq!(instantiations, &["Box<i32>", "Box<string>"]);
    }
}

#[cfg(test)]
mod publish_tests {
    use super::*;

    fn method(sig: &str) -> Function {
        Function {
            doc: Vec::new(),
            native: false,
            signature: sig.to_string(),
        }
    }

    #[test]
    fn test_is_published_keeps_an_ordinary_method() {
        assert!(is_published(&method("fn get(self, i : i32) : T")));
    }

    #[test]
    fn test_is_published_drops_a_double_underscore_helper() {
        // `__growTo` / `__insertRaw` / `__rehashInto` are container internals
        // whose preconditions only the class maintains. Publishing them invites
        // a caller to violate an invariant the class never advertised.
        assert!(!is_published(&method(
            "fn __growTo(mut self, n : i32) : void"
        )));
        assert!(!is_published(&method(
            "fn __insertRaw(mut self, k : K) : void"
        )));
    }

    #[test]
    fn test_is_published_keeps_a_single_underscore_name() {
        // Only the doubled prefix is the privacy convention; a single `_` is an
        // ordinary identifier and must not be swept up with it.
        assert!(is_published(&method("fn _tick(self) : void")));
    }
}
