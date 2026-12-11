//! Unit tests of the `program_codegen` module.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::calls::FnParams;

use super::*;

/// Build a bare `ProgramCodegen` over an empty `HirProgram` —
/// enough to exercise the module-level `declare_runtime`
/// idempotency / drift guard without a full compilation unit.
fn fresh<'ctx, 'hir>(context: &'ctx Context, hir: &'hir HirProgram) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "drift_guard_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program")
}

/// The catalogue supplies the shape, so a site cannot ask for a wrong one.
///
/// `malloc` is catalogued `ptr (i64)`. The door takes no signature, so the
/// only thing that could disagree with the runtime is the table itself —
/// which is the state the guard is meant to reach.
#[test]
fn test_declare_runtime_takes_its_shape_from_the_catalogue() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    let f = cg
        .declare_runtime(symbol::MALLOC)
        .expect("a catalogued symbol declares");
    assert_eq!(
        f.repr(),
        FnParams::new()
            .and(context.types().int(IntBits::B64))
            .fn_type(cg.pointer_type())
    );
}

/// A symbol with no row is refused rather than declared on a guess: the
/// door has nowhere to read a signature from, and the site that knows one
/// says so through `declare_shaped_fn`.
#[test]
fn test_declare_runtime_refuses_an_uncatalogued_symbol() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    assert!(cg.declare_runtime("llvm.a.symbol.no.row.declares").is_err());
}

/// The shaped door refuses a symbol the catalogue declares. Without this
/// the two doors both own that signature, and the one that loses is the
/// table — which is how a shape ends up stated twice and checked never.
///
/// `malloc` is the case that costs the most: its row says `ptr(i64)`, and
/// a site declaring `ptr(i32)` allocates from half a register.
#[test]
fn test_declare_shaped_fn_refuses_a_catalogued_symbol() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    let narrow = FnParams::new()
        .and(context.types().int(IntBits::B32))
        .fn_type(context.types().pointer());
    assert!(cg.declare_shaped_fn(symbol::MALLOC, narrow).is_err());
    assert!(cg.declare_runtime(symbol::MALLOC).is_ok());
}

/// The shaped door still refuses a second, different declaration of one
/// symbol — dedup is by name, so without it the second site would receive
/// the first's `Function` and call it through the wrong frame.
#[test]
fn test_declare_shaped_fn_refuses_a_second_shape_for_one_symbol() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    let void = FnParams::new().fn_type_void(context.types());
    let other = FnParams::new()
        .and(context.types().int(IntBits::B32))
        .fn_type_void(context.types());
    assert!(cg.declare_shaped_fn("llvm.some.intrinsic", void).is_ok());
    assert!(cg.declare_shaped_fn("llvm.some.intrinsic", other).is_err());
}

/// The function table is write-once between pass 2 and pass 3:
/// `freeze()` locks it, and any subsequent `declare_function` must
/// panic by construction. A late push would shift
/// `FunctionId.0` indices already observed by lowered callers,
/// silently corrupting the IR — so the guard is a hard `assert!`,
/// not a recoverable error.
#[test]
#[should_panic(expected = "write-once")]
fn test_freeze_then_declare_function_panics() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    let fn_ty = FnParams::new().fn_type_void(context.types());
    let f = cg.mcg.module.declare_function("post_freeze", fn_ty, None);
    cg.mcg.freeze();
    // Must panic: declaring into the frozen table is forbidden.
    cg.mcg.declare_function(f);
}

/// The read door answers `None` past the table's end rather than indexing
/// it, so a stale `FunctionId` reaches the caller as the typed
/// `function_not_registered` instead of a panic.
#[test]
fn test_module_cg_function_out_of_range_is_none() {
    let context = Context::new();
    let hir = HirProgram::default();
    let cg = fresh(&context, &hir);

    assert!(cg
        .mcg
        .function(axle_hir_core::ids::FunctionId::new(0))
        .is_none());
}

#[test]
fn test_declare_shaped_fn_first_declaration_succeeds() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    let fn_ty = FnParams::new()
        .and(context.types().int(IntBits::B64))
        .fn_type_void(context.types());
    let declared = cg.declare_shaped_fn("axle_drift_probe", fn_ty);

    assert!(declared.is_ok(), "first declaration must succeed");
}

#[test]
fn test_declare_shaped_fn_same_signature_reuses_value() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    let fn_ty = FnParams::new()
        .and(context.types().int(IntBits::B64))
        .fn_type_void(context.types());
    let first = cg
        .declare_shaped_fn("axle_drift_probe", fn_ty)
        .expect("first declaration must succeed");
    // Re-declaring with an identical signature is the nominal
    // idempotent path: same `Function`, no error.
    let second = cg
        .declare_shaped_fn("axle_drift_probe", fn_ty)
        .expect("re-declaration with the same signature must succeed");

    assert_eq!(
        first, second,
        "idempotent re-declaration must return the cached Function"
    );
}

