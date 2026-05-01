//! Field / Index / StructInit / array-malloc lowering.
//!
//! Heap / stack / arena / shared allocation lives in
//! [`super::allocation`] — this file only handles direct struct
//! accesses and the `malloc<T>(count)` array helper.

use super::{HeapPtrSlot, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirFieldInit, HirType, TypeId};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, PointerValue};

/// `obj.field` — receiver must resolve to a value-or-pointer of a
/// user type. We GEP at the given field index on the struct layout
/// registered for `origin`, then load.
pub(super) fn field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: TypeId,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(origin.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(origin)))?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    let gep = cg
        .builder
        .build_struct_gep(st, recv_ptr, index, &labels::ll_field_gep(index))?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(llvm_ty, gep, labels::LL_FIELD_LOAD)
        .map_err(Into::into)
}

/// `arr[i]` — pick the GEP shape from `receiver.ty`.
///
/// Thin wrapper over [`compute_index_gep`] that loads the element.
/// Read and write paths share the same dispatcher.
pub(super) fn index<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let gep = compute_index_gep(cg, receiver, idx, labels::LL_ARR_TMP, labels::LL_INDEX_GEP)?;
    let storage_ty = cg.type_mapper.array_elem_storage_type(result_ty)?;
    let raw = cg
        .builder
        .build_load(storage_ty, gep, labels::LL_IDX_LOAD)?;
    super::array_storage::narrow_to_hir(cg, raw, result_ty)
}

/// Shared GEP computation for `arr[i]` — used by both the read
/// path ([`index`]) and the write path
/// ([`super::assignment::assign`] for `HirLValue::Index`).
///
/// Dispatches on the HIR receiver type:
///
/// * Receiver peels to `Array<T, N>` → GEP `[0, i]` on source
///   type `[N x T]`.
/// * Receiver is any other pointer wrapper (`HeapOwned<T>`,
///   `HeapShared<T>`, `Borrow<T>`, `Nullable<T>`, `ArenaRef<T>`)
///   → GEP `[i]` on source type `T`.
///
/// Read and write share this dispatcher so the write path can't
/// diverge and emit a mismatched `[0, i]` GEP on a pointer-to-
/// scalar.
pub(super) fn compute_index_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    tmp_label: &str,
    gep_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let idx_val = cg.lower_expr(idx)?.into_int_value();
    let ptr = receiver_base_ptr(cg, receiver, tmp_label)?;
    let gep = unsafe {
        if let Some(arr_hir) = peel_to_array(&receiver.ty) {
            let arr_llvm = cg.type_mapper.map(arr_hir)?;
            let zero = cg.const_i32_zero();
            cg.builder
                .build_in_bounds_gep(arr_llvm, ptr, &[zero, idx_val], gep_label)?
        } else {
            let elem_hir = peel_pointer_element(&receiver.ty)
                .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
            let elem_llvm = cg.type_mapper.array_elem_storage_type(elem_hir)?;
            cg.builder
                .build_in_bounds_gep(elem_llvm, ptr, &[idx_val], gep_label)?
        }
    };
    Ok(gep)
}

