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

use axle_common::limits::STRING_STATIC_LEN_TAG;
use axle_common::IntBits;
use axle_hir::HirExpr;

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::mem::ObjectHeaders;
use crate::labels;

/// `string_byte_at(s, i) : i32` — load the unsigned byte at
/// `s.ptr + i`. Caller is responsible for bounds (the builtin is
/// `_unchecked` semantically); the typical pattern is the hash
/// loop that walks until the NUL terminator returned from the
/// last byte.
pub(super) fn lower_string_byte_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Arity (string + index) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(2)` check before this lowering runs.
    let s_val = cg.lower_expr(&args[0])?;
    let i_val = cg.lower_int(&args[1])?;
    let s_ptr = downcast::expect_ptr(
        s_val,
        msg::STRING_BYTE_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER,
    )?;
    let i8_ty = cg.types().int(IntBits::B8);
    let i32_ty = cg.types().int(IntBits::B32);
    // SAFETY: `AxleString` is a ptr to a NUL-terminated heap buffer. The caller
    // guarantees `i < length(s)` — `__string_byte_at` is the unchecked form
    // (unlike the bounds-checked `s.byteAt(i)` shim, which returns -1 on OOB) —
    // so `s_ptr + i` stays inside the allocation and `byte_gep`'s `inbounds`
    // obligation holds.
    let elem_ptr = unsafe { cg.ir().byte_gep(s_ptr, i_val, labels::LL_NOOP)? };
    let byte = cg.ir().load(i8_ty, elem_ptr, labels::LL_NOOP)?;
    // Zero-extend to i32 so callers can `& 0xff` / arithmetic-mix
    // without sign-extending high bytes. Matches the FFI shim's
    // i32 return that pure-Axle callers already consume.
    let widened = cg.ir().int_z_extend(byte, i32_ty, labels::LL_NOOP)?;
    Ok(widened.into())
}

/// `string_word_at(s, off) : i64` — load the eight bytes at `s.ptr + off` as
/// one little-endian word.
///
/// The wide sibling of [`lower_string_byte_at`], and the reason it exists: a
/// word assembled from eight byte loads is eight loads, seven shifts and seven
/// ors for something the buffer already holds contiguously, and no pass in the
/// pipeline puts it back together (`foldConsecutiveLoads` runs before the
/// unroller that would expose the eight loads to it).
///
/// The load is **byte-aligned**: `off` is an arbitrary byte offset into the
/// payload, so claiming the word's natural alignment would be a promise about
/// the address rather than a description of it.
///
/// Little-endian by construction — the word reproduces `byte[0] | byte[1] << 8 |
/// …` exactly on a little-endian target, which is what lets a caller replace an
/// assembly loop with this and keep its digest. A big-endian target needs
/// `__bswap_i64` on the result, and that is the caller's to apply because only
/// the caller knows whether the byte order is load-bearing.
pub(super) fn lower_string_word_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Arity (string + offset) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(2)` check before this lowering runs.
    let s_val = cg.lower_expr(&args[0])?;
    let off = cg.lower_int(&args[1])?;
    let s_ptr = downcast::expect_ptr(
        s_val,
        msg::STRING_WORD_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER,
    )?;
    let i64_ty = cg.types().int(IntBits::B64);
    // SAFETY: the caller guarantees `off + 8 <= __string_byte_len(s)`, which is
    // the builtin's documented obligation (a wider one than
    // `__string_byte_at`'s `off < len`). Within it the eight bytes at
    // `s_ptr + off` all sit inside the backing allocation, so `byte_gep`'s
    // `inbounds` obligation holds for the whole word.
    let word_ptr = unsafe { cg.ir().byte_gep(s_ptr, off, labels::LL_NOOP)? };
    Ok(cg
        .ir()
        .load_unaligned(i64_ty, word_ptr, labels::LL_NOOP)?
        .into())
}

/// `string_word32_at(s, off) : i64` — load the four bytes at `s.ptr + off` as one
/// little-endian word, zero-extended to `i64`.
///
/// [`lower_string_word_at`]'s narrow sibling: byte-aligned, zero-extended.
pub(super) fn lower_string_word32_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Arity (string + offset) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(2)` check before this lowering runs.
    let s_val = cg.lower_expr(&args[0])?;
    let off = cg.lower_int(&args[1])?;
    let s_ptr = downcast::expect_ptr(
        s_val,
        msg::STRING_WORD32_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER,
    )?;
    let i32_ty = cg.types().int(IntBits::B32);
    let i64_ty = cg.types().int(IntBits::B64);
    // SAFETY: the caller guarantees `off + 4 <= __string_byte_len(s)`, so the
    // four bytes sit inside the allocation and `byte_gep`'s `inbounds` holds.
    let word_ptr = unsafe { cg.ir().byte_gep(s_ptr, off, labels::LL_NOOP)? };
    let word = cg.ir().load_unaligned(i32_ty, word_ptr, labels::LL_NOOP)?;
    Ok(cg.ir().int_z_extend(word, i64_ty, labels::LL_NOOP)?.into())
}

