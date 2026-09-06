//! CONV-025 — `TypeId(0)` is the unresolved sentinel and is never constructed.
//!
//! Ids are minted in registration order, so index 0 belongs to the first type
//! sema pre-registers. A fabricated `TypeId::new(0)` therefore aliases whatever
//! owns that slot, and feeding it to codegen corrupts a GEP, a vtable or an
//! alignment with no diagnostic anywhere.
//!
//! `TypeId::default()` is the same value by another spelling, which is why
//! both are asked. Asked of the call and of its argument, so the sentinel named
//! in the prose that explains it is not a finding.

use syn::visit::Visit;

use super::scope::{Scope, SEMA_AND_CODEGEN};
use super::{call_path_ends_with, is_int_literal, CallWalk, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct NoTypeIdZero;

const SCOPE: Scope = SEMA_AND_CODEGEN;

impl Pass for NoTypeIdZero {
    fn rule(&self) -> Rule {
        Rule::NoTypeIdZero
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }
            let mut w = CallWalk::new(|call| {
                if call_path_ends_with(call, &["TypeId", "default"]) {
                    return Some("TypeId::default()".to_string());
                }
                if call_path_ends_with(call, &["TypeId", "new"])
                    && call.args.len() == 1
                    && is_int_literal(&call.args[0], 0)
                {
                    return Some("TypeId::new(0)".to_string());
                }
                None
            });
            w.visit_file(&file.ast);
            for (line, found) in w.out {
                report.push(Finding {
                    rule: Rule::NoTypeIdZero,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "resolve the type through the naming table or the stdlib \
                             metadata before constructing its id"
                        .to_string(),
                });
            }
        }
    }
}
