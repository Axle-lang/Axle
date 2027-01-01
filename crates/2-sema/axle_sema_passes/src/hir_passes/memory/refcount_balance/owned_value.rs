//! A `Shared<T>` value that must bring a count of its own to whoever takes it.
//!
//! A position that owns a value (a `let`, an assignment, a `return`, a body's
//! tail, an operand an aggregate stores) releases it later, so the value has to
//! arrive with a count. Two shapes cannot be raised by a statement written ahead
//! of them:
//!
//! | Value | Why | Becomes |
//! |---|---|---|
//! | `flag ? a : b`, `a ?? b`, a `match` | which handle is taken is known at run time | each path raises its own: `{ inc(a); a }` |
//! | `slots[next()]`, `make().shared` | naming the source again runs the call again | the value is read once: `{ let t = slots[next()]; inc(t); t }` |
//!
//! Either way the whole value then reads as a fresh count, which every owning
//! position already balances, so nothing downstream changes.
//!
//! Asked only at owning positions. A value read once and dropped
//! (`(flag ? a : b).v`, a borrowed argument) raises nothing: an increment there
//! would have no decrement to meet.
//!
//! Entry: a statement or a value [`super`] has not balanced yet. Exit: a value
//! already raised is left as it is, so a value reached through two walks is
//! raised once.

use std::mem;

use axle_common::Mutability;
use axle_hir_core::naming;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::ownership::rc::{classify_init, RcInitSource};

use super::Walker;

