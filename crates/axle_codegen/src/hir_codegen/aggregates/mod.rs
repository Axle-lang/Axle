//! Aggregate literal lowering — `TupleInit`, `ArrayInit`,
//! `ArrayRepeat`, plus the `This` / `ScopedPath` placeholders.
//!
//! Tuples and `[a, b, c]` arrays alloca in the entry block, populate
//! their slots via GEPs, then load as a basic value. `T[count]` /
//! `T[count](value)` constructors instead heap-allocate via
//! `build_array_malloc` and keep the buffer pointer as the SSA result,
//! so multi-megabyte arrays never round-trip through a register.
//!
//! Split into one file per surface concern:
//!
//! * [`tuple`]       — `(a, b, c)` literals.
//! * [`array`]       — `[a, b, c]` literals + `T[count]` /
//!                     `T[count](value)` repeat-fills (with the
//!                     memset fast path / loop fallback inside).
//! * [`this_expr`]   — `this` / `self` receiver read.
//! * [`scoped_path`] — `Namespace::variant` resolution.

pub(in crate::hir_codegen) mod array;
mod scoped_path;
mod this_expr;
mod tuple;

pub(super) use array::{array_init, array_repeat};
pub(super) use scoped_path::scoped_path;
pub(super) use this_expr::this_expr;
pub(super) use tuple::{tuple_access, tuple_init};

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef,
    };
    use inkwell::context::Context;

    /// `(10, 20, 30).1` must lower to an `extractvalue` of the
    /// loaded tuple struct at index 1 — no GEP, no bounds branch.
    /// (`compile_hir_to_module` emits unoptimised IR, so the
    /// constant doesn't fold here — the shape is what matters.)
    #[test]
    fn tuple_access_lowers_to_extractvalue() {
        let mk_int = |n: i64| {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(n),
            )
        };
        let tuple_ty = HirType::Tuple(vec![HirType::I32, HirType::I32, HirType::I32]);
        let tuple = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            tuple_ty,
            HirExprKind::TupleInit(vec![mk_int(10), mk_int(20), mk_int(30)]),
        );
        let access = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::TupleAccess {
                base: Box::new(tuple),
                index: 1,
            },
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "pick".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(access)),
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
            inline_hint: axle_hir::InlineHint::default(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("extractvalue { i32, i32, i32 } %tuple.load, 1"),
            "tuple.1 must lower via `extractvalue … %tuple.load, 1` — IR was:\n{}",
            ir,
        );
        assert!(
            ir.contains("ret i32 %tuple.elem"),
            "the extracted element must be the returned value — IR was:\n{}",
            ir,
        );
    }

    /// Regression: `Color::Blue` on `enum Color { Red, Green, Blue }`
    /// must lower to the variant's index (2), not `i32 0`.
    #[test]
    fn scoped_path_lowers_to_variant_index() {
        let mut hir = HirProgram::new();
        let color_id = hir.add_type(HirTypeDef::Enum {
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
        });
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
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
        let mut hir = HirProgram::new();
        let status_id = hir.add_type(HirTypeDef::Enum {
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
        });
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,

            inline_hint: axle_hir::InlineHint::default(),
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

    /// Helper: build a single-statement function `fn mk(): HeapOwned<T>
    /// { return T[count](value); }` and return its compiled module IR.
    fn compile_repeat_ir(elem_ty: HirType, value: HirExprKind, count: i64) -> String {
        let count_e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(count),
        );
        let value_e = HirExpr::new(HirNodeId::new(0), Span::dummy(), elem_ty.clone(), value);
        let repeat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(elem_ty.clone())),
            HirExprKind::ArrayRepeat {
                value: Box::new(value_e),
                count: Box::new(count_e),
                uninit_ok: false,
            },
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "mk".into(),
            params: vec![],
            return_type: HirType::HeapOwned(Box::new(elem_ty)),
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,

            inline_hint: axle_hir::InlineHint::default(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        module.print_to_string().to_string()
    }

    /// `T[count](false)` for small `count` (under
    /// `STACK_ALLOC_BYTES_THRESHOLD`) lowers to an entry-block
    /// `alloca [N x T]` + a single `@llvm.memset` — no libc syscall,
    /// no page fault on first touch, lets `mem2reg` / `sroa` promote
    /// individual slots when access pattern allows.
    #[test]
    fn array_repeat_zero_init_small_uses_stack_alloca() {
        let ir = compile_repeat_ir(HirType::Bool, HirExprKind::BoolLiteral(false), 500);
        assert!(
            ir.contains("alloca [500 x i8]"),
            "small zero-fill must alloca [N x T] — IR was:\n{}",
            ir,
        );
        assert!(
            ir.contains("llvm.memset"),
            "small zero-fill stack path uses memset — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("@calloc") && !ir.contains("@malloc"),
            "small zero-fill must NOT call libc allocator — IR was:\n{}",
            ir,
        );
    }

    /// `T[count](false)` for `count` whose total bytes exceed
    /// `STACK_ALLOC_BYTES_THRESHOLD` falls through to the
    /// `calloc(count, sizeof(elem))` path. `boolean[40_000]` is
    /// 40 KiB → above the 32 KiB stack budget.
    #[test]
    fn array_repeat_zero_init_large_uses_calloc() {
        let ir = compile_repeat_ir(HirType::Bool, HirExprKind::BoolLiteral(false), 40_000);
        assert!(
            ir.contains("@calloc"),
            "large zero-fill must lower to calloc — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("llvm.memset"),
            "calloc path must skip the explicit memset — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("arr.fill.body"),
            "calloc path must skip the open-coded fill loop — IR was:\n{}",
            ir,
        );
    }
}
