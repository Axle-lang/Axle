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
//! Sema-side dispatch (`Shared::wrap(...)` / `Shared::try_unwrap(...)`
//! call sites → these HIR variants) is the missing wiring : when
//! that lands the lowerers below get exercised by user code.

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
        "Shared::wrap(own) codegen — sema dispatch pending",
    ))
}

pub(in crate::hir_codegen) fn emit_try_unwrap<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _inner: &HirExpr,
    _result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(
        "Shared::try_unwrap codegen — sema dispatch pending",
    ))
}