/// Obtain the LLVM pointer that addresses `receiver`'s backing
/// storage. For `HirExprKind::Local` / `Param` we read the alloca
/// directly from `cg.state.locals` / `cg.state.params` so writes through an
/// `arr[i] = ...` land on the original slot instead of a fresh
/// rvalue spill (which would silently discard the write).
///
/// For every other receiver shape we fall back to `lower_expr` +
/// pointer-or-spill, which is correct for reads and best-effort
/// for writes.
fn receiver_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use axle_hir::HirExprKind;
    match &receiver.kind {
        // Local of a heap-pointer type stores **the pointer** in its
        // alloca, not the buffer. GEPing into the alloca directly would
        // index into the stack-resident pointer slot. Load the pointer
        // first so the subsequent GEP walks the heap buffer instead.
        // A `LocalSlot::Direct` of pointer type already IS the buffer
        // pointer — no load to elide.
        HirExprKind::Local(id) => {
            let slot = *cg
                .state
                .locals
                .get(&id.0)
                .ok_or_else(|| internal_err(msg::local_not_bound("index receiver", id.0)))?;
            match slot {
                super::slot::LocalSlot::Alloca(alloca) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, alloca, HeapPtrSlot::Local(id.0))
                }
                super::slot::LocalSlot::Direct(v) => Ok(v.into_pointer_value()),
            }
        }
        HirExprKind::Param(id) => {
            let slot = *cg
                .state
                .params
                .get(&id.0)
                .ok_or_else(|| internal_err(msg::param_not_bound("index receiver", id.0)))?;
            match slot {
                super::slot::ParamSlot::Alloca(alloca) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, alloca, HeapPtrSlot::Param(id.0))
                }
                super::slot::ParamSlot::Direct(v) => Ok(v.into_pointer_value()),
            }
        }
        _ => {
            let recv_val = cg.lower_expr(receiver)?;
            match recv_val {
                BasicValueEnum::PointerValue(p) => Ok(p),
                BasicValueEnum::ArrayValue(_) => {
                    cg.entry_alloca_init(recv_val.get_type(), recv_val, tmp_label)
                }
                _ => Err(internal_err(msg::index_receiver_not_indexable(
                    &receiver.ty,
                ))),
            }
        }
    }
}

/// Resolve the heap-buffer pointer that the index path will GEP
/// into, with a per-block cache for `Local` / `Param` receivers.
///
/// For heap-pointer wrappers (`HeapOwned<T>`, `HeapShared<T>`,
/// `Borrow<T>`, `ArenaRef<T>`) the alloca at `slot` holds the
/// pointer to the heap buffer, not the buffer itself — GEPing into
/// the alloca directly would index into the stack-resident pointer
/// slot. This function emits the `load ptr, ptr %slot` once per
/// basic block (no aliased stores can reach the alloca without
/// going through `addr_of` or a call, both of which trip
/// [`ProgramCodegen::clear_local_load_cache`]), so subsequent reads
/// of `arr[i]`, `arr[j]`, … reuse a single SSA pointer.
///
/// Inline arrays and scalar receivers short-circuit at the type
/// check below: there's no load to elide, so they keep the alloca
/// pointer unchanged and skip the cache machinery entirely.
fn cached_heap_pointer_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver_ty: &HirType,
    slot: PointerValue<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if !is_heap_pointer_type(receiver_ty) {
        // Inline arrays / scalars: no load to elide, no cache entry
        // to maintain. Skip the cache machinery.
        return Ok(slot);
    }
    if let Some(cached) = cg.cached_heap_ptr(cache_key) {
        return Ok(cached);
    }
    let ptr_ty = cg.opaque_ptr_type();
    let loaded = cg
        .builder
        .build_load(ptr_ty, slot, labels::LL_HEAP_PTR_LOAD)?
        .into_pointer_value();
    cg.record_heap_ptr(cache_key, loaded);
    Ok(loaded)
}

/// `true` if reading the heap-buffer pointer behind a value of this
/// type requires a `load ptr, ptr %slot` (the alloca holds the
/// pointer, not the buffer). Lifted out of
/// [`cached_heap_pointer_payload`] so the type test stays in one
/// place — adding a future heap-pointer wrapper only edits this
/// match arm.
fn is_heap_pointer_type(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
    )
}

