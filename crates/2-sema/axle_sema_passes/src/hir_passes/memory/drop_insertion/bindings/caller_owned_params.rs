//! A borrowed parameter the body overwrites with a value it owns.
//!
//! A borrowed parameter names storage the caller owns and releases. Writing to
//! it only rebinds the name inside the callee, so the value it is given
//! belongs to nobody the caller knows about: this body made it, and this body
//! must release it. Left alone, the ledger keeps the name on the caller's
//! withheld backing for the whole body and the stored value leaks.
//!
//! The name is moved onto an entry binding, as a written `own` parameter's is,
//! so every value it holds is an ordinary local's. What differs is the first
//! value: it is the caller's, so the binding starts on the caller-owned backing
//! and releases nothing until a store proves otherwise.
//!
//! A store gives the binding its own release only when it provably runs on every
//! path that reaches the exit the release is emitted at: a statement of the
//! block that declares the binding, storing a fresh allocation or a call's
//! handed-over result. A copy given its value under a branch or a loop holds
//! one owner's value or the other's at the exit, which only a drop flag tells
//! apart: a name the flag planner took is left to it
//! (`flag_candidates::scan::unowned_start`). One the planner refused stays on the
//! caller's backing. A release at the exit would free the caller's value on the
//! path that skipped the store, so the stored value leaks, and an allocation is
//! filed as that declared leak.
//!
//! A parameter the body hands on in any form (returns it, parks it, passes it
//! to a retaining callee, drops it) gets no entry binding: the receiver of that
//! hand-off releases it, and a second release here would free it twice.
//!
//! Source code never re-binds a parameter: a body that evolves one copies it,
//! `var cur = a;`. That copy is the same entry binding written by the author, so
//! it is adopted under the same conditions rather than given a second one. The
//! hand-off to look for is then the copy's: a value stored into it that a later
//! door gives away is its receiver's, and the store files nothing for it.
//!
//! Entry: the body as the author wrote it. Exit: the stores that qualify have
//! moved their binding onto a fresh backing and filed its release in the
//! declaring block; every other store is untouched.

use axle_common::{Mutability, OwnershipKind};
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;
use axle_hir_core::verdict::LeakReason;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::ownership::param::capture::MatchOverParam;

