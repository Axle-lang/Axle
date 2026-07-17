//! `__string_byte_at(s, i)` / `__string_byte_len(s)` — pure-LLVM
//! byte and BYTE-length primitives over `AxleString`'s null-
//! terminated buffer. Distinct from the `String.length` property
//! (codepoint count, UTF-8 aware) and `String.byteAt(i)` (bounds-checked,
//! returns -1 on OOB) — those keep their FFI shims because the
//! inline lowering doesn't reproduce those semantics.
//!
//! `AxleString` lowers to a single `ptr` (see
//! `axle_runtime::marshal`), so byte access is one
//! `getelementptr i8 + load i8`, and length is the O(1) `i64`
//! length-header read at `ptr - STRING_HEADER_SIZE`. Reached only
//! from the byte-iterating FNV-1a hash loop in
//! `axle/text/hashing.axle`.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_common::limits::{STRING_HEADER_SIZE, STRING_STATIC_LEN_TAG};
use axle_hir::HirExpr;
use inkwell::values::BasicValueEnum;

/// `string_byte_at(s, i) : i32` — load the unsigned byte at
/// `s.ptr + i`. Caller is responsible for bounds (the builtin is
/// `_unchecked` semantically); the typical pattern is the hash
/// loop that walks until the NUL terminator returned from the
/// last byte.
pub(super) fn lower_string_byte_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (string + index) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(2)` check before this lowering runs.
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
        cg.ir()
            .gep_in_bounds(i8_ty, s_ptr, &[i_val], labels::LL_NOOP)?
    };
    let byte = expect_int(
        cg.ir().load(i8_ty, elem_ptr, labels::LL_NOOP)?,
        "__string_byte_at loaded byte is an i8",
    )?;
    // Zero-extend to i32 so callers can `& 0xff` / arithmetic-mix
    // without sign-extending high bytes. Matches the FFI shim's
    // i32 return that pure-Axle callers already consume.
    let widened = cg.ir().int_z_extend(byte, i32_ty, labels::LL_NOOP)?;
    Ok(widened.into())
}

/// `string_len(s) : i64` — the O(1) length-header read. Every
/// `string` payload is preceded by its `i64` byte length at
/// `ptr - STRING_HEADER_SIZE` (the start of the libc allocation,
/// see `axle_common::limits::STRING_HEADER_SIZE`), so the length is
/// a single aligned `load` plus the mask that strips
/// `STRING_STATIC_LEN_TAG` — the high bit codegen sets on literal
/// globals to mark them as static, read-only buffers. This mirrors
/// the runtime leaf `axle_string_byte_len`
/// (`axle_runtime::ffi::marshal::string_len`), which folds to the
/// same `load` + `and` at its own call sites.
///
/// The header is authoritative over a NUL scan: it counts the bytes
/// the string actually holds, so an interior NUL no longer truncates
/// the hashed span.
pub(super) fn lower_string_byte_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (exactly one string) is guaranteed by the builtin
    // dispatcher's `Arity::Exact(1)` check before this lowering runs.
    let s_val = cg.lower_expr(&args[0])?;
    let s_ptr = expect_ptr(
        s_val,
        "__string_byte_len source AxleString lowers to a pointer",
    )?;

    let i64_ty = cg.context.i64_type();
    // The header sits immediately before the payload, so the slot offset is
    // the negated header size — derived from the `axle_common::limits` SSOT
    // rather than restated, so a header-layout change moves both together.
    let header_offset = -(STRING_HEADER_SIZE as i64);
    let header_ptr = crate::hir_codegen::mem::header_slot(
        cg,
        s_ptr,
        header_offset,
        labels::LL_STRLEN_HEADER_PTR,
    )?;
    let raw = expect_int(
        cg.ir()
            .load(i64_ty, header_ptr, labels::LL_STRLEN_HEADER_LOAD)?,
        "__string_byte_len loaded length header is an i64",
    )?;
    // Mask off the static-literal tag: a literal's header carries the
    // length OR'd with the high bit, so an unmasked read would report
    // ~2^63 bytes.
    let mask = i64_ty.const_int(!STRING_STATIC_LEN_TAG, false);
    let len = cg.ir().and(raw, mask, labels::LL_STRLEN_LEN)?;
    Ok(len.into())
}
