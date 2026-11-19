//! The one "which fields does this body rewrite?" walk.
//!
//! Four consumers need the field writes through a receiver that may be `self` —
//! the grow-helper recognition ([`super::grow`]), the positivity fixpoint
//! ([`super::positivity`]), the grow-precondition taint
//! ([`super::grow_precondition`]) and the invariant fixpoint's `rebound_fields`
//! (over the fields it watches). Spelling it once keeps a store from slipping
//! past one consumer that another sees: an `op=` / `++` write or an aliased
//! receiver missing from one scan is a fact asserted on a value the program does
//! not hold.
//!
//! A write is any of the three store forms [`HirExprKind::write`] reports —
//! `self.F = v`, `self.F op= v`, `self.F++` / `self.F--` — through `self`, a
//! proven self-alias (`let r = self; r.F = v`) or any bare local/param (an
//! unseen alias, or another instance whose class invariant is assumed).
//!
//! Entry: a body (or an expression subtree) and its receiver. Exit:
//! [`SelfFieldWrite`] for every such store, in walk order.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{ExprWrite, HirBlock, HirExpr, HirExprKind, HirLValue, ParamId};

use crate::hir_analyses::relational::graph::extract::{
    is_bare_binding, is_self_or_alias, self_alias_locals,
};

/// One write to a field of a receiver that could be `self`.
pub(crate) struct SelfFieldWrite<'a> {
    /// The field index written.
    pub(crate) field: u32,
    /// The stored value for a plain `self.F = value`; `None` for a compound
    /// (`self.F op= v`) or `self.F++` write — a read-modify-write whose result
    /// the right-hand side alone does not give.
    pub(crate) value: Option<&'a HirExpr>,
    /// `true` when the receiver is `self` or a proven self-alias — a store that
    /// genuinely mutates `self`'s field. `false` for a bare local/param that is
    /// only a *possible* self: a consumer that would **assert** a fact from the
    /// store (the grow transfer) must not trust it, while one that only keeps a
    /// check when it sees a store may.
    pub(crate) on_self: bool,
}

