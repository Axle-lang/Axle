//! Aggregate literal lowering — `TupleInit`, `ArrayInit`,
//! `ArrayRepeat`, plus the `This` / `ScopedPath` placeholders.
//!
//! Tuples and `[a, b, c]` arrays alloca in the entry block, populate
//! their slots via GEPs, then load as a basic value. `T[count]` /
//! `T[count](value)` constructors instead heap-allocate via
//! `build_array_malloc` and keep the buffer pointer as the SSA result,
//! so multi-megabyte arrays never round-trip through a register.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType, HirTypeDef, TypeId};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

pub(super) fn tuple_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(tuple_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_TUPLE_ALLOCA)?;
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
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(array_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_ARRAY_ALLOCA)?;

    let arr_ty = llvm_ty.into_array_type();
    let elem_hir = array_element_hir(array_ty);
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v_raw = cg.lower_expr(e)?;
        let v = match elem_hir {
            Some(et) => super::array_storage::widen_to_storage(cg, v_raw, et)?,
            None => v_raw,
        };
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
        cg.builder.build_store(gep, v)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}

/// Pull the HIR element type out of an `Array` so callers can ask
/// the storage helpers whether it needs widening. Non-array types
/// (the caller hit `array_init` through an unusual path) return
/// `None` and the caller stores the value as-is.
fn array_element_hir(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { elem, .. } => Some(elem),
        _ => None,
    }
}

/// `T[count]` / `T[count](value)` lowering. The parser normalised the
/// surface form so we always have a concrete `value` expression
/// alongside the count. The result is `HeapOwned<T>` so large arrays
/// (`boolean[2_000_000]`) live on the heap rather than burning the
/// caller's stack frame; sema already enforced the count is a
/// non-negative integer literal, so the runtime just has to malloc,
/// fill, and hand back the heap pointer.
pub(super) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_storage_ty = cg.type_mapper.array_elem_storage_type(&value.ty)?;
    let count_v = cg.lower_expr(count)?.into_int_value();
    let buffer = cg
        .builder
        .build_array_malloc(elem_storage_ty, count_v, labels::LL_MALLOC_ARR)?;
    fill_heap_buffer(cg, buffer, elem_storage_ty, count_v, value)?;
    Ok(buffer.into())
}

/// Walk a freshly-malloc'd `count`-element heap buffer and store
/// `value` into every slot. The fast path emits a single
/// `llvm.memset.p0.i*` intrinsic when `value` is a byte-replicable
/// constant — covers `i32[N] = i32[N]` (zeros), `boolean[N] = boolean[N]`
/// (false bytes), `boolean[N](true)` (0x01 bytes), pointer arrays
/// initialised to `null`, etc. LLVM's backend lowers `memset` to
/// `rep stosb` / SIMD stores, which is orders of magnitude faster
/// than an open-coded element loop at -O0 and what the
/// `loop-idiom-recognize` pass would do at -O3 anyway.
///
/// The fallback path (non-replicable fill values, e.g.
/// `i32[N](read_random())`) keeps the original loop emission. The
/// loop counter takes its width from `count` so a 64-bit count
/// drives a 64-bit induction variable.
pub(super) fn fill_heap_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v_raw = cg.lower_expr(value)?;
    let v = super::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    if let Some(byte) = byte_replicable_fill_byte(cg, v) {
        return emit_memset_fill(cg, buffer, elem_ty, count, byte);
    }
    emit_loop_fill(cg, buffer, elem_ty, count, v)
}

/// Lower the fast path — a single `llvm.memset` intrinsic call that
/// stamps `byte` across `count * sizeof(elem_ty)` bytes starting at
/// `buffer`. Returns the same shape as the loop fallback: the
/// builder is positioned at a fresh continuation block once the
/// fill is done, so the caller can keep emitting downstream IR
/// against `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    byte: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let elem_size = elem_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    // `elem_ty.size_of()` returns an `i64` constant. Bring `count`
    // up to that width so `build_int_mul` doesn't trip on
    // mismatched widths. `build_int_z_extend_or_bit_cast` is the
    // no-op when the widths already match.
    let count_i64 = cg.builder.build_int_z_extend_or_bit_cast(
        count,
        elem_size.get_type(),
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let total_bytes = cg
        .builder
        .build_int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    // `build_memset(dest, align, val, size)` lowers to
    // `@llvm.memset.p0.iN(ptr, i8 val, iN size, i1 isvolatile)`.
    // Alignment 1 is conservative; LLVM widens the access to the
    // natural alignment when it can prove `buffer` was malloc'd.
    cg.builder.build_memset(buffer, 1, byte, total_bytes)?;
    Ok(())
}

