//! Aggregate literal lowering — `TupleInit`, `ArrayInit`, plus
//! the `This` / `ScopedPath` placeholders.
//!
//! Tuples and arrays are alloca'd in the entry path, populated
//! field-by-field via GEPs, then loaded as a basic value.

use super::HirCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType, HirTypeDef, TypeId};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;


pub(super) fn tuple_init<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(tuple_ty)?;
    let alloca = cg.builder.build_alloca(llvm_ty, labels::LL_TUPLE_ALLOCA)?;
    let struct_ty = llvm_ty.into_struct_type();
    for (i, e) in elements.iter().enumerate() {
        let v = cg.lower_expr(e)?;
        let gep =
            cg.builder
                .build_struct_gep(struct_ty, alloca, i as u32, &labels::ll_tuple_field(i))?;
        cg.builder.build_store(gep, v)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_TUPLE_LOAD)
        .map_err(Into::into)
}

pub(super) fn array_init<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(array_ty)?;
    let alloca = cg.builder.build_alloca(llvm_ty, labels::LL_ARRAY_ALLOCA)?;

    // Determine the element type and index it with GEP.
    let arr_ty = llvm_ty.into_array_type();
    let elem_ty = arr_ty.get_element_type();
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v = cg.lower_expr(e)?;
        let idx0 = i32_ty.const_int(0, false);
        let idx_i = i32_ty.const_int(i as u64, false);
        let gep = unsafe {
            cg.builder.build_in_bounds_gep(
                arr_ty.as_basic_type_enum(),
                alloca,
                &[idx0, idx_i],
                &labels::ll_array_elem(i),
            )?
        };
        // Store element; suppress the unused-elem warning by using it.
        let _ = elem_ty;
        cg.builder.build_store(gep, v)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}

/// `this` — loads the implicit receiver pointer.
///
/// `convert_method` injects a compiler-generated `"self"` parameter
/// at position 0 of every method (invisible to the user who writes
/// `this`). `emit_body` records its `ParamId` in `cg.current_this`
/// so this function never needs to assume a fixed index (audit §7.5).
pub(super) fn this_expr<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let self_id = cg.current_this.ok_or_else(|| {
        internal_err("`this` used outside a method (no self parameter in current function)")
    })?;
    let ptr = cg
        .params
        .get(&self_id)
        .copied()
        .ok_or_else(|| internal_err(format!("`this` param id {} not found in params map", self_id)))?;
    let ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(ty, ptr, labels::LL_THIS_LOAD)
        .map_err(Into::into)
}

/// `ScopedPath { namespace, name }` — enum variant access.
///
/// Audit E1 / BUG-CG-01: the old MVP lowered *every* scoped path to
/// `i32 0`, so `match Color::Red` always selected the first arm. The
/// variant index now comes from the enum definition registered on
/// `HirProgram.types` — we look up `name` in the enum's `variants`
/// list and emit its position as an `i32`.
///
/// Associated constants on a non-enum (`SomeClass::CONST_NAME`) are
/// still future work; that path surfaces as an internal error rather
/// than silently returning zero.
pub(super) fn scoped_path<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    namespace: TypeId,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let def = cg
        .hir
        .types
        .iter()
        .find(|(id, _)| *id == namespace)
        .map(|(_, d)| d);
    let variants = match def {
        Some(HirTypeDef::Enum { variants, .. }) => variants,
        _ => return Err(internal_err(msg::scoped_path_not_enum(namespace))),
    };
    let idx = variants
        .iter()
        .position(|v| v.name == name)
        .ok_or_else(|| internal_err(msg::scoped_path_unknown_variant(name, namespace)))?
        as u64;
    Ok(cg.context.i32_type().const_int(idx, false).into())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, TypeId,
    };
    use inkwell::context::Context;

    /// Audit E1 / BUG-CG-01 regression: `Color::Blue` on
    /// `enum Color { Red, Green, Blue }` must lower to `i32 1`, not
    /// `i32 0`. The old MVP lowered every scoped path to zero, so
    /// every `match` arm after the first was dead.
    #[test]
    fn scoped_path_lowers_to_variant_index() {
        let color_id = TypeId::new(0);
        let mut hir = HirProgram::new();
        hir.types.push((
            color_id,
            HirTypeDef::Enum {
                name: "Color".into(),
                variants: vec![
                    HirEnumVariant {
                        name: "Red".into(),
                        fields: vec![],
                        span: Span::dummy(),
                    },
                    HirEnumVariant {
                        name: "Green".into(),
                        fields: vec![],
                        span: Span::dummy(),
                    },
                    HirEnumVariant {
                        name: "Blue".into(),
                        fields: vec![],
                        span: Span::dummy(),
                    },
                ],
            },
        ));
        // `fn pick() : i32 { return Color::Blue; }` — Blue is at
        // index 2 so the returned i32 must be 2.
        let sp = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(color_id),
            HirExprKind::ScopedPath {
                namespace: color_id,
                name: "Blue".into(),
            },
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "pick".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(sp)), Span::dummy())],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("ret i32 2"),
            "Color::Blue at index 2 must lower to `ret i32 2`; IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("ret i32 0"),
            "Regression guard: Color::Blue must not fall back to `ret i32 0`; IR was:\n{}",
            ir,
        );
    }

    /// Different variants must produce different indices.
    #[test]
    fn scoped_path_variants_have_distinct_indices() {
        let status_id = TypeId::new(0);
        let mut hir = HirProgram::new();
        hir.types.push((
            status_id,
            HirTypeDef::Enum {
                name: "Status".into(),
                variants: vec![
                    HirEnumVariant {
                        name: "Ok".into(),
                        fields: vec![],
                        span: Span::dummy(),
                    },
                    HirEnumVariant {
                        name: "Fail".into(),
                        fields: vec![],
                        span: Span::dummy(),
                    },
                ],
            },
        ));
        let ok = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(status_id),
            HirExprKind::ScopedPath {
                namespace: status_id,
                name: "Ok".into(),
            },
        );
        let fail = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(status_id),
            HirExprKind::ScopedPath {
                namespace: status_id,
                name: "Fail".into(),
            },
        );
        let mk_fn = |name: &str, body_expr: HirExpr| HirFunction {
            id: FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(body_expr)), Span::dummy())],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        hir.push_function(mk_fn("ok", ok));
        hir.push_function(mk_fn("fail", fail));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(ir.contains("ret i32 0"), "Ok → index 0\n{}", ir);
        assert!(ir.contains("ret i32 1"), "Fail → index 1\n{}", ir);
    }
}
