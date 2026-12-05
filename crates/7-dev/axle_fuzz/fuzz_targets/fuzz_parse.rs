//! Fuzz target for the lexer + parser front-end.
//!
//! Contract: for ANY input bytes, the front-end must return a
//! `Result<…, Vec<…Error>>` and never panic, never overflow the
//! stack, never read uninitialised memory.
//!
//! Stack overflow under deep nesting (`((((…))))`) is the most
//! likely escape — the parser uses recursive descent. If a regression
//! introduces an unbounded recursion or a sneaky `unwrap()`, this
//! target turns into a crashing input within seconds.
//!
//! Run with nightly:
//!
//! ```bash
//! rustup install nightly
//! cargo install cargo-fuzz
//! cd crates/7-dev/axle_fuzz
//! cargo +nightly fuzz run fuzz_parse
//! ```

#![no_main]

use std::str;

use libfuzzer_sys::fuzz_target;

use axle_parser::Parser;

fuzz_target!(|data: &[u8]| {
    let Ok(src) = str::from_utf8(data) else {
        return;
    };
    let Ok(tokens) = axle_lexer::tokenize(src) else {
        return;
    };
    // Parser is the actual fuzz target — lex success is just the
    // gate. `parse_program` must return Ok or Err, never panic.
    let _ = Parser::new(tokens).parse_program();
});
