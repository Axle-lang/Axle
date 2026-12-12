//! Unit tests of the `discard` module.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, AsyncDropKind, HandedRelease, SpawnResult, SpawnRuntime,
};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::{HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::CodegenError;
use crate::labels;
use crate::test_support::fn_from_stmts;

fn sp() -> Span {
    Span::dummy()
}

fn class_def(name: &str) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: sp(),
        facts: Default::default(),
    }
}

/// A program declaring `Cell` with a registered destructor, and its id. A
/// dummy type is pushed first so the class never sits on the unresolved
/// sentinel id.
fn program_with_cell() -> (HirProgram, TypeId) {
    let mut hir = HirProgram::new();
    hir.push_type(class_def("Dummy"));
    let cell = hir.push_type(class_def("Cell"));
    let mut dtor = fn_from_stmts(
        "Cell::__dtor",
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Return(None), sp())],
    );
    dtor.params = vec![one_param(HirType::Ptr(None))];
    hir.push_function(dtor);
    (hir, cell)
}

fn one_param(ty: HirType) -> HirParameter {
    HirParameter {
        id: ParamId::new(0),
        name: "p".into(),
        ty,
        ..Default::default()
    }
}

fn read_param(ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        ty,
        HirExprKind::Param(ParamId::new(0)),
    )
}

/// Add `worker(p : ty) : ty { return p; }` and `launcher(p : ty)`, whose body
/// launches `worker(p)` through `runtime` with `result` stamped, then
/// compile the program.
fn compile_launch(
    hir: HirProgram,
    ty: HirType,
    runtime: SpawnRuntime,
    result: SpawnResult,
) -> Result<String, Vec<CodegenError>> {
    compile_launch_walking(hir, ty, runtime, result, None)
}

/// [`compile_launch`] with the node's `result_release` stamped as `walked`.
fn compile_launch_walking(
    mut hir: HirProgram,
    ty: HirType,
    runtime: SpawnRuntime,
    result: SpawnResult,
    walked: Option<HandedRelease>,
) -> Result<String, Vec<CodegenError>> {
    let mut worker = fn_from_stmts(
        "worker",
        ty.clone(),
        vec![HirStmt::new(
            HirStmtKind::Return(Some(read_param(ty.clone()))),
            sp(),
        )],
    );
    worker.params = vec![one_param(ty.clone())];
    let worker = hir.push_function(worker);
    let call = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        ty.clone(),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(worker),
            args: vec![read_param(ty.clone())],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let mut spawn = HirSpawn::launch(Box::new(call), runtime);
    spawn.set_result(result);
    spawn.set_result_release(walked);
    let launch = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::Spawn(spawn),
    );
    let mut launcher = fn_from_stmts(
        "launcher",
        HirType::Unit,
        vec![
            HirStmt::new(HirStmtKind::Expression(launch), sp()),
            HirStmt::new(HirStmtKind::Return(None), sp()),
        ],
    );
    launcher.params = vec![one_param(ty)];
    hir.push_function(launcher);

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "discard")?;
    module
        .verify()
        .expect("the launch and its thunk must verify");
    Ok(thunk_body(&module.ir_text()))
}

/// The text of the one spawn thunk's definition.
fn thunk_body(ir: &str) -> String {
    let name = format!("@{}(", symbol::spawn_thunk_name(1));
    let start = ir
        .match_indices(&name)
        .map(|(at, _)| at)
        .find(|&at| {
            ir[..at]
                .rsplit('\n')
                .next()
                .is_some_and(|line| line.starts_with("define"))
        })
        .unwrap_or_else(|| panic!("the launch must define its thunk — IR:\n{ir}"));
    let end = ir[start..]
        .find("\n}\n")
        .map_or(ir.len(), |len| start + len);
    ir[start..end].to_string()
}

fn owned(cell: TypeId) -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(cell)))
}

