//! Backticked identifiers from the four closed namespaces.
//!
//! A page writing `` `E0756` `` or `` `check_no_dummy_span.sh` `` or
//! `` `HirExprKind::Call` `` is making a checkable claim, because the set of
//! things with that spelling is enumerable from the source. A page writing
//! `` `resolve_import` `` is not: the set of Rust function names is open, and
//! a checker that guessed would report the backticked prose that is ordinary
//! English — 87% of all spans, measured — and be switched off within a week.
//!
//! So the token scanner recognises exactly the four shapes
//! [`crate::universe::Namespace`] enumerates, and everything else is left
//! alone. The value of the gate is that its silence means something.

use crate::report::{Finding, Rule};
use crate::Scan;
use regex::Regex;
use std::sync::OnceLock;

pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    for page in &scan.pages {
        for (offset, span) in &page.code_spans {
            for m in token_re().find_iter(span) {
                if !is_whole_word(span, m.start(), m.end()) {
                    continue;
                }
                let token = m.as_str();
                let Some(known) = scan.universe.verdict(token) else {
                    continue;
                };
                examined += 1;
                if known.exists {
                    continue;
                }
                if scan
                    .exceptions
                    .permits(Rule::UnknownSymbol, &page.rel, token)
                {
                    continue;
                }
                findings.push(Finding::new(
                    Rule::UnknownSymbol,
                    &page.rel,
                    page.line_of(*offset),
                    token,
                    format!("nothing of that name in {}", known.namespace.home()),
                ));
            }
        }
    }
    (findings, examined)
}

/// Does the match at `[start, end)` span a whole word of `span`?
///
/// Both edges matter, and each is a shape the patterns match mid-word. The
/// trailing edge: `v.shuffle(...)` contains `v.sh`, which has a watchdog's
/// exact spelling. The leading edge: an `E0\d{3}` run is found anywhere in a
/// longer word, so a spelling that merely ends in one would be scored as an
/// error code. A token is a claim only when nothing word-like touches it on
/// either side.
fn is_whole_word(span: &str, start: usize, end: usize) -> bool {
    let before = span[..start].chars().next_back();
    let after = span[end..].chars().next();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !before.is_some_and(word) && !after.is_some_and(word)
}

/// Exactly the four recognisable shapes, so a token that reaches
/// [`crate::universe::Universe::verdict`] is already a claim about a closed
/// set rather than a word that happened to be in backticks.
fn token_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"CONV-\d{3}|E0\d{3}|[a-z0-9_]+\.sh|[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z0-9_]+)+")
            .expect("the pattern is a compile-time literal of this crate")
    })
}
