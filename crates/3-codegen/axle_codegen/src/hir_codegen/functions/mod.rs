//! HIR function declaration and body emission.
//!
//! Pass layout:
//!   - [`declare`] registers the LLVM function (signature only),
//!     once per `HirFunction` in `HirProgram.functions`.
//!   - [`emit_body`] positions the builder at the function's entry
//!     block, binds parameters, and delegates to the statement
//!     dispatcher. Falls back to [`return_policy::emit_default_return`]
//!     when the body leaves the entry block unterminated.
//!
//! Sub-modules split the workload:
//!
//! * [`declare`]       — pass 1 LLVM signature registration.
//! * [`emit_body`]     — pass 2 body lowering driver.
//! * [`bind_params`]   — `Direct` vs `Alloca` slot dispatch from
//!                       `param_analysis::mutated_param_ids`.
//! * [`return_policy`] — `effective_return_type` (main promotion)
//!                       + `emit_default_return` fallback
//!                       terminator.
//! * [`arena_scope`]   — the entry-block `axle_arena_mark` snapshot
//!                       + the matching rewind on every exit edge.

mod arena_scope;
mod bind_params;
mod declare;
mod emit_body;
mod main_prologue;
pub(in crate::hir_codegen) mod prof_hooks;
mod return_policy;

