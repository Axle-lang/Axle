//! An `own` parameter the body still owes for a while before it hands it on,
//! bound to an entry local before the drop flags are planned.
//!
//! Two shapes owe it:
//!
//! | The body hands it on | Owed | Released through |
//! |---|---|---|
//! | along some paths only | on the others | a drop flag |
//! | past an exit, or by a `return` under a condition | until it leaves | the exits that go without it (`bindings::departing`) |
//!
//! `fn f(own a : Node, c : i32) { if (c > 5) { return eat(a); } return 0; }`:
//! the callee owes `a` on the path that skips `eat`, and only a drop flag says
//! which path ran. A flag belongs to a **local** and is planned over the
//! untouched body (`Walker::for_function`), while the entry binding a claimed
//! parameter is released through is written later (`Walker::enter_body`). So
//! such a parameter is bound here, before the plan reads the body:
//!
//! ```text
//! let __owned_a = a;                        // LocalRole::TransferredParam
//! if (c > 5) { return eat(__owned_a); }
//! ```
//!
//! From then on it is an ordinary flagged local: the plan reads its role as
//! owned storage (`bindings::flag_candidates`), its declaration mints the flag
//! (`Walker::flag_intent`), and `enter_body` files the transfer against it
//! instead of minting a second binding.
//!
//! The second shape, `let k = risky(); return eat(a, k);` or
//! `if (c) { return a; } return b;`, needs no more than the name: a fresh local
//! that leaves by the same statement is released by every exit that goes without
//! it, a raise in `risky` and the `return` of the other parameter among them. It
//! serves a value no `drop` names.
//!
//! In the first shape a parameter is bound only when the plan would flag its
//! binding and every way the body hands it on is a door a flag marks in place
//! (`bindings::departure_doors`). The test runs on a copy of the body: bound
//! there, the binding's every door must be one the walk marks
//! (`MovedLocals::flaggable`), the candidate scan must accept it, and with
//! those doors taken out the capture walk must find the parameter handed on
//! nowhere. A `return`, a `throw`, a closure capture, `&p`, a launch — any
//! position the capture walk lists that is not such a door — leaves the
//! parameter withheld, which leaks and never frees twice.
//!
//! Only a parameter a flag can guard the release of is bound: a dynamic array
//! whose slots own no storage, or an owned object, never written.
//!
//! A body that runs as a machine is bound alike. Its binding becomes a frame
//! field, which the machine clears where the value leaves
//! (`machine_lowering::frame::departure_hoist`), so the teardown of a task given
//! up midway releases it only while the frame still holds it.
//!
//! Entry: the body with its declarations folded, before any per-body fact is
//! read. Exit: each bound parameter is read through its binding alone,
//! declared at the top of the body.

use std::collections::{HashMap, HashSet};

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::LocalRole;

use axle_hir::build::ParamRename;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirLocal, HirParameter, NodeIdAllocator};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::ownership::param::capture::MatchOverParam;

use super::departing::an_exit_goes_without;
use super::departure_doors::DepartureDoors;
use super::flag_candidates::{flag_candidates, Departures};
use super::hand_release::DroppedLocals;
use super::null_start::NullStarts;
use super::own_params;
use crate::hir_passes::memory::drop_insertion::program::owned_object::is_drop_owned_object;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;
use crate::hir_passes::{self, LocalMinter};

/// Gives a local of its own to each `own` parameter a body owes until it hands it on.
pub(in super::super) struct HandedOnParamBinder<'a> {
    /// The program tables of the pass.
    pub(in super::super) tables: ProgramTables<'a>,
}

/// One parameter and the local that reads it from the top of the body on.
struct BoundParam<'p> {
    param: &'p HirParameter,
    local: LocalId,
}

