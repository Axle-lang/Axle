//! IR guards for a launch's argument handover, its one-thunk-per-shape cache,
//! and the release pair the task door is handed.
//!
//! Hand-built HIR: each test states the handover sema would stamp and reads
//! back what codegen transcribed. The sema half has its own tests beside the
//! stamp, and the run-time half is the corpus's spawn-argument samples.

use axle_common::abi::{self, symbol};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, CountSource, HandedRelease, SlotDropKind, SpawnResult, SpawnRuntime,
    UnconsumedArray, ValueRelease,
};

use axle_hir::expr::{ArgHandover, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::{HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::test_support::fn_from_stmts;

fn sp() -> Span {
    Span::dummy()
}

/// A program declaring `Cell` with a registered destructor. A dummy type is
/// pushed first so the class never sits on the unresolved sentinel id.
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

fn owned(cell: TypeId) -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(cell)))
}

fn shared(cell: TypeId) -> HirType {
    HirType::HeapShared(Box::new(HirType::User(cell)))
}

/// One launch of `worker(p)` with the handover `handover` stamped on its one
/// argument and, for a task, `unclaimed` as its result's release.
struct Launch {
    runtime: SpawnRuntime,
    handover: ArgHandover,
    unclaimed: Option<ValueRelease>,
}

impl Launch {
    fn task(handover: ArgHandover) -> Self {
        Self {
            runtime: SpawnRuntime::Task,
            handover,
            unclaimed: None,
        }
    }
}

/// Add `worker(p : ty)` and `launcher(p : ty)`, whose body runs every launch
/// in `launches` in order, then compile and return the module's IR.
fn compile_launches(mut hir: HirProgram, ty: HirType, launches: Vec<Launch>) -> String {
    let mut worker = fn_from_stmts(
        "worker",
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Return(None), sp())],
    );
    worker.params = vec![one_param(ty.clone())];
    let worker = hir.push_function(worker);
    let mut stmts: Vec<HirStmt> = launches
        .into_iter()
        .map(|launch| {
            let call = HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(worker),
                    args: vec![read_param(ty.clone())],
                    callee_span: sp(),
                    effect: Default::default(),
                }),
            );
            let mut spawn = HirSpawn::launch(Box::new(call), launch.runtime);
            spawn.set_handover(vec![launch.handover]);
            if launch.runtime.is_pooled() {
                spawn.set_result(SpawnResult::Handed {
                    unclaimed: launch.unclaimed,
                });
            }
            let node = HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::Spawn(spawn),
            );
            HirStmt::new(HirStmtKind::Expression(node), sp())
        })
        .collect();
    stmts.push(HirStmt::new(HirStmtKind::Return(None), sp()));
    let mut launcher = fn_from_stmts("launcher", HirType::Unit, stmts);
    launcher.params = vec![one_param(ty)];
    hir.push_function(launcher);

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "handover")
        .unwrap_or_else(|errs| panic!("the launches must compile: {errs:?}"));
    module
        .verify()
        .expect("the launches and thunks must verify");
    module.ir_text()
}

/// How many thunk bodies the module defines.
fn thunk_definitions(ir: &str) -> usize {
    ir.lines()
        .filter(|l| l.starts_with("define") && l.contains("__axle_spawn_thunk_"))
        .count()
}

/// The text of the `n`th thunk definition (1-based, in the order emitted).
fn thunk_body(ir: &str, n: u32) -> String {
    let name = format!("@{}(", symbol::spawn_thunk_name(n));
    let start = ir
        .match_indices(&name)
        .map(|(at, _)| at)
        .find(|&at| {
            ir[..at]
                .rsplit('\n')
                .next()
                .is_some_and(|line| line.starts_with("define"))
        })
        .unwrap_or_else(|| panic!("thunk {n} must be defined — IR:\n{ir}"));
    let end = ir[start..]
        .find("\n}\n")
        .map_or(ir.len(), |len| start + len);
    ir[start..end].to_string()
}

/// The text of the module's one function releasing handed-over arguments.
fn release_body(ir: &str) -> String {
    definition_of(ir, symbol::SPAWN_RELEASE_PREFIX)
        .unwrap_or_else(|| panic!("a release function must be defined — IR:\n{ir}"))
}

/// The call a thunk or a reclaim makes to release what it was handed.
fn released_through() -> String {
    format!("call void @{}", symbol::SPAWN_RELEASE_PREFIX)
}

/// The text of the first definition whose name starts with `prefix`.
fn definition_of(ir: &str, prefix: &str) -> Option<String> {
    let start = ir
        .lines()
        .scan(0, |offset, line| {
            let at = *offset;
            *offset += line.len() + 1;
            Some((at, line))
        })
        .find(|(_, line)| line.starts_with("define") && line.contains(prefix))
        .map(|(at, _)| at)?;
    let end = ir[start..]
        .find("\n}\n")
        .map_or(ir.len(), |len| start + len);
    Some(ir[start..end].to_string())
}

