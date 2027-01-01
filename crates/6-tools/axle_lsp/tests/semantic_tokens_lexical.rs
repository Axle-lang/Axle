//! The colour a name or a keyword gets from the lexical layer, and the HIR
//! facts that now refine it: struct / class / enum told apart, `self` and the
//! literals in their own types, and the `mutable` modifier.
//!
//! Every index is derived from the advertised legend, never a literal, so the
//! tests state what a token *is* and stay correct if the legend grows.

use tower_lsp::lsp_types::{
    Position, Range, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::semantic_tokens::{self, legend};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

/// One decoded token: where it starts and what it carries.
#[derive(Debug, Clone, Copy)]
struct Painted {
    line: u32,
    character: u32,
    length: u32,
    ty: u32,
    mods: u32,
}

fn decode(toks: &SemanticTokens) -> Vec<Painted> {
    let mut out = Vec::new();
    let (mut line, mut character) = (0u32, 0u32);
    for t in &toks.data {
        if t.delta_line == 0 {
            character += t.delta_start;
        } else {
            line += t.delta_line;
            character = t.delta_start;
        }
        out.push(Painted {
            line,
            character,
            length: t.length,
            ty: t.token_type,
            mods: t.token_modifiers_bitset,
        });
    }
    out
}

/// The legend index of `ty`.
fn type_index(ty: &SemanticTokenType) -> u32 {
    legend()
        .token_types
        .iter()
        .position(|t| t == ty)
        .expect("type in legend") as u32
}

/// The single-bit mask of modifier `m`.
fn mod_bit(m: &SemanticTokenModifier) -> u32 {
    1 << legend()
        .token_modifiers
        .iter()
        .position(|x| x == m)
        .expect("modifier in legend")
}

fn custom_type(id: &'static str) -> u32 {
    type_index(&SemanticTokenType::new(id))
}

fn custom_mod(id: &'static str) -> u32 {
    mod_bit(&SemanticTokenModifier::new(id))
}

/// A source and the tokens the server sends for it.
struct Scene {
    src: &'static str,
    tokens: Vec<Painted>,
}

impl Scene {
    fn of(src: &'static str) -> Self {
        let tokens = decode(&semantic_tokens::tokens(&doc_with(src)));
        Self { src, tokens }
    }

    /// The `(line, UTF-16 column)` of `needle` plus `within` bytes, counted the
    /// way the wire counts: in UTF-16 code units from the start of the line.
    fn position(&self, needle: &str, within: usize) -> (u32, u32) {
        let idx = self.src.find(needle).expect("needle present") + within;
        let line = self.src[..idx].matches('\n').count() as u32;
        let line_start = self.src[..idx].rfind('\n').map_or(0, |n| n + 1);
        let character = self.src[line_start..idx].encode_utf16().count() as u32;
        (line, character)
    }

    fn token(&self, needle: &str, within: usize) -> Option<Painted> {
        let (line, character) = self.position(needle, within);
        self.tokens
            .iter()
            .copied()
            .find(|t| t.line == line && t.character == character)
    }

    fn expect_token(&self, needle: &str, within: usize) -> Painted {
        self.token(needle, within).unwrap_or_else(|| {
            panic!(
                "no token at `{needle}`+{within}; the server sent {:?}",
                self.tokens
            )
        })
    }
}

#[test]
fn keyword_carries_no_control_flow_modifier_but_if_and_return_do() {
    let scene =
        Scene::of("fn pick(flag : bool) : i32 {\n  if (flag) { return 1; }\n  return 0;\n}\n");
    let keyword = type_index(&SemanticTokenType::KEYWORD);
    let control_flow = custom_mod("controlFlow");

    let declaration = scene.expect_token("fn pick", 0);
    assert_eq!(declaration.ty, keyword, "`fn` is a keyword");
    assert_eq!(
        declaration.mods & control_flow,
        0,
        "`fn` moves no control, got bits {:#b}",
        declaration.mods
    );

    let branch = scene.expect_token("if (", 0);
    assert_eq!(branch.ty, keyword);
    assert_eq!(branch.length, 2);
    assert_ne!(branch.mods & control_flow, 0, "`if` is control flow");

    let exit = scene.expect_token("return 1", 0);
    assert_eq!(exit.ty, keyword);
    assert_ne!(exit.mods & control_flow, 0, "`return` is control flow");
}

#[test]
fn unsafe_keyword_carries_the_unsafe_modifier_only() {
    let scene = Scene::of("fn main() : void { unsafe { } }");
    let word = scene.expect_token("unsafe", 0);
    assert_eq!(word.ty, type_index(&SemanticTokenType::KEYWORD));
    assert_ne!(word.mods & custom_mod("unsafe"), 0, "`unsafe` is marked");
    assert_eq!(word.mods & custom_mod("controlFlow"), 0);
}

#[test]
fn ownership_words_carry_the_ownership_modifier_and_declarations_do_not() {
    let scene = Scene::of("fn main() : void { var count : i32 = 0; let fixed : i32 = 1; }");
    let keyword = type_index(&SemanticTokenType::KEYWORD);
    let ownership = custom_mod("ownership");

    let var = scene.expect_token("var count", 0);
    assert_eq!(var.ty, keyword);
    assert_ne!(var.mods & ownership, 0, "`var` is an ownership word");

    let binding = scene.expect_token("let fixed", 0);
    assert_eq!(binding.ty, keyword);
    assert_eq!(binding.mods & ownership, 0, "`let` owns nothing new");
}

#[test]
fn use_path_segments_are_modules_and_imported_names_follow_their_spelling() {
    let scene = Scene::of(
        "use std::collections::HashMap;
use std::math::{absI, MAX_LEVEL};
",
    );
    let namespace = type_index(&SemanticTokenType::NAMESPACE);
    let class = type_index(&SemanticTokenType::CLASS);
    let function = type_index(&SemanticTokenType::FUNCTION);
    let variable = type_index(&SemanticTokenType::VARIABLE);

    assert_eq!(scene.expect_token("collections", 0).ty, namespace);
    assert_eq!(scene.expect_token("HashMap", 0).ty, class);
    assert_eq!(scene.expect_token("absI", 0).ty, function);
    assert_eq!(scene.expect_token("MAX_LEVEL", 0).ty, variable);
}

#[test]
fn primitive_type_names_are_builtin_types() {
    let scene = Scene::of(
        "fn half(x : f64) : f64 { return x; }\nfn name(s : string) : string { return s; }",
    );
    let builtin = custom_type("builtinType");
    for (needle, within) in [("f64)", 0), ("f64 {", 0), ("string)", 0), ("string {", 0)] {
        let token = scene.expect_token(needle, within);
        assert_eq!(token.ty, builtin, "`{needle}` is a builtin type");
    }
}

#[test]
fn void_is_written_where_a_type_is_and_painted_as_one() {
    let scene = Scene::of("fn main() : void { }");
    let token = scene.expect_token("void", 0);
    assert_eq!(token.ty, custom_type("builtinType"));
}

#[test]
fn simd_sugar_is_a_builtin_type_over_its_whole_spelling() {
    let scene = Scene::of("fn lanes(v : i32x4) : void { }");
    let token = scene.expect_token("i32x4", 0);
    assert_eq!(token.ty, custom_type("builtinType"));
    assert_eq!(token.length, "i32x4".len() as u32);
}

#[test]
fn annotation_is_a_decorator_including_the_at_sign() {
    let scene = Scene::of("@float(fast)\nfn scale(x : f64) : f64 { return x; }\n");
    let token = scene.expect_token("@float", 0);
    assert_eq!(token.ty, type_index(&SemanticTokenType::DECORATOR));
    assert_eq!(token.length, "@float".len() as u32, "the `@` is painted");
}

#[test]
fn class_name_in_an_annotation_and_after_extends_is_a_class() {
    let scene = Scene::of(
        "class Animal { n : i32 }\nclass Dog extends Animal { m : i32 }\nfn main() : void { let a : Animal = new Animal(); }\n",
    );
    let class = type_index(&SemanticTokenType::CLASS);
    let declaration = mod_bit(&SemanticTokenModifier::DECLARATION);

    let base = scene.expect_token("extends Animal", "extends ".len());
    assert_eq!(base.ty, class, "the base class is a class");
    assert_eq!(base.mods & declaration, 0, "a mention is not a declaration");

    let annotation = scene.expect_token(": Animal =", 2);
    assert_eq!(annotation.ty, class, "`let a : Animal` names a class");
}

#[test]
fn trait_in_a_conformance_clause_is_an_interface() {
    let scene = Scene::of(
        "trait Shape { fn area(self) : i32; }\nclass Sq : Shape { s : i32, fn area(self) : i32 { return self.s; } }\nfn main() : void { }\n",
    );
    let interface = type_index(&SemanticTokenType::INTERFACE);
    let declaration = mod_bit(&SemanticTokenModifier::DECLARATION);

    let clause = scene.expect_token(": Shape {", 2);
    assert_eq!(clause.ty, interface, "`class Sq : Shape` names a trait");
    assert_eq!(clause.mods & declaration, 0);

    let head = scene.expect_token("trait Shape", "trait ".len());
    assert_eq!(head.ty, interface);
    assert_ne!(
        head.mods & declaration,
        0,
        "the trait head is a declaration"
    );

    let keyword = scene.expect_token("fn area(self) : i32;", 0);
    assert_eq!(
        keyword.ty,
        type_index(&SemanticTokenType::KEYWORD),
        "the `fn` of a trait method keeps the keyword colour"
    );
    let method = scene.expect_token("fn area(self) : i32;", "fn ".len());
    assert_eq!(method.ty, type_index(&SemanticTokenType::METHOD));
}

#[test]
fn struct_class_and_enum_are_three_distinct_types() {
    let scene = Scene::of(
        "struct Vec2 { x : i32, y : i32 }\nclass Body { m : i32 }\nenum Color { Red, Green }\nfn f(v : Vec2, b : Body, c : Color) : void { }\n",
    );
    let structure = type_index(&SemanticTokenType::STRUCT);
    let class = type_index(&SemanticTokenType::CLASS);
    let enumeration = type_index(&SemanticTokenType::ENUM);
    let declaration = mod_bit(&SemanticTokenModifier::DECLARATION);

    for (needle, within, expected) in [
        ("Vec2 {", 0, structure),
        ("Body {", 0, class),
        ("Color {", 0, enumeration),
    ] {
        let head = scene.expect_token(needle, within);
        assert_eq!(head.ty, expected, "declaration head `{needle}`");
        assert_ne!(head.mods & declaration, 0, "`{needle}` is a declaration");
    }
    for (needle, expected) in [
        ("v : Vec2", structure),
        ("b : Body", class),
        ("c : Color", enumeration),
    ] {
        let mention = scene.expect_token(needle, 4);
        assert_eq!(mention.ty, expected, "annotation `{needle}`");
        assert_eq!(mention.mods & declaration, 0);
    }
}

#[test]
fn self_and_the_literals_have_their_own_types() {
    let scene = Scene::of(
        "class Holder { v : i32, fn get(self) : i32 { return self.v; } }\nfn yes() : bool { return true; }\nfn no() : bool { return false; }\nfn empty() : void { var s : string | null = null; }\n",
    );
    let self_keyword = custom_type("selfKeyword");
    let boolean = custom_type("boolean");

    assert_eq!(scene.expect_token("self.v", 0).ty, self_keyword);
    assert_eq!(
        scene.expect_token("(self)", 1).ty,
        self_keyword,
        "the receiver in the signature is `self` too"
    );
    assert_eq!(scene.expect_token("true;", 0).ty, boolean);
    assert_eq!(scene.expect_token("false;", 0).ty, boolean);
    assert_eq!(
        scene.expect_token("= null;", 2).ty,
        custom_type("nullLiteral")
    );
}

#[test]
fn mutable_modifier_follows_var_declarations_and_their_uses() {
    let scene = Scene::of("fn main() : void { var s = \"ab\"; let t = s; let u = t; }");
    let variable = type_index(&SemanticTokenType::VARIABLE);
    let declaration = mod_bit(&SemanticTokenModifier::DECLARATION);
    let mutable = custom_mod("mutable");

    let var_declaration = scene.expect_token("s =", 0);
    assert_eq!(var_declaration.ty, variable);
    assert_ne!(var_declaration.mods & declaration, 0);
    assert_ne!(var_declaration.mods & mutable, 0, "`var s` is mutable");

    let var_use = scene.expect_token("= s;", 2);
    assert_eq!(var_use.ty, variable);
    assert_ne!(var_use.mods & mutable, 0, "a read of `s` stays mutable");

    let let_declaration = scene.expect_token("t = s", 0);
    assert_ne!(let_declaration.mods & declaration, 0);
    assert_eq!(let_declaration.mods & mutable, 0, "`let t` is not mutable");

    let let_use = scene.expect_token("= t;", 2);
    assert_eq!(let_use.ty, variable);
    assert_eq!(let_use.mods & mutable, 0, "a read of `t` is not mutable");
}

#[test]
fn mutable_modifier_follows_mut_parameters() {
    let scene = Scene::of(
        "class Tally { n : i32 }\nfn peek(mut b : Tally) : i32 { return b.n; }\nfn look(c : Tally) : i32 { return c.n; }\n",
    );
    let parameter = type_index(&SemanticTokenType::PARAMETER);
    let declaration = mod_bit(&SemanticTokenModifier::DECLARATION);
    let mutable = custom_mod("mutable");

    let prefix = scene.expect_token("mut b", 0);
    assert_eq!(
        prefix.ty,
        type_index(&SemanticTokenType::KEYWORD),
        "`mut` is a keyword, not the parameter"
    );
    let mut_declaration = scene.expect_token("b : Tally", 0);
    assert_eq!(mut_declaration.ty, parameter);
    assert_ne!(mut_declaration.mods & declaration, 0);
    assert_ne!(mut_declaration.mods & mutable, 0, "`mut b` is mutable");
    let mut_use = scene.expect_token("b.n", 0);
    assert_eq!(mut_use.ty, parameter);
    assert_ne!(mut_use.mods & mutable, 0, "a read of `b` stays mutable");

    let plain_declaration = scene.expect_token("c : Tally", 0);
    assert_ne!(plain_declaration.mods & declaration, 0);
    assert_eq!(plain_declaration.mods & mutable, 0, "`c` is not mutable");
    let plain_use = scene.expect_token("c.n", 0);
    assert_eq!(plain_use.mods & mutable, 0);
}

#[test]
fn field_declaration_sits_on_the_name_not_the_visibility_keyword() {
    let scene = Scene::of("class Box<T> { pub(file) v : T }");
    let modifier = scene.expect_token("pub(file)", 0);
    assert_eq!(
        modifier.ty,
        type_index(&SemanticTokenType::KEYWORD),
        "`pub` keeps the keyword colour"
    );
    let field = scene.expect_token("v : T", 0);
    assert_eq!(field.ty, type_index(&SemanticTokenType::PROPERTY));
    assert_ne!(field.mods & mod_bit(&SemanticTokenModifier::DECLARATION), 0);
    let annotation = scene.expect_token("T }", 0);
    assert_eq!(
        annotation.ty,
        type_index(&SemanticTokenType::TYPE_PARAMETER)
    );
}

#[test]
fn hir_token_wins_over_the_lexical_guess_on_the_same_spelling() {
    // A field named like a class is a property: sema's declaration token is
    // first at that position, and the lexical layer would call it a class.
    let scene =
        Scene::of("class Foo { n : i32 }\nclass Holder { Foo : i32 }\nfn main() : void { }\n");
    let field = scene.expect_token("{ Foo :", 2);
    assert_eq!(field.ty, type_index(&SemanticTokenType::PROPERTY));
    assert_ne!(field.mods & mod_bit(&SemanticTokenModifier::DECLARATION), 0);
}

#[test]
fn keyword_text_in_a_string_or_a_comment_is_not_painted() {
    let scene = Scene::of(
        "fn main() : void {\n  // if else class f64\n  let s = \"if else class f64\";\n}\n",
    );
    assert!(
        scene.tokens.iter().all(|t| t.line != 1),
        "a comment line carries no token: {:?}",
        scene.tokens
    );
    let (_, quote) = scene.position("\"if", 0);
    let string = type_index(&SemanticTokenType::STRING);
    assert!(
        scene
            .tokens
            .iter()
            .filter(|t| t.line == 2 && t.character >= quote)
            .all(|t| t.ty == string),
        "only the literal itself may be painted from its opening quote: {:?}",
        scene.tokens
    );
}

#[test]
fn lexical_columns_count_utf16_units_after_multibyte_text() {
    let src = "fn run(flag : bool) : void { let s = \"é😀\"; if (flag) { return; } }";
    let scene = Scene::of(src);
    let byte_column = src.find("if (flag)").expect("branch present") as u32;
    let (_, character) = scene.position("if (flag)", 0);
    assert_ne!(
        character, byte_column,
        "the fixture must make bytes and UTF-16 units disagree"
    );
    let branch = scene.expect_token("if (flag)", 0);
    assert_eq!(branch.length, 2);
    assert_eq!(branch.ty, type_index(&SemanticTokenType::KEYWORD));
}

#[test]
fn range_request_keeps_the_lexical_tokens_of_its_lines() {
    let src = "fn a() : void { }\nfn b() : void { }\n";
    let doc = doc_with(src);
    let range = Range::new(Position::new(1, 0), Position::new(1, 100));
    let decoded = decode(&semantic_tokens::tokens_in_range(&doc, range));
    let keyword = type_index(&SemanticTokenType::KEYWORD);
    assert!(
        decoded
            .iter()
            .any(|t| t.line == 1 && t.character == 0 && t.ty == keyword),
        "`fn` of line 1 must be in the window: {decoded:?}"
    );
    assert!(decoded.iter().all(|t| t.line == 1), "{decoded:?}");
}
