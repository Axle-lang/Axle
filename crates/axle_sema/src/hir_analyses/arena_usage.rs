//! Per-function "uses arena" analysis.
//!
//! Walks each non-native function body once and flips
//! [`axle_hir::HirFunction::uses_arena`] when any
//! `HirExprKind::ArenaAlloc` is found — including one in dead code
//! (after an unconditional `return`/`throw`). The over-approximation
//! is safe: an extra `axle_arena_reset` on an unused arena is a
//! no-op. Codegen reads the field at
//! every exit path (return / throw / unwind) to decide whether to
//! emit the `axle_arena_reset` runtime call — keeping the analysis
//! here means every codegen-side exit path is a one-line
//! `if f.uses_arena` check instead of a re-entrant HIR walker.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram};

/// Run the arena-usage analysis over every function in `program`,
/// writing the result to each [`axle_hir::HirFunction::uses_arena`].
///
/// Idempotent — a second invocation overwrites the previous result
/// with the same value provided the HIR didn't change in between.
pub(crate) fn compute(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        if f.is_native {
            f.uses_arena = false;
            continue;
        }
        f.uses_arena = body_uses_arena(&f.body);
    }
}

/// `true` iff `body` contains any `HirExprKind::ArenaAlloc` (the walk
/// has no reachability model, so an `ArenaAlloc` in dead code counts —
/// the over-approximation is safe, a reset of an unused arena is a
/// no-op). Short-circuits as soon as one is observed — for arena-heavy
/// code the walk bails out at the first hit.
fn body_uses_arena(body: &HirBlock) -> bool {
    #[derive(Default)]
    struct Detector {
        found: bool,
    }
    impl HirVisit for Detector {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
                self.found = true;
                return;
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut d = Detector::default();
    walk_hir_block(&mut d, body);
    d.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType,
        TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn make_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        }
    }

    #[test]
    fn empty_body_does_not_use_arena() {
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(HirBlock::new(vec![], sp())));
        compute(&mut prog);
        assert!(!prog.functions[0].uses_arena);
    }

    #[test]
    fn arena_alloc_flips_flag() {
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::ArenaAlloc(axle_hir::HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: axle_hir::ArenaId::new(0),
                strategy: axle_hir::HirAllocStrategy::ArenaBump,
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
            sp(),
        );
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
    }

    #[test]
    fn native_function_stays_arena_free() {
        let mut f = make_fn(HirBlock::new(vec![], sp()));
        f.is_native = true;
        f.uses_arena = true; // pre-set bogus value to confirm it gets reset
        let mut prog = HirProgram::new();
        prog.push_function(f);
        compute(&mut prog);
        assert!(!prog.functions[0].uses_arena);
    }
}
