//! `__string_byte_at(s, i)` / `__string_byte_len(s)` and the `string_word*_at`
//! word reads — inline byte, byte-length and word reads over `AxleString`'s
//! NUL-terminated buffer. Distinct from the `String.length` property
//! (codepoint count) and the bounds-checked `String.byteAt(i)` (-1 on OOB),
//! which keep their FFI shims.
//!
//! `AxleString` lowers to one `ptr`, so a byte read is `getelementptr i8` +
//! `load i8` and the length the O(1) `i64` header at `ptr - STRING_HEADER_SIZE`.
//! Reached from the string hash loops in `axle/text/hashing.axle`.

use axle_common::limits::STRING_STATIC_LEN_TAG;
use axle_common::IntBits;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::widths::SignFill;

use crate::error::{msg, CodegenError};
use crate::labels;
use crate::mem::ObjectHeaders;
use crate::ProgramCodegen;

/// `string_byte_at(s, i) : i32` — the unsigned byte at `s.ptr + i`. The caller
/// owns the bounds: the builtin is the unchecked form.
pub(super) fn lower_string_byte_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let s_val = cg.lower_expr(&args[0])?;
    let i_val = cg.lower_int(&args[1])?;
    let s_ptr = downcast::expect_ptr(
        s_val,
        msg::STRING_BYTE_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER,
    )?;
    let i8_ty = cg.types().int(IntBits::B8);
    let i32_ty = cg.types().int(IntBits::B32);
    // SAFETY: the caller guarantees `i < length(s)` (this is the unchecked
    // form), so `s_ptr + i` stays inside the allocation and `byte_gep`'s
    // `inbounds` obligation holds.
    let elem_ptr = unsafe { cg.ir().byte_gep(s_ptr, i_val, labels::LL_STRING_BYTE_PTR)? };
    let byte = cg.ir().load(i8_ty, elem_ptr, labels::LL_STRING_BYTE)?;
    // Zero-extended, matching the FFI shim's i32 return, so `& 0xff` and
    // arithmetic mixing never see a sign-extended high byte.
    let widened = cg
        .ir()
        .int_z_extend(byte, i32_ty, labels::LL_STRING_BYTE_WIDE)?;
    Ok(widened.into())
}

/// `string_word_at(s, off) : i64` — load the eight bytes at `s.ptr + off` as
/// one little-endian word.
///
/// The wide sibling of [`lower_string_byte_at`]: a word assembled from eight
/// byte loads is eight loads, seven shifts and seven ors for what the buffer
/// holds contiguously, and no pass puts it back together
/// (`foldConsecutiveLoads` runs before the unroller that would expose them).
///
/// The load is **byte-aligned**: `off` is an arbitrary offset, so claiming the
/// natural alignment would promise something about the address.
///
/// Little-endian by construction: the word equals `byte[0] | byte[1] << 8 | …`
/// on a little-endian target. A big-endian target needs `__bswap_i64` on the
/// result, which only the caller knows to apply.
pub(super) fn lower_string_word_at<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let s_val = cg.lower_expr(&args[0])?;
    let off = cg.lower_int(&args[1])?;
    let s_ptr = downcast::expect_ptr(
        s_val,
        msg::STRING_WORD_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER,
    )?;
    let i64_ty = cg.types().int(IntBits::B64);
    // SAFETY: the caller guarantees `off + 8 <= __string_byte_len(s)`, so all
    // eight bytes sit inside the allocation and `byte_gep`'s `inbounds`
    // obligation holds for the whole word.
    let word_ptr = unsafe { cg.ir().byte_gep(s_ptr, off, labels::LL_STRING_WORD_PTR)? };
    Ok(cg
        .ir()
        .load_unaligned(i64_ty, word_ptr, labels::LL_STRING_WORD)?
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
    let word_ptr = unsafe { cg.ir().byte_gep(s_ptr, off, labels::LL_STRING_WORD_PTR)? };
    let word = cg
        .ir()
        .load_unaligned(i32_ty, word_ptr, labels::LL_STRING_WORD32)?;
    Ok(cg
        .ir()
        .int_z_extend(word, i64_ty, labels::LL_STRING_WORD32_WIDE)?
        .into())
}