/// A thread's owned result is destructed and freed by the worker, and the
/// slot it would have widened into carries zero: nothing narrows it.
#[test]
fn test_discarded_owned_result_is_destructed_and_freed_in_the_thunk() {
    let (hir, cell) = program_with_cell();
    let release = SpawnResult::Discarded(Some(AsyncDropKind::Owned(Some(cell))));
    let body = compile_launch(hir, owned(cell), SpawnRuntime::OsThread, release)
        .expect("a discarded owned result must compile");
    assert!(
        body.contains("call void @\"Cell::__dtor\"(ptr"),
        "the discarded object's destructor must run in the worker:\n{body}"
    );
    assert!(
        body.contains(&format!("call void @{}(ptr", symbol::FREE)),
        "the discarded object must be freed in the worker:\n{body}"
    );
    assert!(
        body.contains("ret i64 0"),
        "a discarded result must not be widened into the slot:\n{body}"
    );
}

/// The null guard, the destructor and the free all read the address
/// selected to null when the target raised, never the call's value.
#[test]
fn test_discarded_release_reads_null_when_the_target_raised() {
    let (hir, cell) = program_with_cell();
    let release = SpawnResult::Discarded(Some(AsyncDropKind::Owned(Some(cell))));
    let body = compile_launch(hir, owned(cell), SpawnRuntime::OsThread, release)
        .expect("a discarded owned result must compile");
    assert!(
        body.contains(&format!("@{}(", symbol::HAS_EXCEPTION)),
        "the release must poll for a raised target:\n{body}"
    );
    let select = line_with(&body, |l| {
        l.contains(" = select i1 ") && l.contains("ptr null")
    })
    .unwrap_or_else(|| panic!("a raised target must select a null address:\n{body}"));
    let (selected, _) = select
        .trim_start()
        .split_once(" = ")
        .expect("a select names its value");
    let null_compare = format!("ptr {selected}, null");
    let guard = line_with(&body, |l| l.contains("icmp") && l.contains(&null_compare));
    assert!(
        guard.is_some(),
        "the null guard must test the selected address `{selected}`:\n{body}"
    );
    let operand = format!(" {selected})");
    for callee in [
        "@\"Cell::__dtor\"(".to_string(),
        format!("@{}(", symbol::FREE),
    ] {
        let call = line_with(&body, |l| l.contains(&callee))
            .unwrap_or_else(|| panic!("the release must reach `{callee}`:\n{body}"));
        assert!(
            call.contains(&operand),
            "`{callee}` must read the selected address `{selected}`:\n{body}"
        );
    }
}

/// The first line of `body` that `wanted` accepts.
fn line_with(body: &str, wanted: impl Fn(&str) -> bool) -> Option<&str> {
    body.lines().find(|line| wanted(line))
}

/// The same value handed on is widened for its consumer and released by
/// nobody here — the fate is the stamp's, not the runtime's or the type's.
#[test]
fn test_handed_owned_result_is_widened_not_released() {
    let (hir, cell) = program_with_cell();
    let body = compile_launch(hir, owned(cell), SpawnRuntime::Task, SpawnResult::Handed)
        .expect("a handed owned result must compile");
    assert!(
        !body.contains("ret i64 0"),
        "a handed-on object crosses the slot as its address, not as zero:\n{body}"
    );
    assert!(
        !body.contains("Cell::__dtor"),
        "the consumer owns a handed-on object; the worker must not destruct it:\n{body}"
    );
}

/// A discarded value with no release is left alone.
#[test]
fn test_discarded_result_without_a_release_is_left_alone() {
    let (hir, cell) = program_with_cell();
    let body = compile_launch(
        hir,
        owned(cell),
        SpawnRuntime::OsThreadCreated,
        SpawnResult::Discarded(None),
    )
    .expect("a discarded result with no release must compile");
    assert!(
        !body.contains("Cell::__dtor") && !body.contains(&format!("@{}(ptr", symbol::FREE)),
        "no release is stamped, so none may be emitted:\n{body}"
    );
    assert!(body.contains("ret i64 0"), "the slot carries zero:\n{body}");
}

