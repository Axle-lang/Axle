//! What a call to each function may write in memory its caller can see — the
//! one derivation of [`CalleeWrites`].
//!
//! Entry: a whole [`HirProgram`] whose `purity` table holds what the purity
//! classifier and `nofree` proved, and whose `uses_arena` stamps are final.
//! Exit: one summary per function, indexed by position in
//! `program.functions`, never by `FunctionId`.
//!
//! # How a summary is built
//!
//! 1. A function `purity` proves to write nothing and free nothing is
//!    **pinned** to `Nothing`: it is not seeded, so it keeps the engine's
//!    bottom, and it receives nothing from its callees.
//! 2. Every other function is seeded with what its own body does: `Anything`
//!    for a body that is not a source body, uses the arena (its reset at exit
//!    is a free) or calls a site the graph could not resolve; otherwise the
//!    level its stores reach ([`BodyWrites`]).
//! 3. The seeds flow from each callee to its callers along the call graph,
//!    joined at every node — [`propagate_joined`], the engine `may_throw` rides.
//!
//! Every unpinned node is seeded explicitly: a node left unseeded reads as
//! writing nothing, which only a purity pin may claim.
//!
//! # Why this is a function and not a type
//!
//! The family's reason, stated at [`super::from_hir`]: the product is the
//! kernel's vector, and a wrapper would only forward to it.
//!
//! # Which way it errs
//!
//! Toward `Anything`. A store this walk cannot bound, a call it cannot follow
//! and a statement that frees or runs hidden code all raise the summary to the
//! top, which costs a reader an optimisation; a summary one step too low lets
//! a reader keep a fact across a call that changed it.

use std::collections::HashSet;

use axle_hir_core::ids::ParamId;
use axle_hir_core::tables::builtins::builtin_writes_caller_memory;
use axle_hir_core::verdict::{CalleeWrites, ParamPassing, PurityInfo, StoreShape};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, NodeEffect};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, StmtSideEffect};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::{propagate_joined, ExpansionCap, Unsettled};
use axle_sema_kernel::graph::cfg::CfgError;

use super::from_hir;
use super::sites::{EdgeSemantics, TraitPolicy};
use super::trait_rows::TraitRows;

/// One summary per function, indexed by position in `program.functions`.
///
/// `traits` is how a call through a trait slot is followed: `Opaque` reads it
/// as an unknown callee, `Expand` as a call to every body its rows can run.
///
/// # Errors
/// [`CfgError`] when the call graph cannot be built. No summary is then
/// trustworthy, and the caller reads every function as `Anything`.
pub fn summarise(
    program: &HirProgram,
    traits: TraitPolicy<'_>,
) -> Result<Vec<CalleeWrites>, CfgError> {
    let rows = match &traits {
        TraitPolicy::Expand(rows) => Some(*rows),
        TraitPolicy::Opaque => None,
    };
    let sites = from_hir::build(program, EdgeSemantics::EverySite, traits)?;

    let pinned: Vec<bool> = program
        .functions
        .iter()
        .map(|f| {
            program
                .purity
                .get(&f.id)
                .is_some_and(PurityInfo::writes_nothing_and_frees_nothing)
        })
        .collect();

    let seeds: Vec<(u32, CalleeWrites)> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(node, _)| !pinned[*node])
        .map(|(node, f)| {
            let unresolved = sites.unresolved.get(node).is_none_or(|e| !e.is_empty());
            let own = if !f.is_source_body() || f.uses_arena || unresolved {
                CalleeWrites::Anything
            } else {
                BodyWrites::summary_of(f, rows)
            };
            (node as u32, own)
        })
        .collect();

    let callers = sites.graph.preds();
    // A summary says what a call *may* write, so a join that did not settle is
    // answered by its over-approximation, never by a smaller set.
    let summaries = propagate_joined(
        program.functions.len(),
        CalleeWrites::Nothing,
        seeds,
        |node| {
            callers
                .get(node as usize)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|caller| !pinned.get(**caller).copied().unwrap_or(false))
                .map(|&caller| caller as u32)
                .collect::<Vec<_>>()
        },
        CalleeWrites::join,
        ExpansionCap::RECOMMENDED,
    );
    Ok(summaries.unwrap_or_else(Unsettled::over_approximation))
}

/// What a call whose target names no body may write in its caller's memory.
///
/// A builtin and a vector op answer from their declared effect. A constructor
/// runs a body that may store into what it was handed, and a trait slot, a
/// function value and an import name nothing this reads, so each may write
/// anything; so does a `Function` or `Method` target the caller could not
/// resolve. A resolved callee answers with its own `writes_when_called`.
pub fn at_call_without_a_body(target: &HirCallTarget) -> CalleeWrites {
    let writes = match target {
        HirCallTarget::Builtin(id) => builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => op.has_side_effect(),
        HirCallTarget::Constructor(_)
        | HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_)
        | HirCallTarget::Function(_)
        | HirCallTarget::Method { .. } => true,
    };
    match writes {
        true => CalleeWrites::Anything,
        false => CalleeWrites::Nothing,
    }
}

