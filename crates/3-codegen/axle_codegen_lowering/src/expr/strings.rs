//! `"a" + "b"` / string interpolation lowering.
//!
//! A flat `StringConcat` of [`STRING_CONCAT_VARIADIC_MIN_PARTS`] or more parts
//! (a `+` chain or an interpolation) is emitted as a single variadic
//! `axle_string_concat_n(parts, count)`: one allocation, each part copied once
//! (O(N)). A 2-part concat (`a + b`) keeps the binary path, which routes through
//! [`AbiResolver`] so a custom stdlib can override the concat symbol via
//! `StdlibMetadata::internal_functions`.
//!
//! The parts vec is the fact sema stamped: codegen reads its length and never
//! walks the HIR for a concat shape. Sema's lowering flattens a `+` chain into
//! one node and merges adjacent constants, so a `a + b + c` chain and an
//! interpolation arrive in the same shape and both take the variadic path.

use axle_common::abi::symbol;
use axle_common::limits::STRING_CONCAT_VARIADIC_MIN_PARTS;
use axle_common::IntBits;

use axle_hir::expr::HirExpr;
use axle_hir_exports::InternalRole;

use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::calls::ShapedReturn;
use axle_codegen_llvm_kernel::ir::{ElemGep, Value};
use axle_codegen_llvm_kernel::types;

use super::runtime_call::RuntimeCall;
use super::ProgramCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// Lowers a `StringConcat` to its owned result string.
pub(crate) fn string_concat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    parts: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // A join of fewer than two parts would return its operand, aliasing a
    // buffer another name releases; sema builds every concatenation with two
    // parts or more, so anything shorter is a broken contract, not a case.
    if parts.len() < 2 {
        return Err(internal_err(msg::STRING_CONCAT_TOO_FEW_PARTS));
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

/// The O(N) join: a `[count x ptr]` parts array in the entry block, each part
/// lowered into its slot, then `(base, count)` handed to `axle_string_concat_n`.
/// The runtime copies the parts and consumes none, so their owned temporaries
/// are still freed by the existing `ffi_string_ownership` drops; the result is
/// owned like the binary concat's, released through `axle_string_free`.
fn concat_variadic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    parts: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let arr_ty = types::array_type_of(ptr_ty, parts.len() as u64)?;
    let arr_alloca = cg.entry_slot(arr_ty.into(), labels::LL_STR_CONCAT_N_PARTS)?;

    let i32_ty = cg.types().int(IntBits::B32);
    for (i, part) in parts.iter().enumerate() {
        let value = cg.lower_expr(part)?;
        let idx_i = cg.ir().const_exact(i32_ty, i as i128)?;
        // `i` runs below the `[parts.len() x ptr]` alloca's length; the kernel
        // checks that claim.
        let inside = InBounds::from_const_bound(idx_i, parts.len() as u64)
            .ok_or_else(|| internal_err(msg::literal_slot_not_in_its_own_buffer(i, parts.len())))?;
        let slot = cg.ir().element_addr(
            ElemGep::Inline(arr_ty),
            arr_alloca.ptr(),
            idx_i,
            IndexProof::Bounded(inside),
            &labels::ll_str_concat_part(i),
        )?;
        cg.ir().store_at(slot, value)?;
    }

    let count = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B64), parts.len() as i128)?;
    RuntimeCall::new(cg, symbol::STRING_CONCAT_N)
        .arg(arr_alloca.ptr())
        .arg(count)
        .build_basic(labels::LL_STR_CONCAT_N_CALL)
}

/// Declares (idempotently) and calls the stdlib's
/// `__axle_stdlib_text___string_concat(ptr, ptr) -> ptr`.
fn lower_pair<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: Value<'ctx>,
    b: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let ffi_name =
        AbiResolver::new(&cg.stdlib_meta).resolve_internal(InternalRole::StringConcat)?;
    RuntimeCall::shaped(cg, &ffi_name, ShapedReturn::Handle)
        .arg(a)
        .arg(b)
        .build_basic(labels::LL_STR_CONCAT)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol, symbol};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, StringId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::expr::compile_hir_to_module;

    fn str_literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(id)),
        )
    }

    #[test]
    fn string_concat_declares_runtime_ffi_symbol() {
        let ctx = Context::new();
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
            module.function(&expected).is_some(),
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
        let ctx = Context::new();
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
            module.function(symbol::STRING_CONCAT_N).is_some(),
            "a wide flat StringConcat must declare `{}`",
            symbol::STRING_CONCAT_N
        );
        let binary = stdlib_symbol::mangle(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL);
        assert!(
            module.function(&binary).is_none(),
            "the variadic path must not fall back to the binary `{}`",
            binary
        );
        module.verify().unwrap();
    }

    /// The variadic `axle_string_concat_n` allocator must earn the same
    /// producer attributes as its binary sibling `__stringConcat`: its
    /// declaration carries a return-position `noalias` (a fresh, distinct
    /// buffer per call). Checkable in the printed IR on the `declare` line.
    /// Without that row a wide interpolation is pessimised harder than a
    /// 2-part `a + b`, and nothing in the program's answers says so.
    #[test]
    fn wide_string_concat_declaration_carries_return_noalias() {
        let ctx = Context::new();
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
        let ir = module.ir_text();
        assert!(
            ir.contains(&format!("noalias ptr @{}", symbol::STRING_CONCAT_N)),
            "the variadic concat declaration must carry return `noalias`; IR was:\n{ir}"
        );
        module.verify().unwrap();
    }
}
