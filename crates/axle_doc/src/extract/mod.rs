//! Token-walker that turns a `.axle` source file into a
//! [`Module`] containing one entry per top-level class /
//! interface / free function, plus the doc-comment block that
//! preceded each entry.
//!
//! Deliberately permissive: we accept anything the lexer can
//! tokenise. Malformed source survives the walk and just yields
//! less detailed entries (the bench tests for the lexer cover
//! every keyword we look for).
//!
//! ## Layout
//!
//! - `mod.rs` — pub data types ([`Module`], [`Function`], [`Class`],
//!   [`Interface`], [`Field`], [`Visibility`]), the `extract_module`
//!   entry point, the [`Walker`] struct and the `clean_doc_line`
//!   helper.
//! - `walker.rs` — `impl Walker` block with the declaration parsers
//!   (`walk`, `parse_fn_decl`, `parse_class`, `parse_interface`,
//!   `parse_class_body`, `parse_interface_body`, `parse_ctor_or_dtor`).
//! - `tokens.rs` — `impl Walker` block with the token-stream helpers
//!   (`signature_until_body_or_semi`, `skip_body_or_semi`,
//!   `skip_balanced_braces`, `try_parse_field`,
//!   `try_parse_iface_method`, `consume_generics`,
//!   `consume_until_lbrace`, `consume_identifier`, `peek_token`).

mod tokens;
mod walker;

use axle_lexer::{tokenize, SpannedToken};

/// One Axle source file, post-extraction.
#[derive(Debug, Default)]
pub struct Module {
    pub label: String,
    pub doc: Vec<String>,
    pub free_functions: Vec<Function>,
    pub classes: Vec<Class>,
    pub interfaces: Vec<Interface>,
}

impl Module {
    pub fn is_empty(&self) -> bool {
        self.free_functions.is_empty()
            && self.classes.is_empty()
            && self.interfaces.is_empty()
            && self.doc.is_empty()
    }
}

#[derive(Debug)]
pub struct Function {
    pub doc: Vec<String>,
    pub native: bool,
    pub signature: String,
}

/// Per-field declared visibility. Matches the parser default
/// (`axle_parser::declarations::structs::parse_field_modifiers`):
/// no modifier ⇒ **Private**. Only `Public` reaches the rendered
/// reference — private / protected fields are implementation
/// detail (stdlib FFI `handle : i64` etc.) and would only pollute
/// the public surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Protected,
    Private,
}

#[derive(Debug)]
pub struct Field {
    pub doc: Vec<String>,
    pub visibility: Visibility,
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Default)]
pub struct Class {
    pub doc: Vec<String>,
    pub name: String,
    pub generics: String,
    /// Raw header text between the class name + generics and the
    /// opening `{` — usually `extends Foo` or `implements Bar, Baz`
    /// or both. Empty when the class has no parent / no interfaces.
    pub header: String,
    pub fields: Vec<Field>,
    pub constructors: Vec<Function>,
    pub destructors: Vec<Function>,
    pub methods: Vec<Function>,
}

#[derive(Debug, Default)]
pub struct Interface {
    pub doc: Vec<String>,
    pub name: String,
    pub generics: String,
    /// `extends Foo, Bar` text or empty.
    pub header: String,
    pub methods: Vec<Function>,
}

pub fn extract_module(label: &str, source: &str) -> Result<Module, String> {
    let tokens = tokenize(source).map_err(|errs| {
        errs.iter()
            .map(|e| format!("{}: {}", e.span.start(), e.message))
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let mut module = Module {
        label: label.to_string(),
        ..Module::default()
    };
    let mut walker = Walker {
        tokens: &tokens,
        idx: 0,
        source,
        pending_doc: Vec::new(),
        module_doc_consumed: false,
    };
    walker.walk(&mut module);
    Ok(module)
}

/// Shared parser state. Defined here so both `walker.rs` and
/// `tokens.rs` impl blocks can reach the private fields directly
/// (Rust child modules see the parent's private items).
struct Walker<'a> {
    tokens: &'a [SpannedToken],
    idx: usize,
    source: &'a str,
    pending_doc: Vec<String>,
    /// True after we've absorbed the first run of `///` lines as
    /// the module-level doc (or decided there isn't one). Stops
    /// us reattaching the module preamble to the first declaration.
    module_doc_consumed: bool,
}

/// Strip the leading `///` and at most one space — `/// foo`
/// becomes `foo`, `///   foo` becomes `  foo` (we only eat one
/// space so intentional indentation in the comment survives).
fn clean_doc_line(raw: &str) -> String {
    let stripped = raw.trim_start_matches("///");
    if let Some(rest) = stripped.strip_prefix(' ') {
        rest.to_string()
    } else {
        stripped.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_exception_renders_as_class() {
        // An `exception` body uses class grammar — fields, a
        // `constructor`, and methods all render like a class.
        let src = "exception Foo extends IOException {\n\
                   code : i32,\n\
                   constructor(code : i32) { this.code = code; }\n\
                   fn detail() : i32 { return this.code; }\n}";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.classes.len(), 1, "exception renders as one class");
        let class = &module.classes[0];
        assert_eq!(class.name, "Foo");
        assert_eq!(class.header, "extends IOException");
        assert!(class
            .fields
            .iter()
            .any(|f| f.name == "code" && f.ty == "i32"));
        assert_eq!(class.constructors.len(), 1, "the body constructor");
        assert!(class.methods.iter().any(|m| m.signature.contains("detail")));
    }

    #[test]
    fn test_extract_empty_exception_defaults_to_extends_exception() {
        let module = extract_module("std/test", "exception NotReady").expect("extract");
        assert_eq!(module.classes.len(), 1);
        let class = &module.classes[0];
        assert_eq!(class.name, "NotReady");
        assert_eq!(class.header, "extends Exception", "implicit Exception base");
        assert!(class.fields.is_empty());
        assert!(class.constructors.is_empty());
    }

    #[test]
    fn test_extract_nameless_exception_yields_no_class() {
        // Malformed input must not panic — the walker is permissive
        // and simply produces no entry.
        let module = extract_module("std/test", "exception { }").expect("extract");
        assert!(module.classes.is_empty());
    }
}
