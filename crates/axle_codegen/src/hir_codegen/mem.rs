//! Field / Index / StructInit / HeapAlloc lowering.
//!
//! `Field` and `Index` use a GEP into the receiver — struct
//! layouts were registered by `decl_types`. `StructInit` allocates
//! a struct locally, populates each slot, and loads the value.
//! `HeapAlloc` today just mallocs a block sized for the type —
//! constructor-call wiring lives in the calls module once
//! `HirCallTarget::Constructor` is supported end-to-end.

use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirExpr, HirFieldInit, HirType, TypeId};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, PointerValue};

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

/// `obj.field` — receiver must resolve to a value-or-pointer of a
/// user type. We GEP at the given field index on the struct layout
/// registered for `origin`, then load.
pub(super) fn field<'ctx>(
    cg: &mut HirCodegen<'ctx>,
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
    let recv_val = super::expr::lower(cg, receiver)?;
    let recv_ptr = match recv_val {
        BasicValueEnum::PointerValue(p) => p,
        other => {
            // Spill the struct value into a fresh alloca so we can
            // GEP into it. Values coming from `StructInit` / tuple
            // loads arrive this way.
            let ty = other.get_type();
            let tmp = cg.builder.build_alloca(ty, labels::LL_RECV_TMP).map_err(llvm_err)?;
            cg.builder.build_store(tmp, other).map_err(llvm_err)?;
            tmp
        }
    };
    let gep = cg
        .builder
        .build_struct_gep(st, recv_ptr, index, &format!("f.{}", index))
        .map_err(llvm_err)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(llvm_ty, gep, labels::LL_FIELD_LOAD)
        .map_err(llvm_err)
}

/// `arr[i]` — peel pointer if the receiver is heap-owned, then GEP.
pub(super) fn index<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    receiver: &HirExpr,
    idx: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let recv_val = super::expr::lower(cg, receiver)?;
    let idx_val = super::expr::lower(cg, idx)?.into_int_value();
    let ptr: PointerValue<'ctx> = match recv_val {
        BasicValueEnum::PointerValue(p) => p,
        BasicValueEnum::ArrayValue(_) => {
            // Spill to memory to index.
            let ty = recv_val.get_type();
            let tmp = cg.builder.build_alloca(ty, labels::LL_ARR_TMP).map_err(llvm_err)?;
            cg.builder.build_store(tmp, recv_val).map_err(llvm_err)?;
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
            .build_in_bounds_gep(elem_ty, ptr, &[zero, idx_val], "idx")
            .or_else(|_| {
                cg.builder
                    .build_in_bounds_gep(elem_ty, ptr, &[idx_val], "idx")
            })
            .map_err(llvm_err)?
    };
    cg.builder
        .build_load(elem_ty, gep, labels::LL_IDX_LOAD)
        .map_err(llvm_err)
}

/// `StructName { field: value, ... }` — allocate, populate in
/// declared order, load the resulting struct value.
pub(super) fn struct_init<'ctx>(
    cg: &mut HirCodegen<'ctx>,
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
        .map_err(llvm_err)?;
    for f in fields {
        let v = super::expr::lower(cg, &f.value)?;
        let gep = cg
            .builder
            .build_struct_gep(st, alloca, f.index, &format!("init.{}", f.index))
            .map_err(llvm_err)?;
        cg.builder.build_store(gep, v).map_err(llvm_err)?;
    }
    cg.builder
        .build_load(st.as_basic_type_enum(), alloca, labels::LL_STRUCT_LOAD)
        .map_err(llvm_err)
}

/// `new Foo(args)` — allocate a heap buffer sized for the
/// struct, zero-initialize via `alloca + store zero`, then invoke
/// `Foo::__ctor(ptr, args...)` if the class has a registered
/// constructor (audit §7 + C.HIR.10b). Classes without an
/// explicit constructor (or non-class user types, like structs)
/// skip the invoke — zero-init is all they need.
///
/// Storage-class refinement (`HeapOwned` vs `HeapShared` vs
/// `StackOwned` vs `ArenaRef`) lives on the HIR type itself; the
/// `heap_alloc` / `stack_alloc` / `arena_alloc` variants all use
/// the same alloca lowering for now — the choice is a runtime /
/// safety concern (Pass 6) rather than an LLVM-layout one.
pub(super) fn heap_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, ty, args, labels::LL_HEAP_ALLOC)
}

pub(super) fn stack_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, ty, args, labels::LL_STACK_ALLOC)
}

pub(super) fn arena_alloc<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    alloc_and_construct(cg, ty, args, labels::LL_ARENA_ALLOC)
}

fn alloc_and_construct<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    ty: TypeId,
    args: &[HirExpr],
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = alloc_zero_init(cg, ty, name)?;
    if let Some(&ctor_idx) = cg.constructors.get(&ty.0) {
        let ctor = cg.functions[ctor_idx];
        let mut lowered: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
            Vec::with_capacity(args.len() + 1);
        lowered.push(ptr.into());
        for a in args {
            lowered.push(super::expr::lower(cg, a)?.into());
        }
        cg.builder
            .build_call(ctor, &lowered, labels::LL_CTOR_CALL)
            .map_err(llvm_err)?;
    }
    Ok(ptr)
}

/// `malloc<T>(count)` — allocate a zero-length LLVM alloca of the
/// element type sized by `count`. Still the MVP fallback; once
/// the runtime malloc is linked we'll emit a real call.
pub(super) fn malloc_array<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    elem: &HirType,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_v = super::expr::lower(cg, count)?.into_int_value();
    let elem_ty = cg.type_mapper.map(elem)?;
    let alloca = cg
        .builder
        .build_array_alloca(elem_ty, count_v, labels::LL_MALLOC_ARR)
        .map_err(llvm_err)?;
    Ok(alloca.into())
}

fn alloc_zero_init<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    ty: TypeId,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(ty.0)
        .ok_or_else(|| CodegenError::Internal {
            message: format!("struct layout for TypeId({}) missing", ty.0),
        })?;
    let alloca = cg
        .builder
        .build_alloca(st.as_basic_type_enum(), name)
        .map_err(llvm_err)?;
    cg.builder
        .build_store(alloca, st.const_zero())
        .map_err(llvm_err)?;
    Ok(alloca.into())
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
            HirExprKind::StructInit {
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
            },
        );
        let field_x = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Field {
                receiver: Box::new(init),
                index: 0,
                origin: point_id,
            },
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
        use axle_hir::HirParameter;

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
                    name: "self".into(),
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
            HirExprKind::HeapAlloc {
                ty: box_id,
                args: vec![int(7)],
            },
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
