//! Token-walker that turns a `.axle` source file into a
//! [`Module`] containing one entry per top-level class /
//! trait / free function, plus the doc-comment block that
//! preceded each entry.
//!
//! Doc comments arrive on two channels. `///` line comments survive
//! as `Token::DocComment` and accumulate through `pending_doc`.
//! JSDoc / TS-doc `/** … */` blocks are skipped by the lexer, so
//! [`block_doc`] re-reads the raw source to recover them and the
//! walker binds each block to the declaration that immediately
//! follows it — reaching across an `@link(…)` annotation when
//! one sits between the block and the `fn`.
//!
//! Deliberately permissive: we accept anything the lexer can
//! tokenise. Malformed source survives the walk and just yields
//! less detailed entries (the bench tests for the lexer cover
//! every keyword we look for).
//!
//! ## Layout
//!
//! - `mod.rs` — pub data types ([`Module`], [`Function`], [`Class`],
//!   [`Trait`], [`Field`], [`Visibility`]), the `extract_module`
//!   entry point, the [`Walker`] struct and the `clean_doc_line`
//!   helper.
//! - `walker.rs` — `impl Walker` block with the declaration parsers
//!   (`walk`, `parse_fn_decl`, `parse_class`, `parse_trait`,
//!   `parse_class_body`, `parse_trait_body`, `parse_ctor_or_dtor`).
//! - `tokens.rs` — `impl Walker` block with the token-stream helpers
//!   (`signature_until_body_or_semi`, `skip_body_or_semi`,
//!   `skip_balanced_braces`, `try_parse_field`,
//!   `try_parse_iface_method`, `consume_generics`,
//!   `consume_until_lbrace`, `consume_identifier`, `peek_token`).
//! - `block_doc.rs` — `/** … */` source scanner ([`BlockDoc`],
//!   `scan_block_docs`, `clean_block_doc`).

mod block_doc;
mod tokens;
mod walker;

use axle_lexer::{tokenize, SpannedToken};

use block_doc::{scan_block_docs, BlockDoc};

/// One Axle source file, post-extraction.
#[derive(Debug, Default)]
pub struct Module {
    pub label: String,
    pub doc: Vec<String>,
    pub free_functions: Vec<Function>,
    pub classes: Vec<Class>,
    pub traits: Vec<Trait>,
}

impl Module {
    pub fn is_empty(&self) -> bool {
        self.free_functions.is_empty()
            && self.classes.is_empty()
            && self.traits.is_empty()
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
/// reference — private fields are implementation detail (stdlib FFI
/// `handle : i64` etc.) and would only pollute the public surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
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
    /// opening `{` — the `extends Base : TraitA, TraitB` supertype clause.
    /// Empty when the class has no parent / no traits.
    pub header: String,
    pub fields: Vec<Field>,
    pub constructors: Vec<Function>,
    pub methods: Vec<Function>,
}

#[derive(Debug, Default)]
pub struct Trait {
    pub doc: Vec<String>,
    pub name: String,
    pub generics: String,
    /// `: Foo, Bar` supertrait clause text or empty.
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
        block_docs: scan_block_docs(source),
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
    /// Every `/** … */` block recovered from the source, in order.
    /// The lexer skips block comments, so these are bound to their
    /// following declaration by byte adjacency rather than by token.
    /// The first block is claimed as the module header; the rest are
    /// attached to the declaration each immediately precedes.
    block_docs: Vec<BlockDoc>,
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
    use axle_parser::Parser;

    use super::*;

    #[test]
    fn test_extract_exception_renders_as_class() {
        // An `exception` body uses class grammar — fields, a
        // `constructor`, and methods all render like a class.
        let src = "exception Foo extends IOException {\n\
                   code : i32,\n\
                   constructor(code : i32) { self.code = code; }\n\
                   fn detail(self) : i32 { return self.code; }\n}";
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
    fn test_extract_empty_exception_defaults_to_exception_base() {
        let module = extract_module("std/test", "exception NotReady").expect("extract");
        assert_eq!(module.classes.len(), 1);
        let class = &module.classes[0];
        assert_eq!(class.name, "NotReady");
        assert_eq!(class.header, "extends Exception", "implicit Exception base");
        assert!(class.fields.is_empty());
        assert!(class.constructors.is_empty());
    }

    #[test]
    fn test_exception_grammar_coincides_with_parser() {
        // The walker's `parse_exception` deliberately re-implements the
        // parser's `exception` grammar (`axle_parser::declarations::structs`).
        // This pins the shared surface: what the real parser accepts must
        // extract to the same name/base/field/ctor shape, so the sample follows
        // the grammar.
        let src = "exception Foo extends IOException {
                   code : i32,
                   constructor(code : i32) { self.code = code; }
}";
        let tokens = axle_lexer::tokenize(src).expect("lex");
        Parser::new(tokens)
            .parse_program()
            .expect("the coincidence sample must stay parser-valid");
        let module = extract_module("std/test", src).expect("extract");
        let class = &module.classes[0];
        assert_eq!(class.name, "Foo");
        assert_eq!(class.header, "extends IOException");
        assert_eq!(class.constructors.len(), 1);
    }

