//! One body, read for what its `return`s hand the caller.
//!
//! [`returns_fresh`](super::returns_fresh) comes down to its fixpoint by asking a
//! body the same question again under weaker callee verdicts. Only the answer to
//! a call moves between two rounds: what the body writes, parks, transfers in or
//! takes out of a field is a property of its text. [`ReturnPaths`] is that text
//! read once, and [`ReturnPaths::verdict`] is one round's question.

use std::collections::{BTreeSet, HashMap, HashSet};

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::verdict::ReturnedStorage;

use axle_hir::expr::{HirCallTarget, HirExpr};
use axle_hir::program::{HirFunction, HirTypeDef};
use axle_hir::query::BindingWrites;
use axle_hir::visitor::{self, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use crate::hir_passes::memory::drop_insertion::bindings::parked_locals::ParkedLocals;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::SoleUseTemps;
use crate::hir_passes::memory::drop_insertion::bindings::transferred::Transferred;
use crate::hir_passes::memory::drop_insertion::elements::taken_element::TakenElementOwners;
use crate::hir_passes::memory::drop_insertion::fields::taken_field::TakenFields;

use super::callee_returns::CalleeReturns;
use super::fresh_locals::FreshLocals;
use super::path_verdict::PathCtx;
use super::returns_fresh::returns_single_owner;

/// The body of one function whose result a caller may come to solely own.
pub(super) struct ReturnPaths<'a> {
    f: &'a HirFunction,
    /// The temps a struct literal on a return path may take a buffer over from:
    /// the reading `acquisition` gives the same literal bound by a `let`.
    temps: SoleUseTemps<'a>,
    /// The fields a `return` takes out of a holder the walk releases, the answer
    /// `walk::return_exit` empties the field by.
    fields: TakenFields,
    written: HashSet<LocalId>,
    transferred: Transferred,
    parked: ParkedLocals,
    payload_binders: HashSet<LocalId>,
}

impl<'a> ReturnPaths<'a> {
    /// Read `f`, or `None` when no round can prove anything of it: it has no body
    /// here, or its return type is no single owner's ([`returns_single_owner`]).
    pub(super) fn of(
        f: &'a HirFunction,
        facts: &'a OwnershipFacts,
        strings: &OwnedStringProducers,
        types: &[(TypeId, HirTypeDef)],
    ) -> Option<Self> {
        if f.is_native || !returns_single_owner(&f.return_type) {
            return None;
        }
        let BindingWrites {
            locals: written,
            params: written_params,
        } = f.body.binding_writes();

        Some(Self {
            f,
            temps: SoleUseTemps::of(f, facts, strings),
            fields: TakenFields::of(f, types),
            transferred: Transferred::of(f, &written, &written_params),
            written,
            parked: ParkedLocals::of(&f.body, facts, &|target, position| {
                facts.retains_arg(target, position)
            }),
            payload_binders: f.binders_owning_their_payload(),
        })
    }

    /// The bodies whose verdict [`Self::verdict`] may read: every one a call of the text may
    /// run. One left out would leave this body proven by a verdict that fell. A call that
    /// names no body answers the same whatever the others do.
    pub(super) fn bodies_called(&self, callees: CalleeReturns<'_>) -> Vec<usize> {
        struct Called<'c> {
            callees: CalleeReturns<'c>,
            bodies: BTreeSet<usize>,
        }
        impl HirVisit for Called<'_> {
            fn visit_call_target(&mut self, target: &HirCallTarget) {
                let run = self.callees.bodies_run_by(target).unwrap_or_default();
                self.bodies.extend(run.iter().map(|body| body.index()));
            }
        }

        let mut called = Called {
            callees,
            bodies: BTreeSet::new(),
        };
        called.visit_block(&self.f.body);
        called.bodies.into_iter().collect()
    }

    /// The weakest verdict any return path earns under the callee verdicts still
    /// standing. A body with no return at all (an `extern "C"` declaration) proves
    /// nothing.
    pub(super) fn verdict(
        &self,
        callees: CalleeReturns<'_>,
        elements: &TakenElementOwners,
    ) -> ReturnedStorage {
        let paths = self.paths_under(callees);
        let mut weakest: Option<ReturnedStorage> = None;
        self.f.for_each_return_value(|value| {
            let handed = match self.takes_out(elements, value) {
                true => ReturnedStorage::SoleOwner,
                false => paths.storage_of(value),
            };
            weakest = Some(match weakest {
                Some(so_far) => so_far.meet(handed),
                None => handed,
            });
        });
        weakest.unwrap_or(ReturnedStorage::Unproven)
    }

    /// The path analysis of this round, holding the locals that carry a proven
    /// value: declared from one, and either never written again or only
    /// overwritten by proven stores. They are collected in statement order, so a
    /// local declared from another proven local is proven too.
    fn paths_under<'r>(&'r self, callees: CalleeReturns<'r>) -> PathCtx<'r> {
        let mut paths = PathCtx {
            callees,
            temps: &self.temps,
            transferred: &self.transferred,
            written: &self.written,
            parked: &self.parked,
            payload_binders: &self.payload_binders,
            fresh_locals: HashMap::new(),
        };
        let mut binder = FreshLocals::new(&mut paths);
        visitor::walk_hir_block(&mut binder, &self.f.body);
        binder.settle();
        paths
    }

    /// `true` when the walk takes `value` out of its container before the
    /// teardown: an object slot of a walked array, or an object field of a holder
    /// it releases. The caller is then its only owner.
    ///
    /// Asked of the `return` itself and not in [`PathCtx::storage_of`], which also
    /// judges initialisers: the same read bound to a local first is not taken out.
    fn takes_out(&self, elements: &TakenElementOwners, value: &HirExpr) -> bool {
        elements.takes_out(self.f.id, value) || self.fields.takes_out(value)
    }
}