/// Invoke `f` for every [`SelfFieldWrite`] in `body`, in walk order.
pub(crate) fn for_each_self_field_write(
    body: &HirBlock,
    recv: Option<ParamId>,
    mut f: impl FnMut(SelfFieldWrite<'_>),
) {
    let aliases = self_alias_locals(body, recv);
    let mut walk = SelfFieldWrites::new(&aliases, recv, &mut f);
    walk_hir_block(&mut walk, body);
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

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, CompoundOp, HirAssignExpr, HirBlock,
        HirCompoundExpr, HirExpr, HirExprKind, HirFieldExpr, HirIncDecExpr, HirLValue,
        HirLenSource, HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl, IncDecOp,
        IndexSignedness, LocalId, ParamId, Stamped, TypeId,
    };

    use super::for_each_self_field_write;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    /// `receiver.<index>` as a store target.
    fn field_target(receiver: HirExpr, index: u32) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(receiver),
            index,
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    /// `self.<index>`, the store a method makes to its own field.
    fn self_field_target(index: u32) -> HirLValue {
        field_target(node(HirExprKind::SelfExpr), index)
    }

    /// `local[i] = 1` where `local` is a field of `self`: an element store.
    fn element_target() -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(node(HirExprKind::Field(HirFieldExpr::new(
                Box::new(node(HirExprKind::SelfExpr)),
                2,
                TypeId::new(1),
            )))),
            idx: Box::new(local(4)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }
    }

    fn assign_statement(target: HirLValue) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(node(HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(node(HirExprKind::IntLiteral(1))),
            }))),
            Span::dummy(),
        )
    }

    fn body_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// The `(field, carries a stored value, receiver is self)` triple of each write
    /// the walk reports, in walk order, for a method whose receiver is parameter 0.
    fn writes_of(body: &HirBlock) -> Vec<(u32, bool, bool)> {
        let mut seen = Vec::new();
        for_each_self_field_write(body, Some(ParamId::new(0)), |write| {
            seen.push((write.field, write.value.is_some(), write.on_self));
        });
        seen
    }

    /// A plain `self.F = v` is reported with its stored value and as a self write.
    /// Reddens when the value is dropped or the receiver is not recognised as self.
    #[test]
    fn test_for_each_self_field_write_plain_store_through_self_carries_its_value() {
        let body = body_of(vec![assign_statement(self_field_target(2))]);
        assert_eq!(writes_of(&body), vec![(2, true, true)]);
    }

    /// A store through a bare local that is not a proven alias of `self` may still
    /// be `self`, so it is reported but not as a self write. Reddens when a bare
    /// binding is dropped from the walk, or mislabelled as self.
    #[test]
    fn test_for_each_self_field_write_store_through_bare_local_is_not_on_self() {
        let body = body_of(vec![assign_statement(field_target(local(7), 2))]);
        assert_eq!(writes_of(&body), vec![(2, true, false)]);
    }

    /// `self.F op= v` is a read-modify-write, so the right-hand side is not the new
    /// field value and no value is carried. Reddens when `op=` reports `v` as stored.
    #[test]
    fn test_for_each_self_field_write_compound_store_carries_no_value() {
        let compound = HirStmt::new(
            HirStmtKind::Expression(node(HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target: self_field_target(2),
                value: Box::new(node(HirExprKind::IntLiteral(1))),
            }))),
            Span::dummy(),
        );
        assert_eq!(writes_of(&body_of(vec![compound])), vec![(2, false, true)]);
    }

    /// `self.F++` rewrites the field without a right-hand side, so it is a write with
    /// no value. Reddens when `++` is not classified as a store.
    #[test]
    fn test_for_each_self_field_write_increment_is_a_write_with_no_value() {
        let increment = HirStmt::new(
            HirStmtKind::Expression(node(HirExprKind::IncDec(HirIncDecExpr {
                target: self_field_target(2),
                op: IncDecOp::PostInc,
            }))),
            Span::dummy(),
        );
        assert_eq!(writes_of(&body_of(vec![increment])), vec![(2, false, true)]);
    }

    /// `let r = self; r.F = v` writes `self`'s field through an alias, so the store
    /// is a self write. Reddens when the alias set is not passed to the walk.
    #[test]
    fn test_for_each_self_field_write_store_through_a_self_alias_is_on_self() {
        let alias = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(7),
                name: "r".into(),
                ty: HirType::I64,
                init: Some(node(HirExprKind::SelfExpr)),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let body = body_of(vec![alias, assign_statement(field_target(local(7), 3))]);
        assert_eq!(writes_of(&body), vec![(3, true, true)]);
    }

    /// A store through a field of `self` writes the field of another object, which
    /// the per-method scan does not own. Reddens when any field receiver is counted.
    #[test]
    fn test_for_each_self_field_write_store_through_a_field_of_self_is_not_a_self_write() {
        let inner = node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(node(HirExprKind::SelfExpr)),
            1,
            TypeId::new(1),
        )));
        let body = body_of(vec![assign_statement(field_target(inner, 2))]);
        assert!(writes_of(&body).is_empty());
    }

    /// An element store rewrites contents, not a field, so it is no field write.
    /// Reddens when the `Index` target is read as a write to its receiver field.
    #[test]
    fn test_for_each_self_field_write_element_store_is_not_a_field_write() {
        let body = body_of(vec![assign_statement(element_target())]);
        assert!(writes_of(&body).is_empty());
    }

    /// A write in a body's tail expression is part of the body. Reddens when the
    /// walk ignores `result`.
    #[test]
    fn test_for_each_self_field_write_visits_the_block_result() {
        let mut body = body_of(vec![]);
        body.result = Some(Box::new(node(HirExprKind::Assign(HirAssignExpr {
            target: self_field_target(2),
            value: Box::new(node(HirExprKind::IntLiteral(1))),
        }))));
        assert_eq!(writes_of(&body), vec![(2, true, true)]);
    }

    /// Two stores come back in the order the body makes them. Reddens when the
    /// walk reorders or drops one of them.
    #[test]
    fn test_for_each_self_field_write_reports_stores_in_walk_order() {
        let body = body_of(vec![
            assign_statement(self_field_target(2)),
            assign_statement(self_field_target(5)),
        ]);
        assert_eq!(writes_of(&body), vec![(2, true, true), (5, true, true)]);
    }
}
