//! Stable-side fuzz smoke test for the front-end.
//!
//! Runs in every `cargo test --workspace` invocation — the iteration
//! counts below are sized to keep it a smoke test — so the
//! easiest panic shapes are caught on every PR, not only on the
//! nightly `cargo +nightly fuzz` schedule under
//! `crates/7-dev/axle_fuzz/`.
//!
//! Strategy: a deterministic xorshift PRNG feeds the lexer + parser
//! a fixed sequence of random byte vectors. The seed is hardcoded
//! so failures reproduce identically. On any panic, libcore
//! aborts the test process and the offending payload is printed
//! via `eprintln!` from the per-iter wrap.
//!
//! Coverage goal: catch unwrap()-panics, stack overflows on deeply
//! nested input, slicing panics in the lexer's number / string
//! parsers, and parser recursion bombs. Coverage-guided libfuzzer
//! does this *much* better; this test exists for the
//! no-nightly-toolchain case.

use std::{panic, str};

use axle_lexer::tokenize;
use axle_parser::Parser;

/// xorshift64* — 64-bit period; tiny, deterministic, zero deps.
fn next(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn random_bytes(state: &mut u64, len: usize) -> Vec<u8> {
    let mut buf = Vec::with_capacity(len);
    let mut remaining = len;
    while remaining > 0 {
        let chunk = next(state).to_le_bytes();
        let take = remaining.min(chunk.len());
        buf.extend_from_slice(&chunk[..take]);
        remaining -= take;
    }
    buf
}

/// 1k iterations × len ∈ [0, 256] bytes. Each iteration that
/// happens to be utf-8 reaches the lexer; the rest exits at the
/// utf-8 gate. Sized to stay a smoke test, not a fuzzing session.
#[test]
fn front_end_does_not_panic_on_random_bytes() {
    let mut state: u64 = 0xCAFE_BABE_DEAD_BEEF;
    let mut lexer_reached = 0usize;
    let mut parser_reached = 0usize;
    for iter in 0..1_000 {
        let len = (next(&mut state) % 257) as usize;
        let bytes = random_bytes(&mut state, len);
        let Ok(src) = str::from_utf8(&bytes) else {
            continue;
        };
        // tokenize must not panic on any utf-8 slice.
        let tokens = match tokenize(src) {
            Ok(t) => t,
            Err(_) => continue,
        };
        lexer_reached += 1;
        // parse must not panic on any token stream the lexer
        // produced. Err returns are expected and counted as
        // "parser reached" — only a panic is a fuzz signal here.
        panic::catch_unwind(|| {
            let _ = Parser::new(tokens).parse_program();
        })
        .unwrap_or_else(|_| {
            panic!(
                "parser panicked on iter {} (seed 0xCAFEBABEDEADBEEF) — \
                 input bytes (len {}): {:02x?}",
                iter,
                bytes.len(),
                bytes,
            )
        });
        parser_reached += 1;
    }
    // Sanity: at least *some* random input must reach each stage.
    // If none does, the harness itself regressed (e.g. utf-8 gate
    // miscompiles), and a green test would be misleading.
    assert!(
        lexer_reached > 0,
        "no random input reached the lexer — harness regressed"
    );
    assert!(
        parser_reached > 0,
        "no random input reached the parser — harness regressed \
         (lexer accepted {} samples but parser entry failed)",
        lexer_reached,
    );
}

/// Deep nesting is the most likely stack-overflow trigger for
/// recursive-descent parsers. Feed `((((((…))))))` of growing
/// depth and assert no panic up to a reasonable cap. The MVP
/// parser doesn't implement Pratt-style iteration for grouping,
/// so this locks the upper bound that's currently safe.
#[test]
fn parser_survives_deep_paren_nesting() {
    const MAX_DEPTH: usize = 256;
    for depth in [16usize, 64, MAX_DEPTH] {
        let mut src = String::with_capacity(depth * 2 + 16);
        src.push_str("fn main() : void { let _ = ");
        for _ in 0..depth {
            src.push('(');
        }
        src.push('0');
        for _ in 0..depth {
            src.push(')');
        }
        src.push_str("; }");
        let tokens = tokenize(&src).expect("synthetic source must lex");
        panic::catch_unwind(|| {
            let _ = Parser::new(tokens).parse_program();
        })
        .unwrap_or_else(|_| panic!("parser overflowed at depth {}", depth));
    }
}
