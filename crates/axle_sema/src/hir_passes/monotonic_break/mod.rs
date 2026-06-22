//! `for-of` early-exit recognition for monotonic-flag patterns.
//!
//! The Mandelbrot inner kernel — and any escape-style fixed-trip
//! loop — produces this shape:
//!
//! ```text
//! let escaped : bool = false;
//! for (iter of 0..N) {
//!     if (!escaped) {
//!         …
//!         if (cond) { escaped = true; }
//!         …
//!     }
//! }
//! ```
//!
//! Once `escaped` flips to `true` the loop body becomes a no-op, but
//! the loop still spends `N - escape_iter` iterations propagating
//! identical phi values through the back-edge. Modern OoO cores
//! pipeline these "shuffle iters" cheaply, but they're still wasted
//! cycles — on `mandelbrot.axle` (16 M pixels × avg n=7.6 → ~42 wasted
//! iters/pixel × ~2 cycles each ≈ 85 ms at 4 GHz, ~30 % of the
//! current 314 ms wall-clock).
//!
//! LLVM doesn't transform `for { if !flag: … }` to its `break`-form
//! equivalent because the bodies have different semantics in the
//! general case (a body holding side effects *outside* the
//! `if (!flag)` guard would observe different behaviour after the
//! flag flips). The transform is sound only when the body is
//! **wholly** wrapped in the `if (!flag) { … }` guard, which
//! recognising that requires a HIR-level pattern match.
//!
//! ## Soundness gates
//!
//! For each candidate `for-of`:
//!
//!   1. Body has exactly one statement: an `if (Unary(LogicalNot,
//!      Local(flag))) { then } else <none>`. No `else` / `else_if`.
//!      No trailing `result` expression.
//!   2. `flag` is a local of type `Bool`.
//!   3. `flag` is **never** assigned `BoolLiteral(false)` anywhere in
//!      the function — once `true`, stays `true` (monotonic). The
//!      initial `let flag = false` is a `VariableDecl`, not an
//!      `Assign`, and is therefore exempt from the scan.
//!   4. `flag` is not address-of'd (`AddrOf(Local(flag))`) anywhere.
//!      Without this guard a foreign function could observe the
//!      flag mid-mutation.
//!
//! ## Rewrite
//!
//! When the gates pass, the body becomes:
//!
//! ```text
//! for (iter of 0..N) {
//!     if (flag) { break; }
//!     <inner stmts hoisted out of the if(!flag) wrapper>
//! }
//! ```
//!
//! The inner statements run identically up to and including the
//! iteration that flips the flag — every variable they assign keeps
//! its final value. Subsequent iterations exit at the new top check
//! instead of cycling through the wasted phi shuffle.
//!
//! ## Pass ordering
//!
//! Runs **before** `slot_class` so the rewritten body has its phi
//! shape settled before the slot annotator looks at it. Runs after
//! the existing peephole / DCE / inline_trivial passes so a
//! constant-folded predicate isn't visible as `Unary(LogicalNot, …)`
//! at this stage.

mod pattern;
mod rewrite;

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{HirFunction, HirProgram, HirStmt, HirStmtKind, NodeIdAllocator};

use pattern::{detect_monotonic_flag_pattern, ForbiddenLocals};
use rewrite::rewrite_body_with_break;

/// Public entry: walk every function in `program` and apply the
/// monotonic-flag → break transform in place.
pub(super) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        process_function(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

fn process_function(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    // First scan: collect every local that is assigned `false` or
    // `&`-taken anywhere in the function. Those are *non*-monotonic
    // and disqualified.
    let scanner = ForbiddenLocals::scan(&f.body);
    let mut rewriter = Rewriter {
        forbidden: &scanner,
        ids,
    };
    rewriter.visit_block(&mut f.body);
}

pub(super) struct Rewriter<'a> {
    forbidden: &'a ForbiddenLocals,
    pub(super) ids: &'a mut NodeIdAllocator,
}

impl<'a> HirVisitMut for Rewriter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first (post-order) so nested for-ofs — Mandelbrot has
        // three levels: y / x / iter — are rewritten before the outer
        // loop. The canonical walk reaches every nested loop, including
        // those inside switch / try / synchronized bodies.
        walk_hir_stmt_mut(self, stmt);

        // Only ForOf carries the canonical iter induction + body
        // shape we recognise. ForLoop (C-style `for(;;)`) has a
        // different structure that this transform doesn't target.
        let body = match &mut stmt.kind {
            HirStmtKind::ForOf(f) => &mut f.body,
            _ => return,
        };
        let Some(flag_id) = detect_monotonic_flag_pattern(body, self.forbidden) else {
            return;
        };
        rewrite_body_with_break(body, flag_id, self);
    }
}

