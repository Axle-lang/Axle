//! `Shared::wrap(own x)` / `Shared::try_unwrap(s)` codegen.
//!
//! Both transitions move ownership across the `own` ↔
//! `Shared<T>` boundary :
//!
//! - `ShareOwned(inner)` : allocate a fresh refcounted slot,
//!   memcpy the payload from the source heap buffer, release the
//!   original allocation, return the new shared pointer.
//! - `TryUnwrapShared(inner)` : speculative
//!   `axle_refcount_decrement` ; on `count == 1` malloc a fresh
//!   owned buffer, memcpy the payload, release the refcount
//!   header ; otherwise undo the dec with
//!   `axle_refcount_increment` and return `Nullable::None`.
//!
//! Sema dispatch from source-level `Shared.wrap(...)` / `Shared.try_unwrap(...)` call sites to these HIR variants is in place (see `axle_sema::hir_builder::expr::dispatch::calls::method::shared_transition_call`). The lowerers below still error out with the unsupported-feature helper ; user code that calls `Shared.wrap` / `Shared.try_unwrap` compiles through sema and surfaces the codegen error cleanly. The inkwell corps (memcpy + RTTI stamp + libc free for wrap ; speculative refcount-dec diamond for try_unwrap) is the open follow-up.

use super::ProgramCodegen;
use crate::error::{unsupported, CodegenError};
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn emit_share_owned<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _inner: &HirExpr,
    _result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(
        "Shared::wrap(own) codegen — inkwell corps not yet emitted",
    ))
}

pub(in crate::hir_codegen) fn emit_try_unwrap<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _inner: &HirExpr,
    _result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(
        "Shared::try_unwrap codegen — inkwell corps not yet emitted",
    ))
}
