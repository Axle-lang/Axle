//! P2 handler tests: inlay hints and semantic tokens.

use tower_lsp::lsp_types::{Position, Range};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{inlay_hints, semantic_tokens};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

// -- Inlay hints -----------------------------------------------------

#[test]
fn inlay_hints_emit_type_before_equals_for_let() {
    let src = "fn main() : void { let x = 42; let y = 3.14; }";
    let doc = doc_with(src);
    let range = Range {
        start: Position::new(0, 0),
        end: Position::new(2, 0),
    };
    let hints = inlay_hints::hints_in_range(&doc, range);
    assert!(
        hints.len() >= 2,
        "expected >= 2 inlay hints, got {}: {:?}",
        hints.len(),
        hints
    );
    // Each hint should mention a primitive type.
    for h in &hints {
        let label = match &h.label {
            tower_lsp::lsp_types::InlayHintLabel::String(s) => s.clone(),
            other => panic!("expected String label, got {:?}", other),
        };
        assert!(
            label.contains("i32") || label.contains("f64") || label.contains(":"),
            "hint label looks malformed: {}",
            label
        );
    }
}

#[test]
fn inlay_hints_skip_lets_outside_visible_range() {
    let src = "\
fn a() : void { let x = 1; }
fn b() : void { let y = 2; }
fn c() : void { let z = 3; }
";
    let doc = doc_with(src);
    // Only the second fn line.
    let range = Range {
        start: Position::new(1, 0),
        end: Position::new(2, 0),
    };
    let hints = inlay_hints::hints_in_range(&doc, range);
    // We should see y but not x or z.
    assert_eq!(
        hints.len(),
        1,
        "expected exactly 1 hint in the visible range, got {}",
        hints.len()
    );
}

#[test]
fn inlay_hints_only_for_inferred_lets() {
    // A declaration that already spells its type gets NO hint (the `: T`
    // would just duplicate the annotation already on screen); only the
    // inferred `let b` / `let d` are hinted.
    let src =
        "fn main() : void { let mut a : i64 = 1; let mut b = 2; let mut c : f64 = 3.0; let d = 4.0; }";
    let doc = doc_with(src);
    let range = Range {
        start: Position::new(0, 0),
        end: Position::new(1, 0),
    };
    let hints = inlay_hints::hints_in_range(&doc, range);
    assert_eq!(
        hints.len(),
        2,
        "expected hints only on the 2 inferred decls (b, d), got {}: {:?}",
        hints.len(),
        hints
    );
}

#[test]
fn inlay_hints_no_duplicate_per_declaration() {
    // Regression: one inferred decl must produce exactly one hint — never
    // a stack of `: T : T : T` at the same anchor.
    let src = "fn main() : void { let x = 7; }";
    let doc = doc_with(src);
    let range = Range {
        start: Position::new(0, 0),
        end: Position::new(1, 0),
    };
    let hints = inlay_hints::hints_in_range(&doc, range);
    assert_eq!(
        hints.len(),
        1,
        "expected exactly one hint for one inferred decl, got {:?}",
        hints
    );
}

// -- Semantic tokens --------------------------------------------------

#[test]
fn semantic_tokens_produce_non_empty_output_for_real_program() {
    let src = "fn main() : i32 { let x = 42; return x; }";
    let doc = doc_with(src);
    let toks = semantic_tokens::tokens(&doc);
    assert!(
        !toks.data.is_empty(),
        "expected at least one semantic token, got empty"
    );
    // Every entry must have a valid tokenType index.
    let legend = semantic_tokens::token_types();
    for t in &toks.data {
        assert!(
            (t.token_type as usize) < legend.len(),
            "token_type {} out of range (legend has {})",
            t.token_type,
            legend.len()
        );
    }
}

#[test]
fn semantic_tokens_legend_is_nonempty() {
    let types = semantic_tokens::token_types();
    assert!(!types.is_empty());
}
