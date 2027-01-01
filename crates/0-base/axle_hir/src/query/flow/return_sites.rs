//! Where a function's result comes from — every expression node whose value
//! can reach the caller.
//!
//! # Two carriers, and why that is the whole point of this module
//!
//! A function hands its value back through **two** unrelated HIR carriers:
//!
//! 1. `HirStmtKind::Return(Some(e))` — the explicit `return e;`, a statement;
//! 2. `HirBlock::result` on the **function body** — the implicit tail
//!    expression, which is not a statement at all and which no statement walk
//!    ever reaches.
//!
//! The second is not an exotic shape. `hir_builder::stmt::block` lifts *any*
//! trailing expression statement into `result`, because the AST carries no
//! "had a semicolon" flag, and `hir_analyses::tail_expr` then stamps
//! [`HirFunction::tail_expr_returns`] so codegen routes it into a real `ret`.
//! A body can therefore carry both carriers at once — an early `return` plus a
//! lifted tail — and a consumer that knows only about the first sees a
//! *proper subset* of the returns while believing it has them all.
//!
//! That subset is not a precision loss, it is a wrong fact: an analysis that
//! joins "every return" over the `return 0;` of
//!
//! ```text
//! fn pick(x : i64) : i64 {
//!     if (x < 0) { return 0; }
//!     x + 3;
//! }
//! ```
//!
//! concludes `pick` returns `[0, 0]`, and a caller indexing with it drops a
//! bounds check on an access that is out of bounds. So the enumeration lives
//! here, once, and every consumer asks rather than re-walking — the same
//! reason [`crate::query::borrowed_return`] handles `body.result` explicitly instead
//! of trusting the statement walker.
//!
//! # Which way it errs
//!
//! Towards **listing too much**. [`tail_is_a_return`] asks only whether the
//! body has a trailing expression, not whether the declared return type makes
//! it a value — so a `void` function's discarded tail is listed. Every
//! consumer joins over the list, so an extra node can only widen the answer,
//! while a missing one narrows it to a claim the function does not honour.

use axle_hir_core::ids::HirNodeId;

use crate::expr::HirExpr;
use crate::program::HirFunction;
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};
use crate::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

/// `true` when `f`'s trailing expression carries the function's result.
///
/// Deliberately **not** read off the [`HirFunction::tail_expr_returns`] stamp:
/// that field is written by one analysis at one schedule position, and a
/// consumer running before it would read `false` on a body that does return
/// through its tail. The structural question — "is there a trailing
/// expression?" — is true from lowering onwards and needs nothing to have run.
#[must_use]
pub fn tail_is_a_return(f: &HirFunction) -> bool {
    f.body.result.is_some()
}

/// Every expression node whose value can become `f`'s result: each explicit
/// `return e;` value, plus the body's trailing expression when
/// [`tail_is_a_return`].
///
/// Order is body order, `return`s first then the tail; callers join over the
/// list, so the order is not load-bearing.
#[must_use]
pub fn return_value_nodes(f: &HirFunction) -> Vec<HirNodeId> {
    let mut out = Vec::new();
    f.for_each_return_value(|e| out.push(e.id));
    out
}

impl HirFunction {
    /// Hand `visit` every expression whose value can become this function's
    /// result: each explicit `return e;` value, nested statements included, then
    /// the body's trailing expression when [`tail_is_a_return`].
    ///
    /// The one enumeration — [`return_value_nodes`] and every consumer that needs
    /// the expression itself (its shape, not its id) ask here. A callback and not
    /// a returned `Vec<&HirExpr>` because [`HirVisit`] hands a walker references
    /// of its own anonymous lifetime, which a collected list cannot outlive.
    ///
    /// A bare `return;` carries no value and is not listed. A consumer whose
    /// function returns a value cannot contain one; a `void` function lists only
    /// what it discards.
    pub fn for_each_return_value(&self, visit: impl FnMut(&HirExpr)) {
        let mut returns = ReturnValues { visit };
        walk_hir_block(&mut returns, &self.body);
        if tail_is_a_return(self) {
            if let Some(tail) = self.body.result.as_ref() {
                (returns.visit)(tail);
            }
        }
    }
}