use crate::hir_passes::memory::drop_insertion::bindings::own_params::{
    captured_by_body, EntryBindings, RetargetedParam,
};
use crate::hir_passes::memory::drop_insertion::bindings::surrendered_scrutinees::SurrenderedScrutinees;
use crate::hir_passes::memory::drop_insertion::decision::facts::leaked_site;
use crate::hir_passes::memory::drop_insertion::ledger::rearm::{RearmedName, StoreReach};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan, Withheld};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Add an entry binding to `entry` for every borrowed parameter of `f` that
    /// the body overwrites and never hands on, and remember it as caller-owned
    /// until a store gives it a value of its own. A `var` the author declared
    /// from such a parameter and overwrites is that binding already, and is
    /// adopted as one.
    ///
    /// Only an array or an owned object qualifies, and only in a body whose
    /// frame this walk owns: a machine moves its parameters into a
    /// coroutine frame, and a receiver is never assigned.
    pub(super) fn bind_caller_owned_params(&mut self, f: &HirFunction, entry: &mut EntryBindings) {
        if f.is_machine() {
            return;
        }
        let written = f.body.binding_writes();
        let captured = captured_by_body(
            f,
            self.tables.exit_retention.facts,
            MatchOverParam::HandsItOn,
        );
        let surrendered = SurrenderedScrutinees::of(f);
        let receiver = f.receiver_param();
        let kept_in_this_body = |p: &HirParameter| {
            !captured.contains(&p.id) && !surrendered.contains(&p.id) && receiver != Some(p.id)
        };
        for copy in f.body.param_copies() {
            let Some(p) = f.params.iter().find(|p| p.id == copy.param) else {
                continue;
            };
            let overwritten_copy = written.locals.contains(&copy.local)
                && !self.drop_flags.is_candidate(copy.local)
                && !written.params.contains(&p.id)
                && kept_in_this_body(p);
            if self.lends_releasable_storage(p) && overwritten_copy {
                self.caller_owned_entries.insert(copy.local);
                entry.adopted.push(RetargetedParam {
                    param: p.id,
                    binding: copy.local,
                    ty: p.ty.clone(),
                });
            }
        }
        for p in &f.params {
            let overwritten_here = written.params.contains(&p.id) && kept_in_this_body(p);
            if !(self.lends_releasable_storage(p) && overwritten_here) {
                continue;
            }
            let span = self.fn_span;
            let name = naming::owned_param_binding_name(&p.name);
            let binding = self.minter.fresh(|_| name.clone(), p.ty.clone(), span);
            self.local_tys.insert(binding, p.ty.clone());
            self.caller_owned_entries.insert(binding);
            let init = self.build_expr(span, p.ty.clone(), HirExprKind::Param(p.id));
            entry.retargeted.push(RetargetedParam {
                param: p.id,
                binding,
                ty: p.ty.clone(),
            });
            entry.stmts.push(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: binding,
                    name,
                    ty: p.ty.clone(),
                    init: Some(init),
                    mutability: Mutability::Mutable,
                }),
                span,
            ));
        }
    }

    /// `true` for a borrowed parameter whose storage this body could release:
    /// an array or an owned object.
    fn lends_releasable_storage(&self, p: &HirParameter) -> bool {
        let borrowed = matches!(p.ownership, OwnershipKind::Borrowed);
        borrowed && (p.ty.is_dynamic_array() || self.owned_object_drop(&p.ty).is_some())
    }

    /// The entry binding `store` writes and the value it writes, when that value
    /// is one this body owns: an array allocated on the heap, an object
    /// allocated on the heap, or a call that hands its result over.
    ///
    /// A frame-resident array is excluded: the frame reclaims it, and a release
    /// would hand a stack address to the allocator.
    fn owned_value_stored_into_entry<'e>(
        &self,
        store: &'e HirExpr,
    ) -> Option<(LocalId, &'e HirExpr)> {
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let HirLValue::Local(local) = &assign.target else {
            return None;
        };
        if !self.caller_owned_entries.contains(local) {
            return None;
        }
        let value: &HirExpr = &assign.value;
        self.stored_value_is_owned(value).then_some((*local, value))
    }

    /// `true` when `store` is the kind this module may give a release to, so
    /// the statement walk lifts it out of a block's tail where the release is
    /// filed after its unwind snapshot.
    pub(in super::super) fn store_may_own_into_caller_owned(&self, store: &HirExpr) -> bool {
        self.owned_value_stored_into_entry(store).is_some()
    }

    /// Give `a = <owned value>` a release when `a` still names the caller's
    /// storage and the store runs on every path to the declaring block's exit.
    ///
    /// The name leaves the caller-owned backing for a fresh one, filed and
    /// registered in the declaring block. The caller-owned backing keeps its
    /// verdict, so a second name on the caller's value still releases nothing.
    /// Answers nothing: the ledger and the scope stack are the report.
    pub(in super::super) fn rearm_caller_owned_store(&mut self, store: &HirExpr) {
        let Some((local, value)) = self.owned_value_stored_into_entry(store) else {
            return;
        };
        let on_caller_backing = matches!(
            self.releases.withheld_reason(&Backed::Local(local)),
            Some(Withheld::CallerOwned)
        );
        if !on_caller_backing || self.leaves_by_an_unwalked_door(local) {
            return;
        }
        let Some(site) = self.rearm_site(local, StoreReach::DeclaringBlock) else {
            let left = leaked_site(LeakReason::StoredOffTheDeclaringBlock);
            self.file_stored_allocation(value, &left);
            return;
        };
        let name = RearmedName::StoredName {
            target: local,
            value,
        };
        self.rearm(site, name, ReleasePlan::ByType);
    }

    /// `true` when the body gives `local` away where this walk cannot take a
    /// filed release off again: its receiver releases the value, and the scope
    /// exit would release it a second time.
    ///
    /// A name that leaves only as a call argument the walk reads is not one of
    /// them, since the call withdraws the release (`Walker::note_own_moves`).
    fn leaves_by_an_unwalked_door(&self, local: LocalId) -> bool {
        match self.releases.withheld_reason_against(&Backed::Local(local)) {
            None => false,
            Some(Withheld::MovedOut) => !self.rebindable_moves.contains(&local),
            Some(
                Withheld::ReleasedByHand
                | Withheld::HandleIndexEscaped
                | Withheld::TransitionConsumed
                | Withheld::CallerOwned
                | Withheld::LentOnSomePaths(_)
                | Withheld::DisplacedFieldValue(_),
            ) => true,
        }
    }
}
