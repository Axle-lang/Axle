//! `synchronized (lock) { body }` lowering. Audit V4 §18 Phase H.4.
//!
//! Wraps `body` between `axle_mutex_lock(lock)` and
//! `axle_mutex_unlock(lock)` runtime calls. If the body itself
//! returns or throws, the unlock is *not* emitted — matches Go-style
//! semantics where `defer` is the idiomatic way to guarantee release.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirExpr;

pub(super) fn synchronized_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    lock: Option<&HirExpr>,
    body: &axle_hir::HirBlock,
) -> Result<(), CodegenError> {
    let lock_val = match lock {
        Some(l) => cg.lower_expr(l)?,
        None => cg
            .context
            .ptr_type(inkwell::AddressSpace::default())
            .const_null()
            .into(),
    };
    let lock_ptr = cg.as_ptr_or_spill(lock_val, labels::LL_SYNC_LOCK)?;
    mutex_call(cg, symbol::MUTEX_LOCK, lock_ptr)?;
    super::stmt::lower_block(cg, body)?;
    if !cg.current_block_is_terminated() {
        mutex_call(cg, symbol::MUTEX_UNLOCK, lock_ptr)?;
    }
    Ok(())
}

fn mutex_call<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    sym: &str,
    lock_ptr: inkwell::values::PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, sym, RuntimeReturn::Void)
        .arg_ptr(lock_ptr)
        .build(labels::LL_SYNC_CALL)?;
    Ok(())
}