    #[test]
    fn test_extract_nameless_exception_yields_no_class() {
        // Malformed input must not panic — the walker is permissive
        // and simply produces no entry.
        let module = extract_module("std/test", "exception { }").expect("extract");
        assert!(module.classes.is_empty());
    }

    #[test]
    fn test_extract_block_doc_attaches_to_free_function() {
        let src = "/** Module header. */\n\n\
                   /** Adds two numbers. */\n\
                   fn add(a : i32, b : i32) : i32 { return a + b; }";
        let module = extract_module("std/test", src).expect("extract");
        assert!(
            module.doc.iter().any(|l| l.contains("Module header")),
            "first block is the module header"
        );
        assert_eq!(module.free_functions.len(), 1);
        assert!(
            module.free_functions[0]
                .doc
                .iter()
                .any(|l| l.contains("Adds two numbers")),
            "second block attaches to the function"
        );
    }

    #[test]
    fn test_extract_block_doc_attaches_to_public_method() {
        let src = "/** Module header. */\n\n\
                   class Box {\n\
                   \x20   /** Number of items. */\n\
                   \x20   pub fn size(self) : i32 { return 0; }\n\
                   \x20   /** Visible to the file only. */\n\
                   \x20   pub(file) fn count(self) : i32 { return 0; }\n\
                   \x20   fn hidden(self) : i32 { return 0; }\n\
                   }";
        let module = extract_module("std/test", src).expect("extract");
        let methods = &module.classes[0].methods;
        let doc_of = |name: &str| {
            methods
                .iter()
                .find(|m| m.signature.starts_with(&format!("fn {name}(")))
                .map(|m| m.doc.join(" "))
                .unwrap_or_default()
        };
        assert!(doc_of("size").contains("Number of items"));
        assert!(doc_of("count").contains("Visible to the file only"));
        assert!(
            doc_of("hidden").is_empty(),
            "a neighbour's block must not bleed forward"
        );
    }

    #[test]
    fn test_extract_first_block_is_header_even_when_adjacent() {
        // No blank line / `use` / banner between the header and the
        // first declaration: the block is still the module header, not
        // the trait's doc.
        let src = "/** The framework header. */\n\
                   trait It { fn hasNext() : bool; }";
        let module = extract_module("std/test", src).expect("extract");
        assert!(module.doc.iter().any(|l| l.contains("framework header")));
        assert_eq!(module.traits.len(), 1);
        assert!(
            module.traits[0].doc.is_empty(),
            "the header must not bleed into the trait"
        );
    }

    #[test]
    fn test_extract_block_doc_crosses_link_annotation() {
        let src = "/** Header. */\n\n\
                   /** Allocates a thing. */\n\
                   @link(symbol = \"__x\")\n\
                   extern \"C\" fn make() : i32;";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.free_functions.len(), 1);
        assert!(
            module.free_functions[0]
                .doc
                .iter()
                .any(|l| l.contains("Allocates a thing")),
            "the doc reaches the fn across the @link(symbol = …) annotation"
        );
    }

    #[test]
    fn test_extract_block_doc_preserves_ts_doc_tags() {
        let src = "/** Header. */\n\
                   /** Sums two ints.\n\
                   \x20* @param a the left addend\n\
                   \x20* @return the sum */\n\
                   fn add(a : i32, b : i32) : i32 { return a + b; }";
        let module = extract_module("std/test", src).expect("extract");
        let doc = &module.free_functions[0].doc;
        assert!(doc.iter().any(|l| l == "@param a the left addend"));
        assert!(doc.iter().any(|l| l == "@return the sum"));
    }

    #[test]
    fn test_extract_block_doc_ignored_inside_string_literal() {
        // A `/*` inside a string is not a doc block.
        let src = "/** Header. */\n\
                   fn re() : string { return \"/** not a doc */\"; }";
        let module = extract_module("std/test", src).expect("extract");
        assert!(module.doc.iter().any(|l| l.contains("Header")));
        assert!(
            module.free_functions[0].doc.is_empty(),
            "string-embedded /** must not attach as a doc"
        );
    }

