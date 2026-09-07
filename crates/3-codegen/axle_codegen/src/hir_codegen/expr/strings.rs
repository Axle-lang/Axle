//! `"a" + "b"` / string interpolation lowering.
//!
//! A flat `StringConcat` of [`STRING_CONCAT_VARIADIC_MIN_PARTS`] or more parts
//! (a wide interpolation) is emitted as a single variadic
//! `axle_string_concat_n(parts, count)` — one allocation, each part copied
//! once (O(N)). A 2-part concat (`a + b`) keeps the binary path, which routes
//! through [`AbiResolver`] so a custom stdlib can override the concat symbol
//! via `StdlibMetadata::internal_functions`.
//!
//! The parts vec is the fact sema stamped: codegen reads its length, it never
//! re-derives a concat shape by walking HIR (CONV-001). The number of parts is
//! exactly what materialised on the node — a left-folded `a + b + c` binary
//! chain reaches codegen already split into 2-part `StringConcat` temps by
//! `sema::hir_passes::materialize_temps`, so the wide-parts path here fires for
//! the flat interpolation shape; folding the binary chain into a single
//! variadic call is a sema-side flattening (a flat `StringConcat`), not a
//! codegen shape decision.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_codegen_kernel::{array_type_of, ElemGep};
use axle_common::abi::symbol;
use axle_common::limits::STRING_CONCAT_VARIADIC_MIN_PARTS;
use axle_hir::stdlib_metadata::InternalRole;
use axle_hir::HirExpr;
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn string_concat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if parts.is_empty() {
        // Invariant: HIR's `StringConcat` is produced from `a + b` or
        // interpolation, which always has ≥ 2 operands. Returning a
        // null pointer silently would crash the runtime at the first
        // dereference; fail loudly instead so the sema regression is
        // pointed at directly.
        return Err(internal_err(msg::STRING_CONCAT_EMPTY));
    }
    if parts.len() >= STRING_CONCAT_VARIADIC_MIN_PARTS {
        return concat_variadic(cg, parts);
    }
    let mut acc = cg.lower_expr(&parts[0])?;
    for rest in &parts[1..] {
        let next = cg.lower_expr(rest)?;
        acc = lower_pair(cg, acc, next)?;
    }
    Ok(acc)
}

/// Emit the O(N) join: materialise a `[count x ptr]` parts array in the entry
/// block, lower each part into its slot, then hand `(base, count)` to
/// `axle_string_concat_n`. The parts are copied by the runtime — never
/// consumed — so their own owned temporaries are still freed by the existing
/// `ffi_string_ownership` drops; the variadic result is owned exactly like the
/// binary concat's, released through the same `axle_string_free` path.
fn concat_variadic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    // Parts fit a `u32` array length: a flat `StringConcat`'s part count is the
    // source operand / interpolation-segment count, far under `u32::MAX`.
    let arr_ty = array_type_of(ptr_ty, parts.len() as u64)?;
    let arr_alloca =
        cg.build_entry_alloca(arr_ty.as_basic_type_enum(), labels::LL_STR_CONCAT_N_PARTS)?;

    let i32_ty = cg.context.i32_type();
    for (i, part) in parts.iter().enumerate() {
        let value = cg.lower_expr(part)?;
        let idx_i = cg.ir().const_exact(i32_ty, i as i128)?;
        // SAFETY: `i` ranges over `0..parts.len()` and the alloca is
        // `[parts.len() x ptr]`, so the inline `[0, i]` GEP addresses an
        // in-bounds slot of the array.
        let slot = unsafe {
            cg.ir().element_gep(
                ElemGep::Inline(arr_ty),
                arr_alloca,
                idx_i,
                &labels::ll_str_concat_part(i),
            )?
        };
        cg.ir().store(slot, value)?;
    }

    let count = cg
        .ir()
        .const_exact(cg.context.i64_type(), parts.len() as i128)?;
    RuntimeCall::new(
        cg,
        symbol::STRING_CONCAT_N,
        RuntimeReturn::Basic(ptr_ty.as_basic_type_enum()),
    )
    .arg_ptr(arr_alloca)
    .arg_int(count)
    .build_basic(labels::LL_STR_CONCAT_N_CALL)
}

/// Declare (idempotent) + call the runtime's
/// `__axle_stdlib_text___string_concat(i8*, i8*) -> i8*`.
fn lower_pair<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ffi_name = cg.abi().resolve_internal(InternalRole::StringConcat)?;
    let ptr_ty = cg.opaque_ptr_type();
    let ret_ty = ptr_ty.as_basic_type_enum();
    RuntimeCall::new(cg, &ffi_name, RuntimeReturn::Basic(ret_ty))
        .arg(
            a.into(),
            inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty),
        )
        .arg(
            b.into(),
            inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty),
        )
        .build_basic(labels::LL_STR_CONCAT)
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::expr::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };
    use inkwell::context::Context;

    fn str_literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(axle_hir::StringId::new(id)),
        )
    }

    #[test]
    fn string_concat_declares_runtime_ffi_symbol() {
        let ctx = Context::create();
        let concat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![str_literal(0), str_literal(1)],
            },
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(concat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.strings = vec!["a".into(), "b".into()];
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        let expected = stdlib_symbol::mangle(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL);
        assert!(
            module.get_function(&expected).is_some(),
            "string_concat lowering must declare `{}`",
            expected
        );
        module.verify().unwrap();
    }

    /// A flat `StringConcat` of ≥ `STRING_CONCAT_VARIADIC_MIN_PARTS` parts (a
    /// wide interpolation) lowers to a single `axle_string_concat_n` call, not
    /// the left-folded chain of binary `__string_concat` calls — the O(N) join.
    #[test]
    fn wide_string_concat_declares_variadic_symbol_not_binary() {
        use axle_common::abi::symbol;

        let ctx = Context::create();
        let concat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![
                    str_literal(0),
                    str_literal(1),
                    str_literal(2),
                    str_literal(3),
                ],
            },
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(concat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.strings = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        assert!(
            module.get_function(symbol::STRING_CONCAT_N).is_some(),
            "a wide flat StringConcat must declare `{}`",
            symbol::STRING_CONCAT_N
        );
        let binary = stdlib_symbol::mangle(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL);
        assert!(
            module.get_function(&binary).is_none(),
            "the variadic path must not fall back to the binary `{}`",
            binary
        );
        module.verify().unwrap();
    }

    /// The variadic `axle_string_concat_n` allocator must earn the same
    /// producer attributes as its binary sibling `__stringConcat`: its
    /// declaration carries a return-position `noalias` (a fresh, distinct
    /// buffer per call). Checkable in the printed IR on the `declare` line —
    /// before the `runtime_attrs` catalog row for `STRING_CONCAT_N` existed,
    /// the declaration carried no attributes at all and this assertion failed,
    /// so a wide interpolation was pessimised harder than a 2-part `a + b`.
    #[test]
    fn wide_string_concat_declaration_carries_return_noalias() {
        use axle_common::abi::symbol;

        let ctx = Context::create();
        let concat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![
                    str_literal(0),
                    str_literal(1),
                    str_literal(2),
                    str_literal(3),
                ],
            },
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(concat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.strings = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains(&format!("noalias ptr @{}", symbol::STRING_CONCAT_N)),
            "the variadic concat declaration must carry return `noalias`; IR was:\n{ir}"
        );
        module.verify().unwrap();
    }
}
