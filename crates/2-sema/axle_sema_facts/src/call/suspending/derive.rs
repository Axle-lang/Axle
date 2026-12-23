//! The fixpoint: from the bodies that wait in their own right to every caller
//! that shares their stack.
//!
//! Entry: a program and how a trait slot reaches its bodies. Exit: the finished
//! [`SuspendingFrames`].

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::graph::cfg::{CfgError, CfgGraph};

use crate::call::edge::CallEdge;
use crate::call::from_hir::{self, EdgeSemantics, TraitPolicy};

use super::seed::frame_parks;
use super::stack_needs::StackNeeds;
use super::SuspendingFrames;

/// Which functions of `program` wait on their own frame, and what each needs.
pub fn derive(program: &HirProgram, traits: TraitPolicy<'_>) -> Result<SuspendingFrames, CfgError> {
    derive_with_known_parks(program, traits, &HashSet::new())
}

/// [`derive`], where the functions in `known_to_park` wait too.
///
/// For the stdlib build: a sibling module's wrapper around a parking native is
/// a bodiless import declaring nothing, so the modules are derived again until
/// no new one is found.
///
/// `Err` is the graph build's, handed on: either default would accept a bad
/// program or refuse a good one.
pub fn derive_with_known_parks(
    program: &HirProgram,
    traits: TraitPolicy<'_>,
    known_to_park: &HashSet<FunctionId>,
) -> Result<SuspendingFrames, CfgError> {
    let sites = from_hir::build(program, EdgeSemantics::CallerFrameOnly, traits)?;

    let suspends = frames_reaching(program, &sites.graph, |f, _| {
        frame_parks(f) || known_to_park.contains(&f.id)
    });
    let unnameable = frames_reaching(program, &sites.graph, |_, position| {
        sites.unresolved[position]
            .iter()
            .copied()
            .any(CallEdge::is_unnameable_frame)
    });

    let mut frames = SuspendingFrames {
        suspends,
        unnameable,
        needs_stack: HashMap::new(),
        ctors: sites.ctors,
        dtors: sites.dtors,
    };
    // Read with `needs_stack` still empty: a call to a body that needs a stack
    // looks awaitable there, and the climb over the caller edges corrects it.
    frames.needs_stack = StackNeeds {
        program,
        graph: &sites.graph,
        traits,
        known_to_park,
        frames: &frames,
    }
    .reasons();
    Ok(frames)
}