/// The text of `launcher`'s definition.
fn launcher_body(ir: &str) -> String {
    let start = ir
        .find("@launcher(")
        .unwrap_or_else(|| panic!("launcher must be defined — IR:\n{ir}"));
    let end = ir[start..]
        .find("\n}\n")
        .map_or(ir.len(), |len| start + len);
    ir[start..end].to_string()
}

/// Two launches of one shape share one body.
#[test]
fn test_two_launches_of_one_shape_share_one_thunk() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        owned(cell),
        vec![
            Launch::task(ArgHandover::Lent),
            Launch::task(ArgHandover::Lent),
        ],
    );
    assert_eq!(
        thunk_definitions(&ir),
        1,
        "two `spawn worker(p)` sites must reuse one thunk:\n{ir}"
    );
}

/// The same callee launched with two different argument fates needs two
/// bodies: sharing one would release the lent object or leak the handed one.
#[test]
fn test_launches_differing_in_an_argument_fate_get_two_thunks() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        owned(cell),
        vec![
            Launch::task(ArgHandover::Lent),
            Launch::task(ArgHandover::Transferred(HandedRelease::Object(Some(cell)))),
        ],
    );
    assert_eq!(thunk_definitions(&ir), 2, "two fates, two bodies:\n{ir}");
    let lent = thunk_body(&ir, 1);
    let handed = thunk_body(&ir, 2);
    assert!(
        !lent.contains(symbol::SPAWN_RELEASE_PREFIX),
        "a lent object is the frame's; its thunk releases nothing:\n{lent}"
    );
    assert!(
        handed.contains(&released_through()),
        "a handed object is released once the target returns:\n{handed}"
    );
    let release = release_body(&ir);
    assert!(
        release.contains("call void @\"Cell::__dtor\"(ptr")
            && release.contains(&format!("call void @{}(ptr", symbol::FREE)),
        "a handed object is destructed and freed by the worker:\n{release}"
    );
}

/// A co-owned `Shared<T>` the frame keeps is raised at the launch and dropped
/// in the worker; one handed over is only dropped.
#[test]
fn test_co_owned_shared_argument_is_raised_by_the_frame_and_dropped_by_the_worker() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        shared(cell),
        vec![Launch::task(ArgHandover::CoOwned {
            class: Some(cell),
            count: CountSource::Raised,
        })],
    );
    let launcher = launcher_body(&ir);
    let raise = launcher
        .find("atomicrmw add")
        .unwrap_or_else(|| panic!("the frame must raise the count:\n{launcher}"));
    let door = launcher
        .find(&format!("@{}(", symbol::TASK_SPAWN_RELEASING))
        .unwrap_or_else(|| panic!("the launch must reach the task door:\n{launcher}"));
    assert!(
        raise < door,
        "the count is raised before the task can run:\n{launcher}"
    );
    let thunk = thunk_body(&ir, 1);
    assert!(
        thunk.contains(&released_through()),
        "the worker releases its arguments once the target returns:\n{thunk}"
    );
    let release = release_body(&ir);
    assert!(
        release.contains("atomicrmw sub"),
        "the worker drops its reference:\n{release}"
    );
}

/// A handed-over count is not raised a second time.
#[test]
fn test_handed_shared_count_is_not_raised_by_the_frame() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        shared(cell),
        vec![Launch::task(ArgHandover::CoOwned {
            class: Some(cell),
            count: CountSource::Handed,
        })],
    );
    let launcher = launcher_body(&ir);
    assert!(
        !launcher.contains("atomicrmw add"),
        "a handed count already belongs to the task:\n{launcher}"
    );
    assert!(thunk_body(&ir, 1).contains(&released_through()));
    assert!(release_body(&ir).contains("atomicrmw sub"));
}

/// The argument block is released before the target runs, and no release
/// fence precedes the launch.
#[test]
fn test_args_block_is_freed_before_the_target_and_no_fence_precedes_the_launch() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(hir, owned(cell), vec![Launch::task(ArgHandover::Lent)]);
    let thunk = thunk_body(&ir, 1);
    let freed = thunk
        .find(&format!("@{}(", symbol::SPAWN_ARGS_FREE))
        .unwrap_or_else(|| panic!("the thunk frees the block:\n{thunk}"));
    let called = thunk
        .find("@worker(")
        .unwrap_or_else(|| panic!("the thunk calls the target:\n{thunk}"));
    assert!(
        freed < called,
        "the block is freed before the call:\n{thunk}"
    );
    assert!(
        !launcher_body(&ir).contains("fence release"),
        "the runtime's publication orders the block; no fence:\n{ir}"
    );
}

