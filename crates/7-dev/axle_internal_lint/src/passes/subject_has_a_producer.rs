//! Every askable decision axis is answered by at least one pass.
//!
//! `axle_hir::decision::Subject` is the axis a reader queries on
//! (`axle_why --target not:tail`). A variant nobody ever files is a question
//! that returns empty forever — and empty is exactly what a *satisfied* query
//! looks like, so the reader concludes "no refusals here" when the truth is
//! "nobody wrote any down".
//!
//! Not hypothetical: `Subject::TailCall` and `Subject::ParameterAbi` both
//! shipped with no producer at all, while the schedule-level observer reported
//! their passes as having found no opportunity.
//!
//! # The list is read, not written
//!
//! The variants come out of the enum's own definition. A hand-kept list here
//! would be the same failure one level up — a question added to the axis and
//! never added to the gate, answered by nothing and asked by nobody.
//!
//! An empty reading is itself a finding, for the same reason: a subject list
//! that parsed to nothing would pass this rule over every variant at once.

use std::collections::BTreeSet;

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct SubjectHasAProducer;

/// Where the axis is defined.
const DEFINITION: &str = "axle_hir/src/decision/subject.rs";

/// The enum whose variants are the subject list.
const ENUM: &str = "Subject";

/// The crate a verdict is filed from.
const PRODUCERS: &str = "axle_sema";

/// Filed by the schedule observer for every pass, from one site that answers
/// for all of them.
const OBSERVER_OWNED: &[&str] = &["PassEffect"];

impl Pass for SubjectHasAProducer {
    fn rule(&self) -> Rule {
        Rule::SubjectHasNoProducer
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let Some((path, variants)) = subject_variants(corpus) else {
            report.push(Finding {
                rule: Rule::SubjectHasNoProducer,
                file: DEFINITION.into(),
                line: 0,
                found: format!("no `pub enum {ENUM}` read"),
                remedy: "this rule's subject list is that enum's variants; an empty one \
                         means the definition moved or did not parse, and the rule is \
                         checking nothing"
                    .to_string(),
            });
            return;
        };

        let filed = filed_subjects(corpus);
        for (variant, line) in variants {
            if OBSERVER_OWNED.contains(&variant.as_str()) || filed.contains(&variant) {
                continue;
            }
            report.push(Finding {
                rule: Rule::SubjectHasNoProducer,
                file: path.clone(),
                line,
                found: format!("{ENUM}::{variant}"),
                remedy: format!(
                    "a reader can ask about `{variant}` and will always get an empty \
                     answer, which is indistinguishable from `nothing was refused here`. \
                     File the verdict from the pass that decides it — both outcomes, not \
                     only the refusal — or remove the variant"
                ),
            });
        }
    }
}

/// The variants of `Subject`, with the file and line each is declared at.
fn subject_variants(corpus: &Corpus) -> Option<(std::path::PathBuf, Vec<(String, usize)>)> {
    let file = corpus.production().find(|f| {
        f.path
            .to_string_lossy()
            .replace('\\', "/")
            .contains(DEFINITION)
    })?;
    let variants: Vec<(String, usize)> = file
        .ast
        .items
        .iter()
        .filter(|i| !item_is_test_gated(i))
        .find_map(|i| match i {
            syn::Item::Enum(e) if e.ident == ENUM => Some(e),
            _ => None,
        })?
        .variants
        .iter()
        .map(|v| (v.ident.to_string(), line_of(v.ident.span())))
        .collect();
    (!variants.is_empty()).then_some((file.path.clone(), variants))
}

/// Every `Subject::X` named anywhere in the producing crate.
///
/// Naming it is the test, not calling a particular filing function: a pass
/// files through whichever helper its phase uses, and pinning the helper here
/// would make this rule a list of those.
fn filed_subjects(corpus: &Corpus) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for file in corpus.production() {
        if file.crate_name() != Some(PRODUCERS) {
            continue;
        }
        let mut w = SubjectPaths { out: &mut out };
        syn::visit::Visit::visit_file(&mut w, &file.ast);
    }
    out
}

struct SubjectPaths<'a> {
    out: &'a mut BTreeSet<String>,
}

impl<'ast> syn::visit::Visit<'ast> for SubjectPaths<'_> {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if let [.., owner, variant] = segs.as_slice() {
            if owner == ENUM {
                self.out.insert(variant.clone());
            }
        }
        syn::visit::visit_path(self, path);
    }
}
