//! Per-function termination analysis.
//!
//! Audit items 3.2.17 (`willreturn`), 3.2.18 (`mustprogress`).
//! Populates [`HirProgram::termination`] with a [`TerminationInfo`]
//! per function so codegen can attach the matching LLVM attribute.
//!
//! ## Classification rule (today)
//!
//! Conservative will-return detector — a function maps to
//! `will_return = true` iff its body contains:
//!
//!   * no `while` / `do-while` / `for-loop` / `for-of` / `for-in`
//!     statement (any loop is potentially infinite without a
//!     trip-count proof we don't run yet),
//!   * no recursive call to its own `FunctionId` (direct recursion
//!     can be unbounded; mutual recursion is conservatively
//!     accepted because chasing it requires a fixed-point pass).
//!
//! `must_progress` is `true` whenever `will_return` is — Axle's
//! semantics don't admit observable non-progress short of an
//! infinite loop, so the two flags coincide.
//!
//! Loops with a const-bounded `for i in 0..N` shape are obvious
//! candidates for a `will_return = true` lift; that lives in a
//! follow-up paired with [`super::super::bounds::infer`].

use axle_hir::analysis::TerminationInfo;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
};

pub fn compute(program: &mut HirProgram) {
    let mut entries = Vec::new();
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        let info = classify(f);
        if info != TerminationInfo::default() {
            entries.push((f.id, info));
        }
    }
    for (id, info) in entries {
        program.termination.insert(id, info);
    }
}

fn classify(f: &HirFunction) -> TerminationInfo {
    let mut walker = TerminationWalker {
        own_id: f.id,
        has_loop: false,
        has_self_call: false,
    };
    walker.visit_block(&f.body);
    let will_return = !walker.has_loop && !walker.has_self_call;
    TerminationInfo {
        will_return,
        must_progress: will_return,
    }
}

struct TerminationWalker {
    own_id: FunctionId,
    has_loop: bool,
    has_self_call: bool,
}

impl HirVisit for TerminationWalker {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(
            stmt.kind,
            HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
                | HirStmtKind::ForIn(_)
        ) {
            self.has_loop = true;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Function(fid) = &c.target {
                if *fid == self.own_id {
                    self.has_self_call = true;
                }
            }
        }
        // Delegate to the generic walker so we recurse into every
        // operand-bearing variant (Field / Index / StructInit /
        // ArrayInit / Cast / NullCoalesce / …). Earlier code relied on
        // `trivial_leaf_children`, which deliberately stops at those
        // shapes — a recursive self-call buried in `a[f()]` or
        // `MyStruct { x: f() }` slipped past, so `willreturn` was
        // emitted for genuinely recursive functions.
        walk_hir_expr(self, expr);
    }
}