/// A discarded `Shared<T>` drops its strong reference, and only the last
/// drop runs the destructor and frees the block.
#[test]
fn test_discarded_shared_result_drops_its_strong_reference() {
    let (hir, cell) = program_with_cell();
    let shared = HirType::HeapShared(Box::new(HirType::User(cell)));
    let release = SpawnResult::Discarded(Some(AsyncDropKind::Shared(Some(cell))));
    let body = compile_launch(hir, shared, SpawnRuntime::OsThread, release)
        .expect("a discarded shared result must compile");
    for callee in [symbol::REFCOUNT_DECREMENT, symbol::SHARED_FREE] {
        assert!(
            body.contains(&format!("@{callee}(ptr")),
            "a discarded strong reference must reach `{callee}`:\n{body}"
        );
    }
    assert!(
        body.contains("Cell::__dtor"),
        "the last drop destructs:\n{body}"
    );
}

/// A discarded `string` is freed through the runtime's string release.
#[test]
fn test_discarded_string_result_is_freed() {
    let (hir, _) = program_with_cell();
    let release = SpawnResult::Discarded(Some(AsyncDropKind::String));
    let body = compile_launch(hir, HirType::String, SpawnRuntime::OsThread, release)
        .expect("a discarded string result must compile");
    assert!(
        body.contains(&format!("@{}(ptr", symbol::STRING_FREE)),
        "a discarded string must be freed in the worker:\n{body}"
    );
}

/// A `T[]` result no runtime kind names is walked and freed by the worker,
/// behind the exception flag: the buffer of a target that raised is
/// undefined, so the release is skipped rather than handed a null.
#[test]
fn test_discarded_array_result_is_freed_behind_the_exception_flag() {
    let (hir, _) = program_with_cell();
    let array = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let walked = HandedRelease::Array(ArrayElementCleanup::None);
    let body = compile_launch_walking(
        hir,
        array,
        SpawnRuntime::OsThread,
        SpawnResult::Discarded(None),
        Some(walked),
    )
    .expect("a walked array result must compile");
    let poll = body
        .find(&format!("@{}(", symbol::HAS_EXCEPTION))
        .unwrap_or_else(|| panic!("the release must poll for a raised target:\n{body}"));
    let release = body
        .find(labels::LL_THUNK_RESULT_RELEASE_BB)
        .unwrap_or_else(|| panic!("the buffer must be released in the worker:\n{body}"));
    assert!(
        poll < release,
        "the release must sit behind the exception poll:\n{body}"
    );
    assert!(body.contains("ret i64 0"), "the slot carries zero:\n{body}");
}

/// The control: a discarded array with no stamped walk is left alone, which
/// is what the stamp's absence means.
#[test]
fn test_discarded_array_result_without_a_walk_is_left_alone() {
    let (hir, _) = program_with_cell();
    let array = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let body = compile_launch(
        hir,
        array,
        SpawnRuntime::OsThread,
        SpawnResult::Discarded(None),
    )
    .expect("an unstamped array result must compile");
    assert!(
        !body.contains(labels::LL_THUNK_RESULT_RELEASE_BB),
        "no walk is stamped, so none may be emitted:\n{body}"
    );
}

/// A release stamped on a value that is no pointer is a drift between sema
/// and codegen, reported as a typed error rather than a crash or a free of a
/// number.
#[test]
fn test_release_stamped_on_a_scalar_is_a_typed_error() {
    let (hir, _) = program_with_cell();
    let release = SpawnResult::Discarded(Some(AsyncDropKind::String));
    let errs = compile_launch(hir, HirType::I32, SpawnRuntime::OsThread, release)
        .expect_err("a release on an i32 result must be refused");
    assert!(!errs.is_empty(), "the refusal must carry an error");
}