impl HirFunction {
    /// `true` when this function has a body, declares a buffer of scalars and
    /// returns at least one value, every one of which is an expression that
    /// allocates a new buffer where it is returned.
    ///
    /// The result then names no storage that existed before the call: it holds
    /// no pointer, and no local named it that the body could have parked in an
    /// operand's field. A bare `return;` is not enumerated, and cannot occur in a
    /// function whose declared result is a buffer.
    pub fn returns_only_new_scalar_buffers(&self) -> bool {
        self.returns_scalar_buffers_where(HirExpr::is_array_allocation)
    }

    /// `true` when this function has a body the passes read, declares a buffer
    /// of scalars, and `holds` is true of every value it returns (and it returns
    /// at least one).
    ///
    /// The one guard behind every "this callee hands back a buffer nothing else
    /// names" proof: a body that is not read, or a result that can hold a
    /// pointer, proves nothing whatever its returns look like.
    pub fn returns_scalar_buffers_where(&self, holds: impl FnMut(&HirExpr) -> bool) -> bool {
        if !self.is_rewritable_body() || !self.return_type.is_scalar_buffer() {
            return false;
        }
        self.returns_every(holds)
    }

    /// `true` when this function returns at least one value and `holds` is
    /// true of every value it returns.
    pub fn returns_every(&self, mut holds: impl FnMut(&HirExpr) -> bool) -> bool {
        let mut any = false;
        let mut all = true;
        self.for_each_return_value(|value| {
            any = true;
            all &= holds(value);
        });
        any && all
    }
}

impl HirFunction {
    /// The place of the parameter a body that is exactly `return p;` gives back untouched.
    pub fn parameter_given_back(&self) -> Option<usize> {
        let given_back = self.body.sole_returned_value()?.reads_param()?;
        self.params.iter().position(|param| param.id == given_back)
    }
}

impl HirBlock {
    /// The value of a body that consists of that one return and nothing more: either
    /// the block result alone, or a lone `return <e>` statement.
    pub fn sole_returned_value(&self) -> Option<&HirExpr> {
        match (self.stmts.as_slice(), self.result.as_deref()) {
            ([], Some(result)) => Some(result),
            ([only], None) => only.as_returned_value(),
            _ => None,
        }
    }
}

/// The statement walk behind [`HirFunction::for_each_return_value`].
struct ReturnValues<Visit> {
    visit: Visit,
}