/// `obj?.field` — null-guarded field access. Lowering shape:
/// ```text
///    recv_ptr = lower(receiver)
///    is_null  = recv_ptr == null
///    slot     = alloca(NullableT)  // zero-initialised in entry
///    if is_null branch → safe.null  (leave slot at null)
///    else branch        → safe.load (GEP + load + store into slot)
///    merge branch        → load slot
/// ```
///
/// Requires the field's LLVM representation to be pointer-shaped —
/// `Nullable<T>` lowers to `opaque_ptr` per `HirTypeMapper::map`.
/// Returns `Unsupported` for a safe-read of a scalar field so the
/// user sees a clean diagnostic instead of a wrong-width load.
pub(super) fn safe_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: TypeId,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // The field stored in the struct has type `inner` where
    // `result_ty == Nullable(inner)` (or result_ty itself if inner
    // was already Nullable and sema preserved it).
    let inner_hir = match result_ty {
        HirType::Nullable(inner) => inner.as_ref(),
        other => other,
    };
    let inner_llvm = cg.type_mapper.map(inner_hir)?;
    if !inner_llvm.is_pointer_type() {
        return Err(crate::error::unsupported(msg::safe_field_non_pointer(
            inner_llvm,
        )));
    }

    let st = cg
        .type_mapper
        .user_type(origin.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(origin)))?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = match recv_val {
        BasicValueEnum::PointerValue(p) => p,
        _ => {
            return Err(internal_err(
                crate::error::msg::safe_field_receiver_not_pointer(recv_val.get_type()),
            ));
        }
    };

    let result_llvm = cg.type_mapper.map(result_ty)?;
    let slot = cg.build_entry_alloca(result_llvm, labels::LL_SAFE_SLOT)?;
    // Null-initialise the slot so the null branch is a no-op.
    cg.builder.build_store(slot, cg.zero_of(result_llvm))?;

    let function = cg.current_function()?;
    let null_bb = cg
        .context
        .append_basic_block(function, labels::LL_SAFE_NULL);
    let load_bb = cg
        .context
        .append_basic_block(function, labels::LL_SAFE_LOAD);
    let merge_bb = cg
        .context
        .append_basic_block(function, labels::LL_SAFE_MERGE);

    let is_null = cg.builder.build_is_null(recv_ptr, labels::LL_SAFE_ISNULL)?;
    cg.builder
        .build_conditional_branch(is_null, null_bb, load_bb)?;

    // Null branch — slot stays at its zero/null init; fall through.
    cg.builder.position_at_end(null_bb);
    cg.builder.build_unconditional_branch(merge_bb)?;

    // Load branch — GEP into the struct layout, load the field with
    // its *inner* LLVM type, and store it into the slot. The slot is
    // pointer-shaped (Nullable<T> == ptr); the field is also
    // pointer-shaped (checked above), so they share a layout.
    cg.builder.position_at_end(load_bb);
    let gep = cg
        .builder
        .build_struct_gep(st, recv_ptr, index, &labels::ll_field_gep(index))?;
    let loaded = cg
        .builder
        .build_load(inner_llvm, gep, labels::LL_FIELD_LOAD)?;
    cg.builder.build_store(slot, loaded)?;
    cg.builder.build_unconditional_branch(merge_bb)?;

    // Merge — reload the slot as the Nullable result.
    cg.builder.position_at_end(merge_bb);
    cg.builder
        .build_load(result_llvm, slot, labels::LL_SAFE_VAL)
        .map_err(Into::into)
}

/// Peel through pointer/borrow wrappers and return the innermost
/// `HirType::Array {...}` when present. Indexing a pointer-to-array
/// needs a `[0, i]` GEP on the array source; indexing a pointer-to-
/// element-T (what `malloc<T>(count)` returns) needs `[i]` on T.
fn peel_to_array(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { .. } => Some(ty),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => peel_to_array(inner),
        HirType::ArenaRef(inner, _) => peel_to_array(inner),
        _ => None,
    }
}

/// Strip one pointer wrapper and return the element type, for the
/// non-array branch of [`compute_index_gep`]. `malloc<T>(count)`
/// returns `HeapOwned<T>`, `shared<T>`-borrow combinations etc. —
/// the element to GEP at `[i]` is the immediate inner type.
fn peel_pointer_element(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => Some(inner.as_ref()),
        HirType::ArenaRef(inner, _) => Some(inner.as_ref()),
        _ => None,
    }
}

/// `StructName { field: value, ... }` — allocate, populate in
/// declared order, load the resulting struct value.
pub(super) fn struct_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    fields: &[HirFieldInit],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(ty.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(ty)))?;
    let alloca = cg.build_entry_alloca(st.as_basic_type_enum(), labels::LL_STRUCT_INIT)?;
    for f in fields {
        let v = cg.lower_expr(&f.value)?;
        let gep = cg.builder.build_struct_gep(
            st,
            alloca,
            f.index,
            &labels::ll_struct_init_gep(f.index),
        )?;
        cg.builder.build_store(gep, v)?;
    }
    cg.builder
        .build_load(st.as_basic_type_enum(), alloca, labels::LL_STRUCT_LOAD)
        .map_err(Into::into)
}

