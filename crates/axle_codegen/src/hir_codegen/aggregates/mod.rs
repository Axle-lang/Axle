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
mod enum_ctor;
mod scoped_path;
mod this_expr;
mod tuple;

pub(super) use array::{array_init, array_repeat};
pub(super) use enum_ctor::enum_ctor;
pub(super) use scoped_path::scoped_path;
pub(super) use this_expr::this_expr;
pub(super) use tuple::{tuple_access, tuple_init};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::TypeId;
use inkwell::values::BasicValueEnum;

/// Normalise an enum operand to its tag value. A variant literal is
/// already the bare tag; a value loaded from an enum-typed slot is the
/// single-field `{ iN }` wrapper struct whose field 0 is the tag. Shared
/// by `ops::cmp` (enum `==`) and `expr::match_expr` (variant patterns) so
/// both read the tag the same way — no drift.
pub(in crate::hir_codegen) fn unwrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => {
            Ok(cg
                .mcg
                .builder
                .build_extract_value(sv, 0, labels::LL_ENUM_TAG)?)
        }
        other => Ok(other),
    }
}

/// Inverse of [`unwrap_enum_tag`]: lift a bare tag value into the
/// single-field `%T.<Enum>` wrapper struct so it matches the LLVM type
/// of an enum-typed parameter or field. A value already in the wrapper
/// shape (a loaded enum slot) passes through unchanged.
///
/// A nullary variant literal (`Enum::Variant` on a payload-free enum)
/// materialises as the bare tag, but a callee's enum parameter has the
/// wrapper-struct type. Passing the bare tag through would emit a call
/// whose argument type disagrees with the signature — tolerated in
/// memory and at direct object emit, but rejected by the bitcode reader
/// when the stdlib merge re-parses the module. Wrapping here keeps the
/// argument's LLVM type equal to the parameter's.
pub(in crate::hir_codegen) fn wrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    enum_ty: TypeId,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if matches!(v, BasicValueEnum::StructValue(_)) {
        return Ok(v);
    }
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let agg = cg
        .mcg
        .builder
        .build_insert_value(enum_st.get_undef(), v, 0, labels::LL_ENUM_TAG)?;
    Ok(agg.into_struct_value().into())
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
        HirStmt, HirStmtKind, HirType, HirTypeDef,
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
            name: "pick".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(access)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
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
            backing: HirType::I32,
            variants: vec![
                HirEnumVariant {
                    name: "Red".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: Span::dummy(),
                },
                HirEnumVariant {
                    name: "Green".into(),
                    fields: vec![],
                    discriminant: 1,
                    span: Span::dummy(),
                },
                HirEnumVariant {
                    name: "Blue".into(),
                    fields: vec![],
                    discriminant: 2,
                    span: Span::dummy(),
                },
            ],
            span: Span::dummy(),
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
            name: "pick".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(sp)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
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
            backing: HirType::I32,
            variants: vec![
                HirEnumVariant {
                    name: "Ok".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: Span::dummy(),
                },
                HirEnumVariant {
                    name: "Fail".into(),
                    fields: vec![],
                    discriminant: 1,
                    span: Span::dummy(),
                },
            ],
            span: Span::dummy(),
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
            name: name.into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(body_expr)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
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
    fn compile_repeat_ir(
        elem_ty: HirType,
        value: HirExprKind,
        count: i64,
        strategy: axle_hir::HirAllocStrategy,
    ) -> String {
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
                strategy,
            },
        );
        let f = HirFunction {
            name: "mk".into(),
            return_type: HirType::HeapOwned(Box::new(elem_ty)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(repeat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        module.print_to_string().to_string()
    }

    /// `T[count](false)` for small `count` (under
    /// `STACK_ALLOC_BYTES_MAX`) lowers to an entry-block
    /// `alloca [N x T]` + a single `@llvm.memset` — no libc syscall,
    /// no page fault on first touch, lets `mem2reg` / `sroa` promote
    /// individual slots when access pattern allows.
    #[test]
    fn array_repeat_zero_init_small_uses_stack_alloca() {
        let ir = compile_repeat_ir(
            HirType::Bool,
            HirExprKind::BoolLiteral(false),
            500,
            axle_hir::HirAllocStrategy::StackAlloca,
        );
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
    /// `STACK_ALLOC_BYTES_MAX` falls through to the
    /// `calloc(count, sizeof(elem))` path. `bool[40_000]` is
    /// 40 KiB → above the 32 KiB stack budget.
    #[test]
    fn array_repeat_zero_init_large_uses_calloc() {
        let ir = compile_repeat_ir(
            HirType::Bool,
            HirExprKind::BoolLiteral(false),
            40_000,
            axle_hir::HirAllocStrategy::LibcCalloc,
        );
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

    /// Variant of [`compile_repeat_ir`] that also threads `uninit_ok`,
    /// for the heap paths whose fill is skipped (the user loop is the
    /// real initialiser).
    fn compile_repeat_ir_uninit(
        elem_ty: HirType,
        value: HirExprKind,
        count: i64,
        strategy: axle_hir::HirAllocStrategy,
        uninit_ok: bool,
    ) -> String {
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
                uninit_ok,
                strategy,
            },
        );
        let f = HirFunction {
            name: "mk".into(),
            return_type: HirType::HeapOwned(Box::new(elem_ty)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(repeat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        module.print_to_string().to_string()
    }

    /// Finding-1 lock: a stamped `HugeCalloc` must call
    /// `__axle_runtime_huge_calloc`, never libc `calloc`. Codegen reads
    /// the stamped tier (CONV-001); allocating with libc while the
    /// scope-exit free uses `__axle_runtime_huge_free` (munmap) would be
    /// a deallocator mismatch — silent heap corruption.
    #[test]
    fn test_array_repeat_huge_calloc_uses_huge_allocator() {
        let ir = compile_repeat_ir(
            HirType::I32,
            HirExprKind::IntLiteral(0),
            1_000_000,
            axle_hir::HirAllocStrategy::HugeCalloc,
        );
        assert!(
            ir.contains("@__axle_runtime_huge_calloc"),
            "HugeCalloc must lower to __axle_runtime_huge_calloc — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("@calloc("),
            "HugeCalloc must NOT call libc calloc — IR was:\n{}",
            ir,
        );
    }

    /// Finding-1 lock (malloc family): a stamped `HugeAlloc` with a
    /// non-zero fill must call `__axle_runtime_huge_alloc`, never libc
    /// `malloc`. Same deallocator-pairing rationale as the calloc case.
    #[test]
    fn test_array_repeat_huge_alloc_uses_huge_allocator() {
        let ir = compile_repeat_ir(
            HirType::I32,
            // 0x01020304 is not byte-replicable → malloc + fill path.
            HirExprKind::IntLiteral(0x0102_0304),
            1_000_000,
            axle_hir::HirAllocStrategy::HugeAlloc,
        );
        assert!(
            ir.contains("@__axle_runtime_huge_alloc"),
            "HugeAlloc must lower to __axle_runtime_huge_alloc — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("@malloc("),
            "HugeAlloc must NOT call libc malloc — IR was:\n{}",
            ir,
        );
    }

    /// A stamped `LibcMalloc` with a non-byte-replicable fill above the
    /// stack threshold must allocate via libc `malloc` and fill through
    /// the open-coded `arr.fill.body` loop (memset cannot replicate a
    /// multi-byte pattern).
    #[test]
    fn test_array_repeat_malloc_nonreplicable_uses_fill_loop() {
        let ir = compile_repeat_ir(
            HirType::I32,
            HirExprKind::IntLiteral(0x0102_0304),
            40_000,
            axle_hir::HirAllocStrategy::LibcMalloc,
        );
        assert!(
            ir.contains("@malloc("),
            "LibcMalloc must call libc malloc — IR was:\n{}",
            ir,
        );
        assert!(
            ir.contains("arr.fill.body"),
            "a non-byte-replicable fill must use the open-coded loop — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("@__axle_runtime_huge_alloc"),
            "LibcMalloc must NOT call the huge allocator — IR was:\n{}",
            ir,
        );
    }

    /// `uninit_ok` on a stamped `HugeAlloc` must still route to the huge
    /// allocator (the tier is read off the strategy, not the fill) and
    /// must emit no fill: neither a memset nor the open-coded loop.
    #[test]
    fn test_array_repeat_uninit_huge_skips_fill() {
        let ir = compile_repeat_ir_uninit(
            HirType::I32,
            HirExprKind::IntLiteral(0),
            1_000_000,
            axle_hir::HirAllocStrategy::HugeAlloc,
            true,
        );
        assert!(
            ir.contains("@__axle_runtime_huge_alloc"),
            "uninit HugeAlloc must lower to __axle_runtime_huge_alloc — IR was:\n{}",
            ir,
        );
        assert!(
            !ir.contains("arr.fill.body") && !ir.contains("llvm.memset"),
            "uninit_ok must skip every fill — IR was:\n{}",
            ir,
        );
    }

    /// Error case (CONV-033): `array_repeat` with a strategy it never
    /// legitimately receives (`ArenaBump`) must surface an internal
    /// error rather than silently emitting the wrong tier.
    #[test]
    fn test_array_repeat_arena_strategy_is_internal_error() {
        let count_e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(8),
        );
        let value_e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let repeat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(value_e),
                count: Box::new(count_e),
                uninit_ok: false,
                strategy: axle_hir::HirAllocStrategy::ArenaBump,
            },
        );
        let f = HirFunction {
            name: "mk".into(),
            return_type: HirType::HeapOwned(Box::new(HirType::I32)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(repeat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        assert!(
            compile_hir_to_module(&hir, &ctx, "t").is_err(),
            "an ArenaBump strategy on ArrayRepeat must be rejected as an internal error",
        );
    }
}
