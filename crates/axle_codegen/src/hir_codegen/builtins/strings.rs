//! `__string_byte_at(s, i)` / `__string_byte_len(s)` — pure-LLVM
//! byte and BYTE-length primitives over `AxleString`'s null-
//! terminated buffer. Distinct from `String.length()` (codepoint
//! count, UTF-8 aware) and `String.byteAt(i)` (bounds-checked,
//! returns -1 on OOB) — those keep their FFI shims because the
//! inline lowering doesn't reproduce those semantics.
//!
//! `AxleString` lowers to a single `ptr` (see
//! `axle_runtime::marshal`), so byte access is one
//! `getelementptr i8 + load i8`, and length is a strlen scan
//! inlined into the caller's IR. Reached only from the byte-
//! iterating FNV-1a hash loop in `axle/text/hashing.axle`.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_common::abi::fn_name;
use axle_hir::HirExpr;
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

/// `string_byte_at(s, i) : i32` — load the unsigned byte at
/// `s.ptr + i`. Caller is responsible for bounds (the builtin is
/// `_unchecked` semantically); the typical pattern is the hash
/// loop that walks until the NUL terminator returned from the
/// last byte.
pub(super) fn lower_string_byte_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::string_intrinsic_arity(
            fn_name::STRING_BYTE_AT,
            2,
            args.len(),
        )));
    }
    let s_val = cg.lower_expr(&args[0])?;
    let i_val = cg.lower_int(&args[1])?;
    let s_ptr = expect_ptr(
        s_val,
        "__string_byte_at source AxleString lowers to a pointer",
    )?;
    let i8_ty = cg.context.i8_type();
    let i32_ty = cg.context.i32_type();
    // SAFETY: `AxleString` is a single ptr to a heap buffer the
    // runtime guarantees stays NUL-terminated. The caller is
    // responsible for `i < length(s)` — `__string_byte_at` is the
    // "unchecked" form distinct from the bounds-checked
    // `s.byteAt(i)` FFI shim (which returns -1 on OOB). Within
    // those bounds, `gep i8 + load i8` is always in-bounds of the
    // backing allocation, so `build_in_bounds_gep` is sound.
    let elem_ptr = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(i8_ty, s_ptr, &[i_val], labels::LL_NOOP)?
    };
    let byte = expect_int(
        cg.ir().load(i8_ty, elem_ptr, labels::LL_NOOP)?,
        "__string_byte_at loaded byte is an i8",
    )?;
    // Zero-extend to i32 so callers can `& 0xff` / arithmetic-mix
    // without sign-extending high bytes. Matches the FFI shim's
    // i32 return that pure-Axle callers already consume.
    let widened = cg
        .mcg
        .builder
        .build_int_z_extend(byte, i32_ty, labels::LL_NOOP)?;
    Ok(widened.into())
}

/// `string_len(s) : i64` — open-coded `strlen`. Scans until the
/// NUL terminator and returns the count of bytes before it.
///
/// Inlined as a small loop CFG so cross-block analysis can hoist
/// repeated lengths out of the caller (e.g. when a body calls
/// `string_len` once before iterating with `string_byte_at`,
/// LICM keeps the length scan out of the inner loop).
pub(super) fn lower_string_byte_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::string_intrinsic_arity(
            fn_name::STRING_BYTE_LEN,
            1,
            args.len(),
        )));
    }
    let s_val = cg.lower_expr(&args[0])?;
    let s_ptr = expect_ptr(
        s_val,
        "__string_byte_len source AxleString lowers to a pointer",
    )?;

    let i8_ty = cg.context.i8_type();
    let i64_ty = cg.context.i64_type();
    let zero8 = i8_ty.const_zero();
    let zero64 = i64_ty.const_zero();
    let one64 = i64_ty.const_int(1, false);

    // Resolve the entry block once and reuse it as the PHI's incoming edge:
    // the index PHI's `zero64` value must be tied to the block that branched
    // into the loop, so the same block handle feeds both the GEP setup and
    // `add_incoming`.
    let entry_bb = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::STRLEN_NO_INSERT_BLOCK.to_string()))?;
    let func = entry_bb
        .get_parent()
        .ok_or_else(|| internal_err(msg::STRLEN_NO_PARENT_FN.to_string()))?;
    let loop_bb = cg.ir().append_in(func, labels::LL_STRLEN_LOOP);
    let exit_bb = cg.ir().append_in(func, labels::LL_STRLEN_EXIT);

    cg.ir().br(loop_bb)?;
    cg.ir().position(loop_bb);

    let mut phi = cg.ir().phi_seal(i64_ty, labels::LL_STRLEN_INDEX)?;
    phi.add_incoming(&zero64, entry_bb);
    let i_val = expect_int(phi.value(), "strlen loop counter phi is i64")?;
    // SAFETY: `AxleString` is a NUL-terminated heap buffer
    // (`axle_runtime::marshal::AxleString` contract). The scan either
    // terminates at the NUL byte (always within the allocation) or earlier;
    // `gep i8 + load i8` walks bytes strictly inside the buffer plus the
    // trailing NUL. Hence `build_in_bounds_gep` is sound. It stays raw —
    // inkwell marks GEP `unsafe`, which the kernel `#![forbid(unsafe_code)]`s.
    let elem_ptr = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(i8_ty, s_ptr, &[i_val], labels::LL_NOOP)?
    };
    let byte = expect_int(
        cg.ir().load(i8_ty, elem_ptr, labels::LL_NOOP)?,
        "__string_byte_len loaded byte is an i8",
    )?;
    let is_nul = cg
        .ir()
        .int_compare(IntPredicate::EQ, byte, zero8, labels::LL_NOOP)?;
    let next_i = cg.ir().int_add(i_val, one64, labels::LL_NOOP)?;
    phi.add_incoming(&next_i, loop_bb);
    cg.ir().cond_br(is_nul, exit_bb, loop_bb)?;
    // The joined value was taken as `i_val`; seal enforces the φ is non-empty
    // now that both incoming edges are wired.
    phi.seal()?;

    cg.ir().position(exit_bb);
    Ok(i_val.into())
}
