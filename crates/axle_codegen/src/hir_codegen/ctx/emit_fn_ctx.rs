//! Per-function lifetime guard.
//!
//! `emit_body` constructs an `EmitFnCtx` wrapping the program-wide
//! [`super::program_codegen::ProgramCodegen`]. Per-function state
//! on the wrapped `cg.state` (locals, params, defer_stack,
//! loop_stack, current_class, current_this) is reset implicitly by
//! [`EmitFnCtx::drop`] when the guard goes out of scope at
//! function-body exit — no more explicit
//! `cg.reset_per_function_state()` book-keeping at every emit_body
//! site, no more risk of forgetting it on an early return.
//!
//! `Deref` / `DerefMut` to `ProgramCodegen` keep every existing
//! helper signature (`fn foo(cg: &mut ProgramCodegen)` etc.)
//! callable through the guard via `&mut *emit`.

use super::program_codegen::ProgramCodegen;

pub(crate) struct EmitFnCtx<'cg, 'ctx, 'hir> {
    pub(crate) cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
}

impl<'cg, 'ctx, 'hir> EmitFnCtx<'cg, 'ctx, 'hir> {
    pub(in crate::hir_codegen) fn new(cg: &'cg mut ProgramCodegen<'ctx, 'hir>) -> Self {
        // Pre-check: the previous body must have left every per-fn
        // stack drained. We're not unwinding here, so a panic from
        // a leaked stack is the right failure mode — surfaces the
        // bug at the function boundary instead of producing IR
        // against the wrong scope.
        cg.assert_per_function_state_clean();
        // Reset BEFORE the body runs so a previous function's
        // leftover state can never leak into the new lowering.
        cg.reset_per_function_state();
        Self { cg }
    }
}

impl<'cg, 'ctx, 'hir> std::ops::Deref for EmitFnCtx<'cg, 'ctx, 'hir> {
    type Target = ProgramCodegen<'ctx, 'hir>;
    fn deref(&self) -> &Self::Target {
        self.cg
    }
}

impl<'cg, 'ctx, 'hir> std::ops::DerefMut for EmitFnCtx<'cg, 'ctx, 'hir> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.cg
    }
}

impl<'cg, 'ctx, 'hir> Drop for EmitFnCtx<'cg, 'ctx, 'hir> {
    fn drop(&mut self) {
        // **Drop must never panic.** If `emit_body` was unwinding
        // because of a panic deeper in the lowering, panicking here
        // (panic-in-panic) aborts the whole process and masks the
        // original error. The leak asserts that used to live in
        // `reset_per_function_state` were moved to the dedicated
        // `assert_per_function_state_clean` helper, called by the
        // success path (`emit_body`) and by the next `EmitFnCtx::new`
        // — both of which run with no unwind in flight.
        //
        // The reset itself is just an assignment to `EmitState::default()`,
        // which can't panic (no allocator failure paths reachable from
        // primitive defaults), so it stays in Drop and guarantees that
        // a leaked state in fn N can never observably leak into fn N+1.
        self.cg.reset_per_function_state();
    }
}