#[cfg(test)]
mod tests {
    use super::pattern::{detect_monotonic_flag_pattern, ForbiddenLocals};
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirIfStmt, HirLValue, HirNodeId, HirStmt,
        HirStmtKind, HirType, HirUnaryExpr, LocalId, UnaryOp,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn bool_lit(v: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(v),
        )
    }

    fn assign(target: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(target)),
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn not_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(local_expr(id, HirType::Bool)),
            }),
        )
    }

    /// `for-of` body = `if (!flag) { flag = true; }` — canonical
    /// pattern, must trigger.
    #[test]
    fn detects_canonical_pattern() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &f),
            Some(LocalId::new(0))
        );
    }

    /// `for-of` body has an `else` arm — disqualifies (non-monotonic
    /// shape).
    #[test]
    fn rejects_if_with_else() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let else_block = Some(HirBlock::new(vec![], sp()));
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// `for-of` body = two statements — disqualifies (extra side
    /// effects after the if-wrapper).
    #[test]
    fn rejects_body_with_extra_stmts() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::If(if_stmt), sp()),
                assign(1, bool_lit(false)),
            ],
            sp(),
        );
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// `flag` is in the forbidden set (assigned `false` somewhere) —
    /// rejected.
    #[test]
    fn rejects_when_flag_reassigned_false() {
        let then_block = HirBlock::new(vec![assign(0, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[0], &[]); // local 0 was assigned false
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// Flag never flipped to `true` inside `then_block` — rejected
    /// (loop wouldn't escape, break is dead).
    #[test]
    fn rejects_when_flag_never_set_true() {
        let then_block = HirBlock::new(vec![assign(1, bool_lit(true))], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(detect_monotonic_flag_pattern(&body, &f), None);
    }

    /// A flag assigned a *dynamic* boolean (`flag = (x > y)`) anywhere is
    /// non-monotonic — the value can fall back to `false`, so the rewrite
    /// would break prematurely. `ForbiddenLocals::scan` must add it to the
    /// forbidden set (only `flag = true` is monotone). Guards LOOP_MISC F1.
    #[test]
    fn detect_monotonic_rejects_flag_assigned_dynamic_value() {
        // `then` block: `flag = true; flag = <local 5 : bool>;`
        let then_block = HirBlock::new(
            vec![
                assign(0, bool_lit(true)),
                assign(0, local_expr(5, HirType::Bool)),
            ],
            sp(),
        );
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        // The real scan (not `for_tests`) must classify the dynamic
        // assignment as forbidden.
        let scanned = ForbiddenLocals::scan(&body);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &scanned),
            None,
            "a flag receiving a dynamic boolean must be rejected (non-monotonic)"
        );
    }

    /// A `then_block` carrying a tail `result` expression is off-shape (an
    /// `if` statement yields Unit). The detection refuses the body's own
    /// result already; it must symmetrically refuse a then-block result it
    /// would otherwise hoist. Guards LOOP_MISC F3.
    #[test]
    fn detect_monotonic_rejects_then_block_with_result() {
        let then_block = HirBlock::with_result(
            vec![assign(0, bool_lit(true))],
            local_expr(0, HirType::Bool),
            sp(),
        );
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let f = ForbiddenLocals::for_tests(&[], &[]);
        assert_eq!(
            detect_monotonic_flag_pattern(&body, &f),
            None,
            "a then-block with a tail result must be rejected"
        );
    }

    /// `rewrite_body_with_break` turns `[If(!flag, [flag=true], …)]` into
    /// `[If(flag, [Break]), flag=true]` — the break check first, then the
    /// hoisted then-statements. Exercises the mutation (not just detection).
    /// Guards LOOP_MISC F6.
    #[test]
    fn rewrite_monotonic_produces_break_then_hoisted_stmts() {
        use super::rewrite::rewrite_body_with_break;
        use super::Rewriter;
        use axle_hir::NodeIdAllocator;

        let inner_assign = assign(0, bool_lit(true));
        let then_block = HirBlock::new(vec![inner_assign], sp());
        let if_stmt = HirIfStmt {
            condition: not_local(0),
            then_block,
            else_block: None,
            else_if: None,
        };
        let mut body = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());

        let forbidden = ForbiddenLocals::for_tests(&[], &[]);
        let mut ids = NodeIdAllocator::new(0);
        let mut rw = Rewriter {
            forbidden: &forbidden,
            ids: &mut ids,
        };
        rewrite_body_with_break(&mut body, LocalId::new(0), &mut rw);

        assert_eq!(body.stmts.len(), 2, "break-check + one hoisted assign");
        // First statement: `if (flag) { break; }` — a plain Local cond,
        // a single Break in its then-block, no else.
        let HirStmtKind::If(check) = &body.stmts[0].kind else {
            panic!("first rewritten stmt must be the break-check `if`");
        };
        assert!(
            matches!(check.condition.kind, HirExprKind::Local(LocalId(_))),
            "break-check condition must be the bare flag local (not negated)"
        );
        assert!(check.else_block.is_none() && check.else_if.is_none());
        assert!(matches!(
            check.then_block.stmts.as_slice(),
            [HirStmt {
                kind: HirStmtKind::Break,
                ..
            }]
        ));
        // Second statement: the hoisted `flag = true`.
        assert!(matches!(
            &body.stmts[1].kind,
            HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_))
        ));
    }
}
