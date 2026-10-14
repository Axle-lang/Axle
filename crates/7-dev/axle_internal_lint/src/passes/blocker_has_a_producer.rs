//! Every refusal a pass can file is filed by at least one pass.
//!
//! `axle_hir::decision::Blocker` names the premise a pass lacked when it
//! declined. A reader asks for it — `axle_why not:bounds` — and a variant
//! nobody ever files is a question that returns empty forever, which is
//! exactly what a *satisfied* query looks like: the reader concludes "nothing
//! was refused here" when the truth is "nobody wrote any down". This is the
//! same silence
//! [`SubjectHasAProducer`](super::subject_has_a_producer::SubjectHasAProducer)
//! ends for the axis a reader queries, one level down: the verdict's vocabulary
//! rather than the axis it is filed under.
//!
//! # The list is read, not written
//!
//! The variants come out of the enum's own definition. A hand-kept list here
//! would be the same failure one level up — a blocker added to the vocabulary
//! and never added to the gate, filed by nothing and watched by nobody.
//!
//! An empty reading is itself a finding, for the same reason: a variant list
//! that parsed to nothing would pass this rule over every variant at once.

use std::collections::BTreeSet;

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct BlockerHasAProducer;

/// Where the axis is defined.
const DEFINITION: &str = "axle_hir/src/decision/blocker.rs";

/// The enum whose variants are the blocker list.
const ENUM: &str = "Blocker";

/// The crate a verdict is filed from.
const PRODUCERS: &str = "axle_sema";

/// Refusals a pass decides but never writes down.
///
/// Each names a pass that *does* conclude this — it declines, keeps the guard
/// or leaves the node unstamped — and simply reaches the verdict through a path
/// with no journal hook, so wiring one is the whole repair. Listed rather than
/// forced, because the fix belongs in that pass and not in this rule.
pub const DECIDED_BUT_UNFILED: &[(&str, &str)] = &[
    (
        "NoConvergence",
        "the relational solve returns the fail-closed empty state when a unit's \
         dataflow did not converge, and traces the skip without filing it",
    ),
    (
        "CandidateOverBudget",
        "the whole-program refine drops its candidate set wholly when it exceeds \
         the budget, and traces the drop without filing it",
    ),
    (
        "DivisorNotLoopInvariant",
        "the loop-invariant-divisor analysis leaves a division unstamped when its \
         divisor is written inside the loop, and files nothing on either outcome",
    ),
    (
        "PairShapeNotRecognised",
        "the upsert fuser leaves a lookup-then-update pair alone when the container \
         is fusable but the pair is not the shape it rewrites, filing nothing",
    ),
    (
        "TripCountBelowVectorFloor",
        "loop_unroll marks a loop NoVectorize when its proven trip count is too \
         short to repay a vector body, and files that as OperandIntervalTooWide",
    ),
    (
        "StridedScatterAccess",
        "loop_unroll marks a strided-scatter body NoVectorize, and files that as \
         OperandIntervalTooWide rather than naming the shape",
    ),
];

/// Refusals no pass concludes, and why the design leaves them so.
///
/// Each names a mechanism that is real — the construct is handled, or refused —
/// but reaches no decision of its own: nothing separates the case from its
/// neighbour, so producing the variant would be a change of shape rather than a
/// hook. Listed so the gate refuses a variant that is *neither* filed nor
/// accounted for, which is the only thing it can honestly say.
pub const NOT_CONCLUDED: &[(&str, &str)] = &[
    (
        "CallBarrierForgetsTerm",
        "a call between a guard and an access still clears the relation, but \
         nothing tells that apart from a relation never present — the dataflow \
         reports the missing relation, not the barrier that dropped it",
    ),
    (
        "CastOutsideBoundedIndexSlot",
        "the width witness is stamped only on the index slot of a discharged \
         bounded call; a truncation elsewhere is excluded by construction and \
         never reaches a decision, so no site concludes this",
    ),
];

