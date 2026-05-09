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
pub(super) use tuple::tuple_init;

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef,
    };
    use inkwell::context::Context;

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

    /// `T[count]` with a zero fill and a const count lowers to a
    /// single `calloc(count, sizeof(elem))` libc call — no malloc +
    /// memset and no open-coded fill loop. Big
    /// `boolean[N] = boolean[N]` style inits at -O0 used to pay
    /// `N` element stores; calloc stays one instruction regardless
    /// of `N` (and skips zero-fill entirely on calloc-from-mmap
    /// pages). Non-zero byte-replicable fills (e.g. `boolean[N](true)`)
    /// still take the memset fast path — see
    /// `array_repeat_byte_replicable_uses_memset`.
    #[test]
    fn array_repeat_zero_init_uses_calloc() {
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
                uninit_ok: false,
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        // Match either `call ptr @calloc(...)` (no return attrs) or
        // `call align N ptr @calloc(...)` (after the align-attr fix
        // — see `attach_alloc_align`).
        assert!(
            ir.contains("@calloc"),
            "zero-fill const-count repeat must lower to calloc — IR was:\n{}",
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
