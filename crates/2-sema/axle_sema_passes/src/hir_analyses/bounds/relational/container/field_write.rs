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
//! `self.F = v`, `self.F op= v`, `self.F++` / `self.F--` — through any
//! receiver: `self`, a proven self-alias (`let r = self; r.F = v`), a bare
//! local or parameter, or a field path (`h.ring.F = v`). Every one but the
//! first two may be an unseen alias of `self` or another instance whose class
//! invariant is assumed, so none is left out; only the first two are
//! [`WriteReceiver::SelfItself`]. A store typed against a class that shares no
//! object with the walked one is left out
//! ([`axle_hir::program::HirProgram::may_be_one_object`]): it fills the field of the
//! same index in an unrelated layout, such as an element of `self.entries`.
//!
//! Entry: a body (or an expression subtree) and its receiver. Exit:
//! [`SelfFieldWrite`] for every such store, in walk order.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::hir_analyses::relational::graph::extract::{is_self_or_alias, self_alias_locals};

/// One write to a field, through a receiver that could be `self`.
pub(crate) struct SelfFieldWrite<'a> {
    /// The field index written.
    pub(crate) field: FieldIndex,
    /// The stored value for a plain `self.F = value`; `None` for a compound
    /// (`self.F op= v`) or `self.F++` write — a read-modify-write whose result
    /// the right-hand side alone does not give.
    pub(crate) value: Option<&'a HirExpr>,
    /// Whether the receiver is certainly `self`. A consumer that would
    /// **assert** a fact from the store (the grow transfer) must not trust a
    /// [`WriteReceiver::MaybeSelf`], while one that only keeps a check when it
    /// sees a store may.
    pub(crate) receiver: WriteReceiver,
}

/// What is known of the receiver of a field write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteReceiver {
    /// Any receiver other than the two below: only a *possible* self, or
    /// another instance whose class invariant is assumed.
    MaybeSelf,
    /// `self` or a proven self-alias — a store that genuinely mutates `self`'s
    /// field.
    SelfItself,
}

/// The class whose fields a walk asks about, and the program that says which
/// other classes may name the same object.
#[derive(Clone, Copy)]
pub(crate) struct FieldOwner<'a> {
    pub(crate) program: &'a HirProgram,
    pub(crate) class: TypeId,
}

/// Invoke `f` for every [`SelfFieldWrite`] in `body`, in walk order.
pub(crate) fn for_each_self_field_write(
    body: &HirBlock,
    recv: Option<ParamId>,
    owner: FieldOwner<'_>,
    mut f: impl FnMut(SelfFieldWrite<'_>),
) {
    let aliases = self_alias_locals(body, recv);
    let mut walk = SelfFieldWrites::new(&aliases, recv, owner, &mut f);
    walk_hir_block(&mut walk, body);
}

/// The walk behind [`for_each_self_field_write`], over any expression subtree —
/// for a consumer that taints per statement or arm rather than over a whole
/// body, and so computes the method's self-alias set itself
/// ([`self_alias_locals`]).
pub(super) struct SelfFieldWrites<'a, F> {
    aliases: &'a HashSet<LocalId>,
    recv: Option<ParamId>,
    owner: FieldOwner<'a>,
    on_write: F,
}

impl<'a, F: FnMut(SelfFieldWrite<'_>)> SelfFieldWrites<'a, F> {
    /// A walk over `aliases` / `recv`, calling `on_write` per store. The alias
    /// set must come from the enclosing body ([`self_alias_locals`]) so a
    /// `let r = self` seen earlier in the method is honoured here.
    pub(super) fn new(
        aliases: &'a HashSet<LocalId>,
        recv: Option<ParamId>,
        owner: FieldOwner<'a>,
        on_write: F,
    ) -> Self {
        Self {
            aliases,
            recv,
            owner,
            on_write,
        }
    }
}

impl<F: FnMut(SelfFieldWrite<'_>)> HirVisit for SelfFieldWrites<'_, F> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let Some(ExprWrite::Place(HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        })) = e.kind.write()
        {
            if !self
                .owner
                .program
                .may_be_one_object(*origin, self.owner.class)
            {
                walk_hir_expr(self, e);
                return;
            }
            // Only a plain `=` carries the stored value; `op=` and `++` are
            // read-modify-writes whose RHS is not the field's new value.
            let value = if let HirExprKind::Assign(a) = &e.kind {
                Some(a.value.as_ref())
            } else {
                None
            };
            (self.on_write)(SelfFieldWrite {
                field: *index,
                value,
                receiver: match is_self_or_alias(receiver, self.aliases, self.recv) {
                    true => WriteReceiver::SelfItself,
                    false => WriteReceiver::MaybeSelf,
                },
            });
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{
        HirAssignExpr, HirCompoundExpr, HirExpr, HirExprKind, HirFieldExpr, HirIncDecExpr,
        HirLValue,
    };
    use axle_hir::program::{ClassFacts, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::{for_each_self_field_write, FieldOwner, WriteReceiver};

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
            index: FieldIndex::new(index),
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
                FieldIndex::new(2),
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

    /// A program whose types 0, 1 and 2 are three classes, none the base of
    /// another: the fixtures type their stores against 1, and 2 is a foreign
    /// class.
    fn three_unrelated_classes() -> HirProgram {
        let mut program = HirProgram::new();
        for name in ["Zero", "Own", "Foreign"] {
            program.push_type(HirTypeDef::Class {
                name: name.to_string(),
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                facts: ClassFacts::default(),
                span: Span::dummy(),
            });
        }
        program
    }

    /// The `(field, carries a stored value, receiver is self)` triple of each write
    /// the walk reports, in walk order, for a method whose receiver is parameter 0.
    fn writes_of(body: &HirBlock) -> Vec<(u32, bool, bool)> {
        let mut seen = Vec::new();
        let program = three_unrelated_classes();
        let owner = FieldOwner {
            program: &program,
            class: TypeId::new(1),
        };
        for_each_self_field_write(body, Some(ParamId::new(0)), owner, |write| {
            seen.push((
                write.field.into(),
                write.value.is_some(),
                write.receiver == WriteReceiver::SelfItself,
            ));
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
                exactness: Default::default(),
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
                exactness: Default::default(),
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

    /// A store through a field path (`self.peer.F = v`) may land on `self` or on
    /// another instance whose invariant is assumed, so it is reported, though
    /// not as a self write. Reddens when a field-path receiver is dropped: a
    /// method breaking another instance's invariant was then skipped by the
    /// invariant fixpoint as one that changes nothing.
    #[test]
    fn test_for_each_self_field_write_store_through_a_field_of_self_is_reported_off_self() {
        let inner = node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(node(HirExprKind::SelfExpr)),
            FieldIndex::new(1),
            TypeId::new(1),
        )));
        let body = body_of(vec![assign_statement(field_target(inner, 2))]);
        assert_eq!(writes_of(&body), vec![(2, true, false)]);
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

    /// A store typed against a class that shares no object with the walked one
    /// fills a field of an unrelated layout at the same index, so it is left
    /// out. Reddens when the walk counts every field store by its index alone:
    /// an `Entry` write then cost `HashMap` the floor of its own `cap`.
    #[test]
    fn test_for_each_self_field_write_store_into_an_unrelated_class_is_left_out() {
        let foreign = HirLValue::Field {
            receiver: Box::new(local(7)),
            index: FieldIndex::new(2),
            origin: TypeId::new(2),
            bytes: AccessBytes::default(),
        };
        let body = body_of(vec![assign_statement(foreign)]);
        assert!(writes_of(&body).is_empty());
    }
}
