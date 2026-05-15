//! Per-function "uses arena" analysis.
//!
//! Walks each non-native function body once and flips
//! [`axle_hir::HirFunction::uses_arena`] when a reachable
//! `HirExprKind::ArenaAlloc` is found. Codegen reads the field at
//! every exit path (return / throw / unwind) to decide whether to
//! emit the `axle_arena_reset` runtime call — keeping the analysis
//! here means every codegen-side exit path becomes a one-line
//! `if f.uses_arena` check instead of a re-entrant HIR walker.
//!
//! Audit `AXLE_HIR_AUDIT_REPORT.md` §3.1 — the analysis was
//! previously running at codegen time via `function_body_uses_arena`
//! in `crates/axle_codegen/src/hir_codegen/functions/arena_reset.rs`,
//! which mixed analysis + transcription on the codegen side.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram};

/// Run the arena-usage analysis over every function in `program`,
/// writing the result to each [`axle_hir::HirFunction::uses_arena`].
///
/// Idempotent — a second invocation overwrites the previous result
/// with the same value provided the HIR didn't change in between.
pub fn compute(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        if f.is_native {
            f.uses_arena = false;
            continue;
        }
        f.uses_arena = body_uses_arena(&f.body);
    }
}

/// `true` iff `body` contains a reachable `HirExprKind::ArenaAlloc`.
/// Short-circuits as soon as one is observed — for arena-heavy code
/// the walk bails out at the first hit.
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
        FpMode, FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
        HirNodeId, HirStmt, HirStmtKind, HirType, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn make_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![],
            return_type: HirType::Unit,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
            fp_mode: FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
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
