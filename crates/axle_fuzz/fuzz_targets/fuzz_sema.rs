//! Fuzz target for the sema pipeline.
//!
//! Contract: for any input that lexes + parses cleanly, sema must
//! return either a clean HIR or a typed `Vec<SemanticError>` —
//! never panic, never produce a `HirType::Error` that escapes its
//! intended scope, never deadlock on a cyclic type.
//!
//! The interesting bugs are NOT crashes on random bytes (most input
//! is rejected at parse time); they are *parse-clean but sema-buggy*
//! shapes. We rely on the parser's structural soundness to gate, then
//! exercise sema. Coverage-guided fuzz quickly discovers programs the
//! parser accepts — that's what makes this target valuable beyond
//! `fuzz_parse`.

#![no_main]

use std::str;

use libfuzzer_sys::fuzz_target;

use axle_parser::Parser;
use axle_sema::AnalyzeOptions;

#[path = "common.rs"]
mod common;

#[path = "invariants.rs"]
mod invariants;

fuzz_target!(|data: &[u8]| {
    let Ok(src) = str::from_utf8(data) else {
        return;
    };
    let Ok(tokens) = axle_lexer::tokenize(src) else {
        return;
    };
    let Ok(program) = Parser::new(tokens).parse_program() else {
        return;
    };
    let opts = AnalyzeOptions::with_stdlib(common::merged_stdlib_metadata());
    // `analyze_with_opts` must return Ok or Err — never panic; an Ok
    // HIR must additionally pass the structural well-formedness oracle.
    if let Ok(hir) = axle_sema::analyze_with_opts(&program, opts) {
        invariants::assert_hir_well_formed(&hir);
    }
});
