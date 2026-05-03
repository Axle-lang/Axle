//! `exit` / `sleep` / `now` — stdlib FFI builtin lowering.
//!
//! Each routes to the matching `__axle_stdlib_system_*` extern.
//! `exit` and `sleep` are void-returning and the caller gets a
//! `unit_placeholder`; `now` returns `i64` and the caller forwards
//! the value through `cg.call_basic_value`.

use super::super::ProgramCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::HirExpr;
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::BasicValueEnum;

/// `exit` / `sleep` / `now` — bind the matching
/// `__axle_stdlib_system_*` extern declaration and emit a call
/// with the expected LLVM signature. Fails if the argument count
/// or types don't match, so a sema regression surfaces
/// immediately at codegen.
pub(super) fn emit_stdlib_system_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    short_name: &str,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let mangled = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(short_name)?;
    // `declare_runtime_fn` is the canonical idempotent extern
    // declaration; same get-or-add behaviour as the inline match
    // it replaces.
    let fn_ty = system_signature(cg, short_name)?;
    let fn_val = cg.declare_runtime_fn(&mangled, fn_ty);
    let lowered = cg.lower_args(args)?;
    let site = cg
        .mcg
        .builder
        .build_call(fn_val, &lowered, &labels::ll_system_call(short_name))?;
    // Audit L.4 (P-CG-07): `exit` / `sleep` legitimately return
    // void; `now` returns `i64`. Decide based on the system fn's
    // declared return type rather than silently falling back to
    // `unit_placeholder()` — that fallback hid a real bug-class
    // where `now` would lower to `i8 0` if LLVM ever failed to
    // surface the return value.
    if matches!(short_name, fn_name::EXIT | fn_name::SLEEP) {
        // Void return — call is purely for side effect.
        Ok(cg.unit_placeholder())
    } else {
        cg.call_basic_value(
            site,
            format!(
                "stdlib system fn `{}` returned void unexpectedly",
                short_name
            ),
        )
    }
}

fn system_signature<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    short_name: &str,
) -> Result<inkwell::types::FunctionType<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let i64_ty = cg.context.i64_type();
    let void_ty = cg.context.void_type();
    Ok(match short_name {
        s if s == fn_name::EXIT => {
            void_ty.fn_type(&[BasicMetadataTypeEnum::IntType(i32_ty)], false)
        }
        s if s == fn_name::SLEEP => {
            void_ty.fn_type(&[BasicMetadataTypeEnum::IntType(i64_ty)], false)
        }
        s if s == fn_name::NOW => i64_ty.fn_type(&[], false),
        other => return Err(internal_err(msg::no_system_signature(other))),
    })
}
