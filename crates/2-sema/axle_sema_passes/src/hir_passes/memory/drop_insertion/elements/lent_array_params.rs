//! Which borrowed array parameters leave every object of the array to the caller.
//!
//! A caller releases the objects of an array it alone holds. Lending the array to a
//! function keeps that true only when the function parks none of them:
//!
//! ```text
//!  fn total(a : Node[]) : i32 { return a[0].v + a[1].v; }      lent: it only looks
//!  fn first(a : Node[]) : Node { return a[0]; }                lent: the caller follows the result
//!  fn park(a : Node[], mut h : Hold) { h.node = a[0]; }        not lent: two owners
//! ```
//!
//! The question is the one [`super::elem_ownership`] asks of an array the body made, so the
//! same walk answers it, the parameter standing in for the array
//! ([`super::param_elements`]).
//!
//! # A parameter lent on
//!
//! A body may lend the array further, to itself included. Every parameter starts out as
//! lent and one that fails is struck out, until nothing changes: a body that parks an
//! object refuses each parameter that reaches it, and a recursion that parks nothing
//! refuses none.
//!
//! # Which way it errs
//!
//! Towards refusing: a body this build did not read, a trait slot a later program can
//! fill, a function value. The caller then leaves the objects, a leak.
//!
//! # Two files
//!
//! `borrower.rs` reads one body. This one settles them together, and answers for a call.
//!
//! Entry: the program as the author wrote it. Exit: the lent parameters.

mod borrower;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirCallExpr, HirCallTarget};
use axle_hir::program::HirProgram;

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::elem_ownership::ElementTables;
use super::param_elements::ArrayParamSlot;
use borrower::Borrower;

/// Whether a call is over when the next expression runs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CallRuns {
    /// `look(arr)`.
    ToItsEnd,
    /// `spawn look(arr)`: the task runs beside its launcher.
    InATask,
}

/// The array parameters whose body keeps no object of the array.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct LentArrayParams {
    params: HashSet<ArrayParamSlot>,
}

impl LentArrayParams {
    /// The lent parameters of `program`. `tables` holds the call verdicts proven so far.
    pub(in super::super) fn compute(program: &HirProgram, tables: ElementTables<'_>) -> Self {
        let borrowers = Borrower::all_of(program, &tables);
        let every_param = Self {
            params: borrowers.iter().flat_map(Borrower::params).collect(),
        };
        let rounds = every_param.rounds_to_settle();
        iterate_to_fixpoint(every_param, rounds, |assumed| {
            assumed.confirmed_by(&borrowers, tables)
        })
        .trusted()
        .unwrap_or_default()
    }

    /// Each round but the last strikes a parameter out.
    fn rounds_to_settle(&self) -> u32 {
        let strikes = u32::try_from(self.params.len()).unwrap_or(u32::MAX);
        strikes.saturating_add(1)
    }

    /// The parameters their own body still proves lent when all of `self` are.
    fn confirmed_by(&self, borrowers: &[Borrower<'_>], tables: ElementTables<'_>) -> Self {
        let mut params = HashSet::new();
        for borrower in borrowers {
            params.extend(borrower.still_lent(tables, self));
        }
        Self { params }
    }

    fn contains(&self, function: FunctionId, position: usize) -> bool {
        self.params.contains(&ArrayParamSlot { function, position })
    }

    /// Whether the array at `position` of `call` is lent: the callee keeps nothing of it,
    /// neither the buffer nor an object of its slots. Both element proofs ask here.
    pub(super) fn lends(
        &self,
        callees: CalleeReturns<'_>,
        call: &HirCallExpr,
        position: usize,
        runs: CallRuns,
    ) -> bool {
        let Some(array) = call.args.get(position) else {
            return false;
        };
        // The slots of an array of structs hold no pointer to park.
        if callees.lends_buffer_of(&array.ty, &call.target, position) {
            return true;
        }
        match runs {
            CallRuns::ToItsEnd => self.leaves_every_object(callees, &call.target, position),
            // The task may still read the objects when its launcher releases them.
            CallRuns::InATask => false,
        }
    }

    /// Whether every body a call to `target` may run leaves the array at `position` and its
    /// objects alone. A target whose bodies were not read, or cannot be named, does not.
    fn leaves_every_object(
        &self,
        callees: CalleeReturns<'_>,
        target: &HirCallTarget,
        position: usize,
    ) -> bool {
        let Some(bodies) = callees.every_body_run_by(target) else {
            return false;
        };
        if bodies.is_empty() || callees.retains_arg(target, position) {
            return false;
        }
        bodies.into_iter().all(|body| self.contains(body, position))
    }
}
