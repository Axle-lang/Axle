//! Runtime-effect expressions and statements that don't warrant
//! their own themed module: refcount fiddling, `free`, and the
//! `super(...)` dispatch inside a derived-class constructor.
//!
//! Audit v5 Phase F split the old 620-line `misc.rs` into themed
//! files (`strings`, `match_expr`, `exceptions`, `synchronized`,
//! `pending`). What remains here is the small residue of ptr-shaped
//! runtime ops plus `super_call`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::HirCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::HirExpr;
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

/// `RefcountInc(e)` — emit `axle_refcount_increment(ptr)` then
/// return the pointer unchanged.
pub(super) fn refcount_inc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_INCREMENT);
    let ptr = val.into_pointer_value();
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_INC)?;
    Ok(val)
}

/// `RefcountDec(e)` — emit `axle_refcount_decrement(ptr)` then
/// return the pointer unchanged. The runtime decrements the strong
/// count; drop insertion (destructor run on reaching zero) is a
/// follow-up.
pub(super) fn refcount_dec<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_DECREMENT);
    let i32_ty = cg.context.i32_type().as_basic_type_enum();
    let ptr = val.into_pointer_value();
    RuntimeCall::new(cg, &sym, RuntimeReturn::Basic(i32_ty))
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_DEC)?;
    Ok(val)
}

/// `free(expr)` — emit the libc `free(ptr)` FFI call. Sema is
/// responsible for rejecting non-pointer operands.
pub(super) fn free_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(CodegenError::Internal {
                message: format!(
                    "free operand is not a pointer — got {:?}; sema should have rejected this",
                    other.get_type()
                ),
            });
        }
    };
    RuntimeCall::new(cg, fn_name::FREE, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}

/// `super(args)` inside a derived-class constructor. Resolves the
/// base class via `cg.class_bases[cg.current_class]`, then calls
/// `Base::__ctor(self, args…)`. Audit V4 §18 Phase H.5.
pub(super) fn super_call<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    let Some(class_id) = cg.current_class else {
        return Err(CodegenError::Unsupported {
            feature: "super(...) outside of a class method (no enclosing class)".into(),
        });
    };
    let Some(&Some(base_id)) = cg.class_bases.get(&class_id) else {
        return Err(CodegenError::Unsupported {
            feature: "super(...) in a class with no base".into(),
        });
    };
    let Some(&ctor_idx) = cg.constructors.get(&base_id) else {
        return Err(CodegenError::Unsupported {
            feature: format!(
                "super(...): base class TypeId({}) has no constructor",
                base_id
            ),
        });
    };
    let base_ctor = cg.functions[ctor_idx];

    // Resolve `self` — the first param of the enclosing function.
    let self_param_id = cg.current_this.ok_or_else(|| CodegenError::Internal {
        message: "super(...) called outside a method/ctor — current_this missing".into(),
    })?;
    let self_ptr =
        cg.params
            .get(&self_param_id)
            .copied()
            .ok_or_else(|| CodegenError::Internal {
                message: format!("super(...): self ParamId({}) not bound", self_param_id),
            })?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let self_val = cg
        .builder
        .build_load(ptr_ty, self_ptr, labels::LL_SUPER_SELF)?;

    // Lower the caller-supplied args and prepend `self`.
    let mut lowered: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(args.len() + 1);
    lowered.push(self_val.into());
    for a in args {
        lowered.push(cg.lower_expr(a)?.into());
    }
    cg.builder
        .build_call(base_ctor, &lowered, labels::LL_SUPER_CTOR)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_common::Span;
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
        };
        let mut hir = HirProgram::new();
        hir.strings = vec!["a".into(), "b".into()];
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        let expected = stdlib_symbol::mangle(mod_path::IO, fn_name::STRING_CONCAT_INTERNAL);
        assert!(
            module.get_function(&expected).is_some(),
            "string_concat lowering must declare `{}`",
            expected
        );
        module.verify().unwrap();
    }
}
