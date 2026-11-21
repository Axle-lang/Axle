//! Per-method field-mutation detection for class-invariant verification.
//!
//! [`crate::hir_analyses::relational::invariant`]'s assume-guarantee fixpoint
//! gates a candidate invariant on which of its participating fields each method
//! can change. Two channels change a field out of the fixpoint's model and must
//! be recognised, or a false invariant survives to elide an out-of-bounds
//! `keys[h & mask]` read:
//!
//! * a **rebind** `self.<idx> = …` / `op=` / `++` ([`rebound_fields`]) — a
//!   method with a non-empty rebind set is dataflow-verified rather than skipped;
//! * an **address escape** `&self.<idx>` ([`address_escaped_fields`]) — an opaque
//!   `*p = …` store channel `verify`'s barrier re-injection cannot follow, so the
//!   field can bear no trusted invariant at all.
//!
//! Both count a store or an address through **any** receiver — `self`, an
//! alias, a bare local or parameter, a field path — since each may be `self`
//! or another instance whose invariant is assumed.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirFunction, ParamId};

use crate::hir_analyses::relational::container::field_write::{
    for_each_self_field_write, FieldOwner,
};

/// The field indices whose **address is taken** (`&self.<idx>`, or through any
/// other receiver, which may be `self` or another instance) anywhere in `fns`
/// — the class's own modelled methods. Taking a field's address hands out an opaque store channel
/// (`*p = …`) that `verify`'s barrier re-injection cannot account for, so —
/// like an external write — such a field can bear no trusted invariant.
///
/// Mirrors the `AddrOf ⇒ escape` handling on the external-write
/// (`external_write.rs`) and internal-barrier (`extract.rs`) paths, which this
/// scan was the last to omit.
pub(crate) fn address_escaped_fields(fns: &[&HirFunction]) -> HashSet<u32> {
    struct AddressTaken {
        fields: HashSet<u32>,
    }
    impl HirVisit for AddressTaken {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::AddrOf(inner) = &e.kind {
                if let HirExprKind::Field(fa) = &inner.kind {
                    self.fields.insert(fa.index);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut escaped = HashSet::new();
    for f in fns {
        let mut walk = AddressTaken {
            fields: HashSet::new(),
        };
        for stmt in &f.body.stmts {
            walk_hir_stmt(&mut walk, stmt);
        }
        if let Some(result) = &f.body.result {
            walk.visit_expr(result);
        }
        escaped.extend(walk.fields);
    }
    escaped
}

/// The subset of `fields` that `body` **rebinds** (`self.<idx> = …`,
/// `self.<idx> op= …`, `self.<idx>++`) — a store that can change the field's
/// value or, for a buffer, its length. An element store through the field
/// (`self.keys[slot] = v`) is **not** a rebind and does not count.
///
/// A store through a **self-alias** (`let r = self; r.mask = …`), a bare
/// local/param or a field path (`h.ring.mask = …`) counts too: each may be an
/// unseen alias or *another instance* of the class whose invariant is assumed,
/// and missing it leaves such a mutator wrongly *skipped* by `verify` (assumed
/// to preserve the invariant) — a reproduced silent OOB.
pub(crate) fn rebound_fields(
    body: &HirBlock,
    fields: &HashSet<u32>,
    recv: Option<ParamId>,
    owner: FieldOwner<'_>,
) -> HashSet<u32> {
    let mut rebound = HashSet::new();
    for_each_self_field_write(body, recv, owner, |w| {
        if fields.contains(&w.field) {
            rebound.insert(w.field);
        }
    });
    rebound
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, BoundsCheckPolicy, FunctionId, HirAssignExpr, HirBlock, HirCallExpr,
        HirCallTarget, HirExpr, HirExprKind, HirFieldExpr, HirFunction, HirIncDecExpr, HirLValue,
        HirLenSource, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirVariableDecl,
        IncDecOp, IndexSignedness, LocalId, ParamId, Stamped, TypeId,
    };

    use super::{address_escaped_fields, rebound_fields, FieldOwner};

    const WATCHED_FIELD: u32 = 2;
    const OTHER_FIELD: u32 = 5;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    /// `receiver.<index>` as an expression.
    fn field_of(receiver: HirExpr, index: u32) -> HirExpr {
        node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            index,
            TypeId::new(1),
        )))
    }

    /// `&receiver.<index>`: the address of a field, which hands out a store channel.
    fn address_of_field(receiver: HirExpr, index: u32) -> HirExpr {
        node(HirExprKind::AddrOf(Box::new(field_of(receiver, index))))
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

    fn expression_statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn store_statement(target: HirLValue) -> HirStmt {
        expression_statement(node(HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(node(HirExprKind::IntLiteral(1))),
        })))
    }

    fn body_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn function_with(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            body: body_of(stmts),
            ..Default::default()
        }
    }

    /// [`rebound_fields`] over a method of the class every fixture field is
    /// typed against.
    fn rebound_in(body: &HirBlock, fields: &HashSet<u32>, recv: Option<ParamId>) -> HashSet<u32> {
        let program = HirProgram::new();
        let owner = FieldOwner {
            program: &program,
            class: TypeId::new(1),
        };
        rebound_fields(body, fields, recv, owner)
    }

    fn watched(fields: &[u32]) -> HashSet<u32> {
        fields.iter().copied().collect()
    }

    /// The address of a field reached through a bare local escapes that field: a
    /// later `*p = …` can rewrite it past every check. Reddens when the bare-local
    /// receiver is not admitted.
    #[test]
    fn test_address_escaped_fields_address_of_field_through_a_bare_local_escapes_it() {
        let f = function_with(vec![expression_statement(address_of_field(
            local(3),
            WATCHED_FIELD,
        ))]);
        assert_eq!(address_escaped_fields(&[&f]), watched(&[WATCHED_FIELD]));
    }

    /// The address of a plain local escapes no field. Reddens when an `AddrOf`
    /// of any operand is read as a field escape.
    #[test]
    fn test_address_escaped_fields_address_of_a_plain_local_escapes_nothing() {
        let f = function_with(vec![expression_statement(node(HirExprKind::AddrOf(
            Box::new(local(3)),
        )))]);
        assert!(address_escaped_fields(&[&f]).is_empty());
    }

    /// A plain read of a field is not an address: it hands out no store channel.
    /// Reddens when every `Field` expression is read as an escape.
    #[test]
    fn test_address_escaped_fields_plain_field_read_escapes_nothing() {
        let f = function_with(vec![expression_statement(field_of(
            local(3),
            WATCHED_FIELD,
        ))]);
        assert!(address_escaped_fields(&[&f]).is_empty());
    }

    /// An address taken inside a call argument is still taken. Reddens when the
    /// walk does not descend into call arguments.
    #[test]
    fn test_address_escaped_fields_address_inside_a_call_argument_escapes_the_field() {
        let call = node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![address_of_field(local(3), OTHER_FIELD)],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }));
        let f = function_with(vec![expression_statement(call)]);
        assert_eq!(address_escaped_fields(&[&f]), watched(&[OTHER_FIELD]));
    }

    /// An escape in any of the class's methods escapes the field for the class, so
    /// the escapes of several functions are their union. Reddens when only the
    /// first function is read.
    #[test]
    fn test_address_escaped_fields_unions_the_escapes_of_every_function() {
        let first = function_with(vec![expression_statement(address_of_field(local(3), 1))]);
        let second = function_with(vec![expression_statement(address_of_field(
            local(4),
            OTHER_FIELD,
        ))]);
        assert_eq!(
            address_escaped_fields(&[&first, &second]),
            watched(&[1, OTHER_FIELD])
        );
    }

    /// A rebind of a watched field through `self` is reported. Reddens when the
    /// store is not seen as a rebind of its field.
    #[test]
    fn test_rebound_fields_store_to_a_watched_self_field_is_reported() {
        let body = body_of(vec![store_statement(field_target(
            node(HirExprKind::SelfExpr),
            WATCHED_FIELD,
        ))]);
        assert_eq!(
            rebound_in(&body, &watched(&[WATCHED_FIELD]), Some(ParamId::new(0))),
            watched(&[WATCHED_FIELD])
        );
    }

    /// A rebind of a field the invariant does not watch is not reported: only the
    /// watched set is the answer. Reddens when the watched filter is dropped.
    #[test]
    fn test_rebound_fields_store_to_an_unwatched_field_is_not_reported() {
        let body = body_of(vec![store_statement(field_target(
            node(HirExprKind::SelfExpr),
            OTHER_FIELD,
        ))]);
        assert!(rebound_in(&body, &watched(&[WATCHED_FIELD]), Some(ParamId::new(0))).is_empty());
    }

    /// An element store through a field rewrites contents, and leaves the field's
    /// own value and length alone, so it is not a rebind. Reddens when the `Index`
    /// target is read as a rebind of the field it indexes.
    #[test]
    fn test_rebound_fields_element_store_through_a_field_is_not_a_rebind() {
        let element = HirLValue::Index {
            receiver: Box::new(field_of(node(HirExprKind::SelfExpr), WATCHED_FIELD)),
            idx: Box::new(local(4)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        };
        let body = body_of(vec![store_statement(element)]);
        assert!(rebound_in(&body, &watched(&[WATCHED_FIELD]), Some(ParamId::new(0))).is_empty());
    }

    /// `self.F++` rebinds the field, a length included, so it is reported. Reddens
    /// when `++` is not treated as a store.
    #[test]
    fn test_rebound_fields_increment_of_a_watched_field_is_reported() {
        let increment = expression_statement(node(HirExprKind::IncDec(HirIncDecExpr {
            target: field_target(node(HirExprKind::SelfExpr), WATCHED_FIELD),
            op: IncDecOp::PostInc,
        })));
        let body = body_of(vec![increment]);
        assert_eq!(
            rebound_in(&body, &watched(&[WATCHED_FIELD]), Some(ParamId::new(0))),
            watched(&[WATCHED_FIELD])
        );
    }

    /// A rebind through a proven alias of `self` is a rebind of `self`. Reddens when
    /// the alias set is not consulted.
    #[test]
    fn test_rebound_fields_store_through_a_self_alias_is_reported() {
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
        let body = body_of(vec![
            alias,
            store_statement(field_target(local(7), WATCHED_FIELD)),
        ]);
        assert_eq!(
            rebound_in(&body, &watched(&[WATCHED_FIELD]), Some(ParamId::new(0))),
            watched(&[WATCHED_FIELD])
        );
    }

    /// A bare parameter with no receiver is a possible `self`, another instance of
    /// the class, so its field store counts. Reddens when the bare-binding rule
    /// needs a receiver to fire.
    #[test]
    fn test_rebound_fields_store_through_a_bare_parameter_counts_without_a_receiver() {
        let body = body_of(vec![store_statement(field_target(
            node(HirExprKind::Param(ParamId::new(1))),
            WATCHED_FIELD,
        ))]);
        assert_eq!(
            rebound_in(&body, &watched(&[WATCHED_FIELD]), None),
            watched(&[WATCHED_FIELD])
        );
    }

    /// A store through a field path (`h.ring.F = …`) may reach another instance
    /// whose invariant is assumed, so it is a rebind. Reddens when the walk
    /// admits only `self`, aliases and bare bindings: the method was then
    /// skipped by `verify`, and the instance it shrank kept a false invariant.
    #[test]
    fn test_rebound_fields_store_through_a_field_path_is_reported() {
        let path = field_of(node(HirExprKind::Param(ParamId::new(1))), OTHER_FIELD);
        let body = body_of(vec![store_statement(field_target(path, WATCHED_FIELD))]);
        assert_eq!(
            rebound_in(&body, &watched(&[WATCHED_FIELD]), Some(ParamId::new(0))),
            watched(&[WATCHED_FIELD])
        );
    }

    /// The address of a field reached through a field path escapes it too.
    /// Reddens when the escape scan filters on the receiver's spelling.
    #[test]
    fn test_address_escaped_fields_address_of_field_through_a_field_path_escapes_it() {
        let path = field_of(node(HirExprKind::SelfExpr), OTHER_FIELD);
        let f = function_with(vec![expression_statement(address_of_field(
            path,
            WATCHED_FIELD,
        ))]);
        assert_eq!(address_escaped_fields(&[&f]), watched(&[WATCHED_FIELD]));
    }
}
