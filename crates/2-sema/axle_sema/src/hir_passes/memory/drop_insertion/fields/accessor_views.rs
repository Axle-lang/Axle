//! The fields a function hands its caller as a view, and the call sites that
//! keep such a view alive.
//!
//! A function that returns `recv.f` does not move the field out: the caller
//! holds a view of storage the receiver still owns. That view is harmless while
//! it lives inside one expression (`out.raw()[0]`, `h.raw().len`) and dangerous
//! once something binds it — a `let`, a store, a retained argument, a `return` —
//! because a later reassignment of the field frees the buffer under the binding.
//!
//! So returning a field disqualifies nothing by itself. The field is
//! disqualified where a call to a function that returns it has its result bound
//! ([`AccessorViews::bound_keys`]).
//!
//! Which way it errs: a bound call whose callee is not named (a trait slot, a
//! function value, a builtin) may return any viewed field, so it disqualifies
//! every one — a leak, never a release under a live view.
//!
//! Entry: filled while each body is walked. Exit: read once, after the last
//! body, by the solve that decides eligibility.

use std::collections::{HashMap, HashSet};

use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, TypeId};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// A field as the HIR addresses it: `(origin class, flattened index)`.
pub(super) type FieldKey = (TypeId, u32);

/// What the walked bodies say about fields returned as views.
#[derive(Default)]
pub(super) struct AccessorViews {
    /// The fields each function returns bare, by function id.
    returned_by: HashMap<u32, HashSet<FieldKey>>,
    /// The named callees whose result some binding keeps.
    bound_callees: HashSet<u32>,
    /// A binding kept the result of a call no body can be named for.
    bound_unnamed_callee: bool,
}

impl AccessorViews {
    /// `function` returns field `key` as a view of its receiver.
    pub(super) fn record_return(&mut self, function: FunctionId, key: FieldKey) {
        self.returned_by.entry(function.0).or_default().insert(key);
    }

    /// `expr` sits where a value outlives its expression: every call whose
    /// result it can be, through a branch or a cast, and whose result can name
    /// storage, is bound.
    pub(super) fn bind_result(&mut self, callees: &CalleeReturns, expr: &HirExpr) {
        for leaf in expr.value_leaves_through_casts() {
            self.bind_call_result(callees, leaf);
        }
    }

    /// `call_expr` is one value a binding keeps: bound when it is a call.
    fn bind_call_result(&mut self, callees: &CalleeReturns, call_expr: &HirExpr) {
        let HirExprKind::Call(call) = &call_expr.kind else {
            return;
        };
        if call_expr.ty.names_no_storage() {
            return;
        }
        if let Some(callee) = callees.facts.resolve(&call.target) {
            self.bound_callees.insert(callee);
            return;
        }
        match &call.target {
            // Each may run a user body, one a failed lookup could not name.
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Function(_)
            | HirCallTarget::Method { .. } => {
                self.bound_unnamed_callee = true;
            }
            // These run no user body, so none can hand back a field. What they
            // are passed is bound by the argument rule, not here.
            HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => {}
        }
    }

    /// Every field some function returns bare.
    pub(super) fn viewed(&self) -> HashSet<FieldKey> {
        self.returned_by.values().flatten().copied().collect()
    }

    /// The fields a bound view may name: what a bound callee returns, or every
    /// viewed field when a bound callee is unnamed.
    pub(super) fn bound_keys(&self) -> HashSet<FieldKey> {
        if self.bound_unnamed_callee {
            return self.viewed();
        }
        self.bound_callees
            .iter()
            .filter_map(|callee| self.returned_by.get(callee))
            .flatten()
            .copied()
            .collect()
    }
}