impl Pass for BlockerHasAProducer {
    fn rule(&self) -> Rule {
        Rule::BlockerHasNoProducer
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let Some((path, variants)) = blocker_variants(corpus) else {
            report.push(Finding {
                rule: Rule::BlockerHasNoProducer,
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

        let filed = filed_blockers(corpus);
        for (variant, line) in variants {
            if filed.contains(&variant) || accounted_for(&variant) {
                continue;
            }
            report.push(Finding {
                rule: Rule::BlockerHasNoProducer,
                file: path.clone(),
                line,
                found: format!("{ENUM}::{variant}"),
                remedy: format!(
                    "a reader told this premise was missing can never be told it by any \
                     pass: no site produces `{variant}`. File it from the pass that \
                     decides it — the refusal, not only the success — or, when no pass \
                     concludes it, account for it beside this rule's lists"
                ),
            });
        }
    }
}

/// Whether a variant is a known debt or a known non-decision.
fn accounted_for(variant: &str) -> bool {
    DECIDED_BUT_UNFILED
        .iter()
        .chain(NOT_CONCLUDED)
        .any(|(name, _)| *name == variant)
}

/// The variants of `Blocker`, with the line each is declared at.
///
/// The match in `what_would_unblock` names every variant too, but it is an
/// `impl` rather than the enum definition, and the declaration is what carries
/// the order and the doc each variant owns.
fn blocker_variants(corpus: &Corpus) -> Option<(std::path::PathBuf, Vec<(String, usize)>)> {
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

/// Every `Blocker::X` named anywhere in the producing crate.
///
/// Naming it is the test, not calling a particular filing function: a pass
/// files through whichever helper its phase uses, and pinning the helper here
/// would make this rule a list of those.
fn filed_blockers(corpus: &Corpus) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for file in corpus.production() {
        if file.crate_name() != Some(PRODUCERS) {
            continue;
        }
        let mut w = BlockerPaths { out: &mut out };
        syn::visit::Visit::visit_file(&mut w, &file.ast);
    }
    out
}

struct BlockerPaths<'a> {
    out: &'a mut BTreeSet<String>,
}

impl<'ast> syn::visit::Visit<'ast> for BlockerPaths<'_> {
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    /// The repository the real enum and the real producers live in.
    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|p| p.join("CLAUDE.md").is_file())
            .expect("the repository root is above this crate")
            .to_path_buf()
    }

    /// Every entry of both exception lists still stands: it names a real
    /// `Blocker` variant, and no site in the producing crate files it.
    ///
    /// The two halves are one guard. A variant that is **renamed** stops being
    /// a `Blocker` variant while its row goes on silencing the name that no
    /// longer exists; a debt that is **repaid** — the pass now files it — leaves
    /// the row silencing a name the producer already covers. Either way the
    /// entry silences nothing and would otherwise keep doing so, which is how an
    /// exception list goes stale. `filed_blockers` reads the producing crate, so
    /// it must read at least one site: an empty reading is the failure this
    /// whole rule exists to end, one level up.
    #[test]
    fn test_accounted_for_blocker_is_a_variant_no_site_files() {
        let corpus = Corpus::collect(&repo_root());
        let (_, variants) =
            blocker_variants(&corpus).expect("the `Blocker` enum is defined and parses");
        let names: BTreeSet<String> = variants.into_iter().map(|(name, _)| name).collect();
        assert!(
            !names.is_empty(),
            "the enum parsed to no variants — this guard would pass over nothing"
        );
        let filed = filed_blockers(&corpus);
        assert!(
            !filed.is_empty(),
            "no `{ENUM}::` site was read in {PRODUCERS} — the scan found nothing to compare against"
        );
        assert!(
            !DECIDED_BUT_UNFILED.is_empty() && !NOT_CONCLUDED.is_empty(),
            "an emptied exception list makes this guard vacuous"
        );
        for (name, _) in DECIDED_BUT_UNFILED.iter().chain(NOT_CONCLUDED) {
            assert!(
                names.contains(*name),
                "`{name}` is listed as accounted for but is not a `{ENUM}` variant — a \
                 rename left this entry silencing a name that no longer exists"
            );
            assert!(
                !filed.contains(*name),
                "`{name}` is listed as unaccounted for but a site in {PRODUCERS} now files \
                 it — the debt is repaid and the entry must go"
            );
        }
    }
}
