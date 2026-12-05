//! Backticked identifiers from the four closed namespaces.
//!
//! A page writing `` `E0756` `` or `` `check_layers.sh` `` or
//! `` `HirExprKind::Call` `` is making a checkable claim, because the set of
//! things with that spelling is enumerable from the source. A page writing
//! `` `resolve_import` `` is not: the set of Rust function names is open, and
//! a checker that guessed would report the backticked prose that is ordinary
//! English, which is most of every page, and be switched off within a week.
//!
//! So the token scanner recognises exactly the four shapes
//! [`crate::universe::Namespace`] enumerates, and everything else is left
//! alone. The value of the gate is that its silence means something.

use std::sync::OnceLock;

use regex::Regex;

use crate::report::{Finding, Rule};
use crate::Scan;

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
/// trailing edge: `v.shuffle(...)` contains `v.sh`, which has a script's
/// exact spelling. The leading edge: an `E0\d{3}` run is found anywhere in a
/// longer word, so a spelling that merely ends in one would be scored as an
/// error code. A token is a claim only when nothing word-like touches it on
/// either side.
///
/// A hyphen is word-like here, and it is the third shape: `tools/scripts/build-libs.sh`
/// ends in `libs.sh`, which has a script's exact spelling and is a fragment
/// of a file name rather than a name. A `/` before it would mean a path a page
/// is citing, which is the claim [`crate::checks::paths`] verifies; a `-`
/// before it means the token is half of a word, and half of a word claims
/// nothing.
fn is_whole_word(span: &str, start: usize, end: usize) -> bool {
    let before = span[..start].chars().next_back();
    let after = span[end..].chars().next();
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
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

#[cfg(test)]
mod tests {
    use super::{is_whole_word, token_re};

    /// Every token the scanner would score inside `span`, in order.
    fn claims(span: &str) -> Vec<&str> {
        token_re()
            .find_iter(span)
            .filter(|m| is_whole_word(span, m.start(), m.end()))
            .map(|m| m.as_str())
            .collect()
    }

    /// A watchdog cited by its path is still a claim about a watchdog: the
    /// `/` before it separates the directory from the name.
    #[test]
    fn test_a_watchdog_cited_by_its_path_is_a_claim() {
        assert_eq!(
            claims("tools/watchdogs/check_layers.sh"),
            vec!["check_layers.sh"]
        );
    }

    /// A hyphen makes the tail half of a word, so it claims nothing.
    ///
    /// `tools/scripts/build-libs.sh` ends in a tail that spells a script exactly.
    /// Scored, it reports a gate that does not exist for a file that does —
    /// the false positive that kept `.claude/rules/CONVENTIONS.md`, the one
    /// file where an invented gate name matters, out of the scanned tree.
    #[test]
    fn test_a_hyphenated_script_name_yields_no_watchdog_claim() {
        assert!(claims("tools/scripts/build-libs.sh").is_empty());
        assert!(claims("build-libs.sh").is_empty());
    }

    /// The two edges the hyphen rule must not cost: a bare name and a name
    /// after a directory both stay claims.
    #[test]
    fn test_an_underscored_script_name_is_still_a_claim() {
        assert_eq!(claims("check_layers.sh"), vec!["check_layers.sh"]);
    }

    /// A hyphen does not swallow the shapes that carry one of their own.
    #[test]
    fn test_a_conv_id_is_a_claim_despite_its_own_hyphen() {
        assert_eq!(claims("CONV-035"), vec!["CONV-035"]);
        assert_eq!(claims("E0501"), vec!["E0501"]);
    }

    /// The trailing edge the doc names: a method call is not a watchdog.
    #[test]
    fn test_a_method_call_ending_in_sh_is_not_a_claim() {
        assert!(!claims("v.shuffle(seed)").contains(&"v.sh"));
    }
}
