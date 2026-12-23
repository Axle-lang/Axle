//! Which frames suspend, and which hold a call this program cannot name.
//!
//! Two answers, one fixpoint each, over the **caller** edges the graph build
//! already resolved: a frame parks on its own `await` / `@wait(parks)`, or it
//! calls something that does. The second set asks the same reach question of a
//! call the program cannot name, and reports a different verdict for it.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

use axle_sema_kernel::graph::cfg::CfgError;

use crate::call::from_hir::{self, EdgeSemantics, TraitPolicy};

use super::form;
use super::seed::frame_parks;
use super::SuspendingFrames;

/// Every function whose own frame reaches a suspension, plus every function
/// whose own frame reaches a call **this program cannot name**.
///
/// The first seeds from a non-`async` function whose own frame parks (an
/// `await`, or a native declaring `@wait(parks)`); an `async fn`'s suspension
/// belongs to its caller's `await`. The second seeds from the `unresolved` sites
/// the graph build already collected.
pub fn derive(program: &HirProgram, traits: TraitPolicy<'_>) -> Result<SuspendingFrames, CfgError> {
    derive_with_known_parks(program, traits, &HashSet::new())
}

/// [`derive`], with `known_to_park` seeding beside what each function declares
/// or awaits — for the stdlib build, which sees a sibling module's wrapper
/// around a parking native as a bodiless import declaring nothing, and so
/// iterates the modules to a fixpoint.
///
/// `Err` is the graph build's, handed on rather than turned into a verdict:
/// either default would accept a bad program or refuse a good one.
pub fn derive_with_known_parks(
    program: &HirProgram,
    traits: TraitPolicy<'_>,
    known_to_park: &HashSet<FunctionId>,
) -> Result<SuspendingFrames, CfgError> {
    let sites = from_hir::build(program, EdgeSemantics::CallerFrameOnly, traits)?;

    let seeds = positions(
        program
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_async && (frame_parks(f) || known_to_park.contains(&f.id)))
            .map(|(node, _)| node),
    );
    let unnameable_seeds = positions(
        sites
            .unresolved
            .iter()
            .enumerate()
            .filter(|(_, misses)| misses.iter().any(|e| e.is_unnameable_frame()))
            .map(|(node, _)| node),
    );

    // Node **positions** throughout, never `FunctionId.0`: the two coincide only
    // by dense minting, and mixing them would not panic — it would answer about
    // another function. Ids come back off the payloads at the end.
    // Both sets travel the same edges: a frame is reached the same way whether
    // what it holds is an `await` or a call the compiler cannot name.
    let reaches = sites.graph.reaching(seeds);
    let unnameable_reaches = sites.graph.reaching(unnameable_seeds);
    let ids_of = |reached: &HashSet<u32>| -> HashSet<FunctionId> {
        let nodes = sites.graph.nodes();
        reached
            .iter()
            .filter_map(|&node| nodes.get(node as usize).copied())
            .collect()
    };

    // The frame form reads each site through the fact itself, so the fact is
    // built first. `needs_stack` is empty while it is filled: a call to a body
    // that needs a stack reads as awaitable there, and the caller edge the
    // fixpoint climbs gives the caller its stack all the same.
    let mut frames = SuspendingFrames {
        suspends: ids_of(&reaches),
        unnameable: ids_of(&unnameable_reaches),
        needs_stack: HashMap::new(),
        ctors: sites.ctors,
        dtors: sites.dtors,
    };
    let waits = form::Waits {
        suspends: &reaches,
        unnameable: &unnameable_reaches,
        known_to_park,
        sites: &frames,
        traits,
    };
    frames.needs_stack = waits.stack_reasons(program, &sites.graph);
    Ok(frames)
}

