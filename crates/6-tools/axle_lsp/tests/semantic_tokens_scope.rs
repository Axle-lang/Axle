//! Verify that semantic tokens cover only the identifier portion
//! of compound expressions — not the parens, args, or receiver.
//!
//! Before the `callee_span` / `name_span` plumbing landed,
//! `print("hi")` painted all 12 characters as FUNCTION (blue),
//! including the arg literal. After the fix, the FUNCTION token is
//! exactly `print` (length 5) and the string literal is a separate
//! STRING token.

use tower_lsp::lsp_types::SemanticTokens;

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::semantic_tokens;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

/// Decode the LSP delta-encoded vector into absolute
/// `(line, character, length, token_type)` tuples.
fn decode(toks: &SemanticTokens) -> Vec<(u32, u32, u32, u32)> {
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
        out.push((line, character, t.length, t.token_type));
    }
    out
}

#[test]
fn print_call_function_token_covers_only_callee() {
    // `print("hello")` lives in a free-fn body. The legacy code
    // painted the whole call expression (14 chars) as FUNCTION.
    // Define a user fn `say` and call it. `print` is not a free
    // function in Axle — stdlib uses `Console.print(...)` — so we
    // use a user fn to keep the test free of stdlib dependencies.
    let src = "fn say(s : string) : void { } fn main() : void { say(\"hello\"); }";
    let doc = doc_with(src);
    let toks = semantic_tokens::tokens(&doc);
    let decoded = decode(&toks);

    // FUNCTION tokens (type 2) now cover both declaration names (`say`,
    // `main`) and the call-site callee. None may stretch past its
    // identifier: the legacy bug emitted a length-12 token covering
    // `say("hello")` entirely. The longest legit name here is `main`
    // (4), so any FUNCTION token longer than that is the args bleed.
    let function_tokens: Vec<_> = decoded
        .iter()
        .filter(|(_, _, _, ty)| *ty == 2)
        .copied()
        .collect();
    assert!(
        !function_tokens.is_empty(),
        "no FUNCTION token (type 2) in {:?}",
        decoded
    );
    for (_, _, length, _) in &function_tokens {
        assert!(
            *length <= 4,
            "FUNCTION token must cover only an identifier, got length {} in {:?}",
            length,
            function_tokens
        );
    }
    // The call-site callee `say(` is the last FUNCTION token; it must be
    // exactly `say` (length 3), not the whole `say("hello")` call.
    let call_site = function_tokens
        .iter()
        .max_by_key(|(_, character, _, _)| *character)
        .expect("a call-site FUNCTION token");
    assert_eq!(call_site.2, 3, "call-site callee must be `say` (length 3)");
}

#[test]
fn string_literal_argument_gets_its_own_string_token() {
    // The `"hello"` inside the print should be a STRING token
    // (type 6), not folded into the function-blue paint.
    // Define a user fn `say` and call it. `print` is not a free
    // function in Axle — stdlib uses `Console.print(...)` — so we
    // use a user fn to keep the test free of stdlib dependencies.
    let src = "fn say(s : string) : void { } fn main() : void { say(\"hello\"); }";
    let doc = doc_with(src);
    let toks = semantic_tokens::tokens(&doc);
    let decoded = decode(&toks);

    let has_string = decoded.iter().any(|(_, _, _, ty)| *ty == 6);
    assert!(
        has_string,
        "expected at least one STRING token (type 6) in {:?}",
        decoded
    );
}
