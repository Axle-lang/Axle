//! Capturing-closure tests: the tier an environment is allocated in, the refusal
//! of tiers sema does not emit, the capture read inside a hoisted body, and the
//! release of a stack environment. Each assertion reads one function's body.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir::{
    Capture, CaptureMode, CaptureSource, ClosureEnvLayout, EnvTier, FunctionId, HirBlock,
    HirClosure, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId, ParamId,
};

use axle_codegen_kernel::ir::Context;

use crate::hir_codegen::compile_hir_to_module;
use crate::labels;

fn sp() -> Span {
    Span::dummy()
}

/// The body of `@name`, from its `define` line to the closing brace.
fn function_body(ir: &str, name: &str) -> String {
    let header = format!("@{name}(");
    let mut inside = false;
    let mut body = String::new();
    for line in ir.lines() {
        if !inside {
            inside = line.starts_with("define ") && line.contains(&header);
            continue;
        }
        if line == "}" {
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    assert!(
        !body.is_empty(),
        "no definition of @{name} in the IR:\n{ir}"
    );
    body
}

/// Compiles `hir` and answers the module's IR text, after verifying it.
fn module_ir(hir: &HirProgram) -> String {
    let ctx = Context::new();
    let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

/// A `Unit` function named `name` with `params` and `stmts` as its body.
fn unit_fn(name: &str, params: Vec<HirParameter>, stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: name.into(),
        params,
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(stmts, sp()),
        span: sp(),
        ..Default::default()
    }
}

fn i32_param() -> HirParameter {
    HirParameter {
        id: ParamId::new(0),
        name: "p".into(),
        ty: HirType::I32,
        ..Default::default()
    }
}

fn i64_param() -> HirParameter {
    HirParameter {
        id: ParamId::new(0),
        name: "k".into(),
        ty: HirType::I64,
        ..Default::default()
    }
}

/// The capture of the enclosing function's first parameter, held by value.
fn param_capture() -> Capture {
    Capture {
        source: CaptureSource::Param(ParamId::new(0)),
        ty: HirType::I32,
        mode: CaptureMode::ByValueCopy,
        refcount_on_capture: false,
        nullability: Default::default(),
    }
}

/// The hoisted body of a closure over one `i32` capture; its environment is the
/// trailing parameter the closure convention adds.
fn hoisted_fn() -> HirFunction {
    let mut hoisted = unit_fn(
        "hoisted",
        vec![],
        vec![HirStmt::new(HirStmtKind::Return(None), sp())],
    );
    hoisted.closure_env = Some(ClosureEnvLayout {
        field_tys: vec![HirType::I32],
    });
    hoisted
}

/// `make(p : i32)` creating a closure over `captures` in a `tier` environment.
fn closure_program(tier: EnvTier, captures: Vec<Capture>) -> HirProgram {
    let mut hir = HirProgram::new();
    hir.push_function(hoisted_fn());
    let closure = HirClosure {
        fid: FunctionId::new(0),
        captures,
        env_tier: tier,
        escape: Default::default(),
    };
    let creation = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Unit,
        HirExprKind::Closure(closure),
    );
    hir.push_function(unit_fn(
        "make",
        vec![i32_param()],
        vec![HirStmt::new(HirStmtKind::Expression(creation), sp())],
    ));
    hir
}

/// A heap environment is one `malloc`'d block owned by the closure value.
#[test]
fn test_closure_heap_environment_is_allocated_with_malloc() {
    let ir = module_ir(&closure_program(EnvTier::Heap, vec![param_capture()]));
    let body = function_body(&ir, "make");
    assert!(
        body.contains(&format!("@{}(", symbol::MALLOC)),
        "a heap environment is malloc'd in the creating frame — body:\n{body}"
    );
}

/// A stack environment is an entry-block alloca of the creating frame, so it
/// takes no heap call.
#[test]
fn test_closure_stack_environment_is_an_entry_alloca_without_malloc() {
    let ir = module_ir(&closure_program(EnvTier::Stack, vec![param_capture()]));
    let body = function_body(&ir, "make");
    assert!(
        body.contains(&format!("%{} = alloca", labels::LL_CLOSURE_ENV)),
        "a stack environment is an alloca named for the environment — body:\n{body}"
    );
    assert!(
        !body.contains(&format!("@{}(", symbol::MALLOC)),
        "a stack environment never reaches malloc — body:\n{body}"
    );
}

/// `Shared` is a reserved tier that sema never stamps, so reaching it is a
/// refusal and not a silent heap fallback.
#[test]
fn test_closure_shared_environment_tier_is_refused() {
    let hir = closure_program(EnvTier::Shared, vec![param_capture()]);
    let ctx = Context::new();
    assert!(
        compile_hir_to_module(&hir, &ctx, "t").is_err(),
        "a shared environment tier has no lowering"
    );
}

/// `EnvCapture` reads the environment of a hoisted body; in any other function
/// there is no environment to read and the lowering refuses.
#[test]
fn test_env_capture_outside_a_closure_body_is_refused() {
    let read = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::EnvCapture(0),
    );
    let mut hir = HirProgram::new();
    hir.push_function(unit_fn(
        "plain",
        vec![],
        vec![HirStmt::new(HirStmtKind::Expression(read), sp())],
    ));
    let ctx = Context::new();
    assert!(
        compile_hir_to_module(&hir, &ctx, "t").is_err(),
        "a capture read outside a closure body has no environment"
    );
}

/// The environment is the trailing parameter, after the declared ones. With one
/// `i64` parameter in front, the capture must load its `i32` field from the
/// second slot; reading the first slot would be a pointer-typed mismatch.
#[test]
fn test_env_capture_loads_its_field_from_the_trailing_environment_parameter() {
    let mut reader = unit_fn(
        "reader",
        vec![i64_param()],
        vec![HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::EnvCapture(0),
            ))),
            sp(),
        )],
    );
    reader.return_type = HirType::I32;
    reader.effective_return_type = HirType::I32;
    reader.closure_env = Some(ClosureEnvLayout {
        field_tys: vec![HirType::I32],
    });
    let mut hir = HirProgram::new();
    hir.push_function(reader);
    let ir = module_ir(&hir);
    let body = function_body(&ir, "reader");
    assert!(
        body.contains("load i32"),
        "the capture is loaded at its field type — body:\n{body}"
    );
    assert!(
        body.contains("ret i32"),
        "the loaded capture is the returned value — body:\n{body}"
    );
}

/// `DropClosureEnv` over a stack environment emits nothing: the frame reclaims it,
/// so no `free` of the environment appears in the body.
fn drop_env_program(tier: EnvTier) -> HirProgram {
    let release = HirStmt::new(
        HirStmtKind::DropClosureEnv {
            env_local: LocalId::new(0),
            tier,
            field_tys: vec![],
            owned_fields: vec![],
        },
        sp(),
    );
    let mut hir = HirProgram::new();
    hir.push_function(unit_fn("drop_env", vec![], vec![release]));
    hir
}

#[test]
fn test_drop_closure_env_on_the_stack_tier_emits_no_free() {
    let ir = module_ir(&drop_env_program(EnvTier::Stack));
    let body = function_body(&ir, "drop_env");
    assert!(
        !body.contains(&format!("@{}(", symbol::FREE)),
        "a stack environment is reclaimed with its frame — body:\n{body}"
    );
}

#[test]
fn test_drop_closure_env_on_the_shared_tier_is_refused() {
    let hir = drop_env_program(EnvTier::Shared);
    let ctx = Context::new();
    assert!(
        compile_hir_to_module(&hir, &ctx, "t").is_err(),
        "a shared environment tier has no release"
    );
}