impl Walker<'_> {
    /// Raise the value `stmt` hands to an owning position: a `let`'s
    /// initialiser, an assignment's value, a `return` operand, and what an
    /// aggregate built by any of them stores.
    pub(super) fn own_values_taken_by(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            // The raise of a value read once stands beside its declaration.
            if self.read_once.contains(&decl.local) {
                return;
            }
            if let Some(init) = decl.init.as_mut() {
                self.own_value(init);
                self.own_stored_operands(init);
            }
        }
        if let HirStmtKind::Expression(expr) = &mut stmt.kind {
            self.own_assigned_value(expr);
        }
        if let HirStmtKind::Return(Some(value)) = &mut stmt.kind {
            self.own_value(value);
            self.own_stored_operands(value);
        }
    }

    /// Raise what `expr` stores, when it is an assignment, and what an aggregate
    /// it builds stores. A block's tail is asked this too: a one-statement body
    /// lowers its store to the block's result.
    pub(super) fn own_assigned_value(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Assign(assign) = &mut expr.kind {
            self.own_value(&mut assign.value);
        }
        self.own_stored_operands(expr);
    }

    /// Give `value` a count of its own, when it is a strong reference no
    /// statement ahead of it can raise.
    pub(super) fn own_value(&mut self, value: &mut HirExpr) {
        if !value.ty.is_strong_refcounted() {
            return;
        }
        // A widening (`(c ? a : b) as Shared<T> | null`) carries the choice under
        // it, and each path of that choice raises its own.
        if let HirExprKind::Cast(cast) = &mut value.kind {
            if cast.expr.ty.is_strong_refcounted() {
                self.own_value(&mut cast.expr);
                return;
            }
        }
        match value.is_branching_value() {
            true => {
                self.own_every_path(value);
                value.withdraw_branchless_coalesce();
            }
            false => self.own_value_read_once(value),
        }
    }

    /// Raise the operands an aggregate built inside `expr` stores.
    fn own_stored_operands(&mut self, expr: &mut HirExpr) {
        expr.for_each_stored_operand_mut(&mut |operand| self.own_value(operand));
    }

    /// Raise each value `value` can be, through any nesting of branches and
    /// block tails.
    fn own_every_path(&mut self, value: &mut HirExpr) {
        if value.raises_its_own_count() {
            return;
        }
        if let Some(paths) = value.value_children_mut() {
            for path in paths {
                self.own_every_path(path);
            }
            return;
        }
        self.own_path(value);
    }

    /// Raise the one value a path ends on.
    fn own_path(&mut self, path: &mut HirExpr) {
        match classify_init(path, self.local_tys) {
            RcInitSource::SoleOwner => {}
            RcInitSource::AliasIncDue(source) => {
                let inc = self.mk_inc_stmt(source, path.span);
                self.put_behind(vec![inc], path);
            }
            RcInitSource::AliasIncImpossible => self.own_value_read_once(path),
        }
    }

    /// Replace a source that cannot be named twice by
    /// `{ let t = source; inc(t); t }`.
    fn own_value_read_once(&mut self, value: &mut HirExpr) {
        let RcInitSource::AliasIncImpossible = classify_init(value, self.local_tys) else {
            return;
        };
        let (span, ty) = (value.span, value.ty.clone());
        let local = self
            .minter
            .fresh(naming::shared_read_temp_name, ty.clone(), span);
        self.read_once.insert(local);
        let read = self.build_expr(span, ty.clone(), HirExprKind::Local(local));
        let inc = self.mk_inc_stmt(&read, span);
        let source = mem::replace(value, read);
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: naming::shared_read_temp_name(local),
                ty,
                init: Some(source),
                mutability: Mutability::Immutable,
            }),
            span,
        );
        self.put_behind(vec![decl, inc], value);
    }

    /// Turn `value` into the block that runs `stmts` and then yields it.
    fn put_behind(&mut self, stmts: Vec<HirStmt>, value: &mut HirExpr) {
        let (span, ty) = (value.span, value.ty.clone());
        let placeholder = self.build_expr(span, ty.clone(), HirExprKind::NullLiteral);
        let tail = mem::replace(value, placeholder);
        let mut raised = HirBlock::new(stmts, span);
        raised.result = Some(Box::new(tail));
        *value = self.build_expr(span, ty, HirExprKind::Block(Box::new(raised)));
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{
        HirCastExpr, HirConditional, HirMatch, HirMatchArm, HirMatchType, HirMatchTypeArm,
        HirMatchTypePattern, HirNullCoalesce,
    };
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirFunction, HirLocal, HirProgram};
    use axle_hir::query::Probe;
    use axle_hir::stmt::HirVariableDecl;

    use super::super::run;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    /// A read of the live handle bound to local `id`.
    fn handle(id: u32) -> HirExpr {
        expr(shared_ty(), HirExprKind::Local(LocalId::new(id)))
    }

    /// A condition no arm depends on.
    fn flag() -> HirExpr {
        expr(HirType::Bool, HirExprKind::BoolLiteral(true))
    }

    /// A handle a call hands over: a count of its own, nothing to raise.
    fn fresh_handle() -> HirExpr {
        expr(
            shared_ty(),
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: axle_hir::expr::HirCallTarget::Function(
                    axle_hir_core::ids::FunctionId::new(0),
                ),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn ternary(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        let ty = then_expr.ty.clone();
        expr(
            ty,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(flag()),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
        )
    }

    fn coalesce(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let ty = rhs.ty.clone();
        expr(
            ty,
            HirExprKind::NullCoalesce(HirNullCoalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                branchless: false,
            }),
        )
    }

    fn matched(bodies: Vec<HirExpr>) -> HirExpr {
        let ty = bodies[0].ty.clone();
        let arms = bodies
            .into_iter()
            .map(|body| HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body,
                span: sp(),
            })
            .collect();
        expr(
            ty,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(flag()),
                arms,
            }),
        )
    }

    fn matched_type(bodies: Vec<HirExpr>) -> HirExpr {
        let ty = bodies[0].ty.clone();
        let arms = bodies
            .into_iter()
            .map(|body| HirMatchTypeArm {
                pattern: HirMatchTypePattern::Wildcard,
                body,
                unsupported: None,
            })
            .collect();
        expr(
            ty,
            HirExprKind::MatchType(HirMatchType {
                scrutinee_ty: HirType::I32,
                arms,
            }),
        )
    }

    fn block_ending_in(value: HirExpr) -> HirExpr {
        let ty = value.ty.clone();
        let mut block = HirBlock::new(Vec::new(), sp());
        block.result = Some(Box::new(value));
        expr(ty, HirExprKind::Block(Box::new(block)))
    }

    fn local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("l{id}"),
            ty: shared_ty(),
            span: sp(),
            ..Default::default()
        }
    }

    fn decl(local: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("l{local}"),
                ty: init.ty.clone(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// How many leaves of `value` carry a raise of their own: a block whose
    /// statements hold a `RefcountInc`.
    fn raised_leaves(value: &HirExpr) -> usize {
        let own = match &value.kind {
            HirExprKind::Block(block)
                if block.stmts.iter().any(|s| {
                    matches!(&s.kind, HirStmtKind::Expression(e)
                        if matches!(e.kind, HirExprKind::RefcountInc { .. }))
                }) =>
            {
                1
            }
            _ => 0,
        };
        let below = value
            .value_children()
            .map_or(0, |children| children.into_iter().map(raised_leaves).sum());
        own + below
    }

    /// `let c = <branch>;` over the live handles `l0` and `l1`, balanced, and
    /// the initialiser left behind.
    fn balanced_init(branch: HirExpr) -> HirExpr {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl(2, branch)], sp()),
            locals: vec![local(0), local(1), local(2)],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog.functions[0]
            .body
            .stmts
            .iter()
            .find_map(|s| match &s.kind {
                HirStmtKind::VariableDecl(d) if d.local == LocalId::new(2) => d.init.clone(),
                _ => None,
            })
            .unwrap_or_else(|| expr(HirType::Unit, HirExprKind::Error))
    }

    #[test]
    fn test_own_value_raises_both_arms_of_a_ternary() {
        let init = balanced_init(ternary(handle(0), handle(1)));
        assert_eq!(raised_leaves(&init), 2);
    }

    #[test]
    fn test_own_value_raises_both_sides_of_a_null_coalesce() {
        let init = balanced_init(coalesce(handle(0), handle(1)));
        assert_eq!(raised_leaves(&init), 2);
    }

    #[test]
    fn test_own_value_raises_every_arm_of_a_match() {
        let init = balanced_init(matched(vec![handle(0), handle(1), handle(0)]));
        assert_eq!(raised_leaves(&init), 3);
    }

    #[test]
    fn test_own_value_raises_every_arm_of_a_match_type() {
        let init = balanced_init(matched_type(vec![handle(0), handle(1)]));
        assert_eq!(raised_leaves(&init), 2);
    }

    /// Every construct that forwards a sub-value is peeled, in any nesting: a
    /// `??` inside a `match type` arm, a ternary in a block tail.
    #[test]
    fn test_own_value_reaches_leaves_through_nested_constructs() {
        let nested = matched_type(vec![
            coalesce(handle(0), handle(1)),
            block_ending_in(ternary(handle(1), handle(0))),
        ]);
        assert_eq!(raised_leaves(&balanced_init(nested)), 4);
    }

    /// A leaf that is a fresh count is left alone; only the alias is raised.
    #[test]
    fn test_own_value_leaves_a_fresh_leaf_alone() {
        let init = balanced_init(coalesce(handle(0), fresh_handle()));
        assert_eq!(raised_leaves(&init), 1);
    }

    /// A count raised on the fallback runs on the fallback's path only: a
    /// `select` over both sides would raise it whichever side is chosen.
    #[test]
    fn test_own_value_withdraws_the_branchless_stamp_of_a_coalesce() {
        let mut stamped = coalesce(handle(0), handle(1));
        if let HirExprKind::NullCoalesce(nc) = &mut stamped.kind {
            nc.branchless = true;
        }
        let init = balanced_init(stamped);
        let HirExprKind::NullCoalesce(nc) = &init.kind else {
            panic!("the initialiser stays a `??`");
        };
        assert!(!nc.branchless);
    }

    /// A branching value that is not a strong reference owes no count.
    #[test]
    fn test_own_value_ignores_a_branch_over_plain_values() {
        let ints = ternary(
            expr(HirType::I32, HirExprKind::IntLiteral(1)),
            expr(HirType::I32, HirExprKind::IntLiteral(2)),
        );
        assert_eq!(raised_leaves(&balanced_init(ints)), 0);
    }

    // ─── A source that runs a call is read once ─────────────────────

    /// `next()`: an index naming the element again would run twice.
    fn next_index() -> HirExpr {
        expr(
            HirType::I32,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: axle_hir::expr::HirCallTarget::Function(
                    axle_hir_core::ids::FunctionId::new(1),
                ),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `slots[<index>]`, `slots` an array of `ty`.
    fn element(index: HirExpr, ty: HirType) -> HirExpr {
        let slots = expr(
            HirType::Array {
                elem: Box::new(ty.clone()),
                size: axle_hir_core::ty::ArraySize::Dynamic,
            },
            HirExprKind::Local(SLOTS),
        );
        expr(
            ty,
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                receiver: Box::new(slots),
                idx: Box::new(index),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: Default::default(),
            }),
        )
    }

    /// The array the elements are read from.
    const SLOTS: LocalId = LocalId::new(9);

    /// `slots[next()]`.
    fn unrepeatable() -> HirExpr {
        element(next_index(), shared_ty())
    }

    /// How many calls `value` holds, wherever they sit.
    fn calls_in(value: &HirExpr) -> usize {
        #[derive(Default)]
        struct Calls {
            seen: usize,
        }
        impl axle_hir::visitor::HirVisit for Calls {
            fn visit_expr(&mut self, e: &HirExpr) {
                if matches!(e.kind, HirExprKind::Call(_)) {
                    self.seen += 1;
                }
                axle_hir::visitor::walk_hir_expr(self, e);
            }
        }
        let mut calls = Calls::default();
        axle_hir::visitor::HirVisit::visit_expr(&mut calls, value);
        calls.seen
    }

    /// `true` when `value` is `{ let t = <source>; inc(t); t }`.
    fn is_read_once(value: &HirExpr) -> bool {
        let HirExprKind::Block(block) = &value.kind else {
            return false;
        };
        let [declared, raised] = block.stmts.as_slice() else {
            return false;
        };
        let HirStmtKind::VariableDecl(decl) = &declared.kind else {
            return false;
        };
        let raises_it = matches!(&raised.kind, HirStmtKind::Expression(e)
            if matches!(&e.kind, HirExprKind::RefcountInc { inner, .. }
                if inner.reads_local() == Some(decl.local)));
        let yields_it = block
            .result
            .as_deref()
            .and_then(HirExpr::reads_local)
            .is_some_and(|read| read == decl.local);
        raises_it && yields_it
    }

    /// The body `stmts` and `tail` make, balanced.
    fn balanced_body(stmts: Vec<HirStmt>, tail: Option<HirExpr>) -> HirFunction {
        let mut body = HirBlock::new(stmts, sp());
        body.result = tail.map(Box::new);
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: shared_ty(),
            body,
            locals: vec![local(0), local(1), local(2)],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog.functions.remove(0)
    }

    fn returned(value: HirExpr) -> HirExpr {
        let ret = HirStmt::new(HirStmtKind::Return(Some(value)), sp());
        let mut f = balanced_body(vec![ret], None);
        match f.body.stmts.pop().map(|s| s.kind) {
            Some(HirStmtKind::Return(Some(value))) => value,
            other => panic!("the body still ends on its return: {other:?}"),
        }
    }

    fn assigned(target: axle_hir::expr::HirLValue, value: HirExpr) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        )
    }

    fn field_place() -> axle_hir::expr::HirLValue {
        axle_hir::expr::HirLValue::Field {
            receiver: Box::new(expr(HirType::I32, HirExprKind::SelfExpr)),
            index: FieldIndex::new(0),
            origin: axle_hir_core::ids::TypeId::new(1),
            bytes: Default::default(),
        }
    }

    fn stored_value(e: &HirExpr) -> &HirExpr {
        let HirExprKind::Assign(assign) = &e.kind else {
            panic!("the store stays a store");
        };
        &assign.value
    }

    fn enum_of(payload: Vec<HirExpr>) -> HirExpr {
        expr(
            HirType::User(axle_hir_core::ids::TypeId::new(3)),
            HirExprKind::EnumCtor {
                enum_ty: axle_hir_core::ids::TypeId::new(3),
                variant_index: VariantIndex::new(1),
                discriminant: 1,
                payload,
            },
        )
    }

    fn payload(e: &HirExpr) -> &[HirExpr] {
        let HirExprKind::EnumCtor { payload, .. } = &e.kind else {
            panic!("the constructor stays a constructor");
        };
        payload
    }

    #[test]
    fn test_own_value_a_returned_element_at_a_call_is_read_once() {
        let value = returned(unrepeatable());
        assert!(is_read_once(&value));
        assert_eq!(calls_in(&value), 1);
    }

    #[test]
    fn test_own_value_a_tail_element_at_a_call_is_read_once() {
        let f = balanced_body(Vec::new(), Some(unrepeatable()));
        let tail = f.body.result.expect("the body keeps its tail");
        assert!(is_read_once(&tail));
        assert_eq!(calls_in(&tail), 1);
    }

    #[test]
    fn test_own_value_a_bound_element_at_a_call_is_read_once() {
        let init = balanced_init(unrepeatable());
        assert!(is_read_once(&init));
        assert_eq!(calls_in(&init), 1);
    }

    #[test]
    fn test_own_value_an_element_at_a_call_stored_into_a_field_is_read_once() {
        let store = HirStmt::new(
            HirStmtKind::Expression(assigned(field_place(), unrepeatable())),
            sp(),
        );
        let f = balanced_body(vec![store], None);
        let HirStmtKind::Expression(e) = &f.body.stmts[0].kind else {
            panic!("the store stays a statement");
        };
        assert!(is_read_once(stored_value(e)));
    }

    #[test]
    fn test_own_value_a_field_store_at_the_tail_is_read_once() {
        let f = balanced_body(Vec::new(), Some(assigned(field_place(), unrepeatable())));
        let tail = f.body.result.expect("the body keeps its tail");
        assert!(is_read_once(stored_value(&tail)));
    }

    #[test]
    fn test_own_value_an_enum_payload_at_a_call_is_read_once() {
        let init = balanced_init(enum_of(vec![unrepeatable(), handle(0)]));
        assert!(is_read_once(&payload(&init)[0]));
        assert!(matches!(payload(&init)[1].kind, HirExprKind::Local(_)));
        assert_eq!(calls_in(&init), 1);
    }

    #[test]
    fn test_own_value_a_nested_enum_payload_at_a_call_is_read_once() {
        let init = balanced_init(enum_of(vec![enum_of(vec![unrepeatable()])]));
        assert!(is_read_once(&payload(&payload(&init)[0])[0]));
    }

    #[test]
    fn test_own_value_a_branching_enum_payload_raises_each_path() {
        let init = balanced_init(enum_of(vec![ternary(handle(0), handle(1))]));
        assert_eq!(raised_leaves(&payload(&init)[0]), 2);
    }

    #[test]
    fn test_own_value_each_path_of_a_ternary_is_read_once() {
        let init = balanced_init(ternary(unrepeatable(), handle(0)));
        let HirExprKind::Ternary(t) = &init.kind else {
            panic!("the initialiser stays a ternary");
        };
        assert!(is_read_once(&t.then_expr));
        assert_eq!(raised_leaves(&t.else_expr), 1);
        assert_eq!(calls_in(&init), 1);
    }

    #[test]
    fn test_own_value_a_nullable_element_at_a_call_is_read_once() {
        let nullable = HirType::Nullable(Box::new(shared_ty()));
        assert!(is_read_once(&returned(element(next_index(), nullable))));
    }

    /// The count of a zeroed slot is raised under a guard: the name the element
    /// is read into is not proven to hold an object.
    #[test]
    fn test_own_value_the_raise_of_an_element_read_once_is_guarded() {
        let value = returned(unrepeatable());
        let HirExprKind::Block(block) = &value.kind else {
            panic!("the element is read once");
        };
        let HirStmtKind::Expression(raise) = &block.stmts[1].kind else {
            panic!("the second statement raises");
        };
        assert!(matches!(
            raise.kind,
            HirExprKind::RefcountInc {
                nullability: axle_hir_core::verdict::PointerNullability::MaybeNull,
                ..
            }
        ));
    }

    /// A source that can be named again is raised ahead of the statement, with
    /// no name of its own.
    #[test]
    fn test_own_value_an_element_at_a_literal_index_gains_no_name() {
        let zero = expr(HirType::I32, HirExprKind::IntLiteral(0));
        let value = returned(element(zero, shared_ty()));
        assert!(matches!(value.kind, HirExprKind::Index(_)));
    }

    /// `value as Shared<i32> | null`, the widening a nullable slot takes.
    fn widened(value: HirExpr) -> HirExpr {
        let to = HirType::Nullable(Box::new(shared_ty()));
        expr(
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(value),
                to,
                kind: CastKind::NullableWrap,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// How many counts the pass raises in `value`, once a `return` takes it.
    fn counts_raised(value: HirExpr) -> usize {
        let mut raised = 0;
        returned(value).any_expr(|e| {
            raised += usize::from(matches!(e.kind, HirExprKind::RefcountInc { .. }));
            Probe::Descend
        });
        raised
    }

    /// Whichever branch runs hands over a live handle, so each raises its own
    /// count, widened or not.
    #[test]
    fn test_own_value_a_widened_choice_raises_one_count_per_live_branch() {
        let choice = || ternary(handle(1), handle(2));
        assert_eq!(counts_raised(choice()), 2);
        assert_eq!(counts_raised(widened(choice())), 2);
        assert_eq!(counts_raised(widened(widened(choice()))), 2);
    }

    /// The fresh branch already owns a count; only the live one raises.
    #[test]
    fn test_own_value_a_widened_choice_leaves_its_fresh_branch_alone() {
        let choice = ternary(fresh_handle(), widened(handle(2)));
        assert_eq!(counts_raised(widened(choice)), 1);
    }

    #[test]
    fn test_own_value_an_element_that_is_not_counted_gains_no_name() {
        let value = returned(element(next_index(), HirType::I32));
        assert!(matches!(value.kind, HirExprKind::Index(_)));
    }

    #[test]
    fn test_own_value_a_fresh_handle_gains_no_name() {
        assert!(matches!(
            returned(fresh_handle()).kind,
            HirExprKind::Call(_)
        ));
    }

    /// Two values of one body take two names, and the function lists both.
    #[test]
    fn test_own_value_two_values_read_once_take_two_listed_names() {
        let f = balanced_body(vec![decl(1, unrepeatable()), decl(2, unrepeatable())], None);
        let minted: Vec<LocalId> = f
            .locals
            .iter()
            .filter(|l| l.name.starts_with("__shr"))
            .map(|l| l.id)
            .collect();
        assert_eq!(minted.len(), 2);
        assert_ne!(minted[0], minted[1]);
    }

    /// The pass over a body it already balanced names nothing more.
    #[test]
    fn test_own_value_a_value_already_read_once_is_left_alone() {
        let once = returned(unrepeatable());
        let twice = returned(once);
        assert!(is_read_once(&twice));
    }
}

#[cfg(test)]
#[path = "owned_value_source_tests.rs"]
mod source_tests;
