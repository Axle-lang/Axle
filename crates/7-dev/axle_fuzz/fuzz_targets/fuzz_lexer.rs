//! Fuzz target for the lexer (`axle_lexer::tokenize`).
//!
//! Contract: for ANY input bytes (utf8 or not), the lexer must
//! return a `Result<Vec<SpannedToken>, Vec<LexError>>` and never
//! panic. Span arithmetic must stay within `0..=input.len()` so
//! downstream diagnostics never index past the source slice.
//!
//! Why a dedicated lexer target instead of relying on `fuzz_parse`:
//! the parser gates on `tokenize` succeeding, so most fuzz cycles
//! are spent on the parser. A lexer-only target iterates ~10× faster
//! on garbage input and exposes lexer-only bugs (overflow in
//! number-literal parsing, UTF-8 boundary crashes in identifiers,
//! span underflow on raw-string close).

#![no_main]

use std::str;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(src) = str::from_utf8(data) else {
        return;
    };
    let result = axle_lexer::tokenize(src);
    // Spans must stay in `0..=src.len()`. A lex success that points
    // at byte src.len()+1 would crash the diagnostic renderer.
    if let Ok(tokens) = result {
        for tok in &tokens {
            let s = tok.span;
            assert!(
                s.start() <= s.end(),
                "lexer produced inverted span: start={} end={}",
                s.start(),
                s.end(),
            );
            assert!(
                (s.end() as usize) <= src.len(),
                "lexer produced out-of-bounds span: end={} > src.len()={}",
                s.end(),
                src.len(),
            );
        }
    }
});
