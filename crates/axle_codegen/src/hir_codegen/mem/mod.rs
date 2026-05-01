//! Field / Index / StructInit / array-malloc lowering.
//!
//! Heap / stack / arena / shared allocation lives in
//! [`crate::hir_codegen::allocation`] — this module only handles
//! direct struct accesses, indexing, and the `malloc<T>(count)`
//! array helper.
//!
//! Split into four sub-modules so each file stays focused on a
//! single piece of the read path:
//!
//! * [`field`] — `obj.field` and `obj?.field`.
//! * [`index`] — `arr[i]` plus the shared GEP computation reused
//!   by `assignment::lvalue_ptr` for the write path. The
//!   per-block heap-pointer cache lives here too.
//! * [`struct_init`] — `StructName { f: v, … }` literal.
//! * [`malloc_array`] — `malloc<T>(count)` typed array allocation.
//!
//! Re-exports below preserve the legacy `super::mem::*` call
//! sites in `expr.rs` and `assignment.rs`. New code can also
//! import directly through `crate::hir_codegen::mem::index::*`
//! etc. when one specific helper is needed.

mod field;
mod index;
mod malloc_array;
mod struct_init;

pub(super) use field::{field, safe_field};
pub(super) use index::{compute_index_gep, index};
pub(super) use malloc_array::malloc_array;
pub(super) use struct_init::struct_init;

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
                    slot_class: axle_hir::SlotClass::default(),
                },
                HirParameter {
                    id: axle_hir::ParamId::new(1),
                    name: "v".into(),
                    ty: HirType::I32,
                    ownership: axle_common::OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    noalias: false,
                    slot_class: axle_hir::SlotClass::default(),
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