impl BoundParam<'_> {
    /// `let <local> = <param>;`, its initialiser carrying the node id `init`.
    fn declaration(&self, init: HirNodeId, span: Span) -> HirStmt {
        let value = HirExpr::new(
            init,
            span,
            self.param.ty.clone(),
            HirExprKind::Param(self.param.id),
        );
        let decl = HirVariableDecl {
            local: self.local,
            name: naming::owned_param_binding_name(&self.param.name),
            ty: self.param.ty.clone(),
            init: Some(value),
            mutability: Mutability::Immutable,
        };
        HirStmt::new(HirStmtKind::VariableDecl(decl), span)
    }

    /// A copy of `f` that reads the parameter through the binding alone, the
    /// binding declared first and stamped with its role.
    fn bound_copy_of(&self, f: &HirFunction) -> HirFunction {
        let mut copy = f.clone();
        let onto = HashMap::from([(self.param.id, self.local)]);
        ParamRename {
            onto: &onto,
            receiver: f.receiver_param(),
        }
        .apply(&mut copy.body);
        let binding = self.declaration(HirNodeId::SYNTHETIC, f.span);
        copy.body.stmts.insert(0, binding);
        let mut bound = HirLocal {
            id: self.local,
            name: naming::owned_param_binding_name(&self.param.name),
            ty: self.param.ty.clone(),
            span: f.span,
            ..HirLocal::default()
        };
        bound.set_role(LocalRole::TransferredParam);
        copy.locals.push(bound);
        copy
    }
}

impl HandedOnParamBinder<'_> {
    /// Bind every parameter of `f` the module documentation admits, minting
    /// the initialisers' node ids from `ids`.
    pub(in super::super) fn bind_in(&self, f: &mut HirFunction, ids: &mut NodeIdAllocator) {
        let bound: Vec<HirParameter> = self
            .admitted(f)
            .into_iter()
            .filter_map(|id| f.params.iter().find(|p| p.id == id).cloned())
            .collect();
        if bound.is_empty() {
            return;
        }
        let span = f.span;
        let receiver = f.receiver_param();
        let mut minter = LocalMinter::for_function(f);
        let mut onto = HashMap::new();
        let mut declarations = Vec::new();
        for param in &bound {
            let local = minter.fresh_in_role(
                |_| naming::owned_param_binding_name(&param.name),
                param.ty.clone(),
                span,
                LocalRole::TransferredParam,
            );
            onto.insert(param.id, local);
            declarations.push(BoundParam { param, local }.declaration(ids.fresh(), span));
        }
        ParamRename {
            onto: &onto,
            receiver,
        }
        .apply(&mut f.body);
        f.body.stmts.splice(0..0, declarations);
        minter.commit_to(f);
    }

    /// The parameters of `f` to bind.
    fn admitted(&self, f: &HirFunction) -> Vec<ParamId> {
        let receiver = f.receiver_param();
        let written = f.body.binding_writes().params;
        let facts = self.tables.exit_retention.facts;
        let captured = own_params::captured_by_body(f, facts, MatchOverParam::HandsItOn);
        f.params
            .iter()
            .filter(|p| p.ownership.retains_argument())
            .filter(|p| receiver != Some(p.id) && !written.contains(&p.id))
            .filter(|p| captured.contains(&p.id))
            .filter(|p| self.flag_can_guard(&p.ty))
            .filter(|p| self.released_once_bound(f, p))
            .map(|p| p.id)
            .collect()
    }

    /// `true` when a drop flag can guard the release of a value of `ty`: the
    /// shapes `Walker::flag_intent` mints a flag for. An array whose slots own
    /// storage is left out, since the slot proof is asked of the parameter.
    fn flag_can_guard(&self, ty: &HirType) -> bool {
        match ty.is_dynamic_array() {
            true => ty
                .array_element()
                .is_some_and(HirType::is_primitive_or_void),
            false => is_drop_owned_object(ty, |id| self.tables.trait_ids.contains(&id)),
        }
    }

    /// `true` when, asked of a copy of `f` with the parameter bound, some exit
    /// releases it through the binding.
    fn released_once_bound(&self, f: &HirFunction, param: &HirParameter) -> bool {
        let local = LocalId::new(hir_passes::mint_seed(f));
        let trial = BoundParam { param, local }.bound_copy_of(f);
        self.owed_until_it_leaves(&trial, local) || self.flagged(trial, local, param.id)
    }

    /// `true` when the body of `trial` hands `local` on and some exit goes
    /// without it.
    fn owed_until_it_leaves(&self, trial: &HirFunction, local: LocalId) -> bool {
        !DroppedLocals::in_body(&trial.body).contains(local)
            && an_exit_goes_without(&trial.body, local, self.tables.exit_retention.facts)
    }

    /// `true` when the plan flags `local` in `trial` and every position that
    /// hands `param` on is a door the walk marks.
    fn flagged(&self, mut trial: HirFunction, local: LocalId, param: ParamId) -> bool {
        let rebound: HashSet<LocalId> = trial.body.binding_writes().locals;
        let doors = self.tables.departure_doors(None);
        let moved = self.tables.moved_locals(&trial, &rebound, doors);
        if !moved.flaggable.contains(&local) {
            return false;
        }
        let departures = Departures {
            all: &moved.all,
            flaggable: &moved.flaggable,
        };
        let results = self.tables.callee_returns();
        let types = self.tables.reclaimable_types();
        let found = flag_candidates(
            &trial,
            doors,
            results,
            types,
            &NullStarts::of(&trial, results, types),
            departures,
        );
        if !found
            .sets
            .iter()
            .any(|set| set.members().any(|member| member == local))
        {
            return false;
        }
        trial.body.stmts.remove(0);
        let mut taken_out = DoorsTakenOut {
            doors,
            local,
            param,
        };
        taken_out.visit_block(&mut trial.body);
        let facts = self.tables.exit_retention.facts;
        !own_params::captured_by_body(&trial, facts, MatchOverParam::HandsItOn).contains(&param)
    }
}

