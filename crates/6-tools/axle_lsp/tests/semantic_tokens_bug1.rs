//! Regression guard for BUG-1: in a real multi-file project, identifiers
//! must be coloured — they used to render white.
//!
//! Two root causes, both fixed in `semantic_tokens::decls`:
//!   * a local binding emitted a `VARIABLE` token covering its *entire*
//!     `let` statement, overlapping (and, since overlapping semantic
//!     tokens render as the outermost, whitening) every identifier on the
//!     line — the call, its receiver, its arguments;
//!   * a global binding's token sat on the `let` / `const` keyword instead
//!     of the name.
//!
//! Both are anchored on the binding's name identifier.

use std::fs;
use std::path::PathBuf;
use std::process;

use tower_lsp::lsp_types::SemanticTokens;

use axle_lsp::analysis::analyze_project;
use axle_lsp::document::Document;
use axle_lsp::semantic_tokens;
use axle_project::discover;

fn scratch_src(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("axle_lsp_b1_{}_{}", process::id(), tag))
        .join("src");
    fs::create_dir_all(&dir).expect("create scratch src");
    dir
}

fn decode(toks: &SemanticTokens) -> Vec<(u32, u32, u32, u32, u32)> {
    let mut out = Vec::new();
    let mut line = 0u32;
    let mut character = 0u32;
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

// Legend indices (semantic_tokens::legend): 0 VARIABLE, 3 METHOD, 9 CLASS.
const TOK_VARIABLE: u32 = 0;
const TOK_METHOD: u32 = 3;
const TOK_CLASS: u32 = 9;

#[test]
fn test_semantic_tokens_colour_cross_module_and_static_calls() {
    let src = scratch_src("colour");
    fs::write(src.join("config.axle"), "const tubeR : f64 = 1.0;\n").unwrap();
    let main = src.join("main.axle");
    let main_text = "use std::numeric::random;\nuse crate::config::tubeR;\nfn main() : void {\n    let sA : f64 = Random::nextF64() + tubeR;\n}\n";
    fs::write(&main, main_text).unwrap();

    let model = discover(&main);
    let report = analyze_project(&model, &main, main_text);
    assert!(
        report.analysis.is_some(),
        "multi-file analysis should succeed, errors: {:?}",
        report
            .semantic_errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );

    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());
    doc.report = Some(report);
    let toks = decode(&semantic_tokens::tokens(&doc));

    // The bug emitted a VARIABLE token covering the whole `let` line
    // (`let sA : f64 = Random::nextF64() + tubeR;`). No token may span more
    // than a single identifier; the longest here is `nextF64` (7).
    for (_, _, len, _, _) in &toks {
        assert!(
            *len <= 7,
            "a semantic token spans more than one identifier (len {len}) — the overlap bug: {toks:?}"
        );
    }

    // `Random` colours as a CLASS, `nextF64` as a METHOD — the static call.
    assert!(
        toks.iter()
            .any(|(_, _, l, ty, _)| *ty == TOK_CLASS && *l == 6),
        "Random should be a CLASS token: {toks:?}"
    );
    assert!(
        toks.iter()
            .any(|(_, _, l, ty, _)| *ty == TOK_METHOD && *l == 7),
        "nextF64 should be a METHOD token: {toks:?}"
    );
    // The cross-module const use `tubeR` colours as a (read-only) VARIABLE,
    // not white. Modifier bit 2 (1<<2) is READONLY.
    assert!(
        toks.iter()
            .any(|(_, _, l, ty, m)| *ty == TOK_VARIABLE && *l == 5 && (m & (1 << 2)) != 0),
        "cross-module const `tubeR` should be a read-only VARIABLE token: {toks:?}"
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}