/// The kernel's node ids for a walk of positions.
///
/// Its worklist is `u32`-indexed while the function table is addressed by
/// `usize`, so the conversion lives here rather than at each seed: a table past
/// `u32::MAX` would drop the node, and one statement of that is one place to
/// read it.
fn positions(nodes: impl IntoIterator<Item = usize>) -> Vec<u32> {
    nodes
        .into_iter()
        .filter_map(|node| u32::try_from(node).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, HirNodeId, ImportId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{FrameForm, StackReason, Wait};

    use axle_hir::expr::{
        HirAllocation, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn,
    };
    use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::call::edge::CallEdge;
    use crate::call::suspending::FrameSuspension;
    use crate::test_support::analyze_code;

    fn sp() -> Span {
        Span::dummy()
    }

    /// A frame-leaving node, `await <local 0>`.
    fn await_expr(node: u32) -> HirExpr {
        let future = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(node),
            sp(),
            HirType::I32,
            HirExprKind::Await(axle_hir::expr::HirAwait {
                future: Box::new(future),
                unwind: axle_hir::expr::UnwindEdge::default(),
            }),
        )
    }

    fn ret(expr: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(expr)), sp())],
            sp(),
        )
    }

    fn func(name: &str, body: HirBlock) -> HirFunction {
        HirFunction {
            name: name.into(),
            body,
            return_type: HirType::I32,
            ..Default::default()
        }
    }

    fn call_expr(target: HirCallTarget, args: Vec<HirExpr>) -> HirCallExpr {
        HirCallExpr {
            target,
            args,
            callee_span: sp(),
            effect: Default::default(),
        }
    }

    fn call_to(callee: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(call_expr(
                HirCallTarget::Function(FunctionId::new(callee)),
                vec![],
            )),
        )
    }

    /// A plain body that leaves its own frame: `return await 0;` — a
    /// stackful-task body, whichever runner ends up calling it.
    fn awaits(id: u32) -> HirFunction {
        let mut f = func(&format!("awaits{id}"), ret(await_expr(1)));
        f.id = FunctionId::new(id);
        f
    }

    /// `return await 0;` inside an `async fn` — a machine's body, not a frame
    /// its caller shares.
    fn async_awaits(id: u32) -> HirFunction {
        let mut f = awaits(id);
        f.is_async = true;
        f
    }

    fn plain(id: u32) -> HirFunction {
        let mut f = func(
            &format!("plain{id}"),
            ret(HirExpr::new(
                HirNodeId::new(2),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
        );
        f.id = FunctionId::new(id);
        f
    }

    fn calls(id: u32, callee: u32) -> HirFunction {
        let mut f = func(&format!("calls{id}"), ret(call_to(callee)));
        f.id = FunctionId::new(id);
        f
    }

    /// `call(a); return b();` — two callees from one body.
    ///
    /// A cycle needs a node that both reaches the seed and closes the loop. One
    /// body, not two functions: the graph resolves a callee to its position,
    /// so a second function reusing an id would be the same node.
    fn calls_two(id: u32, first: u32, second: u32) -> HirFunction {
        let mut f = func(
            &format!("callsTwo{id}"),
            HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(call_to(first)), sp()),
                    HirStmt::new(HirStmtKind::Return(Some(call_to(second))), sp()),
                ],
                sp(),
            ),
        );
        f.id = FunctionId::new(id);
        f
    }

    /// `return spawn callee();`
    fn spawns(id: u32, callee: u32) -> HirFunction {
        let mut f = func(
            &format!("spawns{id}"),
            ret(HirExpr::new(
                HirNodeId::new(3),
                sp(),
                HirType::Unit,
                HirExprKind::Spawn(HirSpawn::task(Box::new(call_to(callee)))),
            )),
        );
        f.id = FunctionId::new(id);
        f
    }

    /// `return spawn callee(await 0);` — the `await` is evaluated on the
    /// spawner's frame, before the hand-off.
    fn spawns_with_await_argument(id: u32, callee: u32) -> HirFunction {
        let call = HirExpr::new(
            HirNodeId::new(5),
            sp(),
            HirType::Unit,
            HirExprKind::Call(call_expr(
                HirCallTarget::Function(FunctionId::new(callee)),
                vec![await_expr(4)],
            )),
        );
        let mut f = func(
            &format!("spawns_with_await{id}"),
            ret(HirExpr::new(
                HirNodeId::new(6),
                sp(),
                HirType::Unit,
                HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
            )),
        );
        f.id = FunctionId::new(id);
        f
    }

    fn calls_target(id: u32, target: HirCallTarget) -> HirFunction {
        let mut f = func(
            &format!("calls_target{id}"),
            ret(HirExpr::new(
                HirNodeId::new(7),
                sp(),
                HirType::I32,
                HirExprKind::Call(call_expr(target, vec![])),
            )),
        );
        f.id = FunctionId::new(id);
        f
    }

    /// `return new <class>();` — the alloc shape a ctor edge rides.
    fn allocates(id: u32, class: TypeId) -> HirFunction {
        let alloc = HirExpr::new(
            HirNodeId::new(8),
            sp(),
            HirType::User(class),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: class,
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            }),
        );
        let mut f = func(&format!("allocates{id}"), ret(alloc));
        f.id = FunctionId::new(id);
        f
    }

    fn program_of(funcs: Vec<HirFunction>) -> HirProgram {
        let mut p = HirProgram::default();
        p.functions = funcs;
        p
    }

    /// Register a stdlib **handle** class the way the synthesiser does: its
    /// ctor is the native `_new` shim under the mangled symbol (never
    /// `ctor_of`, so the ctor index misses it).
    fn push_handle_class(p: &mut HirProgram, name: &str) -> TypeId {
        let class_id = p.push_type(HirTypeDef::Class {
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
        });
        p.add_stdlib_handle_class(class_id);
        let mut new_fn = func(
            &format!("__axle_stdlib_io_{name}_new"),
            HirBlock::empty(sp()),
        );
        new_fn.is_native = true;
        let new_fid = p.push_function(new_fn);
        if let Some(facts) = p.types_def_mut(class_id).and_then(|d| d.class_facts_mut()) {
            facts.handle_ctor = Some(new_fid);
        }
        class_id
    }

    #[test]
    fn test_suspending_frames_seed_is_a_body_with_its_own_await() {
        let p = program_of(vec![awaits(0), plain(1)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(0)),
            FrameSuspension::Suspends,
            "a body that awaits leaves its own frame"
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend,
            "a body with no await and no callee does not"
        );
    }

    #[test]
    fn test_suspending_frames_closure_reaches_the_caller_of_a_seed() {
        let p = program_of(vec![awaits(0), calls(1, 0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::Suspends,
            "calling a suspending body suspends the caller's frame with it"
        );
    }

    #[test]
    fn test_suspending_frames_three_hop_chain_is_reached() {
        let p = program_of(vec![awaits(0), calls(1, 0), calls(2, 1), calls(3, 2)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        for id in 0..4 {
            assert_eq!(
                frames.frame_suspension(FunctionId::new(id)),
                FrameSuspension::Suspends,
                "function {id} reaches the await through the chain"
            );
        }
    }

    #[test]
    fn test_suspending_frames_spawn_target_is_not_an_edge() {
        let p = program_of(vec![awaits(0), spawns(1, 0), calls(2, 1)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend,
            "the spawned body gets a frame of its own — that is what spawn is for"
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(2)),
            FrameSuspension::DoesNotSuspend,
            "and the cut is at the spawn site: the spawner's frame does not \
             suspend, so its caller inherits nothing through it"
        );
    }

    #[test]
    fn test_suspending_frames_await_in_a_spawn_argument_still_seeds_the_body() {
        let p = program_of(vec![plain(0), spawns_with_await_argument(1, 0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::Suspends,
            "a spawn's arguments are evaluated on the spawner's frame, before the hand-off"
        );
    }

    #[test]
    fn test_suspending_frames_async_callee_is_not_in_the_universe() {
        let p = program_of(vec![async_awaits(0), calls(1, 0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(0)),
            FrameSuspension::DoesNotSuspend,
            "an `async fn`'s suspension is the caller's `await`, not its own frame"
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend,
            "a call to an async fn only mints a machine"
        );
    }

    #[test]
    fn test_suspending_frames_intrinsic_is_not_an_edge() {
        let p = program_of(vec![calls_target(
            0,
            HirCallTarget::Builtin(BuiltinId::new(0)),
        )]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(0)),
            FrameSuspension::DoesNotSuspend,
            "a builtin is lowered inline and enters no Axle body"
        );
        let sites = from_hir::build(&p, EdgeSemantics::CallerFrameOnly, TraitPolicy::Opaque)
            .expect("the graph builds");
        assert!(
            sites.unresolved[0].is_empty(),
            "an intrinsic is neither an edge nor an unknown"
        );
        assert!(
            !frames.frame_reaches_unnameable(&p, FunctionId::new(0)),
            "so it seeds neither set"
        );
    }

    #[test]
    fn test_suspending_frames_stdlib_handle_ctor_is_not_an_edge() {
        let mut p = HirProgram::new();
        let map = push_handle_class(&mut p, "HashMap");
        let allocator = p.push_function(allocates(0, map));
        let sites = from_hir::build(&p, EdgeSemantics::CallerFrameOnly, TraitPolicy::Opaque)
            .expect("the graph builds");
        let node = p
            .functions
            .iter()
            .position(|f| f.id == allocator)
            .expect("the allocator is a node");
        let callees: Vec<usize> = sites
            .graph
            .preds()
            .iter()
            .enumerate()
            .filter(|(_, callers)| callers.contains(&node))
            .map(|(callee, _)| callee)
            .collect();
        assert!(
            callees.is_empty(),
            "a handle class' `_new` shim is not a body the allocation calls: {callees:?}"
        );
    }

    #[test]
    fn test_suspending_frames_unresolved_site_taints_only_the_unnameable_set() {
        let p = program_of(vec![
            awaits(0),
            calls_target(1, HirCallTarget::Import(ImportId::new(3))),
        ]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend,
            "an imported callee this program cannot follow is not read as suspending"
        );
        let sites = from_hir::build(&p, EdgeSemantics::CallerFrameOnly, TraitPolicy::Opaque)
            .expect("the graph builds");
        assert!(
            sites.unresolved[1]
                .iter()
                .any(|e| matches!(e, CallEdge::Opaque { .. })),
            "the site is published, and it is the site that seeds the other set"
        );
        assert!(
            frames.frame_reaches_unnameable(&p, FunctionId::new(1)),
            "the frame that holds the site is the one that cannot be vouched for"
        );
    }

    /// The second set travels the same inverse edges as the first and stays
    /// its own answer: a caller of a frame holding a call the program cannot
    /// name is reached by it, while `frame_suspension` keeps saying the frame
    /// does not suspend — the reading an ordinary caller acts on.
    #[test]
    fn test_suspending_frames_unnameable_site_reaches_the_callers_of_its_frame() {
        let p = program_of(vec![
            calls_target(0, HirCallTarget::Import(ImportId::new(3))),
            calls(1, 0),
            calls(2, 1),
            plain(3),
        ]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        for id in 0..3 {
            assert!(
                frames.frame_reaches_unnameable(&p, FunctionId::new(id)),
                "function {id} reaches the unnameable site through the chain it calls"
            );
            assert_eq!(
                frames.frame_suspension(FunctionId::new(id)),
                FrameSuspension::DoesNotSuspend,
                "and the suspension verdict is not where that reach is reported"
            );
        }
        assert!(
            !frames.frame_reaches_unnameable(&p, FunctionId::new(3)),
            "a body that calls none of them is not reached by the site"
        );
    }

    #[test]
    fn test_suspending_frames_verdict_is_total_over_every_function() {
        let p = program_of(vec![awaits(0), calls(1, 0), calls(2, 1), plain(3)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        for (node, f) in p.functions.iter().enumerate() {
            let expected = if node < 3 {
                FrameSuspension::Suspends
            } else {
                FrameSuspension::DoesNotSuspend
            };
            assert_eq!(
                frames.frame_suspension(f.id),
                expected,
                "every function holds a verdict, `{}` included",
                f.name
            );
        }
    }

    #[test]
    fn test_suspending_frames_unknown_id_is_does_not_suspend() {
        let p = program_of(vec![awaits(0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(9999)),
            FrameSuspension::DoesNotSuspend,
            "an id this program does not hold is a body nothing here can reach"
        );
    }

    /// The fixpoint terminates whether or not a seed is inside the cycle; with
    /// one, the whole strongly-connected component answers `Suspends`.
    #[test]
    fn test_suspending_frames_mutual_recursion_terminates() {
        let p = program_of(vec![calls(0, 1), calls(1, 0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(0)),
            FrameSuspension::DoesNotSuspend
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend
        );

        // `calls_two(1, 0, 2)` reaches both the seed and the node closing the loop.
        let p = program_of(vec![awaits(0), calls_two(1, 0, 2), calls(2, 1)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        for id in 0..3 {
            assert_eq!(
                frames.frame_suspension(FunctionId::new(id)),
                FrameSuspension::Suspends,
                "function {id} is in the seed's cycle"
            );
        }
    }

    #[test]
    fn test_suspending_frames_two_hop_chain_from_real_frontend() {
        let hir = analyze_code(
            "use std::concurrent::Async;\n\
             fn helper() : i32 { await Async::sleep(1); return 1; }\n\
             fn mid() : i32 { return helper(); }\n\
             fn top() : i32 { return mid(); }\n\
             fn main() : i32 { return 0; }\n",
        )
        .expect("the guard program must compile");
        let frames = derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        for name in ["helper", "mid", "top"] {
            let fid = hir
                .functions
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.id)
                .unwrap_or_else(|| panic!("the guard program declares no `{name}`"));
            assert_eq!(
                frames.frame_suspension(fid),
                FrameSuspension::Suspends,
                "`{name}` reaches the await through the chain it calls"
            );
        }
    }

    /// A native with no body parks when it says so: `@wait(parks)` is the
    /// seed a channel's `receive` or a lock's `lock` gives, and its caller's
    /// frame suspends with it.
    #[test]
    fn test_suspending_frames_a_native_declared_parking_seeds_its_callers() {
        let mut receive = plain(0);
        receive.is_native = true;
        receive.body = HirBlock::empty(sp());
        receive.set_wait(Wait::Parks);
        let p = program_of(vec![receive, calls(1, 0), calls(2, 1)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        for id in 0..3 {
            assert_eq!(
                frames.frame_suspension(FunctionId::new(id)),
                FrameSuspension::Suspends,
                "function {id} reaches the parking native on its own frame"
            );
        }
    }

    /// A native that declares nothing is taken at its word: it and its caller
    /// do not suspend.
    #[test]
    fn test_suspending_frames_a_native_that_declares_no_wait_does_not_seed() {
        let mut native = plain(0);
        native.is_native = true;
        native.body = HirBlock::empty(sp());
        let p = program_of(vec![native, calls(1, 0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        for id in 0..2 {
            assert_eq!(
                frames.frame_suspension(FunctionId::new(id)),
                FrameSuspension::DoesNotSuspend,
                "function {id} reaches nothing that parks"
            );
        }
    }

    /// An `async fn` declared parking is still a machine: its caller gets a
    /// handle, and its waits are the awaiter's — so it seeds nothing.
    #[test]
    fn test_suspending_frames_an_async_fn_never_seeds_even_when_declared() {
        let mut machine = plain(0);
        machine.is_async = true;
        machine.set_wait(Wait::Parks);
        let p = program_of(vec![machine, calls(1, 0)]);
        let frames = derive(&p, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(0)),
            FrameSuspension::DoesNotSuspend,
            "the declaration does not make a machine a frame that parks"
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend
        );
    }

    /// A wait learned from outside the program seeds like a declared one, and
    /// travels to the callers the same way.
    #[test]
    fn test_suspending_frames_known_park_seeds_its_callers() {
        let p = program_of(vec![plain(0), calls(1, 0), plain(2)]);
        let known: HashSet<FunctionId> = [FunctionId::new(0)].into_iter().collect();
        let frames = derive_with_known_parks(&p, TraitPolicy::Opaque, &known)
            .expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(0)),
            FrameSuspension::Suspends
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::Suspends
        );
        assert_eq!(
            frames.frame_suspension(FunctionId::new(2)),
            FrameSuspension::DoesNotSuspend
        );
    }

    /// A wait learned from outside the program has no form this compilation
    /// can name, so it keeps a stack, and its caller names it.
    #[test]
    fn test_frame_form_known_park_needs_a_stack_and_its_caller_names_it() {
        let p = program_of(vec![plain(0), calls(1, 0)]);
        let known: HashSet<FunctionId> = [FunctionId::new(0)].into_iter().collect();
        let frames = derive_with_known_parks(&p, TraitPolicy::Opaque, &known)
            .expect("the test graph is well formed");
        assert_eq!(
            frames.frame_form(FunctionId::new(0)),
            FrameForm::NeedsStack(StackReason::ParksWithoutASuspendForm)
        );
        assert_eq!(
            frames.frame_form(FunctionId::new(1)),
            FrameForm::NeedsStack(StackReason::CallsABodyThatNeedsAStack(FunctionId::new(0)))
        );
    }

    /// An `async fn` stays a machine whatever the caller learned about it.
    #[test]
    fn test_suspending_frames_known_park_on_an_async_fn_seeds_nothing() {
        let mut machine = plain(0);
        machine.is_async = true;
        let p = program_of(vec![machine, calls(1, 0)]);
        let known: HashSet<FunctionId> = [FunctionId::new(0)].into_iter().collect();
        let frames = derive_with_known_parks(&p, TraitPolicy::Opaque, &known)
            .expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(FunctionId::new(1)),
            FrameSuspension::DoesNotSuspend
        );
    }

    /// The real front end, with the real stdlib: calling a channel's
    /// `receive` from a plain function makes that function a suspending frame
    /// — the metadata carried `@wait(parks)` across.
    #[test]
    fn test_suspending_frames_a_channel_receive_from_the_real_stdlib_seeds() {
        let hir = analyze_code(
            "use std::concurrent::UnboundedChannel;\n\
             fn drain(ch : UnboundedChannel) : i32 ! InterruptedException { return ch.receive(); }\n\
             fn main() : i32 { return 0; }\n",
        )
        .expect("the guard program must compile");
        let frames = derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        let drain = hir
            .functions
            .iter()
            .find(|f| f.name == "drain")
            .map(|f| f.id)
            .expect("the guard program declares `drain`");
        assert_eq!(
            frames.frame_suspension(drain),
            FrameSuspension::Suspends,
            "a receive parks its caller's task, so the caller's frame suspends"
        );
    }
}
