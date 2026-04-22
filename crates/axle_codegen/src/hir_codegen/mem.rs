//! Field / Index / StructInit / alloc lowering (audit V3 Phase 8).
//!
//! Each allocation strategy emits a distinct LLVM pattern:
//!
//! - `heap_alloc`   → `build_malloc(T)` (LLVM malloc intrinsic) + zero-init
//! - `stack_alloc`  → `build_alloca(T)` + zero-init (stack storage)
//! - `arena_alloc`  → `axle_arena_allocate(sizeof(T))` call + zero-init
//! - `shared_alloc` → `axle_shared_alloc(sizeof(T))` call + zero-init
//!
//! All four strategies invoke `T::__ctor(ptr, args…)` if the type has a
//! registered constructor. Helpers `get_struct_type`, `runtime_alloc`, and
//! `invoke_ctor` are private and shared across the four paths.

use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, HirFieldInit, HirType, TypeId};
use inkwell::types::{BasicType, StructType};
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::AddressSpace;


/// `obj.field` — receiver must resolve to a value-or-pointer of a
/// user type. We GEP at the given field index on the struct layout
/// registered for `origin`, then load.
pub(super) fn field<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: TypeId,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(origin.0)
        .ok_or_else(|| CodegenError::Internal {
            message: format!("struct layout for TypeId({}) missing", origin.0),
        })?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    let gep =
        cg.builder
            .build_struct_gep(st, recv_ptr, index, &labels::ll_field_gep(index))?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(llvm_ty, gep, labels::LL_FIELD_LOAD)
        .map_err(Into::into)
}

/// `arr[i]` — peel pointer if the receiver is heap-owned, then GEP.
pub(super) fn index<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let recv_val = cg.lower_expr(receiver)?;
    let idx_val = cg.lower_expr(idx)?.into_int_value();
    let ptr: PointerValue<'ctx> = match recv_val {
        BasicValueEnum::PointerValue(p) => p,
        BasicValueEnum::ArrayValue(_) => {
            // Spill to memory to index.
            let ty = recv_val.get_type();
            let tmp = cg.builder.build_alloca(ty, labels::LL_ARR_TMP)?;
            cg.builder.build_store(tmp, recv_val)?;
            tmp
        }
        _ => {
            return Err(CodegenError::Internal {
                message: "Index receiver is not an array or pointer".into(),
            })
        }
    };
    let elem_ty = cg.type_mapper.map(result_ty)?;
    // For arrays we need a [0, i] GEP; for heap-owned element pointers a [i] GEP.
    let gep = unsafe {
        let zero = cg.context.i32_type().const_int(0, false);
        cg.builder
            .build_in_bounds_gep(elem_ty, ptr, &[zero, idx_val], labels::LL_INDEX_GEP)
            .or_else(|_| {
                cg.builder
                    .build_in_bounds_gep(elem_ty, ptr, &[idx_val], labels::LL_INDEX_GEP)
            })?
    };
    cg.builder
        .build_load(elem_ty, gep, labels::LL_IDX_LOAD)
        .map_err(Into::into)
}

/// `StructName { field: value, ... }` — allocate, populate in
/// declared order, load the resulting struct value.
pub(super) fn struct_init<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    fields: &[HirFieldInit],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(ty.0)
        .ok_or_else(|| CodegenError::Internal {
            message: format!("struct layout for TypeId({}) missing", ty.0),
        })?;
    let alloca = cg
        .builder
        .build_alloca(st.as_basic_type_enum(), labels::LL_STRUCT_INIT)
        ?;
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

/// Allocation strategy — selects the underlying LLVM pattern used by
/// `alloc_and_construct`. Audit V4 §15.3 / §18 Phase E.3.
#[derive(Clone, Copy)]
enum AllocStrategy {
    /// `build_malloc` — LLVM `call ptr @malloc(i64 sizeof(T))`.
    Heap,
    /// `build_alloca` — stack slot in the current function's entry frame.
    Stack,
    /// `axle_arena_allocate(sizeof(T))` runtime call.
    Arena,
    /// `axle_shared_alloc(sizeof(T))` runtime call (refcount header prepended).
    Shared,
}

/// One-shot allocator + zero-init + constructor dispatcher shared by
/// `heap_alloc` / `stack_alloc` / `arena_alloc` / `shared_alloc`.
/// Audit V4 §15.3.
fn alloc_and_construct<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    strategy: AllocStrategy,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = get_struct_type(cg, ty)?;
    let ptr = match strategy {
        AllocStrategy::Heap => {
            let p = cg
                .builder
                .build_malloc(st.as_basic_type_enum(), labels::LL_HEAP_ALLOC)?;
            cg.emit_memset_zero(p, st)?;
            p
        }
        AllocStrategy::Stack => {
            let p = cg
                .builder
                .build_alloca(st.as_basic_type_enum(), labels::LL_STACK_ALLOC)?;
            cg.emit_memset_zero(p, st)?;
            p
        }
        AllocStrategy::Arena => {
            runtime_alloc(cg, st, symbol::ARENA_ALLOCATE, labels::LL_ARENA_ALLOC)?
        }
        AllocStrategy::Shared => {
            runtime_alloc(cg, st, symbol::SHARED_ALLOC, labels::LL_SHARED_ALLOC)?
        }
    };
    invoke_ctor(cg, ty, ptr, args)?;
    Ok(ptr.into())
}

