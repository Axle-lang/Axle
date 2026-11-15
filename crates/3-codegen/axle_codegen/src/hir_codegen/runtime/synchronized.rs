//! `synchronized (lock) { body }` lowering.
//!
//! Wraps `body` between `axle_mutex_lock(lock)` and `axle_mutex_unlock(lock)`
//! runtime calls. The unlock is registered as a [`Cleanup::MutexUnlock`] on the
//! per-function cleanup stack so it runs both on normal block exit AND on early
//! `return` / `throw` that escape the synchronized body — without that, an
//! early-exit path would leak the mutex permanently.
//!
//! Entry: the statement payload carries [`MonitorExclusion`], sema's verdict on
//! whether anything can observe the exclusion. A `Vacuous` block lowers its
//! body alone — no lock, no cleanup frame, because a monitor nothing can
//! contend for is two FFI calls around work that needed neither.
//!
//! Exit: the body is emitted and, on the `Observable` path, the lock is
//! released exactly once on every way out.

use axle_common::abi::symbol;
use axle_hir::{HirExpr, MonitorExclusion};

use axle_codegen_kernel::ir::Pointer;

use super::call_builder::RuntimeCall;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::cleanup::emit_cleanup;
use crate::hir_codegen::{dispatch_stmt, Cleanup, ProgramCodegen};
use crate::labels;

/// Lower the block under its lock, or alone when `exclusion` is `Vacuous`.
///
/// The unlock rides the cleanup stack so an early `return` / `throw` releases
/// it; the frame is popped before the body's error propagates, since an orphan
/// `MutexUnlock` frame would leak into the next function. No `Drop` guard can
/// do that pop: [`emit_cleanup`] needs `&mut cg`.
pub(in crate::hir_codegen) fn lower_synchronized<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lock: &HirExpr,
    body: &axle_hir::HirBlock,
    exclusion: MonitorExclusion,
) -> Result<(), CodegenError> {
    // Must return before the push: the pop below reports an unbalanced stack.
    if exclusion == MonitorExclusion::Vacuous {
        return dispatch_stmt::lower_block(cg, body);
    }
    let lock_val = cg.lower_expr(lock)?;
    let lock_ptr = cg.as_ptr_or_spill(lock_val, labels::LL_SYNC_LOCK)?;
    mutex_call(cg, symbol::MUTEX_LOCK, lock_ptr)?;
    cg.state
        .scopes
        .cleanup_stack
        .push(vec![Cleanup::MutexUnlock(lock_ptr)]);
    let body_result = dispatch_stmt::lower_block(cg, body);

    // An empty stack means the body popped a frame it does not own; the typed
    // door reports it, where skipping the unlock would leak the mutex.
    let frame = cg.state.scopes.pop_cleanup()?;
    body_result?;

    // A terminated body already released the lock through
    // `emit_pending_cleanups`; only the fall-through path unlocks here.
    if !cg.current_block_is_terminated() {
        for cleanup in frame.iter().rev() {
            emit_cleanup(cg, *cleanup)?;
        }
    }
    Ok(())
}

fn mutex_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sym: &str,
    lock_ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, sym)
        .arg(lock_ptr)
        .build(labels::LL_SYNC_CALL)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_codegen_kernel::ir::Context;
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind,
        HirSynchronizedStmt, HirType, MonitorExclusion, ParamId,
    };

    use crate::hir_codegen::compile_hir_to_module;
    use crate::hir_codegen::test_support::fn_from_stmts;

    fn sp() -> Span {
        Span::dummy()
    }

    /// The body of `@name`, from its `define` line to the closing brace.
    fn function_body(ir: &str, name: &str) -> String {
        let header = format!("@{name}(");
        let mut inside = false;
        let mut body = String::new();
        for line in ir.lines() {
            if !inside {
                inside = line.starts_with("define ") && line.contains(&header);
                continue;
            }
            if line == "}" {
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
        assert!(
            !body.is_empty(),
            "no definition of @{name} in the IR:\n{ir}"
        );
        body
    }

    /// `fn guarded(lock : ptr) { synchronized (lock) { } }` with the given verdict,
    /// answered as the module's IR text.
    fn guarded_ir(exclusion: MonitorExclusion) -> String {
        let lock = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Ptr(None),
            HirExprKind::Param(ParamId::new(0)),
        );
        let block = HirSynchronizedStmt {
            lock,
            body: HirBlock::new(vec![], sp()),
            exclusion,
        };
        let mut guarded = fn_from_stmts(
            "guarded",
            HirType::Unit,
            vec![HirStmt::new(HirStmtKind::Synchronized(block), sp())],
        );
        guarded.params = vec![HirParameter {
            id: ParamId::new(0),
            name: "lock".into(),
            ty: HirType::Ptr(None),
            ..Default::default()
        }];
        let mut hir = HirProgram::new();
        hir.push_function(guarded);
        let ctx = Context::new();
        let module =
            compile_hir_to_module(&hir, &ctx, "t").expect("the synchronized block compiles");
        module.verify().expect("the emitted IR verifies");
        module.ir_text()
    }

    /// A block whose exclusion nothing can observe takes no monitor: neither the
    /// lock nor its cleanup is emitted.
    #[test]
    fn test_synchronized_vacuous_block_emits_neither_lock_nor_unlock() {
        let body = function_body(&guarded_ir(MonitorExclusion::Vacuous), "guarded");
        assert!(
            !body.contains(&format!("@{}(", symbol::MUTEX_LOCK)),
            "a vacuous exclusion takes no lock — body:\n{body}"
        );
        assert!(
            !body.contains(&format!("@{}(", symbol::MUTEX_UNLOCK)),
            "a vacuous exclusion releases no lock — body:\n{body}"
        );
    }

    /// An observable block locks before its body and unlocks on the fall-through
    /// path.
    #[test]
    fn test_synchronized_observable_block_locks_then_unlocks_on_fall_through() {
        let body = function_body(&guarded_ir(MonitorExclusion::Observable), "guarded");
        let lock_at = body.find(&format!("@{}(", symbol::MUTEX_LOCK));
        let unlock_at = body.find(&format!("@{}(", symbol::MUTEX_UNLOCK));
        assert!(
            matches!((lock_at, unlock_at), (Some(lock), Some(unlock)) if lock < unlock),
            "the lock is taken before the unlock — body:\n{body}"
        );
    }
}