/// `string_byte_len(s) : i64` — the O(1) length-header read: the `i64` at
/// `ptr - STRING_HEADER_SIZE`, masked of [`STRING_STATIC_LEN_TAG`], the high bit
/// codegen sets on literal globals. Mirrors the runtime leaf
/// `axle_string_byte_len`, which folds to the same `load` + `and`.
///
/// The header is authoritative over a NUL scan: an interior NUL does not
/// truncate the hashed span.
pub(super) fn lower_string_byte_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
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
    // A literal's header carries the length OR'd with the static tag; the mask
    // takes its width from the slot's value, so this site names none.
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
    use axle_hir_core::ids::{BuiltinId, HirNodeId, StringId};
    use axle_hir_core::tables::builtins;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::error::CodegenError;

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
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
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

    /// Error case: `string_byte_at` called with a non-pointer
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

    /// The errors a call on a receiver of the wrong kind is refused with.
    fn refusals_of(call: HirExpr, ret: HirType) -> Vec<CodegenError> {
        let mut hir = HirProgram::new();
        hir.push_function(HirFunction {
            name: "f".into(),
            return_type: ret,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), sp())],
                sp(),
            ),
            ..Default::default()
        });
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "t").expect_err("a non-pointer receiver must be refused")
    }

    /// The eight-byte read sits at an arbitrary offset, so its load carries
    /// byte alignment rather than the word's natural one.
    #[test]
    fn test_string_word_at_loads_a_word_with_byte_alignment() {
        let ir = compile_over_ab(
            fn_name::STRING_WORD_AT,
            vec![int_lit(HirType::I32, 1)],
            HirType::I64,
        );
        assert!(ir.contains("load i64, ptr"), "IR was:\n{ir}");
        assert!(ir.contains("align 1"), "IR was:\n{ir}");
    }

    /// The four-byte read zero-extends, so a set high bit stays a positive count.
    #[test]
    fn test_string_word32_at_zero_extends_its_four_byte_load() {
        let ir = compile_over_ab(
            fn_name::STRING_WORD32_AT,
            vec![int_lit(HirType::I32, 1)],
            HirType::I64,
        );
        assert!(ir.contains("load i32, ptr"), "IR was:\n{ir}");
        assert!(ir.contains("zext i32"), "IR was:\n{ir}");
        assert!(!ir.contains("sext i32"), "IR was:\n{ir}");
    }

    #[test]
    fn test_string_word_at_non_pointer_receiver_is_refused() {
        let call = call_builtin(
            fn_name::STRING_WORD_AT,
            vec![int_lit(HirType::I32, 7), int_lit(HirType::I32, 0)],
            HirType::I64,
        );
        assert!(!refusals_of(call, HirType::I64).is_empty());
    }

    #[test]
    fn test_string_word32_at_non_pointer_receiver_is_refused() {
        let call = call_builtin(
            fn_name::STRING_WORD32_AT,
            vec![int_lit(HirType::I32, 7), int_lit(HirType::I32, 0)],
            HirType::I64,
        );
        assert!(!refusals_of(call, HirType::I64).is_empty());
    }

    #[test]
    fn test_string_byte_len_non_pointer_receiver_is_refused() {
        let call = call_builtin(
            fn_name::STRING_BYTE_LEN,
            vec![int_lit(HirType::I32, 7)],
            HirType::I64,
        );
        assert!(!refusals_of(call, HirType::I64).is_empty());
    }

    /// The length comes from the header, so no byte is compared to find a NUL.
    #[test]
    fn test_string_byte_len_reads_the_header_without_scanning_bytes() {
        let ir = compile_over_ab(fn_name::STRING_BYTE_LEN, vec![], HirType::I64);
        assert!(!ir.contains("icmp"), "IR was:\n{ir}");
    }
}
