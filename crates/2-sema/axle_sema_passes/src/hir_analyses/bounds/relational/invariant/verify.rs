//! The assume-guarantee verification of one class's candidate invariant.
//!
//! The kernel drives the descent ([`refine_greatest_fixpoint_batch`]): every
//! candidate starts assumed, and each round drops the ones some method no longer
//! re-proves at every exit. This module is one round's policy: which methods are
//! asked, what each may assume, and which candidates a refusal withdraws.
//!
//! # Which methods are asked
//!
//! A method that never **rebinds** a field the invariant names (it only reads
//! it, or stores into its elements) cannot change a `keys.length == cap` or
//! `mask == cap - 1` relation, whatever its control flow. It is skipped, which
//! is what lets a container verify despite a probe loop the CFG builder cannot
//! model. Only a rebinding method is solved.
//!
//! # What a method assumes
//!
//! | Method | Assumed at entry and after each barrier |
//! |---|---|
//! | a constructor | nothing: it establishes the invariant |
//! | any other | the surviving candidates and the positivity edges |
//! | a private grow helper | also its precondition, when every call site discharges it |
//!
//! Positivity (`cap >= 1`) is verified separately and feeds the grow transfer:
//! it is assumed, never checked here.
//!
//! A grow helper rebinds `cap` from an unconstrained parameter, so it re-proves
//! `X <= cap` only under `X <= newCap`. That precondition is complete only for
//! a **private** helper, whose call sites are all in the class: a public one is
//! refused it, or `list.resize(0)` would falsely prove `len <= cap`.
//!
//! # Soundness
//!
//! A wrongly kept candidate elides a bounds check. Every refusal therefore
//! withdraws: an exit that does not carry the edge, a body that cannot name its
//! terms, and a body the solver cannot model, which loses every edge naming a
//! field it rebinds unless each write to that field is a literal the edge
//! admits.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::program::HirFunction;

use axle_sema_kernel::dataflow::refine_greatest_fixpoint_batch;

use super::edge_fields::{edge_names_field, invariant_fields, positive_fields};
use super::field_mutation::rebound_fields;
use super::invariant_solve::{ConstructorSolves, ExitVerdict, SolveTables, SolvedBody};
use super::literal_writes::literal_stores;
use super::{InvEdge, Refusal};
use crate::hir_analyses::relational::container::field_write::FieldOwner;
use crate::hir_analyses::relational::container::grow_precondition::{
    precondition_edges, GrowScope,
};
use crate::hir_analyses::relational::trace;

/// What the verification reads about the class, beyond the candidates.
#[derive(Clone, Copy)]
pub(super) struct VerifyScope<'a> {
    /// Every source method of the class.
    pub(super) fns: &'a [&'a HirFunction],
    /// The separately verified `field >= 1` edges, assumed and never checked.
    pub(super) positivity: &'a [InvEdge],
    pub(super) tables: SolveTables<'a>,
    pub(super) class: TypeId,
}

/// The candidates every rebinding method re-proves at every exit, assuming the
/// set itself: the greatest self-supporting subset of `candidates`.
pub(super) fn verify(
    scope: VerifyScope,
    candidates: &[InvEdge],
    constructors: &mut ConstructorSolves,
) -> Vec<InvEdge> {
    let positivity_fields = positive_fields(scope.positivity);
    let active = refine_greatest_fixpoint_batch(candidates.len(), |assumed| {
        let round = Round {
            scope,
            candidates,
            surviving: selected(candidates, assumed),
            positivity_fields: &positivity_fields,
        };
        round.verdicts(assumed, constructors)
    });
    selected(candidates, &active)
}

/// The candidates the mask selects, in order.
fn selected(candidates: &[InvEdge], mask: &[bool]) -> Vec<InvEdge> {
    candidates
        .iter()
        .zip(mask)
        .filter(|(_, &keep)| keep)
        .map(|(&edge, _)| edge)
        .collect()
}