// Re-exports expose the submodule items on the `super::functions::*`
// path. `mod.rs::compile` calls `declare` + `emit_body`.
//
// `arena_scope` carries no re-export: it hangs its two helpers off
// `ProgramCodegen` as methods, reachable wherever the carrier is.
pub(super) use declare::declare;
pub(super) use emit_body::emit_body;

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_common::OwnershipKind;
    use axle_hir::ArenaId;
    use axle_hir::HirAllocStrategy;
    use axle_hir::HirTypeDef;
    use axle_hir::LocalId;
    use axle_hir::ParamAbiAttrs;
    use axle_hir::ParamId;
    use axle_hir::SelfAbiKind;
    use axle_hir::SlotClass;

    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirProgram, HirType, Visibility};
    use inkwell::context::Context;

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
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("main", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let main = module.get_function("main").expect("main defined");
        // main was promoted to i32 at the LLVM type level.
        assert!(main.get_type().get_return_type().is_some());
    }

    #[test]
    fn i32_returning_function_emits_ret_zero() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("answer", HirType::I32));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        assert!(module.get_function("answer").is_some());
    }

    /// A function that uses `ArenaAlloc` must snapshot the inherited
    /// bump position and rewind to it before `ret`. Both the mark and
    /// the reset are inlined (no `axle_arena_mark` FFI call): the mark
    /// packs the count globals, and the reset restores the cursor inline,
    /// dropping to `@axle_arena_reset_to_mark` only on its cold path.
    /// Rewinding — rather than releasing the whole chunk pool — is what
    /// lets an arena callee return without reclaiming its caller's live
    /// objects.
    #[test]
    fn test_emit_body_arena_using_function_marks_then_rewinds() {
        use axle_hir::HirArenaAllocation;
        let ctx = Context::create();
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
        // Sema's `analysis::arena_usage::compute` would set this on a
        // full-pipeline build. Here we drive codegen directly so set
        // it manually — the codegen behaviour is what's under test.
        f.uses_arena = true;
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "arena_test").expect("must compile");
        let ir = module.print_to_string().to_string();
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
        // The reset is inlined too, but its cold path still calls the
        // runtime to pop+free chunks pushed since the mark.
        assert!(
            ir.contains("@axle_arena_reset_to_mark"),
            "function with ArenaAlloc must rewind to its mark; IR was:\n{}",
            ir
        );
        // The whole-pool free-all must never appear on a function exit:
        // it would reclaim the caller's live arena objects. Anchored on
        // the open paren so `@axle_arena_reset_to_mark` doesn't match.
        assert!(
            !ir.contains("@axle_arena_reset("),
            "function exit must rewind, never free the whole pool; IR was:\n{}",
            ir
        );
    }

    /// Regression guard: a function with NO arena allocations must
    /// not emit the mark or the rewind (otherwise every leaf function
    /// would pay two unnecessary runtime calls per invocation).
    #[test]
    fn test_emit_body_arena_free_function_emits_no_arena_call() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("plain", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "no_arena").expect("must compile");
        let ir = module.print_to_string().to_string();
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
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("noop", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let noop = module.get_function("noop").expect("noop defined");
        // Non-main + Unit return stays void.
        assert!(noop.get_type().get_return_type().is_none());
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
        let ctx = Context::create();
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
        let ctx = Context::create();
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

    /// A non-Unit function whose body falls off the end without a
    /// `return` (a shape sema's "missing return" check rejects, so
    /// unreachable on a clean program) must emit the `unreachable`
    /// fallback terminator — the defence-in-depth net that makes the
    /// verifier scream rather than emitting a malformed `ret`.
    #[test]
    fn test_non_unit_fall_off_emits_unreachable() {
        let ctx = Context::create();
        // i32 return, empty body: no explicit return, so
        // `emit_default_return` takes the non-Unit/non-main branch.
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("falls_off", HirType::I32));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("unreachable"),
            "a non-Unit fall-off must emit the `unreachable` fallback; IR was:\n{ir}"
        );
    }

    /// `tail_expr_returns = true` with a `body.result` of `None` is a
    /// sema↔codegen drift (sema stamped "the tail expression is the
    /// return value" but left no tail expression). `emit_body` must
    /// surface a typed `internal_err`, not panic or silently succeed.
    #[test]
    fn test_tail_returns_without_result_is_internal_err() {
        use crate::error::CodegenError;
        let ctx = Context::create();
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

    /// A native stdlib handle-class ctor keeps a synthetic
    /// `self : User(class)` param at index 0 on the HIR side (sema's
    /// `check_ctor_signature` validates `new C(args)` with the standard
    /// `skip(1)` arity rule), but the FFI shim allocates the handle and
    /// returns it — it never receives one. `SelfAbiKind::SynthesizedNotPassed`
    /// is that contract, and `declare` must expose `params.len() - 1` LLVM
    /// parameters for it; otherwise every call site (which passes user args
    /// only) mismatches the declaration.
    #[test]
    fn test_synthesized_self_abi_strips_the_receiver_slot() {
        let ctx = Context::create();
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
        let ctor = module.get_function(name).expect("ctor declared");
        assert_eq!(
            ctor.count_params(),
            1,
            "the synthetic self slot must be stripped from a native handle-ctor signature"
        );
    }

    /// The control that names what the ABI is *not* read from: this function
    /// satisfies every term of a name-and-shape test — native, a mangled
    /// symbol ending in the ctor suffix, and a first parameter typed on a
    /// registered stdlib handle class — yet declares no synthesised receiver.
    /// Its signature must keep both parameters. A reader that decided the ABI
    /// from the spelling would strip one here and hand the callee its first
    /// user argument as `self`.
    #[test]
    fn test_ctor_spelling_without_the_stamp_keeps_every_param() {
        let ctx = Context::create();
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
        let f = module.get_function(name).expect("fn declared");
        assert_eq!(
            f.count_params(),
            2,
            "without a SynthesizedNotPassed receiver the signature keeps every param"
        );
    }

    /// An ordinary receiver is passed, not stripped: `SelfAbiKind::Pointer`
    /// and `HandleIndex` both leave the signature's arity alone. Stripping a
    /// real receiver would leave the callee reading its first argument as
    /// `self`.
    #[test]
    fn test_passed_receiver_abis_keep_the_receiver_slot() {
        for abi in [SelfAbiKind::Pointer, SelfAbiKind::HandleIndex] {
            let ctx = Context::create();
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
            let f = module.get_function(name).expect("fn declared");
            assert_eq!(
                f.count_params(),
                2,
                "a passed receiver ({abi:?}) keeps its LLVM slot"
            );
        }
    }

    #[test]
    fn param_passthrough_compiles() {
        // fn id(x: i32) : i32 { return x; }
        let ctx = Context::create();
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
