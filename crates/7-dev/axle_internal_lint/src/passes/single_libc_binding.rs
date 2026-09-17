//! One Axle-side binding per foreign symbol.
//!
//! `@link_name("read")` declares that this function *is* libc's `read`. Two
//! declarations of the same symbol in two modules are two signatures the linker
//! will happily resolve to one body: if they disagree about a parameter width
//! or about which of them owns the returned buffer, the disagreement is a
//! miscompile with no diagnostic on either side. `std/ffi` is where a foreign
//! symbol is bound, and every other module reaches it through a `use`.
//!
//! Symbols the compiler itself emits (`axle_*`, `__axle_*`) are not foreign:
//! their one authority is `axle_common::abi`, and CONV-005 is the rule about
//! them.
//!
//! # What this asks, and what it does not
//!
//! The subject is a module **outside** `std/ffi` binding a symbol `std/ffi`
//! already owns. That is the convention stated: one place declares the foreign
//! surface, everyone else reaches it through a `use`.
//!
//! Two shapes are deliberately outside it, and both are filed in
//! the ledger (§94) with the evidence rather than decided
//! here:
//!
//! * **Two bindings of one symbol inside `std/ffi`**, under different Axle
//!   signatures — `memcpy` as `(ptr, string, i64)` beside `(ptr, ptr, i64)`.
//!   Whether that is a typed convenience or a hazard rests on what `string`
//!   lowers to at the boundary, which is a question about the ABI and not about
//!   where a declaration sits.
//! * **The runtime's own Axle surface** binding a symbol the stdlib also binds
//!   (`fflush`, `fputs`). Two crates, two FFI surfaces; whether they should
//!   share one is a design question.
//!
//! Reporting either from here would be answering those questions by picking a
//! rule shape.
//!
//! # A declaration, not a line matching a pattern
//!
//! `@link_name("…")` matched out of the text is found in a doc comment
//! explaining the convention as readily as on a declaration. Here the
//! annotation is read off the parsed item.

use std::collections::HashMap;

use axle_ast::{Annotation, AnnotationArg, ExpressionKind};

use super::AxlePass;
use crate::axle_corpus::AxleCorpus;
use crate::report::{Finding, Report, Rule};

pub struct SingleLibcBinding;

/// The annotation that binds an Axle declaration to a foreign symbol.
const LINK_NAME: &str = "link_name";

/// The prefixes of the symbols the compiler and its runtime emit. Those are not
/// foreign, and their single authority is `axle_common::abi` (CONV-005).
const OWN_SYMBOLS: &[&str] = &["axle_", "__axle_"];

/// The tree that owns the foreign surface.
const CANONICAL_TREE: &str = "axle_stdlib/axle/ffi/";

/// The crate whose `.axle` sources this rule is about. The runtime's surface is
/// a second one, and whether the two should share their bindings is the
/// question filed rather than gated.
const SUBJECT_CRATE: &str = "axle_stdlib/axle/";

impl AxlePass for SingleLibcBinding {
    fn rule(&self) -> Rule {
        Rule::SingleLibcBinding
    }

    fn run(&self, corpus: &AxleCorpus, report: &mut Report) {
        let canonical = canonical_bindings(corpus);
        for file in corpus.files() {
            let path = file.path.to_string_lossy().replace('\\', "/");
            if !path.contains(SUBJECT_CRATE) || path.contains(CANONICAL_TREE) {
                continue;
            }
            for decl in &file.program.declarations {
                let Some(symbol) = link_name(&decl.annotations) else {
                    continue;
                };
                let Some(owner) = canonical.get(&symbol) else {
                    continue;
                };
                report.push(Finding {
                    rule: Rule::SingleLibcBinding,
                    file: file.path.clone(),
                    line: 0,
                    found: format!("@link_name(\"{symbol}\")"),
                    remedy: format!(
                        "`{owner}` is where this symbol is bound; reach it through a \
                         `use`. Two bindings are two signatures the linker resolves to \
                         one body, and a disagreement between them has no diagnostic"
                    ),
                });
            }
        }
    }
}

/// Every foreign symbol `std/ffi` binds, and the file that binds it.
///
/// A symbol bound twice inside that tree keeps its first file here. Which of
/// the two is named in a report does not change what the report says, and the
/// pair itself is the question filed in the module `//!` rather than gated.
fn canonical_bindings(corpus: &AxleCorpus) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for file in corpus.files() {
        let path = file.path.to_string_lossy().replace('\\', "/");
        if !path.contains(CANONICAL_TREE) {
            continue;
        }
        for decl in &file.program.declarations {
            if let Some(symbol) = link_name(&decl.annotations) {
                if !OWN_SYMBOLS.iter().any(|p| symbol.starts_with(p)) {
                    out.entry(symbol).or_insert_with(|| path.clone());
                }
            }
        }
    }
    out
}

/// The symbol a declaration's `@link_name("…")` names, if it carries one.
fn link_name(annotations: &[Annotation]) -> Option<String> {
    let a = annotations.iter().find(|a| a.name == LINK_NAME)?;
    let AnnotationArg::Positional(expr) = a.args.first()? else {
        return None;
    };
    match &expr.kind {
        ExpressionKind::StringLiteral(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}
