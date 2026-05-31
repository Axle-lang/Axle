//! `for-of` early-exit recognition for monotonic-flag patterns.
//!
//! The Mandelbrot inner kernel — and any escape-style fixed-trip
//! loop — produces this shape:
//!
//! ```text
//! let escaped : boolean = false;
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

use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{HirFunction, HirProgram, HirStmt, HirStmtKind};

use pattern::{detect_monotonic_flag_pattern, ForbiddenLocals};
use rewrite::rewrite_body_with_break;

/// Public entry: walk every function in `program` and apply the
/// monotonic-flag → break transform in place.
pub(super) fn run(program: &mut HirProgram) {
    let mut next_id = program.next_node_id;
    for f in program.iter_user_functions_mut() {
        process_function(f, &mut next_id);
    }
    program.next_node_id = next_id;
}

fn process_function(f: &mut HirFunction, next_id: &mut u32) {
    // First scan: collect every local that is assigned `false` or
    // `&`-taken anywhere in the function. Those are *non*-monotonic
    // and disqualified.
    let scanner = ForbiddenLocals::scan(&f.body);
    let mut rewriter = Rewriter {
        forbidden: &scanner,
        next_id,
    };
    rewriter.visit_block(&mut f.body);
}

pub(super) struct Rewriter<'a> {
    forbidden: &'a ForbiddenLocals,
    pub(super) next_id: &'a mut u32,
}

impl<'a> HirVisitMut for Rewriter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first so nested for-ofs (Mandelbrot has three
        // levels: y / x / iter) are considered.
        walk_hir_block_recursing(self, stmt);

        // Only ForOf and ForIn carry the canonical iter induction +
        // body shape we recognise. ForLoop (C-style `for(;;)`) has a
        // different structure that this transform doesn't target.
        let body = match &mut stmt.kind {
            HirStmtKind::ForOf(f) => &mut f.body,
            HirStmtKind::ForIn(f) => &mut f.body,
            _ => return,
        };
        let Some(flag_id) = detect_monotonic_flag_pattern(body, self.forbidden) else {
            return;
        };
        rewrite_body_with_break(body, flag_id, self);
    }
}

/// Manual sub-walk that recurses into nested blocks but stops at
/// for-of / for-in / for-loop boundaries — those get handled by the
/// outer `visit_stmt` invocation, which is where the rewrite fires.
fn walk_hir_block_recursing(rw: &mut Rewriter<'_>, stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::ForOf(f) => walk_hir_block_mut(rw, &mut f.body),
        HirStmtKind::ForIn(f) => walk_hir_block_mut(rw, &mut f.body),
        HirStmtKind::ForLoop(f) => walk_hir_block_mut(rw, &mut f.body),
        HirStmtKind::While(w) => walk_hir_block_mut(rw, &mut w.body),
        HirStmtKind::DoWhile(d) => walk_hir_block_mut(rw, &mut d.body),
        HirStmtKind::If(i) => {
            walk_hir_block_mut(rw, &mut i.then_block);
            if let Some(eb) = &mut i.else_block {
                walk_hir_block_mut(rw, eb);
            }
            if let Some(elif) = &mut i.else_if {
                rw.visit_stmt(elif);
            }
        }
        HirStmtKind::Block(b) => walk_hir_block_mut(rw, b),
        // Leaf / non-recursed variants. Enumerated explicitly (no
        // wildcard) so a new loop-bearing `HirStmtKind` forces a
        // descent decision here.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Switch(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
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
}