/// Every plain function `holds` answers `true` for, and every plain function
/// that calls one on its own frame. `holds` is asked with a function and its
/// position in the table, which is its node in `graph`.
fn frames_reaching(
    program: &HirProgram,
    graph: &CfgGraph<FunctionId>,
    holds: impl Fn(&HirFunction, usize) -> bool,
) -> HashSet<FunctionId> {
    let holders = program
        .functions
        .iter()
        .enumerate()
        .filter(|(position, f)| !f.is_machine() && holds(f, *position))
        .filter_map(|(position, _)| u32::try_from(position).ok());
    let is_plain = |node: u32| {
        program
            .functions
            .get(node as usize)
            .is_some_and(|f| !f.is_machine())
    };
    graph
        .reaching_through(holders, is_plain)
        .into_iter()
        .filter_map(|node| graph.nodes().get(node as usize).copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, HirNodeId, ImportId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{FrameForm, MachineForm, StackReason, Wait};

    use axle_hir::expr::{
        HirAllocation, HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn,
        UnwindEdge,
    };
    use axle_hir::program::HirTypeDef;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::test_support::analyze_code;

    fn sp() -> Span {
        Span::dummy()
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    fn await_expr() -> HirExpr {
        expr(HirExprKind::Await(HirAwait {
            future: Box::new(expr(HirExprKind::Local(LocalId::new(0)))),
            unwind: UnwindEdge::default(),
        }))
    }

    fn call(target: HirCallTarget, args: Vec<HirExpr>) -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target,
            args,
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    fn call_to(callee: u32) -> HirExpr {
        call(HirCallTarget::Function(FunctionId::new(callee)), vec![])
    }

    fn spawn(call: HirExpr) -> HirExpr {
        expr(HirExprKind::Spawn(HirSpawn::task(Box::new(call))))
    }

    /// A function evaluating each of `body` in turn. [`program_of`] gives it
    /// its id.
    fn evaluates(body: Vec<HirExpr>) -> HirFunction {
        let stmts = body
            .into_iter()
            .map(|e| HirStmt::new(HirStmtKind::Expression(e), sp()))
            .collect();
        HirFunction {
            name: "fixture".into(),
            body: HirBlock::new(stmts, sp()),
            return_type: HirType::I32,
            ..Default::default()
        }
    }

    fn awaits() -> HirFunction {
        evaluates(vec![await_expr()])
    }

    fn plain() -> HirFunction {
        evaluates(vec![])
    }

    fn calls(callee: u32) -> HirFunction {
        evaluates(vec![call_to(callee)])
    }

    fn calls_an_import() -> HirFunction {
        evaluates(vec![call(HirCallTarget::Import(ImportId::new(3)), vec![])])
    }

    fn machine(natural: HirFunction) -> HirFunction {
        HirFunction {
            machine: MachineForm::Unlowered,
            ..natural
        }
    }

    fn native(wait: Wait) -> HirFunction {
        HirFunction {
            is_native: true,
            wait,
            ..plain()
        }
    }

    /// A program of `functions`, each called by its position in the list.
    fn program_of(functions: Vec<HirFunction>) -> HirProgram {
        let mut program = HirProgram::default();
        for f in functions {
            program.push_function(f);
        }
        program
    }

    fn frames_of(program: &HirProgram) -> SuspendingFrames {
        derive(program, TraitPolicy::Opaque).expect("the test graph is well formed")
    }

    fn frames_knowing(program: &HirProgram, parked: u32) -> SuspendingFrames {
        let known = HashSet::from([FunctionId::new(parked)]);
        derive_with_known_parks(program, TraitPolicy::Opaque, &known)
            .expect("the test graph is well formed")
    }

    /// The positions of the functions `frames` says wait, in order: the whole
    /// answer, so a function wrongly reached fails a test as one missed does.
    fn suspending(program: &HirProgram, frames: &SuspendingFrames) -> Vec<u32> {
        let ids = program.functions.iter().map(|f| f.id);
        ids.filter(|&fid| frames.suspends(fid))
            .map(|fid| fid.0)
            .collect()
    }

    /// [`suspending`], over a program of `functions`.
    fn suspending_among(functions: Vec<HirFunction>) -> Vec<u32> {
        let program = program_of(functions);
        suspending(&program, &frames_of(&program))
    }

    #[test]
    fn test_suspending_frames_an_await_reaches_every_caller_up_the_chain() {
        let functions = vec![awaits(), calls(0), calls(1), calls(2), plain()];
        assert_eq!(suspending_among(functions), [0, 1, 2, 3]);
    }

    /// The spawned body gets a frame of its own, so the spawner does not wait,
    /// and neither does whoever calls the spawner.
    #[test]
    fn test_suspending_frames_a_spawn_target_does_not_reach_its_spawner() {
        let functions = vec![awaits(), evaluates(vec![spawn(call_to(0))]), calls(1)];
        assert_eq!(suspending_among(functions), [0]);
    }

    /// A launch's arguments are evaluated on the spawner's frame, before the
    /// hand-off.
    #[test]
    fn test_suspending_frames_an_await_in_a_spawn_argument_suspends_the_spawner() {
        let target = HirCallTarget::Function(FunctionId::new(0));
        let launch = spawn(call(target, vec![await_expr()]));
        assert_eq!(
            suspending_among(vec![plain(), evaluates(vec![launch])]),
            [1]
        );
    }

    /// A machine's waits belong to whoever awaits it, even when it is declared
    /// to park.
    #[test]
    fn test_suspending_frames_a_machine_neither_suspends_nor_reaches_its_caller() {
        let declared = HirFunction {
            wait: Wait::Parks,
            ..plain()
        };
        for body in [awaits(), declared] {
            assert!(suspending_among(vec![machine(body), calls(0)]).is_empty());
        }
    }

    #[test]
    fn test_suspending_frames_a_native_suspends_its_callers_only_when_it_parks() {
        let calling = |wait| suspending_among(vec![native(wait), calls(0), calls(1)]);
        assert_eq!(calling(Wait::Parks), [0, 1, 2]);
        assert!(calling(Wait::Returns).is_empty());
    }

    /// A builtin is lowered inline: it is neither an edge nor an unknown.
    #[test]
    fn test_suspending_frames_a_builtin_lets_nothing_else_run() {
        let builtin = call(HirCallTarget::Builtin(BuiltinId::new(0)), vec![]);
        let frames = frames_of(&program_of(vec![evaluates(vec![builtin])]));
        assert!(!frames.lets_another_task_run(FunctionId::new(0)));
    }

    /// An import may wait, and nothing here can tell: its callers are not said
    /// to suspend, only to let another task run.
    #[test]
    fn test_suspending_frames_an_import_reaches_its_callers_as_an_unknown() {
        let program = program_of(vec![calls_an_import(), calls(0), calls(1), plain()]);
        let frames = frames_of(&program);
        assert!(suspending(&program, &frames).is_empty());
        let unknown = [0, 1, 2, 3].map(|id| frames.lets_another_task_run(FunctionId::new(id)));
        assert_eq!(unknown, [true, true, true, false]);
    }

    #[test]
    fn test_suspending_frames_an_id_the_program_does_not_hold_runs_to_completion() {
        const ABSENT: FunctionId = FunctionId::new(9999);
        let frames = frames_of(&program_of(vec![awaits()]));
        assert!(!frames.lets_another_task_run(ABSENT));
        assert_eq!(frames.frame_form(ABSENT), FrameForm::RunsToCompletion);
    }

    #[test]
    fn test_suspending_frames_mutual_recursion_terminates() {
        assert!(suspending_among(vec![calls(1), calls(0)]).is_empty());

        let closes_the_loop = evaluates(vec![call_to(0), call_to(2)]);
        assert_eq!(
            suspending_among(vec![awaits(), closes_the_loop, calls(1)]),
            [0, 1, 2]
        );
    }

    #[test]
    fn test_suspending_frames_a_wait_known_from_outside_reaches_its_callers() {
        let program = program_of(vec![plain(), calls(0), plain()]);
        let frames = frames_knowing(&program, 0);
        assert_eq!(suspending(&program, &frames), [0, 1]);
    }

    #[test]
    fn test_suspending_frames_a_machine_known_to_park_reaches_nothing() {
        let program = program_of(vec![machine(plain()), calls(0)]);
        let frames = frames_knowing(&program, 0);
        assert!(suspending(&program, &frames).is_empty());
    }

    /// A wait learned from outside has no form this compilation can name, so it
    /// keeps a stack, and its caller names it.
    #[test]
    fn test_frame_form_a_wait_known_from_outside_needs_a_stack() {
        let frames = frames_knowing(&program_of(vec![plain(), calls(0)]), 0);
        let (parked, caller) = (FunctionId::new(0), FunctionId::new(1));
        assert_eq!(
            frames.frame_form(parked),
            FrameForm::NeedsStack(StackReason::ParksWithoutASuspendForm)
        );
        assert_eq!(
            frames.frame_form(caller),
            FrameForm::NeedsStack(StackReason::CallsABodyThatNeedsAStack(parked))
        );
    }

    /// Register a stdlib handle class the way the synthesiser does: its
    /// constructor is the native `_new` shim under the mangled symbol.
    fn push_handle_class(program: &mut HirProgram) -> TypeId {
        let class = program.push_type(HirTypeDef::Class {
            name: "HashMap".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        program.add_stdlib_handle_class(class);
        let shim = program.push_function(HirFunction {
            name: "__axle_stdlib_io_HashMap_new".into(),
            ..native(Wait::Returns)
        });
        if let Some(facts) = program
            .types_def_mut(class)
            .and_then(|def| def.class_facts_mut())
        {
            facts.handle_ctor = Some(shim);
        }
        class
    }

    /// A handle class' `_new` shim is not a body the allocation calls.
    #[test]
    fn test_suspending_frames_allocating_a_stdlib_handle_is_not_an_edge() {
        let mut program = HirProgram::new();
        let class = push_handle_class(&mut program);
        program.push_function(evaluates(vec![expr(HirExprKind::HeapAlloc(
            HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: class,
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            },
        ))]));
        let sites = from_hir::build(
            &program,
            EdgeSemantics::CallerFrameOnly,
            TraitPolicy::Opaque,
        )
        .expect("the graph builds");
        assert!(sites.graph.preds().iter().all(Vec::is_empty));
    }

    /// The names of the functions of `source` that wait, through the real front
    /// end and the real stdlib.
    fn suspending_in(source: &str, names: &[&str]) -> Vec<bool> {
        let program = analyze_code(source).expect("the guard program must compile");
        let frames = frames_of(&program);
        names
            .iter()
            .map(|name| {
                let f = program.functions.iter().find(|f| f.name == *name);
                frames.suspends(f.expect("the guard program declares it").id)
            })
            .collect()
    }

    #[test]
    fn test_suspending_frames_a_sleep_reaches_its_callers_from_source() {
        let source = "fn helper() : i32 { sleep(1); return 1; }\n\
                      fn mid() : i32 { return helper(); }\n\
                      fn top() : i32 { return mid(); }\n\
                      fn main() : i32 { return 0; }\n";
        assert_eq!(
            suspending_in(source, &["helper", "mid", "top", "main"]),
            [true, true, true, false]
        );
    }

    /// The stdlib metadata carries `@wait(parks)` to the caller of a method.
    #[test]
    fn test_suspending_frames_a_channel_receive_reaches_its_caller_from_source() {
        let source = "use std::concurrent::UnboundedChannel;\n\
             fn drain(ch : UnboundedChannel) : i32 ! InterruptedException { return ch.receive(); }\n\
             fn main() : i32 { return 0; }\n";
        assert_eq!(suspending_in(source, &["drain", "main"]), [true, false]);
    }
}