/// Every door operand naming `local` replaced by a value that names nothing,
/// and every other read of `local` turned back into a read of `param`: what is
/// left hands the parameter on only where no door does.
struct DoorsTakenOut<'a> {
    doors: DepartureDoors<'a>,
    local: LocalId,
    param: ParamId,
}

impl HirVisitMut for DoorsTakenOut<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Asked before the operands are visited, while they still name `local`.
        for door in self.doors.at(expr) {
            if door.local != self.local {
                continue;
            }
            if let Some(operand) = door.operand_to_replace(expr) {
                let (span, ty) = (operand.span, operand.ty.clone());
                *operand = HirExpr::new(HirNodeId::SYNTHETIC, span, ty, HirExprKind::NullLiteral);
            }
        }
        if matches!(expr.kind, HirExprKind::Local(local) if local == self.local) {
            expr.kind = HirExprKind::Param(self.param);
        }
        walk_hir_expr_mut(self, expr);
    }
}

impl Walker<'_> {
    /// File the transfer of every parameter bound before the plan
    /// ([`HandedOnParamBinder`]) against its binding, as
    /// `Walker::file_owned_params` files a claimed parameter's, and answer the
    /// parameters it filed: they need no entry binding of their own.
    pub(in super::super) fn adopt_bound_params(&mut self, f: &HirFunction) -> HashSet<ParamId> {
        let bound = f.locals_in_role(LocalRole::TransferredParam);
        let mut adopted = HashSet::new();
        for stmt in &f.body.stmts {
            let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
                continue;
            };
            let Some(HirExprKind::Param(param)) = decl.init.as_ref().map(|init| &init.kind) else {
                continue;
            };
            if !bound.contains(&decl.local) {
                continue;
            }
            self.adopted_params.insert(decl.local);
            if self.sole_object_params.contains(param) {
                self.sole_object_owners.insert(decl.local);
            }
            self.originate_transferred_param(*param);
            adopted.insert(*param);
        }
        adopted
    }
}

#[cfg(test)]
#[path = "own_param_binding_tests.rs"]
mod tests;