/// Fallback: open-coded fill loop for values that aren't a single
/// byte pattern (e.g. an `i32` literal whose top bytes differ from
/// its low byte). Same shape as the original implementation.
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let counter_ty = count.get_type();
    let zero = counter_ty.const_int(0, false);
    let one = counter_ty.const_int(1, false);

    let function = cg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_NO_INSERT_BLOCK))?
        .get_parent()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_DETACHED_BLOCK))?;
    let cond_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_COND);
    let body_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_BODY);
    let exit_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_EXIT);

    let counter = cg.build_entry_alloca(counter_ty.into(), labels::LL_ARR_FILL_I)?;
    cg.builder.build_store(counter, zero)?;
    cg.builder.build_unconditional_branch(cond_bb)?;

    cg.builder.position_at_end(cond_bb);
    let cur = cg
        .builder
        .build_load(counter_ty, counter, labels::LL_ARR_FILL_CUR)?
        .into_int_value();
    let cmp =
        cg.builder
            .build_int_compare(IntPredicate::ULT, cur, count, labels::LL_ARR_FILL_CMP)?;
    cg.builder.build_conditional_branch(cmp, body_bb, exit_bb)?;

    cg.builder.position_at_end(body_bb);
    let gep = unsafe {
        cg.builder
            .build_in_bounds_gep(elem_ty, buffer, &[cur], labels::LL_ARR_FILL_GEP)?
    };
    cg.builder.build_store(gep, v)?;
    let next = cg
        .builder
        .build_int_add(cur, one, labels::LL_ARR_FILL_NEXT)?;
    cg.builder.build_store(counter, next)?;
    cg.builder.build_unconditional_branch(cond_bb)?;

    cg.builder.position_at_end(exit_bb);
    Ok(())
}

/// If `value` is a constant integer / pointer whose bit pattern is
/// the same byte repeated across its full width, return that byte
/// as an `i8` constant ready for `build_memset`. Returns `None` for
/// non-constants, floats, or constants whose bytes differ.
///
/// Exhaustive test cases: all-zeros (any width), all-ones (i8 0xFF,
/// i32 0xFFFFFFFF, …), `i8 0x42`. Excluded: `i32 0x12345678`
/// (bytes differ), float zero (we don't bit-cast through float
/// representation here — `build_memset` requires an i8 argument
/// and the fast path falls back to the loop, which is harmless).
fn byte_replicable_fill_byte<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Option<inkwell::values::IntValue<'ctx>> {
    let int_val = match value {
        BasicValueEnum::IntValue(iv) => iv,
        BasicValueEnum::PointerValue(pv) if pv.is_null() => {
            return Some(cg.context.i8_type().const_zero());
        }
        _ => return None,
    };
    if !int_val.is_const() {
        return None;
    }
    let raw = int_val.get_zero_extended_constant()?;
    let width = int_val.get_type().get_bit_width();
    if width == 0 || width > 64 {
        return None;
    }
    let lowest_byte = raw & 0xFF;
    let bytes = (width / 8).max(1);
    // Reconstruct the value from the lowest byte tiled `bytes`
    // times — if that matches `raw` (masked to `width` bits), the
    // bit pattern is byte-replicable.
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= lowest_byte << (i * 8);
    }
    let mask: u64 = if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(cg.context.i8_type().const_int(lowest_byte, false))
    } else {
        None
    }
}

/// `this` — loads the implicit receiver pointer.
///
/// `convert_method` injects a compiler-generated `"self"` parameter
/// at position 0 of every method (invisible to the user who writes
/// `this`). `emit_body` records its `ParamId` in `cg.state.current_this`
/// so this function never needs to assume a fixed index.
pub(super) fn this_expr<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let self_id = cg.state.current_this.ok_or_else(|| {
        internal_err("`this` used outside a method (no self parameter in current function)")
    })?;
    // `self` is read-only in const methods (lives in
    // `direct_params`) but mutated in ctors (lives in `params`).
    // Both shapes resolve to the same `BasicValueEnum`: a direct
    // load when alloca'd, or the incoming SSA value verbatim.
    if let Some(value) = cg.state.direct_params.get(&self_id).copied() {
        return Ok(value);
    }
    let ptr = cg
        .state
        .params
        .get(&self_id)
        .copied()
        .ok_or_else(|| internal_err(msg::this_param_not_in_map(self_id)))?;
    let ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(ty, ptr, labels::LL_THIS_LOAD)
        .map_err(Into::into)
}

/// `ScopedPath { namespace, name }` — enum variant access.
///
/// The variant index comes from the enum definition registered on
/// `HirProgram.types` — look up `name` in the enum's `variants`
/// list and emit its position as an `i32`.
///
/// Associated constants on a non-enum (`SomeClass::CONST_NAME`)
/// are still future work; that path surfaces as an internal error
/// rather than silently returning zero.
pub(super) fn scoped_path<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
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
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, TypeId,
    };
    use inkwell::context::Context;

    /// Regression: `Color::Blue` on `enum Color { Red, Green, Blue }`
    /// must lower to the variant's index (2), not `i32 0`.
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
            kind: axle_hir::HirFunctionKind::Free,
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
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(body_expr)),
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
        hir.push_function(mk_fn("ok", ok));
        hir.push_function(mk_fn("fail", fail));
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(ir.contains("ret i32 0"), "Ok → index 0\n{}", ir);
        assert!(ir.contains("ret i32 1"), "Fail → index 1\n{}", ir);
    }

    /// `T[count]` with a byte-replicable fill (zero) lowers to a
    /// single `llvm.memset`, not an open-coded element loop. Big
    /// `boolean[N] = boolean[N]` style inits at -O0 used to pay
    /// `N` element stores; the intrinsic stays one instruction
    /// regardless of N.
    #[test]
    fn array_repeat_zero_init_uses_memset() {
        let count = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(500),
        );
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(false),
        );
        let repeat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::Bool)),
            HirExprKind::ArrayRepeat {
                value: Box::new(value),
                count: Box::new(count),
            },
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "mk".into(),
            params: vec![],
            return_type: HirType::HeapOwned(Box::new(HirType::Bool)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(repeat)),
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
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("llvm.memset"),
            "byte-replicable fill must lower to llvm.memset — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("arr.fill.body"),
            "memset path must skip the open-coded fill loop — IR was:\n{}",
            ir,
        );
    }
}