/// `new Foo(args)` — heap allocation via the LLVM `malloc` intrinsic.
pub(super) fn heap_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, AllocStrategy::Heap, ty, args)
}

/// `stack Foo(args)` — stack slot via LLVM `alloca`.
pub(super) fn stack_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, AllocStrategy::Stack, ty, args)
}

/// `arena Foo(args)` — `axle_arena_allocate(sizeof(T))` runtime call.
pub(super) fn arena_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, AllocStrategy::Arena, ty, args)
}

/// `shared Foo(args)` — reference-counted allocation via
/// `axle_shared_alloc`. Runtime prepends the `{strong, weak}` header.
pub(super) fn shared_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, AllocStrategy::Shared, ty, args)
}

/// `malloc<T>(count)` — array allocation via `build_array_alloca`.
/// Stack-based for now; a follow-up will route to the real `malloc` for
/// dynamically-sized arrays whose size isn't a compile-time constant.
pub(super) fn malloc_array<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_v = cg.lower_expr(count)?.into_int_value();
    let elem_ty = cg.type_mapper.map(elem)?;
    cg.builder
        .build_array_alloca(elem_ty, count_v, labels::LL_MALLOC_ARR)
        .map(|p| p.into())
        .map_err(Into::into)
}

// ── Private helpers ───────────────────────────────────────────────────────────

/// Look up the LLVM struct type for `ty` in the type mapper.
fn get_struct_type<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    ty: TypeId,
) -> Result<StructType<'ctx>, CodegenError> {
    cg.type_mapper.user_type(ty.0).ok_or_else(|| CodegenError::Internal {
        message: format!("struct layout for TypeId({}) missing", ty.0),
    })
}

/// Declare (idempotent) and call a runtime allocator that takes `i64 size`
/// and returns `ptr`. The returned pointer is zero-initialized via a store.
fn runtime_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    st: StructType<'ctx>,
    runtime_sym: &str,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let size = st.size_of().ok_or_else(|| CodegenError::Internal {
        message: format!("cannot compute sizeof({:?}) for runtime alloc", st),
    })?;
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let alloc_fn = match cg.module.get_function(runtime_sym) {
        Some(f) => f,
        None => {
            let fn_ty = ptr_ty.fn_type(&[i64_ty.into()], false);
            cg.module.add_function(runtime_sym, fn_ty, None)
        }
    };
    // Cast size from i64 (LLVM `sizeof` gives a constant i64 expression).
    let size_i64 = cg
        .builder
        .build_int_z_extend_or_bit_cast(size, i64_ty, labels::LL_ALLOC_SIZE)?;
    let call = cg.builder.build_call(alloc_fn, &[size_i64.into()], label)?;
    let ptr = call
        .try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: format!("runtime allocator `{}` returned void", runtime_sym),
        })?
        .into_pointer_value();
    cg.emit_memset_zero(ptr, st)?;
    Ok(ptr)
}

/// Invoke `T::__ctor(ptr, args…)` if the type has a registered constructor.
fn invoke_ctor<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: PointerValue<'ctx>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    if let Some(&ctor_idx) = cg.constructors.get(&ty.0) {
        let ctor = cg.functions[ctor_idx];
        let mut lowered: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
            Vec::with_capacity(args.len() + 1);
        lowered.push(ptr.into());
        for a in args {
            lowered.push(cg.lower_expr(a)?.into());
        }
        cg.builder.build_call(ctor, &lowered, labels::LL_CTOR_CALL)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirField, HirFieldInit, HirFunction,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, TypeId,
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
        compile_hir_to_module(&hir, &ctx, "t").unwrap().verify().unwrap();
    }

    /// Audit §7 + C.HIR.10b — `new ClassWithCtor()` must invoke
    /// `ClassWithCtor::__ctor(ptr)` after zero-init. The test
    /// builds a tiny class with a constructor body, calls
    /// `new Box(7)` from a function, and asserts the emitted IR
    /// contains a call to `Box::__ctor`.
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
            id: FunctionId::new(0),
            name: "Box::__ctor".into(),
            params: vec![
                HirParameter {
                    id: axle_hir::ParamId::new(0),
                    name: naming::SELF_PARAM_NAME.into(),
                    ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
                    ownership: axle_ast::OwnershipKind::Borrowed,
                    span: Span::dummy(),
                },
                HirParameter {
                    id: axle_hir::ParamId::new(1),
                    name: "v".into(),
                    ty: HirType::I32,
                    ownership: axle_ast::OwnershipKind::Borrowed,
                    span: Span::dummy(),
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
            id: FunctionId::new(0),
            name: "make".into(),
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Expression(alloc),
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
}