/// A task launch hands the runtime the release of a result nobody consumes:
/// the kind's discriminant and the class destructor.
#[test]
fn test_task_door_carries_the_unclaimed_result_release() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        owned(cell),
        vec![Launch {
            runtime: SpawnRuntime::Task,
            handover: ArgHandover::Lent,
            unclaimed: Some(ValueRelease::Slot(SlotDropKind::Owned(Some(cell)))),
        }],
    );
    let launcher = launcher_body(&ir);
    let call = launcher
        .lines()
        .find(|l| l.contains(&format!("@{}(", symbol::TASK_SPAWN_RELEASING)))
        .unwrap_or_else(|| panic!("the task door must be reached:\n{launcher}"));
    assert!(
        call.contains(&format!("i64 {}", abi::SLOT_DROP_OWNED))
            && call.contains("@\"Cell::__dtor\""),
        "the door must carry the owned kind and the class destructor: {call}"
    );
}

/// An array has no primitive: the door names the function emitted for its shape,
/// which walks the slots and frees the buffer.
#[test]
fn test_task_door_names_the_function_that_releases_an_unclaimed_array() {
    let (hir, cell) = program_with_cell();
    let array = HirType::Array {
        elem: Box::new(owned(cell)),
        size: ArraySize::Dynamic,
    };
    let ir = compile_launches(
        hir,
        array.clone(),
        vec![Launch {
            runtime: SpawnRuntime::Task,
            handover: ArgHandover::Lent,
            unclaimed: Some(ValueRelease::Array(Box::new(UnconsumedArray {
                array,
                element_cleanup: ArrayElementCleanup::DtorThenFree(cell),
            }))),
        }],
    );
    let released_by = format!("i64 {}, ptr @", abi::SLOT_DROP_ARRAY);
    let launcher = launcher_body(&ir);
    let (_, after) = launcher
        .split_once(&released_by)
        .unwrap_or_else(|| panic!("the door names no array release:\n{ir}"));
    let release: String = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    assert!(
        release.starts_with(symbol::ARRAY_DROP_THUNK_PREFIX),
        "{release}"
    );
    assert!(
        ir.contains(&format!("define internal void @{release}(")),
        "the door names a function nobody defines: {release}\n{ir}"
    );
}

/// An OS-thread launch reaches its own door, which takes no release pair.
#[test]
fn test_thread_door_takes_no_release_pair() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        owned(cell),
        vec![Launch {
            runtime: SpawnRuntime::OsThread,
            handover: ArgHandover::Lent,
            unclaimed: None,
        }],
    );
    assert!(
        !ir.contains(&format!("call i64 @{}(", symbol::TASK_SPAWN_RELEASING)),
        "a thread never reaches the task door:\n{ir}"
    );
}

/// How many reclaim functions the module defines.
fn reclaim_definitions(ir: &str) -> usize {
    ir.lines()
        .filter(|l| l.starts_with("define") && l.contains(symbol::SPAWN_RECLAIM_PREFIX))
        .count()
}

/// The text of the module's one reclaim function.
fn reclaim_body(ir: &str) -> String {
    definition_of(ir, symbol::SPAWN_RECLAIM_PREFIX)
        .unwrap_or_else(|| panic!("a reclaim function must be defined — IR:\n{ir}"))
}

/// Every door is handed the reclaim of the block it publishes: a refused
/// launch runs no worker, and without it the raised count and the block are
/// left with nobody. No test of the handle follows the launch — the door calls
/// the reclaim itself.
#[test]
fn test_launch_door_is_handed_the_reclaim_of_its_block() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        shared(cell),
        vec![Launch::task(ArgHandover::CoOwned {
            class: Some(cell),
            count: CountSource::Raised,
        })],
    );
    let launcher = launcher_body(&ir);
    let door = launcher
        .lines()
        .find(|l| l.contains(&format!("@{}(", symbol::TASK_SPAWN_RELEASING)))
        .unwrap_or_else(|| panic!("the launch must reach the task door:\n{launcher}"));
    assert!(
        door.contains(&format!("ptr @{}", symbol::SPAWN_RECLAIM_PREFIX)),
        "the door must be handed the reclaim: {door}"
    );
    assert!(
        !launcher.contains("icmp eq i64"),
        "the frame does not test the handle; the door reclaims:\n{launcher}"
    );

    let reclaim = reclaim_body(&ir);
    assert!(
        reclaim.contains(&format!("@{}(", symbol::SPAWN_ARGS_FREE)),
        "the reclaim frees the argument block:\n{reclaim}"
    );
    assert!(
        reclaim.contains(&released_through()),
        "the reclaim releases what the worker would have:\n{reclaim}"
    );
    assert!(
        release_body(&ir).contains("atomicrmw sub"),
        "which drops the count the frame raised for the task:\n{ir}"
    );
}