    #[test]
    fn test_extract_pub_field_and_generic_field_type_captured() {
        // `try_parse_field` (tokens.rs): a `pub` modifier flips visibility,
        // and the angle-depth tracking in the type scan must keep the
        // `<i32>` of a generic field type intact instead of stopping at
        // the first `,`/`;` it would hit *inside* the brackets.
        let src = "class Container {\n\
                   pub items : ArrayList<i32>,\n\
                   count : i32,\n\
                   }";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.classes.len(), 1);
        let class = &module.classes[0];
        assert_eq!(class.fields.len(), 2, "both fields captured");
        let items = class
            .fields
            .iter()
            .find(|f| f.name == "items")
            .expect("items field");
        assert_eq!(items.visibility, Visibility::Public);
        assert_eq!(items.ty, "ArrayList<i32>");
        let count = class
            .fields
            .iter()
            .find(|f| f.name == "count")
            .expect("count field");
        assert_eq!(count.visibility, Visibility::Private, "no `pub` ⇒ private");
        assert_eq!(count.ty, "i32");
    }

    #[test]
    fn test_extract_trait_generics_header_and_method_signatures() {
        // `consume_generics` (tokens.rs) must return the raw `<T>` text
        // verbatim, `consume_until_lbrace` (tokens.rs) the `: Base` clause,
        // and `try_parse_iface_method` (tokens.rs) the exact shorthand
        // signature text up to (but excluding) the terminating `;`.
        let src = "trait It<T> : Base {\n\
                   hasNext() : bool;\n\
                   get() : T;\n\
                   }";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.traits.len(), 1);
        let iface = &module.traits[0];
        assert_eq!(iface.name, "It");
        assert_eq!(iface.generics, "<T>");
        assert_eq!(iface.header, ": Base");
        assert_eq!(iface.methods.len(), 2);
        assert_eq!(iface.methods[0].signature, "hasNext() : bool");
        assert_eq!(iface.methods[1].signature, "get() : T");
    }

    #[test]
    fn test_extract_constructor_with_error_set_signature() {
        // `parse_ctor_or_dtor` (walker.rs) must splice the `constructor`
        // keyword back onto the parenthesised parameter list *and* the
        // trailing `! ErrorType` error-set clause.
        let src = "class C {\n\
                   constructor(code : i32) ! Oops { self.code = code; }\n\
                   }";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.classes.len(), 1);
        let class = &module.classes[0];
        assert_eq!(class.constructors.len(), 1);
        assert_eq!(
            class.constructors[0].signature,
            "constructor(code : i32) ! Oops"
        );
    }

    #[test]
    fn test_extract_native_generic_function_angle_depth_tracked() {
        // `signature_until_body_or_semi` tracks paren AND angle depth
        // together: a generic parameter type (`Ptr<T>`) inside the parameter
        // list must not be mistaken for the function's own `<T>` closing, and
        // the `;` must still end the scan at depth 0.
        let src = "extern \"C\" fn make<T>(x : Ptr<T>, y : i32) : T;";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.free_functions.len(), 1);
        let f = &module.free_functions[0];
        assert!(f.native);
        assert_eq!(f.signature, "fn make<T>(x : Ptr<T>, y : i32) : T");
    }

    #[test]
    fn test_extract_class_skips_non_field_identifier_then_parses_next_field() {
        // `try_parse_field` restores its cursor on a shape mismatch (an
        // identifier with no `:` behind it); `parse_class_body` must then
        // advance past just that token and still recover the real field that
        // follows, rather than eating the next field's tokens.
        let src = "class C {\n\
                   stray\n\
                   name : string,\n\
                   }";
        let module = extract_module("std/test", src).expect("extract");
        let class = &module.classes[0];
        assert_eq!(class.fields.len(), 1, "only the real field is captured");
        assert_eq!(class.fields[0].name, "name");
        assert_eq!(class.fields[0].ty, "string");
    }

    #[test]
    fn test_extract_block_doc_not_attached_across_non_blank_gap() {
        // `seed_block_doc` (walker.rs) only binds a `/** … */` block when
        // the gap to the next declaration is pure whitespace. A stray
        // statement between the block and the following `fn` must leave
        // that function's doc empty rather than bleeding the block through.
        let src = "fn noop() : i32 { return 0; }\n\n\
                   /** Should not attach. */\n\
                   let x = 1;\n\
                   fn add() : i32 { return 1; }";
        let module = extract_module("std/test", src).expect("extract");
        assert_eq!(module.free_functions.len(), 2);
        assert!(
            module.free_functions[1].doc.is_empty(),
            "a block doc separated by a non-blank gap must not attach, got {:?}",
            module.free_functions[1].doc
        );
    }
}