/// One round of the descent: the candidates still assumed, judged by every
/// rebinding method of the class.
struct Round<'a> {
    scope: VerifyScope<'a>,
    candidates: &'a [InvEdge],
    /// The candidates this round assumes.
    surviving: Vec<InvEdge>,
    /// The fields positivity proves `>= 1`, for the grow-precondition
    /// discharge of a scaled `self.cap * k` argument.
    positivity_fields: &'a HashSet<FieldIndex>,
}

impl Round<'_> {
    /// Per candidate, whether it is still assumed once every method has
    /// answered. A candidate already dropped stays dropped.
    fn verdicts(&self, assumed: &[bool], constructors: &mut ConstructorSolves) -> Vec<bool> {
        let named_fields = invariant_fields(&self.surviving);
        let mut kept = assumed.to_vec();
        for f in self.scope.fns {
            let owner = FieldOwner {
                program: self.scope.tables.program,
                class: self.scope.class,
            };
            let rebound = rebound_fields(&f.body, &named_fields, f.receiver_param(), owner);
            if rebound.is_empty() {
                continue;
            }
            let mut solved_this_round;
            let solved = match f.is_constructor() {
                true => constructors.of(f),
                false => {
                    let assumed_edges = self.assumed_by(f);
                    solved_this_round = SolvedBody::of(f, &assumed_edges, self.scope.tables);
                    solved_this_round.as_mut()
                }
            };
            match solved {
                Some(solved) => self.withdraw_unproven(f, solved, &mut kept),
                None => self.withdraw_unmodelled(f, &rebound, &mut kept),
            }
        }
        kept
    }

    /// What a method other than a constructor assumes — see the module doc.
    fn assumed_by(&self, f: &HirFunction) -> Vec<InvEdge> {
        let scope = self.scope;
        let mut assumed: Vec<InvEdge> = self
            .surviving
            .iter()
            .chain(scope.positivity)
            .copied()
            .collect();
        if let (true, Some(helper)) = (f.is_private(), scope.tables.helpers.get(&f.id)) {
            let grow = GrowScope {
                program: scope.tables.program,
                positivity_fields: self.positivity_fields,
                fns: scope.fns,
                class: scope.class,
                table: scope.tables.table,
            };
            assumed.extend(precondition_edges(f.id, helper, &self.surviving, grow));
        }
        assumed
    }

    /// Drop each candidate the solved body does not carry at every exit.
    fn withdraw_unproven(&self, f: &HirFunction, solved: &mut SolvedBody, kept: &mut [bool]) {
        for (candidate, &edge) in self.candidates.iter().enumerate() {
            if !kept[candidate] {
                continue;
            }
            let refusal = match solved.verdict(edge) {
                ExitVerdict::Held => continue,
                ExitVerdict::TermNotNamed => Refusal::TermNotNamed,
                ExitVerdict::NotCarried { proven } => Refusal::NotReProven { proven },
            };
            kept[candidate] = false;
            trace::invariant_refusal(self.scope.class, &f.name, refusal, edge);
        }
    }

    /// Drop each candidate naming a field the unmodellable body rebinds, unless
    /// every write to that field is a literal the candidate admits. A candidate
    /// over fields the body does not rebind is out of its reach and stays.
    fn withdraw_unmodelled(
        &self,
        f: &HirFunction,
        rebound: &HashSet<FieldIndex>,
        kept: &mut [bool],
    ) {
        let literals = literal_stores(&f.body, rebound, f.receiver_param());
        for (candidate, &edge) in self.candidates.iter().enumerate() {
            if !kept[candidate] || !edge_names_field(edge, rebound) {
                continue;
            }
            if literals.as_ref().is_some_and(|l| l.preserves(edge)) {
                continue;
            }
            kept[candidate] = false;
            trace::invariant_refusal(self.scope.class, &f.name, Refusal::Unmodellable, edge);
        }
    }
}