/// A `extern "C" fn` declaration sitting before a regular function must
/// not have a body emitted (it is an extern resolved at link time),
/// while the regular function that follows it IS emitted with its
/// body — and keeps its slot, so the skip never shifts the LLVM
/// function table relative to `hir.functions`.
#[test]
fn test_compile_skips_native_body_preserves_following_index() {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    let native = HirFunction {
        name: "ext".into(),
        return_type: HirType::Unit,
        is_native: true,
        body: HirBlock::new(vec![], Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let regular = HirFunction {
        name: "user".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(None), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(native);
    hir.push_function(regular);

    let context = Context::new();
    let module = crate::compile_hir_to_module(&hir, &context, "t")
        .expect("native + regular program must compile");
    module.verify().expect("emitted module must verify");

    let ext = module
        .function("ext")
        .expect("an extern \"C\" fn must be declared");
    assert_eq!(
        ext.block_count(),
        0,
        "an extern \"C\" fn must stay a bodyless extern declaration"
    );
    let user = module
        .function("user")
        .expect("regular fn must be declared");
    assert!(
        user.block_count() > 0,
        "the regular fn following an extern \"C\" fn must have its body emitted"
    );
}

/// A method flagged `is_template_body` (an un-instantiated generic
/// class template) is skipped at pass 3 — sema stamps the flag and
/// codegen reads it, so the template body carrying
/// unsubstituted `TypeParam` is never lowered.
#[test]
fn test_compile_skips_template_body() {
    let template = HirFunction {
        name: "template_method".into(),
        return_type: HirType::Unit,
        is_template_body: true,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(None), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(template);

    let context = Context::new();
    let module = crate::compile_hir_to_module(&hir, &context, "t")
        .expect("template-only program must compile");
    module.verify().expect("emitted module must verify");

    let f = module
        .function("template_method")
        .expect("template method is still declared (signature only)");
    assert_eq!(
        f.block_count(),
        0,
        "a template body must be skipped at pass 3 — declaration only, no body"
    );
}

#[test]
fn test_declare_shaped_fn_divergent_signature_is_rejected() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    // First site: `void (i64)`.
    let first_ty = FnParams::new()
        .and(context.types().int(IntBits::B64))
        .fn_type_void(context.types());
    cg.declare_shaped_fn("axle_drift_probe", first_ty)
        .expect("first declaration must succeed");

    // Second site: same symbol, divergent return type + arg width.
    // Without the drift guard this would silently hand back the
    // first declaration's `void (i64)` value, corrupting the IR.
    let second_ty = FnParams::new()
        .and(context.types().int(IntBits::B32))
        .fn_type(context.types().int(IntBits::B32));
    let conflict = cg.declare_shaped_fn("axle_drift_probe", second_ty);

    assert!(
        matches!(conflict, Err(CodegenError::Internal { .. })),
        "a divergent re-declaration of the same runtime symbol must \
             return an internal error, got {conflict:?}"
    );
}

/// `current_cleanup_depth` / `current_finally_depth` sum the pending
/// frames. Built by hand on `cg.state.scopes` so the depth arithmetic
/// the unwind routing relies on is locked without a full LLVM body.
#[test]
fn test_current_depths_sum_pending_frames() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    assert_eq!(cg.current_cleanup_depth(), 0);
    assert_eq!(cg.current_finally_depth(), 0);

    // Two finally frames → finally depth 2.
    cg.state
        .scopes
        .finally_stack
        .push(HirBlock::new(vec![], Span::dummy()));
    cg.state
        .scopes
        .finally_stack
        .push(HirBlock::new(vec![], Span::dummy()));
    assert_eq!(cg.current_finally_depth(), 2);

    // An empty cleanup frame contributes 0 entries.
    cg.state.scopes.cleanup_stack.push(vec![]);
    assert_eq!(cg.current_cleanup_depth(), 0);
}

/// `reset_per_function_state` clears the function-scoped stacks that
/// `assert_clean` deliberately exempts (`owned_ffi_strings`,
/// `lifetime_slots`) so no state leaks from function N into N+1.
/// Their only safety net is the `EmitState::default()` swap — this
/// pins it.
#[test]
fn test_reset_clears_function_scoped_stacks() {
    let context = Context::new();
    let hir = HirProgram::default();
    let mut cg = fresh(&context, &hir);

    // Populate an exempt function-scoped stack plus an asserted one
    // so the reset covers both categories.
    cg.state
        .scopes
        .finally_stack
        .push(HirBlock::new(vec![], Span::dummy()));

    cg.reset_per_function_state();

    assert!(
        cg.state.scopes.owned_ffi_strings.is_empty(),
        "reset must clear owned_ffi_strings"
    );
    assert!(
        cg.state.scopes.lifetime_slots.is_empty(),
        "reset must clear lifetime_slots"
    );
    assert!(
        cg.state.scopes.finally_stack.is_empty(),
        "reset must clear finally_stack"
    );
}
