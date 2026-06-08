//! Scalar loop-invariant code motion (LICM).
//!
//! Pipeline role: a `run_post_check` transform that lifts a loop body's
//! top-level `let x = <invariant pure arithmetic>` binding into a
//! pre-header *before* the loop, so the value is computed once instead of
//! every iteration — `for i of 0..n { let area = w * h; px[i] = area + i }`
//! evaluates `w * h` a single time.
//!
//! Conservative by construction (sound over fast):
//! - Only `while` and `for-of` loops are targeted.
//! - Only a **top-level** `let` of the loop body is moved (never a
//!   sub-expression spliced out of a larger term, and nothing from a
//!   nested `if` / loop — those keep their original conditional context).
//! - The bound local must be a **by-value scalar** (no drop / refcount
//!   timing to disturb — `drop_insertion` already ran) and **never
//!   reassigned** in the body.
//! - The initialiser must be a non-trapping pure-arithmetic tree
//!   (`is_hoistable_init`: no `Div` / `Mod`, no memory reads) whose
//!   operands are **all defined outside the loop** (`operands_all_external`
//!   — none reassigned, address-taken, body-declared, or the induction).
//!
//! Hoisting a pure non-trapping value ahead of a possibly-zero-trip loop
//! is observationally free: the worst case is one wasted computation whose
//! result `dce` then removes. Nested loops hoist into their own
//! pre-header first (the rewrite descends bottom-up via the central
//! walker), so a chain settles over repeated passes.

mod invariance;

use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{HirBlock, HirForPattern, HirProgram, HirStmt, HirStmtKind};

use invariance::LoopDeps;

/// Hoist loop-invariant scalar `let`s out of every function's loops.
pub(super) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let mut licm = Licm;
        licm.rewrite_block(&mut f.body);
    }
}

struct Licm;

impl HirStmtRewrite for Licm {
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Rewrite nested structure first (inner loops hoist into their own
        // pre-header) via the central exhaustive walker, then examine the
        // rebuilt statement for hoisting.
        let mut rebuilt = Vec::new();
        walk_stmt_rewrite(self, stmt, &mut rebuilt);
        for s in rebuilt {
            self.hoist(s, out);
        }
    }
}

impl Licm {
    /// Pull invariant `let`s out of a `while` / `for-of` body into the
    /// pre-header; pass any other statement through unchanged. A bare
    /// catch-all is sound: descent is the walker's job, so a non-targeted
    /// statement (including a future loop kind) is simply left un-hoisted,
    /// never mis-descended.
    fn hoist(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::While(mut w) => {
                let hoisted = pull_invariants(&mut w.body, None);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::While(w), span));
            }
            HirStmtKind::ForOf(mut fo) => {
                let pattern = fo.pattern.clone();
                let hoisted = pull_invariants(&mut fo.body, Some(&pattern));
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::ForOf(fo), span));
            }
            other => out.push(HirStmt::new(other, span)),
        }
    }
}

/// Remove and return the loop body's hoistable top-level `let`s, leaving
/// the rest of the body intact.
fn pull_invariants(body: &mut HirBlock, pattern: Option<&HirForPattern>) -> Vec<HirStmt> {
    let mut deps = invariance::collect(body);
    if let Some(p) = pattern {
        invariance::add_induction(p, &mut deps.mutated_locals);
    }
    let mut hoisted = Vec::new();
    let mut kept = Vec::with_capacity(body.stmts.len());
    for stmt in std::mem::take(&mut body.stmts) {
        if is_candidate(&stmt, &deps) {
            hoisted.push(stmt);
        } else {
            kept.push(stmt);
        }
    }
    body.stmts = kept;
    hoisted
}

/// A top-level `let x = e` whose local is a never-reassigned scalar and
/// whose `e` is a loop-invariant non-trapping pure-arithmetic tree.
fn is_candidate(stmt: &HirStmt, deps: &LoopDeps) -> bool {
    let HirStmtKind::VariableDecl(vd) = &stmt.kind else {
        return false;
    };
    let Some(init) = &vd.init else {
        return false;
    };
    vd.ty.is_by_value_scalar()
        && !deps.mutated_locals.contains(&vd.local)
        && invariance::is_hoistable_init(init)
        && invariance::operands_all_external(init, deps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, HirArithBinary, HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirNodeId,
        HirType, HirVariableDecl, HirWhileStmt, LocalId, LoopUnrollDirective,
    };

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn mul(a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Mul,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::I32,
            }),
        )
    }

    fn let_stmt(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::new(0, 1),
        )
    }

    fn assign_stmt(id: u32, value: HirExpr) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
    }

    fn while_loop(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: local(99),
                body: HirBlock::new(body, Span::new(0, 1)),
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: LoopUnrollDirective::default(),
            }),
            Span::new(0, 1),
        )
    }

    fn run_block(stmts: Vec<HirStmt>) -> Vec<HirStmt> {
        let mut licm = Licm;
        let mut block = HirBlock::new(stmts, Span::new(0, 1));
        licm.rewrite_block(&mut block);
        block.stmts
    }

    #[test]
    fn test_invariant_let_is_hoisted_before_loop() {
        // while (..) { let x = a(0) * b(1); }  →  let x = a*b; while (..) { }
        let out = run_block(vec![while_loop(vec![let_stmt(5, mul(local(0), local(1)))])]);
        assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(out[1].kind, HirStmtKind::While(_)));
        // The loop body is now empty.
        let HirStmtKind::While(w) = &out[1].kind else {
            panic!("expected while");
        };
        assert!(w.body.stmts.is_empty());
    }

    #[test]
    fn test_variant_operand_blocks_hoist() {
        // The operand local 0 is reassigned in the body → not invariant.
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            assign_stmt(0, local(1)),
        ])]);
        // Nothing hoisted: single while statement, body keeps both stmts.
        assert_eq!(out.len(), 1);
        let HirStmtKind::While(w) = &out[0].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 2);
    }

    #[test]
    fn test_reassigned_candidate_local_not_hoisted() {
        // `let x = a*b; x = a;` — x is reassigned, so its init must stay.
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            assign_stmt(5, local(0)),
        ])]);
        assert_eq!(out.len(), 1);
    }
}