/// What one body writes by itself, its callees left to the graph.
struct BodyWrites<'a> {
    /// The parameters passed by address: rebinding one writes the caller's
    /// storage, whole-value assignment included.
    by_address: HashSet<ParamId>,
    /// The dispatch rows a trait call is followed through, when the caller
    /// holds them.
    rows: Option<&'a TraitRows>,
    writes: CalleeWrites,
}

impl<'a> BodyWrites<'a> {
    /// The level `function`'s own body reaches.
    fn summary_of(function: &HirFunction, rows: Option<&'a TraitRows>) -> CalleeWrites {
        let mut walk = BodyWrites {
            by_address: function
                .params
                .iter()
                .filter(|p| p.passing == ParamPassing::ByAddress)
                .map(|p| p.id)
                .collect(),
            rows,
            writes: CalleeWrites::Nothing,
        };
        walk.visit_block(&function.body);
        if let Some(result) = &function.body.result {
            walk.visit_expr(result);
        }
        walk.writes
    }

    fn note(&mut self, level: CalleeWrites) {
        self.writes = self.writes.join(&level);
    }

    fn is_settled(&self) -> bool {
        self.writes == CalleeWrites::Anything
    }

    /// File one store by the reach of its place.
    fn store(&mut self, shape: StoreShape) {
        match shape {
            StoreShape::OwnLocal => {}
            StoreShape::Parameter(id) => {
                if self.by_address.contains(&id) {
                    self.note(CalleeWrites::Anything);
                }
            }
            StoreShape::ScalarField(slot) => self.note(CalleeWrites::scalar_field(slot)),
            StoreShape::ScalarElement => self.note(CalleeWrites::scalar_element()),
            StoreShape::Unbounded => self.note(CalleeWrites::Anything),
        }
    }

    /// A call whose effect the graph does not carry: an intrinsic that writes
    /// caller memory, a constructor called by name, or a trait slot whose
    /// bodies are not all known. Every other target is an edge of the graph,
    /// or an unresolved site the seed already reads as `Anything`.
    fn call(&mut self, call: &HirCallExpr) {
        let level_here = match &call.target {
            HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Constructor(_) => at_call_without_a_body(&call.target),
            // The graph keeps the rows that carry the slot and drops one that
            // does not; a partial set read as the whole would be a proof over
            // bodies nobody looked at.
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => match self
                .rows
                .is_none_or(|rows| rows.bodies(*trait_id, *method_index).is_none())
            {
                true => CalleeWrites::Anything,
                false => CalleeWrites::Nothing,
            },
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::Import(_)
            | HirCallTarget::Indirect(_) => CalleeWrites::Nothing,
        };
        self.note(level_here);
    }
}

impl HirVisit for BodyWrites<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.is_settled() {
            return;
        }
        match stmt.kind.side_effect() {
            StmtSideEffect::Releases(_)
            | StmtSideEffect::RunsBaseConstructor
            | StmtSideEffect::Synchronizes => self.note(CalleeWrites::Anything),
            StmtSideEffect::WritesElements { target, element } => {
                if element.is_value_primitive() && target.ty.is_array() {
                    self.note(CalleeWrites::scalar_element());
                } else {
                    self.note(CalleeWrites::Anything);
                }
            }
            StmtSideEffect::ThroughItsExpressions => {}
        }
        walk_hir_stmt(self, stmt);
    }

    /// Matched exhaustively over [`NodeEffect`]: an unclassified node would
    /// read as writing nothing, which is the unsafe direction.
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.is_settled() {
            return;
        }
        match expr.kind.effect() {
            NodeEffect::Call(call) => self.call(call),
            NodeEffect::Construct | NodeEffect::TaskRuntime | NodeEffect::Release => {
                self.note(CalleeWrites::Anything)
            }
            // A store is filed below by its shape; an address handed out is a
            // channel, and a store through it is a `Deref` the walk meets.
            NodeEffect::Write
            | NodeEffect::AddressOf(_)
            | NodeEffect::ReadIndirect
            | NodeEffect::ReadField
            | NodeEffect::Pure => {}
        }
        if let Some(shape) = expr.kind.store_shape() {
            self.store(shape);
        }
        // A `malloc` that supersedes a buffer is a `realloc` of a block the
        // caller may still name, with no release statement left to say so.
        if let HirExprKind::NewArray(alloc) = &expr.kind {
            if alloc.supersedes.is_some() {
                self.note(CalleeWrites::Anything);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
#[path = "writes_tests.rs"]
mod tests;