/// `malloc<T>(count)` — array allocation on the heap via LLVM's
/// `@malloc(sizeof(T) * count)` lowering. Must use
/// `build_array_malloc` (not `build_array_alloca`, which would
/// place the buffer in the current stack frame and guarantee a
/// use-after-free once the caller returned). Routes through the
/// same `@malloc` declaration the single-element `HeapAlloc` path
/// uses, so the
/// buffer survives the function that asked for it.
pub(super) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_v = cg.lower_expr(count)?.into_int_value();
    let elem_ty = cg.type_mapper.array_elem_storage_type(elem)?;
    cg.builder
        .build_array_malloc(elem_ty, count_v, labels::LL_MALLOC_ARR)
        .map(|p| p.into())
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirField, HirFieldInit, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, TypeId,
    };
    use inkwell::context::Context;

    fn int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn struct_init_and_field_access_compile() {
        // Point { x: i32, y: i32 }; fn f() : i32 {
        //   return StructInit(Point { x:1, y:2 }).x;
        // }
        let point_id = TypeId::new(0);
        let mut hir = HirProgram::new();
        hir.types.push((
            point_id,
            HirTypeDef::Struct {
                name: "Point".into(),
                fields: vec![
                    HirField {
                        name: "x".into(),
                        ty: HirType::I32,
                        span: Span::dummy(),
                    },
                    HirField {
                        name: "y".into(),
                        ty: HirType::I32,
                        span: Span::dummy(),
                    },
                ],
                implements: vec![],
            },
        ));
        let init = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(point_id),
            HirExprKind::StructInit(axle_hir::HirStructInit {
                ty: point_id,
                fields: vec![
                    HirFieldInit {
                        index: 0,
                        value: int(1),
                        span: Span::dummy(),
                    },
                    HirFieldInit {
                        index: 1,
                        value: int(2),
                        span: Span::dummy(),
                    },
                ],
            }),
        );
        let field_x = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Field(axle_hir::HirFieldExpr {
                receiver: Box::new(init),
                index: 0,
                origin: point_id,
            }),
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(field_x)),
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
        hir.push_function(f);
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    /// `new ClassWithCtor()` must invoke `ClassWithCtor::__ctor(ptr)`
    /// after zero-init. Builds a tiny class with a constructor body,
    /// calls `new Box(7)` from a function, and asserts the emitted
    /// IR contains a call to `Box::__ctor`.
    #[test]
    fn heap_alloc_invokes_registered_constructor() {
        use axle_hir::{naming, HirParameter};

        let box_id = TypeId::new(0);
        let mut hir = HirProgram::new();

        // Type def — `class Box { value : i32 }`.
        hir.types.push((
            box_id,
            HirTypeDef::Class {
                name: "Box".into(),
                is_abstract: false,
                base: None,
                interfaces: vec![],
                fields: vec![HirField {
                    name: "value".into(),
                    ty: HirType::I32,
                    span: Span::dummy(),
                }],
                methods: vec![],
            },
        ));

        // Ctor `Box::__ctor(self : ptr<Box>, v : i32) { }`.
        let ctor = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "Box::__ctor".into(),
            params: vec![
                HirParameter {
                    id: axle_hir::ParamId::new(0),
                    name: naming::SELF_PARAM_NAME.into(),
                    ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
                    ownership: axle_common::OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    noalias: false,
                },
                HirParameter {
                    id: axle_hir::ParamId::new(1),
                    name: "v".into(),
                    ty: HirType::I32,
                    ownership: axle_common::OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    noalias: false,
                },
            ],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        hir.push_function(ctor);

        // Caller `fn make() { new Box(7); }`.
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(box_id))),
            HirExprKind::HeapAlloc(axle_hir::HirAllocation {
                ty: box_id,
                args: vec![int(7)],
            }),
        );
        let make = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "make".into(),
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(alloc), Span::dummy())],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        hir.push_function(make);

        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("call") && ir.contains("Box::__ctor"),
            "heap_alloc must emit a call to Box::__ctor — IR was:\n{}",
            ir,
        );
    }

    /// Regression: `malloc<T>(count)` must lower to `@malloc`, not
    /// `alloca` — a stack alloca returned across function boundaries
    /// would be a use-after-free.
    #[test]
    fn malloc_array_lowers_to_heap_not_stack() {
        let malloc_arr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::MallocArray(axle_hir::HirMallocArray {
                elem: HirType::I32,
                count: Box::new(int(16)),
            }),
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "mk".into(),
            params: vec![],
            return_type: HirType::HeapOwned(Box::new(HirType::I32)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(malloc_arr)),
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
            ir.contains("@malloc"),
            "malloc<T>(count) must call @malloc — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("alloca"),
            "malloc<T>(count) must not stack-alloca — IR was:\n{}",
            ir,
        );
    }

    /// Regression: indexing an `Array<T, N>` must emit a two-index
    /// GEP `[0, i]` on the array type as the source, not `[0, i]`
    /// on a scalar — a try-shape-else-try-other-shape path would
    /// be type-unsafe.
    #[test]
    fn index_array_uses_two_index_gep() {
        use axle_hir::{ArraySize, HirIndexExpr};
        let arr_ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        };
        let arr_init = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_ty.clone(),
            HirExprKind::ArrayInit(vec![int(10), int(20), int(30), int(40)]),
        );
        let ix = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(arr_init),
                idx: Box::new(int(2)),
            }),
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "g".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(ix)), Span::dummy())],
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
        // The two-index GEP must appear against a `[N x T]` source.
        assert!(
            ir.contains("getelementptr inbounds [4 x i32]"),
            "Array index must GEP through the [N x T] source type — IR was:\n{}",
            ir,
        );
    }

    /// Two indexes into the same heap-pointer-typed local in the
    /// same block must share a single `heap.ptr.load` — the per-block
    /// cache collapses the second reload. Regression guard: a naive
    /// implementation re-emits `load ptr, ptr %slot` per access,
    /// which is what we measure here.
    #[test]
    fn heap_ptr_load_is_cached_within_block() {
        use axle_hir::{HirIndexExpr, LocalId};

        // fn sum2() : i32 {
        //     let arr : owned<i32> = malloc<i32>(2);
        //     return arr[0] + arr[1];
        // }
        // `malloc<T>` returns `HeapOwned<T>` — heap-pointer wrapper,
        // so each access goes through `heap_pointer_payload`.
        let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
        let arr_local = LocalId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_ty.clone(),
            HirExprKind::MallocArray(axle_hir::HirMallocArray {
                elem: HirType::I32,
                count: Box::new(int(2)),
            }),
        );
        let read = |i: i64| -> HirExpr {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Index(HirIndexExpr {
                    receiver: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        Span::dummy(),
                        arr_ty.clone(),
                        HirExprKind::Local(arr_local),
                    )),
                    idx: Box::new(int(i)),
                }),
            )
        };
        let sum = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                op: axle_hir::ArithOp::Add,
                lhs: Box::new(read(0)),
                rhs: Box::new(read(1)),
            }),
        );
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local: arr_local,
                    name: "arr".into(),
                    ty: arr_ty.clone(),
                    init: Some(alloc),
                    mutability: axle_common::Mutability::Mutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy()),
        ];
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "sum2".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(stmts, Span::dummy()),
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
        // Count actual load *instructions*, not SSA-name references —
        // `%heap.ptr.load = load …` (definition) vs `…, ptr %heap.ptr.load`
        // (use site). The cache wins when there's at most one definition.
        let load_defs = ir
            .lines()
            .filter(|l| l.contains("%heap.ptr.load") && l.contains("= load"))
            .count();
        assert!(
            load_defs <= 1,
            "two indexes into the same local in one block should collapse to a single heap.ptr.load definition (got {load_defs}) — IR was:\n{}",
            ir,
        );
    }
}
