//! CONV-024 — a production diagnostic carries a real `Span`.
//!
//! `Span::dummy()` points ariadne at the wrong place in the source, or at no
//! place at all. A synthesised node has `Span::RuntimeSynth { function }` for
//! exactly this reason; `dummy` is the tests' spelling.
//!
//! Asked of the call, so the name appearing in a doc comment that explains the
//! rule — or in the message of a diagnostic about it — is not a violation.

use syn::visit::Visit;

use super::scope::{Scope, SEMA_AND_CODEGEN};
use super::{call_path_ends_with, CallWalk, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct NoDummySpan;

const SCOPE: Scope = SEMA_AND_CODEGEN;

impl Pass for NoDummySpan {
    fn rule(&self) -> Rule {
        Rule::NoDummySpan
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }
            let mut w = CallWalk::new(|call| {
                call_path_ends_with(call, &["Span", "dummy"]).then(|| "Span::dummy()".to_string())
            });
            w.visit_file(&file.ast);
            for (line, found) in w.out {
                report.push(Finding {
                    rule: Rule::NoDummySpan,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "carry the source bytes with `Span::Source(…)`, or — for a node \
                             sema synthesised — `Span::RuntimeSynth { function }`"
                        .to_string(),
                });
            }
        }
    }
}
