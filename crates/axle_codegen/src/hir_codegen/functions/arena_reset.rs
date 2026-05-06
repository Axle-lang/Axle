//! Arena reset emission and the body pre-scan that decides whether
//! a function needs it.
//!
//! Pre-scanning the body once at `emit_body` time so every return
//! point can emit `axle_arena_reset` without re-walking the HIR.

use super::super::ProgramCodegen;
use crate::error::CodegenError;

/// Emit a single `call void @axle_arena_reset()` if the function
/// being lowered touches the arena at all. No-op when the
/// pre-scan recorded `Some(false)`, so functions without arena
/// allocations pay nothing.
///
/// Called immediately before each `build_return` (explicit return,
/// implicit tail return, default return) and the runtime-throw
/// abort path. Must run AFTER any pending defer block — defers may
/// still need the arena values.
///
/// Panics in debug builds if reached before `emit_body` populated
/// the decision (the `state.function_uses_arena = Some(...)`
/// assignment near the top of `emit_body`) — signals a
/// per-function-state lifecycle bug rather than silently emitting
/// (or not emitting) the wrong IR.
pub(in crate::hir_codegen) fn emit_arena_reset_if_used<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    let used = cg.state.function_uses_arena.unwrap_or_else(|| {
        debug_assert!(
            false,
            "emit_arena_reset_if_used reached before emit_body's \
             pre-scan ran — every function emission must set \
             EmitState::function_uses_arena from \
             function_body_uses_arena(&f.body) before any return \
             path can flush"
        );
        false
    });
    if !used {
        return Ok(());
    }
    use super::super::runtime_call::{RuntimeCall, RuntimeReturn};
    use crate::labels::LL_ARENA_RESET_CALL;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::ARENA_RESET,
        RuntimeReturn::Void,
    )
    .build(LL_ARENA_RESET_CALL)?;
    Ok(())
}

/// Detect any `HirExprKind::ArenaAlloc` reachable from `body`. Used
/// by `emit_body` to decide whether to emit
/// `axle_arena_reset()` at every return.
pub(super) fn function_body_uses_arena(body: &axle_hir::HirBlock) -> bool {
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
    use axle_hir::{HirExpr, HirExprKind};

    #[derive(Default)]
    struct Detector {
        found: bool,
    }

    impl HirVisit for Detector {
        fn visit_expr(&mut self, expr: &HirExpr) {
            // Short-circuit: once we've seen one ArenaAlloc the answer
            // can't change — every additional walk is wasted work.
            // The `HirVisit` trait has no built-in bail-out so we
            // gate every recursion explicitly.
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
