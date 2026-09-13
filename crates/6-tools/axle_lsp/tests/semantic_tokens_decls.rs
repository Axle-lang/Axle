//! Verify declaration colouring + token modifiers.
//!
//! Every index here is derived from the advertised legend, never a literal
//! — the test asserts *semantics* (a CLASS token carrying the declaration
//! modifier), so it stays correct if the legend order ever changes.

use tower_lsp::lsp_types::{SemanticTokenModifier, SemanticTokenType, SemanticTokens};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::semantic_tokens::{self, legend};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

/// Decode the LSP delta-encoded vector into absolute
/// `(line, character, length, token_type, modifier_bitset)` tuples.
fn decode(toks: &SemanticTokens) -> Vec<(u32, u32, u32, u32, u32)> {
    let mut out = Vec::new();
    let (mut line, mut character) = (0u32, 0u32);
    for t in &toks.data {
        if t.delta_line == 0 {
            character += t.delta_start;
        } else {
            line += t.delta_line;
            character = t.delta_start;
        }
        out.push((
            line,
            character,
            t.length,
            t.token_type,
            t.token_modifiers_bitset,
        ));
    }
    out
}

/// The legend index of `ty` — what a token of that type carries in its
/// `token_type` slot.
fn type_index(ty: &SemanticTokenType) -> u32 {
    legend()
        .token_types
        .iter()
        .position(|t| t == ty)
        .expect("type in legend") as u32
}

/// The single-bit mask a token sets when it carries modifier `m`.
fn mod_bit(m: &SemanticTokenModifier) -> u32 {
    1 << legend()
        .token_modifiers
        .iter()
        .position(|x| x == m)
        .expect("modifier in legend")
}

#[test]
fn class_head_is_a_class_declaration_token() {
    let src = "class Point { x : i32, y : i32 } fn main() : void { }";
    let decoded = decode(&semantic_tokens::tokens(&doc_with(src)));

    let class = type_index(&SemanticTokenType::CLASS);
    let decl = mod_bit(&SemanticTokenModifier::DECLARATION);
    let hit = decoded
        .iter()
        .find(|(_, _, len, ty, _)| *ty == class && *len == 5);
    let (_, _, _, _, mods) =
        hit.unwrap_or_else(|| panic!("no CLASS token for `Point` in {decoded:?}"));
    assert!(
        mods & decl != 0,
        "CLASS head must carry the declaration modifier, got bits {mods:#b}"
    );
}

#[test]
fn fields_are_property_declarations() {
    let src = "class Point { x : i32, y : i32 }";
    let decoded = decode(&semantic_tokens::tokens(&doc_with(src)));

    let property = type_index(&SemanticTokenType::PROPERTY);
    let decl = mod_bit(&SemanticTokenModifier::DECLARATION);
    let props: Vec<_> = decoded
        .iter()
        .filter(|(_, _, _, ty, mods)| *ty == property && mods & decl != 0)
        .collect();
    assert_eq!(
        props.len(),
        2,
        "both fields must be declaration PROPERTY tokens, got {props:?}"
    );
}

#[test]
fn parameter_declaration_carries_declaration_modifier() {
    let src = "fn dist(p : i32) : i32 { return p; }";
    let decoded = decode(&semantic_tokens::tokens(&doc_with(src)));

    let parameter = type_index(&SemanticTokenType::PARAMETER);
    let decl = mod_bit(&SemanticTokenModifier::DECLARATION);
    // The declaration token (`p` in the header) carries the modifier; the
    // use (`return p`) is a bare parameter token with no modifier.
    let has_decl = decoded
        .iter()
        .any(|(_, _, _, ty, mods)| *ty == parameter && mods & decl != 0);
    assert!(
        has_decl,
        "missing declaration PARAMETER token in {decoded:?}"
    );
}

#[test]
fn generic_function_type_parameter_is_a_declaration() {
    let src = "fn id<T>(x : T) : T { return x; }";
    let decoded = decode(&semantic_tokens::tokens(&doc_with(src)));

    let tparam = type_index(&SemanticTokenType::TYPE_PARAMETER);
    let decl = mod_bit(&SemanticTokenModifier::DECLARATION);
    // Only the `<T>` declaration is coloured; the `T`s in the parameter /
    // return annotations are not (type annotations carry no token), so the
    // document holds exactly one TYPE_PARAMETER token.
    let params: Vec<_> = decoded
        .iter()
        .filter(|(_, _, _, ty, _)| *ty == tparam)
        .collect();
    assert_eq!(
        params.len(),
        1,
        "the generic parameter `<T>` must yield one TYPE_PARAMETER token, got {params:?}"
    );
    let (_, _, len, _, mods) = params[0];
    assert!(
        *len == 1 && mods & decl != 0,
        "`T` must be a length-1 declaration TYPE_PARAMETER, got len {len} bits {mods:#b}"
    );
}

#[test]
fn generic_class_type_parameter_is_a_declaration() {
    let src = "class Box<T> { pub(file) v : T }";
    let decoded = decode(&semantic_tokens::tokens(&doc_with(src)));

    let tparam = type_index(&SemanticTokenType::TYPE_PARAMETER);
    let decl = mod_bit(&SemanticTokenModifier::DECLARATION);
    let hit = decoded
        .iter()
        .find(|(_, _, _, ty, mods)| *ty == tparam && mods & decl != 0);
    assert!(
        hit.is_some(),
        "the class generic parameter `<T>` must be a declaration TYPE_PARAMETER, got {decoded:?}"
    );
}

#[test]
fn function_name_is_a_definition() {
    let src = "fn main() : void { }";
    let decoded = decode(&semantic_tokens::tokens(&doc_with(src)));

    let function = type_index(&SemanticTokenType::FUNCTION);
    let decl = mod_bit(&SemanticTokenModifier::DECLARATION);
    let def = mod_bit(&SemanticTokenModifier::DEFINITION);
    let hit = decoded
        .iter()
        .find(|(_, _, len, ty, _)| *ty == function && *len == 4);
    let (_, _, _, _, mods) =
        hit.unwrap_or_else(|| panic!("no FUNCTION token for `main` in {decoded:?}"));
    assert!(
        mods & decl != 0 && mods & def != 0,
        "`main` must be a declaration + definition, got bits {mods:#b}"
    );
}
