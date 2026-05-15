//! `"a" + "b"` / string interpolation lowering.
//!
//! Routes through [`AbiResolver`] so custom stdlibs can override the
//! concat symbol via `StdlibMetadata::internal_functions`. Folds
//! chains of `+` left-to-right — one runtime call per `+`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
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
    let mut acc = cg.lower_expr(&parts[0])?;
    for rest in &parts[1..] {
        let next = cg.lower_expr(rest)?;
        acc = emit_pair(cg, acc, next)?;
    }
    Ok(acc)
}

/// Declare (idempotent) + call the runtime's
/// `__axle_stdlib_text___string_concat(i8*, i8*) -> i8*`.
fn emit_pair<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ffi_name =
        AbiResolver::new(&cg.stdlib_meta).resolve_internal(InternalRole::StringConcat)?;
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
        .build(labels::LL_STR_CONCAT)?
        .ok_or_else(|| internal_err(msg::STRING_CONCAT_RUNTIME_VOID))
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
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
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(concat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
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
}
