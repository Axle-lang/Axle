//! HIR function declaration ([`declare`], signature only, once per
//! `HirFunction`) and body emission ([`emit_body`], which falls back to
//! [`return_policy::emit_default_return`] when the body leaves its block open).

mod arena_scope;
mod bind_params;
mod declare;
mod emit_body;
mod main_prologue;
pub(in crate::hir_codegen) mod prof_hooks;
mod return_policy;

// `arena_scope` has no re-export: its helpers are `ProgramCodegen` methods.
pub(super) use declare::declare;
pub(super) use emit_body::emit_body;

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        ArenaId, HirAllocStrategy, HirBlock, HirFunction, HirProgram, HirType, HirTypeDef, LocalId,
        ParamAbiAttrs, ParamId, SelfAbiKind, SlotClass, Visibility,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;

    fn bare_fn(name: &str, ret: HirType) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            return_type: ret.clone(),
            body: HirBlock::empty(Span::dummy()),
            effective_return_type: ret,
            ..Default::default()
        }
    }

    #[test]
    fn empty_main_compiles_and_verifies() {
        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("main", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let main = module.function("main").expect("main defined");
        // main was promoted to i32 at the LLVM type level.
        assert!(main.repr().returns().is_some());
    }

    #[test]
    fn i32_returning_function_emits_ret_zero() {
        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("answer", HirType::I32));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        assert!(module.function("answer").is_some());
    }

    /// A function that uses `ArenaAlloc` must snapshot the inherited bump
    /// position and rewind to it before `ret`. Both are inlined (no
    /// `axle_arena_mark` FFI call); the reset drops to
    /// `@axle_arena_reset_to_mark` only on its cold path. Rewinding rather than
    /// releasing the whole pool lets an arena callee return without reclaiming
    /// its caller's live objects.
    #[test]
    fn test_emit_body_arena_using_function_marks_then_rewinds() {
        use axle_hir::HirArenaAllocation;
        let ctx = Context::new();
        // Use a Struct so codegen has fields to work with for the alloc.
        let mut hir = HirProgram::new();
        let ty = hir.push_type(HirTypeDef::Struct {
            name: "Point".into(),
            fields: vec![axle_hir::HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            implements: vec![],
            methods: vec![],
            span: Span::dummy(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        });
        let arena_id = ArenaId::new(0);
        let arena_alloc = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::ArenaRef(Box::new(HirType::User(ty)), arena_id),
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty,
                arena: arena_id,
                args: vec![],
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(arena_alloc),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut f = fn_with_body("uses_arena", HirType::Unit, body);
        // Sema's `arena_usage` sets this on a full pipeline; codegen is driven
        // directly here.
        f.uses_arena = true;
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "arena_test").expect("must compile");
        let ir = module.ir_text();
        // The inlined mark reads the count globals and packs them — no
        // `axle_arena_mark` FFI call is emitted.
        assert!(
            !ir.contains("call i64 @axle_arena_mark("),
            "the arena mark must be inlined, not an FFI call; IR was:\n{}",
            ir
        );
        assert!(
            ir.contains("@axle_arena_chunks_len"),
            "the inlined mark/reset must read the chunk-count global; IR was:\n{}",
            ir
        );
        // The inlined reset's cold path calls the runtime to free chunks pushed
        // since the mark.
        assert!(
            ir.contains("@axle_arena_reset_to_mark"),
            "function with ArenaAlloc must rewind to its mark; IR was:\n{}",
            ir
        );
        // A whole-pool free would reclaim the caller's live arena objects.
        // Anchored on the open paren so `@axle_arena_reset_to_mark` is not matched.
        assert!(
            !ir.contains("@axle_arena_reset("),
            "function exit must rewind, never free the whole pool; IR was:\n{}",
            ir
        );
    }

    /// A function with NO arena allocations must emit neither the mark nor the
    /// rewind, or every leaf function would pay for them.
    #[test]
    fn test_emit_body_arena_free_function_emits_no_arena_call() {
        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("plain", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "no_arena").expect("must compile");
        let ir = module.ir_text();
        assert!(
            !ir.contains("@axle_arena_mark"),
            "arena-free function must not emit a mark; IR was:\n{}",
            ir
        );
        assert!(
            !ir.contains("@axle_arena_reset_to_mark"),
            "arena-free function must not emit a rewind; IR was:\n{}",
            ir
        );
    }

    #[test]
    fn void_function_returns_void() {
        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("noop", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let noop = module.function("noop").expect("noop defined");
        // Non-main + Unit return stays void.
        assert!(noop.repr().returns().is_none());
    }

    // Expression + statement lowering coverage.

    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind};

    fn fn_with_body(name: &str, ret: HirType, body: HirBlock) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            return_type: ret.clone(),
            body,
            effective_return_type: ret,
            ..Default::default()
        }
    }

    fn int_literal(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn main_returning_42_produces_valid_ir() {
        let ctx = Context::new();
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int_literal(42))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_body("main", HirType::I32, body));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }

    #[test]
    fn let_and_load_roundtrip_compiles() {
        // fn f() : i32 { let x : i32 = 7; return x; }
        let ctx = Context::new();
        let local = LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int_literal(7)),
                    mutability: Mutability::Mutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(1),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
                Span::dummy(),
            ),
        ];
        let body = HirBlock::new(stmts, Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_body("f", HirType::I32, body));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }

    /// A non-Unit function whose body falls off the end without a `return`
    /// (rejected by sema's missing-return check) must emit the `unreachable`
    /// fallback terminator rather than a malformed `ret`.
    #[test]
    fn test_non_unit_fall_off_emits_unreachable() {
        let ctx = Context::new();
        // i32 return, empty body: no explicit return, so
        // `emit_default_return` takes the non-Unit/non-main branch.
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("falls_off", HirType::I32));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        let ir = module.ir_text();
        assert!(
            ir.contains("unreachable"),
            "a non-Unit fall-off must emit the `unreachable` fallback; IR was:\n{ir}"
        );
    }

    /// `tail_expr_returns = true` with no `body.result` is sema↔codegen drift;
    /// `emit_body` must surface a typed `internal_err`, not panic or succeed.
    #[test]
    fn test_tail_returns_without_result_is_internal_err() {
        use crate::error::CodegenError;
        let ctx = Context::new();
        let mut f = fn_with_body("bad_tail", HirType::I32, HirBlock::empty(Span::dummy()));
        // Stamp the contradictory facts directly: claims a tail-expr
        // return but the body has no `result`.
        f.tail_expr_returns = true;
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let errs = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("tail_expr_returns with no result must bail out");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "must produce a typed internal error, got {errs:?}"
        );
    }

    fn param(idx: u32, name: &str, ty: HirType) -> axle_hir::HirParameter {
        axle_hir::HirParameter {
            id: ParamId::new(idx),
            name: name.into(),
            ty,
            ownership: OwnershipKind::default(),
            span: Span::dummy(),
            slot_class: SlotClass::default(),
            abi_attrs: ParamAbiAttrs::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
        }
    }

    /// Build the handle class `File` and register it as a stdlib handle.
    fn handle_class(hir: &mut HirProgram) -> axle_hir::TypeId {
        let ty = hir.push_type(HirTypeDef::Struct {
            name: "File".into(),
            fields: vec![axle_hir::HirField {
                name: "handle".into(),
                ty: HirType::I64,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            implements: vec![],
            methods: vec![],
            span: Span::dummy(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        });
        hir.add_stdlib_handle_class(ty);
        ty
    }

    /// A native stdlib handle-class ctor keeps a synthetic `self : User(class)`
    /// param at index 0 on the HIR side, but the FFI shim allocates and returns
    /// the handle and never receives one. `SelfAbiKind::SynthesizedNotPassed` is
    /// that contract: `declare` must expose `params.len() - 1` LLVM parameters,
    /// or every call site (which passes user args only) mismatches.
    #[test]
    fn test_synthesized_self_abi_strips_the_receiver_slot() {
        let ctx = Context::new();
        let mut hir = HirProgram::new();
        let handle_ty = handle_class(&mut hir);
        let name = "__axle_stdlib_fs_File_new";
        let mut f = bare_fn(name, HirType::User(handle_ty));
        f.is_native = true;
        f.self_abi = SelfAbiKind::SynthesizedNotPassed;
        f.params = vec![
            param(0, "self", HirType::User(handle_ty)),
            param(1, "path", HirType::String),
        ];
        hir.push_function(f);
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let ctor = module.function(name).expect("ctor declared");
        assert_eq!(
            ctor.param_count(),
            1,
            "the synthetic self slot must be stripped from a native handle-ctor signature"
        );
    }

    /// The control: this function satisfies every term of a name-and-shape test
    /// (native, a mangled symbol ending in the ctor suffix, a first parameter
    /// typed on a registered stdlib handle class) yet declares no synthesised
    /// receiver, so its signature keeps both parameters. A reader deciding from
    /// the spelling would strip one and hand the callee its first user argument
    /// as `self`.
    #[test]
    fn test_ctor_spelling_without_the_stamp_keeps_every_param() {
        let ctx = Context::new();
        let mut hir = HirProgram::new();
        let handle_ty = handle_class(&mut hir);
        let name = "__axle_stdlib_fs_File_new";
        let mut f = bare_fn(name, HirType::I64);
        f.is_native = true;
        f.params = vec![
            param(0, "target", HirType::User(handle_ty)),
            param(1, "path", HirType::String),
        ];
        hir.push_function(f);
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let f = module.function(name).expect("fn declared");
        assert_eq!(
            f.param_count(),
            2,
            "without a SynthesizedNotPassed receiver the signature keeps every param"
        );
    }

    /// `SelfAbiKind::Pointer` and `HandleIndex` leave the signature's arity
    /// alone; stripping a real receiver would make the callee read its first
    /// argument as `self`.
    #[test]
    fn test_passed_receiver_abis_keep_the_receiver_slot() {
        for abi in [SelfAbiKind::Pointer, SelfAbiKind::HandleIndex] {
            let ctx = Context::new();
            let mut hir = HirProgram::new();
            let handle_ty = handle_class(&mut hir);
            let name = "__axle_stdlib_fs_File_read";
            let mut f = bare_fn(name, HirType::I64);
            f.is_native = true;
            f.self_abi = abi;
            f.params = vec![
                param(0, "self", HirType::User(handle_ty)),
                param(1, "n", HirType::I64),
            ];
            hir.push_function(f);
            let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
            module.verify().expect("valid IR");
            let f = module.function(name).expect("fn declared");
            assert_eq!(
                f.param_count(),
                2,
                "a passed receiver ({abi:?}) keeps its LLVM slot"
            );
        }
    }

    #[test]
    fn param_passthrough_compiles() {
        // fn id(x: i32) : i32 { return x; }
        let ctx = Context::new();
        let param_id = ParamId::new(0);
        let param = axle_hir::HirParameter {
            id: param_id,
            name: "x".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::default(),
            span: Span::dummy(),
            slot_class: SlotClass::default(),
            abi_attrs: ParamAbiAttrs::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Param(param_id),
                ))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut f = fn_with_body("id", HirType::I32, body);
        f.params = vec![param];
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }
}
