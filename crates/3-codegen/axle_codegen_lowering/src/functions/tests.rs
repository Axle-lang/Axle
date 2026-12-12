//! Unit tests of the `functions` module.

use axle_common::{Mutability, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, LocalId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirAllocStrategy, ParamAbiAttrs, SelfAbiKind, SlotClass};

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::HirBlock;

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;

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
    use axle_hir::expr::HirArenaAllocation;
    let ctx = Context::new();
    // Use a Struct so codegen has fields to work with for the alloc.
    let mut hir = HirProgram::new();
    let ty = hir.push_type(HirTypeDef::Struct {
        name: "Point".into(),
        fields: vec![axle_hir::program::HirField {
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
            ctor: Default::default(),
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

use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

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
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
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

fn param(idx: u32, name: &str, ty: HirType) -> axle_hir::program::HirParameter {
    axle_hir::program::HirParameter {
        id: ParamId::new(idx),
        name: name.into(),
        ty,
        ownership: OwnershipKind::default(),
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
        ..Default::default()
    }
}

/// Build the handle class `File` and register it as a stdlib handle.
fn handle_class(hir: &mut HirProgram) -> axle_hir_core::ids::TypeId {
    let ty = hir.push_type(HirTypeDef::Struct {
        name: "File".into(),
        fields: vec![axle_hir::program::HirField {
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
    let param = axle_hir::program::HirParameter {
        id: param_id,
        name: "x".into(),
        ty: HirType::I32,
        ownership: OwnershipKind::default(),
        span: Span::dummy(),
        slot_class: SlotClass::default(),
        abi_attrs: ParamAbiAttrs::default(),
        container_move: Default::default(),
        rc_convention: Default::default(),
        body_keep: Default::default(),
        nullability: Default::default(),
        passing: Default::default(),
        ..Default::default()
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

use axle_common::abi::symbol;

use axle_hir_exports::StdlibMetadata;

use crate::error::CodegenError;
use crate::{compile_hir_to_module_with_meta_and_opts, CodegenOptions};

/// Lowers `hir` under `opts`, verifies the module and returns its IR text.
fn ir_under(hir: &HirProgram, opts: CodegenOptions) -> String {
    let ctx = Context::new();
    let meta = StdlibMetadata::with_defaults();
    let module = compile_hir_to_module_with_meta_and_opts(hir, &ctx, "t", &meta, opts)
        .expect("must compile");
    module.verify().expect("valid IR");
    module.ir_text()
}

/// The `define` line of `name`, when the module defines it.
fn define_line<'a>(ir: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("@{name}(");
    ir.lines()
        .find(|line| line.starts_with("define") && line.contains(&needle))
}

/// Whether the module contains a `call` to `symbol`.
fn calls(ir: &str, symbol: &str) -> bool {
    let needle = format!("@{symbol}(");
    ir.lines()
        .any(|line| line.contains("call") && line.contains(&needle))
}

/// `exception name extends RuntimeException {}`, registered in the type table.
fn exception_def(name: &str) -> HirTypeDef {
    HirTypeDef::Exception {
        name: name.into(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        span: Span::dummy(),
    }
}

/// `fn f(x) : i32 { return x; }` with the parameter `p` in place of `x`.
fn returns_param_fn(
    name: &str,
    p: axle_hir::program::HirParameter,
) -> axle_hir::program::HirFunction {
    let read_param = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(
            HirStmtKind::Return(Some(read_param)),
            Span::dummy(),
        )],
        Span::dummy(),
    );
    let mut f = fn_with_body(name, HirType::I32, body);
    f.params = vec![p];
    f
}

/// A hand-built `main` whose effective return type stays at its `Unit` default
/// gets the promoted `i32` signature, so its fall-through must exit with the zero
/// that promotion implies. The fall-through reads the signature's type, not the
/// stamp that still says `Unit`, so it does not emit a bare `unreachable`.
#[test]
fn test_void_main_fixture_falling_off_the_end_returns_zero() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("main", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(
        ir.contains("call void @__axle_exit(i32 0)"),
        "IR was:\n{ir}"
    );
}

/// A void non-entry function that falls off its end returns through the exit
/// chain, not through the `unreachable` fallback reserved for non-void bodies.
#[test]
fn test_unit_function_falling_off_the_end_returns_void() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("probe_void", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(ir.contains("ret void"), "IR was:\n{ir}");
    assert!(!ir.contains("unreachable"), "IR was:\n{ir}");
}

/// The statement after a `return` in a void function is never lowered, so the
/// block carries exactly one terminator.
#[test]
fn test_early_return_in_void_function_emits_one_terminator() {
    let body = HirBlock::new(
        vec![
            HirStmt::new(HirStmtKind::Return(None), Span::dummy()),
            HirStmt::new(HirStmtKind::Return(None), Span::dummy()),
        ],
        Span::dummy(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(fn_with_body("probe_early", HirType::Unit, body));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert_eq!(ir.matches("ret void").count(), 1, "IR was:\n{ir}");
}

/// A native binding has no body, so its symbol is declared and never defined.
#[test]
fn test_native_function_is_declared_not_defined() {
    let mut hir = HirProgram::new();
    let mut f = bare_fn("axle_probe_native", HirType::I32);
    f.is_native = true;
    hir.push_function(f);
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(
        ir.lines()
            .any(|line| line.starts_with("declare") && line.contains("@axle_probe_native(")),
        "IR was:\n{ir}"
    );
    assert!(
        define_line(&ir, "axle_probe_native").is_none(),
        "IR was:\n{ir}"
    );
}

/// Every declaration is `nounwind`: an Axle throw is a polled return, so no
/// call site may assume its callee unwinds.
#[test]
fn test_user_function_is_declared_nounwind() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("probe_unwind", HirType::I32));
    let ir = ir_under(&hir, CodegenOptions::default());
    let define = define_line(&ir, "probe_unwind").expect("probe defined");
    let group = define
        .split_whitespace()
        .find(|token| token.starts_with('#'))
        .expect("the definition names an attribute group");
    let header = format!("attributes {group} =");
    let attrs = ir
        .lines()
        .find(|line| line.starts_with(&header))
        .expect("the attribute group is emitted");
    assert!(attrs.contains("nounwind"), "IR was:\n{ir}");
}

/// Under the internal-linkage default a user function is private to its unit.
#[test]
fn test_user_function_gets_internal_linkage_under_the_internal_default() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("probe_internal", HirType::Unit));
    let opts = CodegenOptions {
        internal_linkage_default: true,
        ..Default::default()
    };
    let ir = ir_under(&hir, opts);
    let define = define_line(&ir, "probe_internal").expect("probe defined");
    assert!(define.contains("internal"), "IR was:\n{ir}");
}

/// `main` stays visible to the linker even under the internal-linkage default.
#[test]
fn test_main_keeps_external_linkage_under_the_internal_default() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("main", HirType::Unit));
    let opts = CodegenOptions {
        internal_linkage_default: true,
        ..Default::default()
    };
    let ir = ir_under(&hir, opts);
    let define = define_line(&ir, "main").expect("main defined");
    assert!(!define.contains("internal"), "IR was:\n{ir}");
}

/// A program that uses SIMD initialises the dispatch table before user code.
#[test]
fn test_main_calls_simd_init_when_the_program_uses_simd() {
    let mut hir = HirProgram::new();
    hir.uses_simd = true;
    hir.push_function(bare_fn("main", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(calls(&ir, symbol::SIMD_INIT), "IR was:\n{ir}");
}

/// Without a SIMD use the table is never read, so `main` skips the call.
#[test]
fn test_main_skips_simd_init_when_the_program_uses_no_simd() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("main", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(!calls(&ir, symbol::SIMD_INIT), "IR was:\n{ir}");
}

/// `main` hands the runtime every exception class in one table call, and the
/// count argument is the number of classes.
#[test]
fn test_main_registers_the_exception_classes_with_their_count() {
    let mut hir = HirProgram::new();
    hir.uses_exceptions = true;
    hir.push_type(exception_def("Boom"));
    hir.push_function(bare_fn("main", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    let call = ir
        .lines()
        .find(|line| {
            line.contains("call")
                && line.contains(&format!("@{}(", symbol::REGISTER_EXCEPTION_CLASSES))
        })
        .expect("the registry call is emitted");
    assert!(call.contains("i64 1"), "IR was:\n{ir}");
}

/// A program that never uses `try`, `catch` or `throw` skips the registry even
/// when a class is declared, because the runtime never reads the table.
#[test]
fn test_main_skips_the_class_registry_when_no_exceptions_are_used() {
    let mut hir = HirProgram::new();
    hir.uses_exceptions = false;
    hir.push_type(exception_def("Boom"));
    hir.push_function(bare_fn("main", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(
        !calls(&ir, symbol::REGISTER_EXCEPTION_CLASSES),
        "IR was:\n{ir}"
    );
}

/// A by-address parameter is the caller's storage itself, which only an alloca
/// slot can name. A `Direct` slot for it is drift, refused as an internal error.
#[test]
fn test_by_address_param_with_direct_slot_is_internal_err() {
    let mut p = param(0, "x", HirType::I32);
    p.passing = axle_hir_core::verdict::ParamPassing::ByAddress;
    p.slot_class = SlotClass::Direct;
    let mut f = fn_with_body(
        "probe_by_address",
        HirType::Unit,
        HirBlock::empty(Span::dummy()),
    );
    f.params = vec![p];
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("a by-address parameter in a direct slot must fail");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "got {errs:?}"
    );
}

/// A read-only by-value parameter is used as the incoming value, so the body
/// allocates no slot for it.
#[test]
fn test_direct_by_value_param_gets_no_entry_alloca() {
    let mut p = param(0, "x", HirType::I32);
    p.slot_class = SlotClass::Direct;
    let mut hir = HirProgram::new();
    hir.push_function(returns_param_fn("probe_direct", p));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(!ir.contains("alloca i32"), "IR was:\n{ir}");
}

/// A mutable by-value parameter gets an entry alloca that the incoming value is
/// stored into, so later writes and reads go through that slot.
#[test]
fn test_alloca_by_value_param_is_stored_into_an_entry_alloca() {
    let p = param(0, "x", HirType::I32);
    let mut hir = HirProgram::new();
    hir.push_function(returns_param_fn("probe_alloca", p));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(ir.contains("alloca i32"), "IR was:\n{ir}");
    assert!(ir.contains("store i32"), "IR was:\n{ir}");
}

// `range` on a bounded integer parameter and result: what the lowering prints for
// the stamp sema writes, and every place it must print nothing.

use axle_common::IntKind;
use axle_hir_core::ty::{BoundedWindow, SlotWindow};

/// The `range` spelling of the window `0..28` on an `i32`, which every positive
/// case below prints.
const RANGE_0_TO_28: &str = "range(i32 0, 28)";

fn window_of(kind: IntKind, lo: i128, hi: i128) -> SlotWindow {
    SlotWindow {
        kind,
        window: BoundedWindow { lo, hi },
    }
}

fn bounded(base: HirType, lo: i128, hi: i128) -> HirType {
    HirType::bounded(base, BoundedWindow { lo, hi })
}

/// Options under which a function that is not an entry or an export is private
/// to the module — the build a whole program gets.
fn private_build() -> CodegenOptions {
    CodegenOptions {
        internal_linkage_default: true,
        ..Default::default()
    }
}

/// `fn probe(c : i32<0..28>) : i32 { return c; }` with the window stamp sema
/// writes on a parameter whose callers it proved checked.
fn bounded_param_fn(name: &str) -> HirFunction {
    let mut p = param(0, "c", bounded(HirType::I32, 0, 27));
    p.abi_attrs = ParamAbiAttrs {
        window: Some(window_of(IntKind::I32, 0, 27)),
        ..Default::default()
    };
    returns_param_fn(name, p)
}

/// A function returning the bounded type `ty` with `window` stamped on its
/// result, its body empty.
fn bounded_result_fn(name: &str, ty: HirType, window: Option<SlotWindow>) -> HirFunction {
    let mut f = bare_fn(name, ty);
    f.set_result_window(window);
    f
}

/// The `define` line of `name`, which prints the parameter and return attributes.
fn defined<'a>(ir: &'a str, name: &str) -> &'a str {
    define_line(ir, name).expect("the probe is defined")
}

#[test]
fn test_bounded_parameter_states_its_window_in_a_private_definition() {
    let mut hir = HirProgram::new();
    hir.push_function(bounded_param_fn("probe_window"));
    let ir = ir_under(&hir, private_build());
    assert!(
        defined(&ir, "probe_window").contains(&format!("i32 {RANGE_0_TO_28}")),
        "IR was:\n{ir}"
    );
}

#[test]
fn test_bounded_result_states_its_window_in_a_private_definition() {
    let mut hir = HirProgram::new();
    let ty = bounded(HirType::I32, 0, 27);
    let window = Some(window_of(IntKind::I32, 0, 27));
    hir.push_function(bounded_result_fn("probe_result", ty, window));
    let ir = ir_under(&hir, private_build());
    assert!(
        defined(&ir, "probe_result").contains(&format!("{RANGE_0_TO_28} i32")),
        "IR was:\n{ir}"
    );
}

/// Each window at its edge prints as the half-open set LLVM reads: a negative
/// lower bound signed, a window up to the type maximum wrapped to its end, a
/// single value a set of one, and the top of an unsigned type ending at zero.
#[test]
fn test_result_window_prints_at_every_edge_of_its_type() {
    let i64_max = i64::MAX as i128;
    let u64_max = u64::MAX as i128;
    for (base, kind, lo, hi, expected) in [
        (HirType::I8, IntKind::I8, -5, 4, "range(i8 -5, 5) i8"),
        (HirType::I32, IntKind::I32, 3, 3, "range(i32 3, 4) i32"),
        (
            HirType::I64,
            IntKind::I64,
            0,
            i64_max,
            "range(i64 0, -9223372036854775808) i64",
        ),
        (HirType::U8, IntKind::U8, 1, 255, "range(i8 1, 0) i8"),
        (
            HirType::U64,
            IntKind::U64,
            1,
            u64_max,
            "range(i64 1, 0) i64",
        ),
    ] {
        let mut hir = HirProgram::new();
        let f = bounded_result_fn(
            "probe_edge",
            bounded(base, lo, hi),
            Some(window_of(kind, lo, hi)),
        );
        hir.push_function(f);
        let ir = ir_under(&hir, private_build());
        assert!(
            defined(&ir, "probe_edge").contains(expected),
            "{kind:?} {lo}..={hi} must print `{expected}`; IR was:\n{ir}"
        );
    }
}

/// A window over the whole type is true and states nothing: LLVM rejects the
/// full set, so nothing is printed and the module still verifies.
#[test]
fn test_result_window_over_the_whole_type_prints_nothing() {
    let mut hir = HirProgram::new();
    let f = bounded_result_fn(
        "probe_whole",
        bounded(HirType::I8, -128, 127),
        Some(window_of(IntKind::I8, -128, 127)),
    );
    hir.push_function(f);
    let ir = ir_under(&hir, private_build());
    assert!(
        !defined(&ir, "probe_whole").contains("range("),
        "IR was:\n{ir}"
    );
}

/// A definition another object file may call states no window: the caller there
/// was never held to it.
#[test]
fn test_no_window_is_stated_on_a_definition_with_external_linkage() {
    let mut hir = HirProgram::new();
    hir.push_function(bounded_param_fn("probe_param"));
    let ty = bounded(HirType::I32, 0, 27);
    let window = Some(window_of(IntKind::I32, 0, 27));
    hir.push_function(bounded_result_fn("probe_result", ty, window));
    let ir = ir_under(&hir, CodegenOptions::default());
    for name in ["probe_param", "probe_result"] {
        assert!(!defined(&ir, name).contains("range("), "IR was:\n{ir}");
    }
}

/// The entry point is the runtime's to call, whatever the stamp says.
#[test]
fn test_no_window_is_stated_on_the_entry_point() {
    let mut hir = HirProgram::new();
    let ty = bounded(HirType::I32, 0, 27);
    let window = Some(window_of(IntKind::I32, 0, 27));
    hir.push_function(bounded_result_fn("main", ty, window));
    let ir = ir_under(&hir, private_build());
    assert!(!defined(&ir, "main").contains("range("), "IR was:\n{ir}");
}

/// An `extern "C"` export is callable from C, so no window is stated even
/// under the whole-program build and a stamp.
#[test]
fn test_no_window_is_stated_on_an_extern_c_export() {
    let mut export = bounded_param_fn("probe_export");
    export.c_export = true;
    export.set_result_window(Some(window_of(IntKind::I32, 0, 27)));
    let mut hir = HirProgram::new();
    hir.push_function(export);
    let ir = ir_under(&hir, private_build());
    assert!(
        !defined(&ir, "probe_export").contains("range("),
        "IR was:\n{ir}"
    );
}

/// The stamp is the only source: a bounded *type* nobody proved the callers of
/// states nothing, and a plain integer slot earns none.
#[test]
fn test_no_window_is_stated_without_the_stamp() {
    let unstamped = param(0, "c", bounded(HirType::I32, 0, 27));
    let plain = param(0, "c", HirType::I32);
    let mut hir = HirProgram::new();
    hir.push_function(returns_param_fn("probe_unstamped", unstamped));
    hir.push_function(returns_param_fn("probe_plain", plain));
    let ty = bounded(HirType::I32, 0, 27);
    hir.push_function(bounded_result_fn("probe_unstamped_result", ty, None));
    let ir = ir_under(&hir, private_build());
    for name in ["probe_unstamped", "probe_plain", "probe_unstamped_result"] {
        assert!(!defined(&ir, name).contains("range("), "IR was:\n{ir}");
    }
}

/// A window stamped on a slot LLVM lowered to a pointer, or to an integer of
/// another width, is dropped: the verifier rejects the attribute on either.
#[test]
fn test_no_window_is_stated_on_a_non_integer_or_mismatched_slot() {
    let mut text = param(0, "s", HirType::String);
    text.abi_attrs = ParamAbiAttrs {
        window: Some(window_of(IntKind::I32, 0, 27)),
        ..Default::default()
    };
    let mut wide = param(0, "w", HirType::I32);
    wide.abi_attrs = ParamAbiAttrs {
        window: Some(window_of(IntKind::I64, 0, 27)),
        ..Default::default()
    };
    let mut takes_text = bare_fn("probe_text", HirType::Unit);
    takes_text.params = vec![text];
    let mut hir = HirProgram::new();
    hir.push_function(takes_text);
    hir.push_function(returns_param_fn("probe_wide", wide));
    let ir = ir_under(&hir, private_build());
    for name in ["probe_text", "probe_wide"] {
        assert!(!defined(&ir, name).contains("range("), "IR was:\n{ir}");
    }
}

/// The profile build brackets a clean exit with the enter and exit hooks.
#[test]
fn test_profile_build_brackets_a_clean_exit_with_enter_and_exit_hooks() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("probe_prof", HirType::Unit));
    let opts = CodegenOptions {
        profile: true,
        ..Default::default()
    };
    let ir = ir_under(&hir, opts);
    assert!(calls(&ir, symbol::PROF_ENTER), "IR was:\n{ir}");
    assert!(calls(&ir, symbol::PROF_EXIT), "IR was:\n{ir}");
}

/// An ordinary build carries no profiler call, so its cost is nil.
#[test]
fn test_default_build_emits_no_profile_hooks() {
    let mut hir = HirProgram::new();
    hir.push_function(bare_fn("probe_plain", HirType::Unit));
    let ir = ir_under(&hir, CodegenOptions::default());
    assert!(!calls(&ir, symbol::PROF_ENTER), "IR was:\n{ir}");
    assert!(!calls(&ir, symbol::PROF_EXIT), "IR was:\n{ir}");
}
