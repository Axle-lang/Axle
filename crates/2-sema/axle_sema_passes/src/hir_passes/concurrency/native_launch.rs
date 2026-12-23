//! A `spawn` of a parking native becomes the call of its suspend form.
//!
//! `spawn sleep(ms)` has no body to run: what it means is the wait itself, as a
//! `Future`. The native's twin (`axle_common::abi::suspend_form`) already
//! returns that future from the reactor or the timer queue, so the launch takes
//! neither a stack nor a machine. A native with no twin is E0710.
//!
//! Entry: the built HIR. Exit: no pooled `spawn` names a native that has a
//! twin; the expression keeps its node id, its span and its `Future<T>` type.

use std::collections::HashMap;
use std::mem;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::call::suspending;

/// Rewrite every `spawn` of a native that has a suspend form.
pub(crate) fn run(program: &mut HirProgram) {
    let twins: HashMap<FunctionId, HirCallTarget> = program
        .functions
        .iter()
        .filter(|f| f.is_native)
        .filter_map(|f| {
            let twin = program.try_function(suspending::twin_of(program, f)?)?;
            Some((f.id, program.target_naming(twin)))
        })
        .collect();
    if twins.is_empty() {
        return;
    }
    let mut walk = NativeLaunches { twins };
    for f in &mut program.functions {
        walk.visit_block(&mut f.body);
    }
}

struct NativeLaunches {
    /// Each native with a suspend form, and the call target naming its twin.
    twins: HashMap<FunctionId, HirCallTarget>,
}

impl NativeLaunches {
    /// The twin's call standing for `spawn`, taking its arguments; `None` for a
    /// launch that has a body to run.
    fn call_of_twin(&self, spawn: &mut HirSpawn) -> Option<HirCallExpr> {
        let call = spawn.pooled_call_mut()?;
        // A native method is no launch: E0711 refuses it by its class.
        let native = call.target.named_function(|_, _| None)?;
        let target = self.twins.get(&native)?.clone();
        Some(HirCallExpr {
            target,
            args: mem::take(&mut call.args),
            callee_span: call.callee_span,
            effect: CallEffect::default(),
        })
    }
}

impl HirVisitMut for NativeLaunches {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            if let Some(call) = self.call_of_twin(spawn) {
                expr.kind = HirExprKind::Call(call);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::pretty;

    use crate::error::ErrorCode;
    use crate::tests::{analyze_code, analyze_code_recovering};

    /// The launch of `sleep` is the timer itself: no `spawn` is left, and the
    /// blocking native is not what runs.
    #[test]
    fn test_native_launch_spawned_sleep_is_its_timer() {
        let program = analyze_code(
            "fn main() : i32 { let nap : Future<void> = spawn sleep(1); await nap; return 0; }",
        )
        .expect("a native with a suspend form can be spawned");
        let dump = pretty::pretty_hir(&program);
        assert!(!dump.contains("spawn"), "the launch survived:\n{dump}");
    }

    /// A native that has no suspend form has nothing to launch.
    #[test]
    fn test_native_launch_native_without_a_form_is_refused() {
        let (_hir, errors) = analyze_code_recovering(
            "use std::ffi::libm::sqrt;\n\
             fn main() : i32 { let root : Future<f64> = spawn sqrt(4.0); return 0; }",
        );
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0710),
            "`sqrt` waits on nothing: {errors:?}"
        );
    }
}