/// `string_len(s) : i64` — the O(1) length-header read. Every
/// `string` payload is preceded by its `i64` byte length at
/// `ptr - STRING_HEADER_SIZE` (the start of the libc allocation,
/// see `axle_common::limits::STRING_HEADER_SIZE`), so the length is
/// a single aligned `load` plus the mask that strips
/// `STRING_STATIC_LEN_TAG` — the high bit codegen sets on literal
/// globals to mark them as static, read-only buffers. This mirrors
/// the runtime leaf `axle_string_byte_len`
/// (`axle_runtime::marshal::string_len`), which folds to the
/// same `load` + `and` at its own call sites.
///
/// The header is authoritative over a NUL scan: it counts the bytes
/// the string actually holds, so an interior NUL does not truncate the
/// hashed span.
pub(super) fn lower_string_byte_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Arity (exactly one string) is guaranteed by the builtin
    // dispatcher's `Arity::Exact(1)` check before this lowering runs.
    let s_val = cg.lower_expr(&args[0])?;
    let s_ptr = downcast::expect_ptr(
        s_val,
        msg::STRING_BYTE_LEN_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER,
    )?;

    let header_ptr = cg
        .ir()
        .string_len_field(s_ptr, labels::LL_STRLEN_HEADER_PTR)?;
    let raw = cg
        .ir()
        .load_int_at(header_ptr, labels::LL_STRLEN_HEADER_LOAD)?;
    // Mask off the static-literal tag: a literal's header carries the
    // length OR'd with the high bit, so an unmasked read would report
    // ~2^63 bytes. The mask takes its width from the value it masks, which
    // took it from the slot — the door named it, so this site does not.
    let mask = cg
        .ir()
        .const_bits(raw.repr(), !STRING_STATIC_LEN_TAG, SignFill::Zeroed);
    let len = cg.ir().and(raw, mask, labels::LL_STRLEN_LEN)?;
    Ok(len.into())
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir::{
        builtins, BuiltinId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, StringId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;

    fn sp() -> Span {
        Span::dummy()
    }

    fn call_builtin(name: &str, args: Vec<HirExpr>, ret: HirType) -> HirExpr {
        let id = builtins::id_for(name)
            .expect("builtin name must resolve to an id")
            .0;
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ret,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Builtin(BuiltinId::new(id)),
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// Compile `fn f() : <ret> { return <builtin>(s, ..); }` over a
    /// program whose interned string table holds `"AB"`, and return the
    /// emitted IR text.
    fn compile_over_ab(name: &str, extra_args: Vec<HirExpr>, ret: HirType) -> String {
        let s = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        );
        let mut args = vec![s];
        args.extend(extra_args);
        let call = call_builtin(name, args, ret.clone());
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.strings.push("AB".into());
        hir.push_function(HirFunction {
            name: "f".into(),
            return_type: ret,
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        });
        let ctx = Context::new();
        let module =
            compile_hir_to_module(&hir, &ctx, "t").expect("string builtin call must compile");
        module.verify().expect("emitted IR must verify");
        module.ir_text()
    }

    fn int_lit(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(v))
    }

    /// `string_byte_at(s, i)` must GEP an `i8` off the string pointer,
    /// `load i8` at that address, and zero-extend the byte to `i32` — a
    /// `sext` here would turn a byte ≥ 0x80 negative, corrupting every
    /// caller that masks or compares the result.
    #[test]
    fn test_string_byte_at_emits_gep_load_zext_shape() {
        let ir = compile_over_ab(
            fn_name::STRING_BYTE_AT,
            vec![int_lit(HirType::I32, 1)],
            HirType::I32,
        );
        // The receiver and index are both compile-time constants here, so
        // the GEP address folds into a constant expression operand of the
        // `load` rather than a standalone instruction — still exactly the
        // "flat i8 GEP + load + zext" shape the doc comment promises.
        assert!(
            ir.contains("getelementptr inbounds (i8,"),
            "string_byte_at must GEP a flat i8 off the string pointer — IR:\n{ir}"
        );
        assert!(
            ir.contains("load i8, ptr getelementptr"),
            "string_byte_at must load a single i8 through the GEP'd address — IR:\n{ir}"
        );
        assert!(
            ir.contains("zext i8"),
            "string_byte_at must zero-extend the loaded byte to i32 — IR:\n{ir}"
        );
        assert!(
            !ir.contains("sext i8"),
            "string_byte_at must NOT sign-extend the loaded byte — IR:\n{ir}"
        );
    }

    /// `string_byte_len(s)` reads the `i64` length header at
    /// `ptr - STRING_HEADER_SIZE` and masks off the static-literal tag bit
    /// with `!STRING_STATIC_LEN_TAG` (`i64::MAX`, since the tag is only
    /// the sign bit) — an unmasked read on a literal string would report
    /// ~2^63 bytes instead of the real length.
    #[test]
    fn test_string_byte_len_emits_header_load_and_static_tag_mask() {
        let ir = compile_over_ab(fn_name::STRING_BYTE_LEN, vec![], HirType::I64);
        // The receiver is a constant global here, so the header address
        // (`payload_ptr - STRING_HEADER_SIZE`) folds into a constant GEP
        // expression rather than a standalone instruction — the `i64 -8`
        // offset is exactly `-(STRING_HEADER_SIZE)`.
        assert!(
            ir.contains("%strlen.header.raw = load i64, ptr getelementptr")
                && ir.contains("i64 -8)"),
            "string_byte_len must load the i64 header at ptr - STRING_HEADER_SIZE — IR:\n{ir}"
        );
        // `!STRING_STATIC_LEN_TAG` == `!(1u64 << 63)` == `i64::MAX` ==
        // 9223372036854775807 — the exact mask constant the static-tag
        // bit must be cleared with.
        assert!(
            ir.contains("and i64 %strlen.header.raw, 9223372036854775807"),
            "string_byte_len must mask off the static-literal tag bit — IR:\n{ir}"
        );
    }

    /// Error case (CONV-033): `string_byte_at` called with a non-pointer
    /// (a bare int) receiver must surface a typed error rather than
    /// crash inside `downcast::expect_ptr`.
    #[test]
    fn test_string_byte_at_non_pointer_receiver_errors() {
        let bad_recv = int_lit(HirType::I32, 7);
        let call = call_builtin(
            fn_name::STRING_BYTE_AT,
            vec![bad_recv, int_lit(HirType::I32, 0)],
            HirType::I32,
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())];
        let mut hir = HirProgram::new();
        hir.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        });
        let ctx = Context::new();
        assert!(
            compile_hir_to_module(&hir, &ctx, "t").is_err(),
            "string_byte_at with a non-pointer receiver must error, not panic",
        );
    }
}