/// A transferred object has no owner left once the launch is refused: the
/// reclaim releases it the way the worker would have.
#[test]
fn test_refused_launch_releases_a_transferred_object() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        owned(cell),
        vec![Launch::task(ArgHandover::Transferred(
            HandedRelease::Object(Some(cell)),
        ))],
    );
    let reclaim = reclaim_body(&ir);
    assert!(
        reclaim.contains(&released_through()),
        "a handed object is released by the reclaim:\n{reclaim}"
    );
    let release_bodies = ir
        .lines()
        .filter(|l| l.starts_with("define") && l.contains(symbol::SPAWN_RELEASE_PREFIX))
        .count();
    assert_eq!(
        release_bodies, 1,
        "the thunk and the reclaim share one release body:\n{ir}"
    );
}

/// The control: a lent argument stays the frame's. The reclaim frees the block
/// and touches nothing the frame still releases itself.
#[test]
fn test_refused_launch_leaves_a_lent_argument_to_the_frame() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(hir, owned(cell), vec![Launch::task(ArgHandover::Lent)]);
    let reclaim = reclaim_body(&ir);
    assert!(
        reclaim.contains(&format!("@{}(", symbol::SPAWN_ARGS_FREE)),
        "the block is freed whatever the arguments owe:\n{reclaim}"
    );
    assert!(
        !ir.contains(symbol::SPAWN_RELEASE_PREFIX),
        "a lent object is released by its frame; no release body exists:\n{ir}"
    );
}

/// Launches of one argument shape share one reclaim function, whichever door
/// they go through — a created thread's included, which keeps it for `run()`.
#[test]
fn test_launches_of_one_argument_shape_share_one_reclaim() {
    let (hir, cell) = program_with_cell();
    let ir = compile_launches(
        hir,
        owned(cell),
        vec![
            Launch::task(ArgHandover::Lent),
            Launch {
                runtime: SpawnRuntime::OsThread,
                handover: ArgHandover::Lent,
                unclaimed: None,
            },
            Launch {
                runtime: SpawnRuntime::OsThreadCreated,
                handover: ArgHandover::Lent,
                unclaimed: None,
            },
        ],
    );
    assert_eq!(reclaim_definitions(&ir), 1, "one shape, one reclaim:\n{ir}");
    let handed = launcher_body(&ir)
        .matches(&format!("ptr @{}", symbol::SPAWN_RECLAIM_PREFIX))
        .count();
    assert_eq!(handed, 3, "each door is handed it:\n{ir}");
}

/// A program declaring the trait `Shape` and its one declarer `Cell`, which
/// has a registered destructor: the shape a `Shape` release dispatches over.
fn program_with_trait_over_cell() -> (HirProgram, TypeId) {
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;

    let mut hir = HirProgram::new();
    hir.push_type(class_def("Dummy"));
    let shape = hir.push_type(HirTypeDef::Trait {
        name: "Shape".into(),
        type_params: vec![],
        methods: vec![],
        extends: vec![],
        span: sp(),
    });
    let cell = hir.push_type(class_def("Cell"));
    hir.push_function(HirFunction {
        name: "Cell::__dtor".into(),
        kind: HirFunctionKind::Destructor {
            class: cell,
            self_param: ParamId::new(0),
        },
        params: vec![one_param(HirType::Ptr(None))],
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });
    hir.trait_impl_closure.insert(shape, vec![cell]);
    (hir, shape)
}

/// A `Trait` argument handed to the task is released by the worker through
/// the trait's tag dispatch — the concrete class is a run-time fact — and not
/// by a free of the bare pointer, which would skip the destructor.
#[test]
fn test_transferred_trait_argument_is_released_by_the_tag_dispatch() {
    let (hir, shape) = program_with_trait_over_cell();
    let ty = HirType::TraitObject {
        trait_id: shape,
        args: vec![],
    };
    let ir = compile_launches(
        hir,
        ty,
        vec![Launch::task(ArgHandover::Transferred(
            HandedRelease::Trait(shape),
        ))],
    );
    assert!(
        thunk_body(&ir, 1).contains(&released_through()),
        "the worker releases what it was handed:\n{ir}"
    );
    let release = release_body(&ir);
    assert!(
        release.contains("switch") && release.contains("call void @\"Cell::__dtor\"(ptr"),
        "the release dispatches on the type tag and runs the class destructor:\n{release}"
    );
}