impl<Visit: FnMut(&HirExpr)> HirVisit for ReturnValues<Visit> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            (self.visit)(value);
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{HirAllocStrategy, MachineForm};

    use super::*;
    use crate::expr::HirExprKind;
    use crate::program::HirParameter;
    use crate::stmt::HirIfStmt;

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I64, kind)
    }

    fn lit(id: u32, n: i128) -> HirExpr {
        expr(id, HirExprKind::IntLiteral(n))
    }

    fn ret(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy())
    }

    fn func(stmts: Vec<HirStmt>, tail: Option<HirExpr>) -> HirFunction {
        let mut body = HirBlock::new(stmts, Span::dummy());
        body.result = tail.map(Box::new);
        HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            effective_return_type: HirType::I64,
            body,
            ..Default::default()
        }
    }

    fn scalar_buffer() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I8),
            size: axle_hir_core::ty::ArraySize::Dynamic,
        }
    }

    /// `[..]` aimed at a dynamic `T[]` slot — the node sema builds for it.
    fn array_literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            scalar_buffer(),
            HirExprKind::HeapArrayInit {
                elements: Vec::new(),
                strategy: HirAllocStrategy::default(),
            },
        )
    }

    fn buffer_func(stmts: Vec<HirStmt>, tail: Option<HirExpr>) -> HirFunction {
        HirFunction {
            return_type: scalar_buffer(),
            ..func(stmts, tail)
        }
    }

    /// `return p;` alone gives the parameter back, written as a statement or as the tail.
    /// Anything beside it, or around it, is another function.
    #[test]
    fn test_parameter_given_back_is_that_of_a_body_that_only_returns_it() {
        const SECOND: u32 = 1;
        let read = || {
            let param = axle_hir_core::ids::ParamId::new(SECOND);
            expr(1, HirExprKind::Param(param))
        };
        let taking_two = |stmts, tail| HirFunction {
            params: [0, SECOND]
                .map(|id| HirParameter {
                    id: axle_hir_core::ids::ParamId::new(id),
                    ..Default::default()
                })
                .into(),
            ..func(stmts, tail)
        };

        let gives_it_back = [
            taking_two(vec![ret(read())], None),
            taking_two(Vec::new(), Some(read())),
        ];
        for f in gives_it_back {
            assert_eq!(f.parameter_given_back(), Some(SECOND as usize));
        }

        let does_not = [
            taking_two(vec![ret(lit(2, 0))], None),
            taking_two(vec![ret(lit(2, 0))], Some(read())),
            taking_two(Vec::new(), None),
        ];
        for f in does_not {
            assert_eq!(f.parameter_given_back(), None);
        }
    }

    /// `return [..];` builds the buffer where it is returned.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_returned_allocation_qualifies() {
        assert!(buffer_func(vec![ret(array_literal(1))], None).returns_only_new_scalar_buffers());
    }

    /// The tail carries the allocation when nothing is returned explicitly.
    #[test]
    fn test_returns_only_new_scalar_buffers_an_allocating_tail_qualifies() {
        assert!(buffer_func(Vec::new(), Some(array_literal(2))).returns_only_new_scalar_buffers());
    }

    /// The predicate decides which returns qualify, once the guard has passed.
    #[test]
    fn test_returns_scalar_buffers_where_asks_the_predicate_of_each_return() {
        let f = buffer_func(vec![ret(array_literal(1))], Some(lit(2, 0)));
        assert!(f.returns_scalar_buffers_where(|_| true));
        assert!(!f.returns_scalar_buffers_where(HirExpr::is_array_allocation));
    }

    /// The guard refuses before the predicate is asked: a result that is not a
    /// buffer of scalars, and a body no pass reads, never qualify.
    #[test]
    fn test_returns_scalar_buffers_where_refuses_what_is_not_a_readable_scalar_buffer() {
        let not_a_buffer = func(vec![ret(lit(1, 0))], None);
        assert!(!not_a_buffer.returns_scalar_buffers_where(|_| true));
        let native = HirFunction {
            is_native: true,
            ..buffer_func(vec![ret(array_literal(1))], None)
        };
        assert!(!native.returns_scalar_buffers_where(|_| true));
    }

    /// A function that returns nothing satisfies no "every returned value".
    #[test]
    fn test_returns_every_without_a_returned_value_is_false() {
        assert!(!func(Vec::new(), None).returns_every(|_| true));
    }

    #[test]
    fn test_returns_every_holds_when_each_returned_value_does() {
        let f = func(vec![ret(array_literal(1))], Some(array_literal(2)));
        assert!(f.returns_every(HirExpr::is_array_allocation));
    }

    /// One value that fails the test fails the whole function.
    #[test]
    fn test_returns_every_fails_when_one_returned_value_does_not() {
        let f = func(vec![ret(array_literal(1))], Some(array_literal(2)));
        let mut seen = 0;
        assert!(!f.returns_every(|_| {
            seen += 1;
            seen < 2
        }));
    }

    /// `let b = [..]; return b;` leaves a name the body could have parked in a
    /// field of an operand.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_returned_local_does_not_qualify() {
        let named = expr(3, HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)));
        assert!(!buffer_func(vec![ret(named)], None).returns_only_new_scalar_buffers());
    }

    /// One path handing back something that existed poisons the function, even
    /// when the other path is an allocation.
    #[test]
    fn test_returns_only_new_scalar_buffers_one_aliasing_path_does_not_qualify() {
        let aliasing = expr(4, HirExprKind::Param(axle_hir_core::ids::ParamId::new(0)));
        let f = buffer_func(vec![ret(array_literal(1))], Some(aliasing));
        assert!(!f.returns_only_new_scalar_buffers());
    }

    /// A buffer of pointers can hold an operand's storage even when new.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_buffer_of_strings_does_not_qualify() {
        let strings = HirType::Array {
            elem: Box::new(HirType::String),
            size: axle_hir_core::ty::ArraySize::Dynamic,
        };
        let f = HirFunction {
            return_type: strings,
            ..buffer_func(vec![ret(array_literal(1))], None)
        };
        assert!(!f.returns_only_new_scalar_buffers());
    }

    /// A machine hands its caller a coroutine frame that may still read the
    /// operands, whatever its body returns.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_machine_does_not_qualify() {
        let f = HirFunction {
            machine: MachineForm::Unlowered,
            ..buffer_func(vec![ret(array_literal(1))], None)
        };
        assert!(!f.returns_only_new_scalar_buffers());
    }

    /// A body-less declaration has nothing to read its returns from.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_native_function_does_not_qualify() {
        let f = HirFunction {
            is_native: true,
            ..buffer_func(vec![ret(array_literal(1))], None)
        };
        assert!(!f.returns_only_new_scalar_buffers());
    }

    /// A body rebuilt from a precompiled template was decided by the build that
    /// made it, and is not read again.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_carried_body_does_not_qualify() {
        let f = HirFunction {
            carried_body: true,
            ..buffer_func(vec![ret(array_literal(1))], None)
        };
        assert!(!f.returns_only_new_scalar_buffers());
    }

    /// A body that returns nothing proves nothing.
    #[test]
    fn test_returns_only_new_scalar_buffers_a_function_with_no_return_does_not_qualify() {
        assert!(!buffer_func(Vec::new(), None).returns_only_new_scalar_buffers());
    }

    #[test]
    fn test_return_value_nodes_explicit_return_is_listed() {
        let f = func(vec![ret(lit(1, 7))], None);
        assert_eq!(f_nodes(&f), vec![1]);
    }

    /// The carrier the statement walker cannot see. A consumer that joins over
    /// this list to summarise the return value would otherwise claim the
    /// function returns nothing at all.
    #[test]
    fn test_return_value_nodes_bare_tail_expression_is_listed() {
        let f = func(Vec::new(), Some(lit(2, 7)));
        assert_eq!(f_nodes(&f), vec![2]);
    }

    /// The shape that made the omission a wrong fact rather than a missing
    /// one: an early `return` **and** a lifted tail. Listing only the first
    /// yields a summary the tail path does not honour, which is what dropped a
    /// bounds check on an out-of-bounds access.
    #[test]
    fn test_return_value_nodes_early_return_and_tail_are_both_listed() {
        let guarded = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: lit(10, 1),
                then_block: HirBlock::new(vec![ret(lit(1, 0))], Span::dummy()),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let f = func(vec![guarded], Some(lit(2, 3)));
        let mut got = f_nodes(&f);
        got.sort_unstable();
        assert_eq!(
            got,
            vec![1, 2],
            "both carriers must be listed — a consumer joining over only the \
             explicit `return` concludes a bound the tail path breaks"
        );
    }

    /// A `return` nested under a loop / branch is still a return.
    #[test]
    fn test_return_value_nodes_descends_into_nested_statements() {
        let inner = HirBlock::new(vec![ret(lit(5, 1))], Span::dummy());
        let stmt = HirStmt::new(HirStmtKind::Block(inner), Span::dummy());
        let f = func(vec![stmt], None);
        assert_eq!(f_nodes(&f), vec![5]);
    }

    /// Error case (CONV-033): a body with neither carrier lists nothing, which
    /// is what makes "no returns to reason about" distinguishable from "one
    /// return I happened to find".
    #[test]
    fn test_return_value_nodes_body_with_no_return_lists_nothing() {
        let f = func(vec![HirStmt::new(HirStmtKind::Break, Span::dummy())], None);
        assert!(f_nodes(&f).is_empty());
        assert!(!tail_is_a_return(&f));
    }

    /// The callback sees the expressions themselves, so a consumer can read a
    /// return's shape: explicit return only, tail only, and both (returns first).
    #[test]
    fn test_for_each_return_value_hands_over_the_expressions_in_order() {
        let shapes = |f: &HirFunction| {
            let mut seen = Vec::new();
            f.for_each_return_value(|e| {
                seen.push(matches!(e.kind, HirExprKind::IntLiteral(n) if n == 7))
            });
            seen
        };
        assert_eq!(shapes(&func(vec![ret(lit(1, 7))], None)), vec![true]);
        assert_eq!(shapes(&func(Vec::new(), Some(lit(2, 3)))), vec![false]);
        assert_eq!(
            shapes(&func(vec![ret(lit(1, 7))], Some(lit(2, 3)))),
            vec![true, false],
            "explicit returns first, then the tail"
        );
        assert!(shapes(&func(Vec::new(), None)).is_empty());
    }

    fn f_nodes(f: &HirFunction) -> Vec<u32> {
        return_value_nodes(f).into_iter().map(u32::from).collect()
    }
}

#[cfg(test)]
#[path = "return_sites_tests.rs"]
mod return_sites_tests;
