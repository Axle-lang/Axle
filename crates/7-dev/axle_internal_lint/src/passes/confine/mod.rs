//! Confinement — a shape that may be written in one place and nowhere else.
//!
//! A dozen of this repository's invariants are the same sentence with different
//! nouns: *this call / this type / this ladder is answered at one door, and a
//! second site answering it is drift with no diagnostic*.
//!
//! So it is a **table**: a row names the shape, the crates the rule is about,
//! the files that own it, and what a reader should do instead. Adding an
//! invariant of this kind is a row; nothing else is written, so there is no
//! second pattern dialect, comment filter or spelling of the door to get wrong.
//!
//! Wiring only — the rows and what a shape is live in [`table`], the scan that
//! asks them in [`walk`].

mod function_table;
mod node_handles;
mod table;
mod walk;

use super::hir_fields;
use super::Pass;
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub(crate) use table::READING_SURFACE_DOOR;
pub use table::{Confinement, Shape, TABLE};
use walk::{found_in, NodeSubject};

/// A row, as a pass. One per row so `--rule` can name each invariant and a
/// report reads as the rule that was broken rather than as "confinement".
pub struct Confined {
    pub(crate) row: &'static Confinement,
}

impl Pass for Confined {
    fn rule(&self) -> Rule {
        self.row.rule
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let row = self.row;
        // The node shapes read their subject out of `axle_hir`: the fields the
        // structs declare for a read, the fields a `set_<fact>` declares for a
        // write. The other shapes answer from their own names, so the scan is
        // skipped for them.
        let node_fields = match row.shape {
            Shape::HirNodeFieldRead => hir_fields::node_field_names(corpus),
            Shape::HirNodeFieldWrite => hir_fields::stamped_fact_names(corpus),
            _ => None,
        };
        // A payload stamp is reached through a pattern, so the write shape
        // also reads which variants bind one.
        let payloads = match row.shape {
            Shape::HirNodeFieldWrite => hir_fields::payload_patterns(corpus),
            _ => hir_fields::PayloadPatterns::default(),
        };
        // The crate is present and declares none of the node structs: the
        // subject went missing, so every comparison below would answer no.
        // Refuse rather than pass, the way a rule with nothing to look for must.
        if matches!(&node_fields, Some(names) if names.is_empty()) {
            report.push(Finding {
                rule: row.rule,
                file: "crates/0-base/axle_hir/src/program/model/bindings/binding.rs".into(),
                line: 0,
                found: "no field of `HirLocal` / `HirParameter` / `HirFunction` found \
                        in `axle_hir`"
                    .to_string(),
                remedy: "this rule's subject is the fields those structs declare; none was \
                         found, which means they moved or did not parse, and the rule is \
                         checking nothing"
                    .to_string(),
            });
        }
        for file in corpus.production() {
            if !row.scope.covers(file) {
                continue;
            }
            let path = file.path.to_string_lossy().replace('\\', "/");
            if row.doors.iter().any(|d| path.contains(d)) {
                continue;
            }
            let subject = NodeSubject {
                fields: node_fields.as_ref(),
                payloads: &payloads,
            };
            for (line, found) in found_in(&row.shape, file, subject) {
                report.push(Finding {
                    rule: row.rule,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: row.remedy.to_string(),
                });
            }
        }
    }
}
