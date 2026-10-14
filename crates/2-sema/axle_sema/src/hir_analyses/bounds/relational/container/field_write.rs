//! The one "which fields does this body rewrite?" walk.
//!
//! Three container analyses each need the field writes through a receiver that
//! may be `self` — the grow-helper recognition ([`super::grow`]), the positivity
//! fixpoint ([`super::positivity`]) and the grow-precondition taint
//! ([`super::grow_precondition`]). Spelling it once keeps a store from slipping
//! past one consumer that another sees: an `op=` / `++` write or an aliased
//! receiver missing from one scan is a fact asserted on a value the program does
//! not hold.
//!
//! A write is any of the three store forms [`HirExprKind::write`] reports —
//! `self.F = v`, `self.F op= v`, `self.F++` / `self.F--` — through `self`, a
//! proven self-alias (`let r = self; r.F = v`) or any bare local/param (an
//! unseen alias, or another instance whose class invariant is assumed). The
//! receiver test mirrors the invariant fixpoint's `rebound_fields`, so both read
//! the same set.
//!
//! Entry: a body (or an expression subtree) and its receiver. Exit:
//! [`SelfFieldWrite`] for every such store, in walk order.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{ExprWrite, HirBlock, HirExpr, HirExprKind, HirLValue, ParamId};

use crate::hir_analyses::relational::graph::extract::{
    is_bare_binding, is_self_or_alias, self_alias_locals,
};

/// One write to a field of a receiver that could be `self`.
pub(super) struct SelfFieldWrite<'a> {
    /// The field index written.
    pub(super) field: u32,
    /// The stored value for a plain `self.F = value`; `None` for a compound
    /// (`self.F op= v`) or `self.F++` write — a read-modify-write whose result
    /// the right-hand side alone does not give.
    pub(super) value: Option<&'a HirExpr>,
    /// `true` when the receiver is `self` or a proven self-alias — a store that
    /// genuinely mutates `self`'s field. `false` for a bare local/param that is
    /// only a *possible* self: a consumer that would **assert** a fact from the
    /// store (the grow transfer) must not trust it, while one that only keeps a
    /// check when it sees a store may.
    pub(super) on_self: bool,
}

/// Invoke `f` for every [`SelfFieldWrite`] in `body`, in walk order.
pub(super) fn for_each_self_field_write(
    body: &HirBlock,
    recv: Option<ParamId>,
    mut f: impl FnMut(SelfFieldWrite<'_>),
) {
    let aliases = self_alias_locals(body, recv);
    let mut walk = SelfFieldWrites::new(&aliases, recv, &mut f);
    for stmt in &body.stmts {
        walk_hir_stmt(&mut walk, stmt);
    }
    if let Some(result) = &body.result {
        walk.visit_expr(result);
    }
}

/// The walk behind [`for_each_self_field_write`], over any expression subtree —
/// for a consumer that taints per statement or arm rather than over a whole
/// body, and so computes the method's self-alias set itself
/// ([`self_alias_locals`]).
pub(super) struct SelfFieldWrites<'a, F> {
    aliases: &'a HashSet<u32>,
    recv: Option<ParamId>,
    on_write: F,
}

impl<'a, F: FnMut(SelfFieldWrite<'_>)> SelfFieldWrites<'a, F> {
    /// A walk over `aliases` / `recv`, calling `on_write` per store. The alias
    /// set must come from the enclosing body ([`self_alias_locals`]) so a
    /// `let r = self` seen earlier in the method is honoured here.
    pub(super) fn new(aliases: &'a HashSet<u32>, recv: Option<ParamId>, on_write: F) -> Self {
        Self {
            aliases,
            recv,
            on_write,
        }
    }
}

impl<F: FnMut(SelfFieldWrite<'_>)> HirVisit for SelfFieldWrites<'_, F> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let Some(ExprWrite::Place(HirLValue::Field {
            receiver, index, ..
        })) = e.kind.write()
        {
            let on_self = is_self_or_alias(receiver, self.aliases, self.recv);
            if on_self || is_bare_binding(receiver) {
                // Only a plain `=` carries the stored value; `op=` and `++`
                // are read-modify-writes whose RHS is not the field's new value.
                let value = if let HirExprKind::Assign(a) = &e.kind {
                    Some(a.value.as_ref())
                } else {
                    None
                };
                (self.on_write)(SelfFieldWrite {
                    field: *index,
                    value,
                    on_self,
                });
            }
        }
        walk_hir_expr(self, e);
    }
}
