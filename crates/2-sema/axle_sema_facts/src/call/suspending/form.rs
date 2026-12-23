//! Which waiting frames need a stack of their own, and why.
//!
//! A least fixpoint over the same caller edges as the suspension fact. A frame
//! needs a stack in its own right when it is declared or known to park and
//! [`suspend_form`] holds no form for it, when its body waits where a machine
//! cannot resume ([`shape::untransformable_waits_through`], a call the machine
//! would await counting as a wait), when it reaches a wait through a call no
//! `await` can stand in for ([`super::call_wait`]), or when it reaches a call
//! this program cannot name; a frame that calls one needs one too. Every other
//! waiting frame can be a state machine, and the machine clone cuts it through
//! the same two readings.
//!
//! # Which way "conservative" runs
//!
//! Wrongly keeping a stack costs the stack's memory; wrongly cutting a machine
//! puts a native frame under a resume, which cannot park. Every undecided case
//! answers "needs a stack": an unnameable call, a declared or learned park with
//! no row, a wait in a nested `async { }` body.
//!
//! An `async fn` is outside the fixpoint: it is a machine by construction, and
//! a call it makes to a frame that needs a stack is E0767.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{StackReason, Wait};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::call::from_hir::TraitPolicy;

use super::{call_wait, shape, SuspendingFrames};

/// What the suspension fact found waiting, by node position of the call graph
/// — which is the position in `program.functions`.
pub(super) struct Waits<'a> {
    /// The frames that suspend.
    pub(super) suspends: &'a HashSet<u32>,
    /// The frames that reach a call the program cannot name.
    pub(super) unnameable: &'a HashSet<u32>,
    /// The functions the caller learned park, beside what each declares.
    pub(super) known_to_park: &'a HashSet<FunctionId>,
    /// The suspension fact over the two sets above, read per site.
    pub(super) sites: &'a SuspendingFrames,
    /// How a site through a trait slot reaches its bodies.
    pub(super) traits: TraitPolicy<'a>,
}

impl Waits<'_> {
    /// The reason each waiting frame of `program` needs a stack, for the
    /// frames that do. A frame waits when it suspends or reaches a call it
    /// cannot name.
    pub(super) fn stack_reasons(
        &self,
        program: &HirProgram,
        graph: &CfgGraph<FunctionId>,
    ) -> HashMap<FunctionId, StackReason> {
        let plain_and_waiting = |node: u32| -> Option<&HirFunction> {
            let waits = self.suspends.contains(&node) || self.unnameable.contains(&node);
            program
                .functions
                .get(node as usize)
                .filter(|f| !f.is_async && waits)
        };
        let own: HashMap<u32, StackReason> = (0..program.functions.len())
            .filter_map(|node| u32::try_from(node).ok())
            .filter_map(|node| {
                let f = plain_and_waiting(node)?;
                self.own_reason(program, f, self.unnameable.contains(&node))
                    .map(|reason| (node, reason))
            })
            .collect();

        let needing = graph.reaching_through(own.keys().copied(), |caller| {
            plain_and_waiting(caller).is_some()
        });

        let nodes = graph.nodes();
        let callees = graph.succ();
        needing
            .iter()
            .filter_map(|&node| {
                let reason = own.get(&node).copied().or_else(|| {
                    callees
                        .get(node as usize)?
                        .iter()
                        .filter_map(|&callee| u32::try_from(callee).ok())
                        .find(|callee| needing.contains(callee))
                        .and_then(|callee| nodes.get(callee as usize).copied())
                        .map(StackReason::CallsABodyThatNeedsAStack)
                })?;
                Some((*nodes.get(node as usize)?, reason))
            })
            .collect()
    }

    /// Why `f`, a plain function whose frame waits, needs a stack before
    /// anything it calls is asked: the first of its own reasons.
    ///
    /// A park `f` declares, or one the caller learned, is a reason unless the
    /// suspend-form table holds a form for it whose twin this program carries:
    /// a learned park names a body this compilation does not see, and no row
    /// names it.
    fn own_reason(
        &self,
        program: &HirProgram,
        f: &HirFunction,
        reaches_unnameable: bool,
    ) -> Option<StackReason> {
        let parks = f.wait == Wait::Parks || self.known_to_park.contains(&f.id);
        if parks && call_wait::twin_of(program, f).is_none() {
            return Some(StackReason::ParksWithoutASuspendForm);
        }
        let awaited = |expr: &_| {
            self.sites
                .call_wait(program, self.traits, expr)
                .is_awaitable()
        };
        if let Some(refusal) = shape::untransformable_waits_through(&f.body, &awaited).first() {
            return Some(StackReason::UntransformableShape(refusal.blocker));
        }
        if let Some(call) = self
            .sites
            .first_unawaitable_call(program, self.traits, &f.body)
        {
            return Some(StackReason::WaitsThroughAnUnawaitableCall(call));
        }
        match reaches_unnameable {
            true => Some(StackReason::ReachesAnUnnameableCall),
            false => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::{
        FrameForm, ProtectedScope, ShapeBlocker, StackReason, UnawaitableCall,
    };

    use axle_hir::program::HirProgram;

    use crate::call::from_hir::TraitPolicy;
    use crate::call::suspending::derive;
    use crate::test_support::analyze_code;

    /// One body per answer the frame form gives, through the real front end.
    const PROGRAM: &str = "use std::concurrent::{ Async, UnboundedChannel };\n\
        async fn tick() : i32 { await Async::sleep(1); return 1; }\n\
        fn waits() : i32 { return await tick(); }\n\
        fn waits_through() : i32 { return waits(); }\n\
        fn loops() : i32 { var s : i32 = 0; for (i of 0..3) { s = s + await tick(); } return s; }\n\
        fn calls_loops() : i32 { return loops() + waits(); }\n\
        fn guarded() : i32 { var r : i32 = 0; try { r = await tick(); } finally { r = r + 1; } return r; }\n\
        fn sleeps() : i32 { sleep(1); return 1; }\n\
        fn sleeps_in_a_loop() : i32 { for (i of 0..3) { sleep(1); } return 1; }\n\
        fn naps_in_a_loop() : i32 { var s : i32 = 0; for (i of 0..3) { s = s + sleeps(); } return s; }\n\
        fn sleeps_before_finally() : i32 { var r : i32 = 0; try { r = sleeps(); } finally { r = r + 1; } return r; }\n\
        fn spawns_in_a_loop() : i32 { for (i of 0..3) { let f : Future<i32> = spawn sleeps(); } return 1; }\n\
        class Napper { pub(file) n : i32; constructor() { self.n = 1; } pub(file) fn nap(self) : i32 { sleep(1); return self.n; } }\n\
        fn naps_through_a_method(p : Napper) : i32 { return p.nap(); }\n\
        struct Pause { pub ms : i32; pub fn nap(self) : i32 { sleep(1); return self.ms; } }\n\
        fn naps_through_a_value(p : Pause) : i32 { return p.nap(); }\n\
        fn drains(ch : UnboundedChannel) : i32 ! InterruptedException { return ch.receive(); }\n\
        fn pure() : i32 { return 2; }\n\
        fn through_a_value(f : () => i32) : i32 { return f(); }\n\
        fn main() : i32 { return 0; }\n";

    fn form_of(name: &str) -> (HirProgram, FrameForm) {
        let hir = analyze_code(PROGRAM).expect("the guard program must compile");
        let frames = derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        let fid = hir
            .functions
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.id)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"));
        let form = frames.frame_form(fid);
        (hir, form)
    }

    fn name_of(hir: &HirProgram, form: FrameForm) -> String {
        match form {
            FrameForm::NeedsStack(StackReason::CallsABodyThatNeedsAStack(fid)) => hir
                .functions
                .iter()
                .find(|f| f.id == fid)
                .map(|f| f.name.clone())
                .unwrap_or_default(),
            other => panic!("not a call to a stack body: {other:?}"),
        }
    }

    #[test]
    fn test_frame_form_nothing_waits_runs_to_completion() {
        assert_eq!(form_of("pure").1, FrameForm::RunsToCompletion);
    }

    #[test]
    fn test_frame_form_await_on_a_future_is_a_machine() {
        assert_eq!(form_of("waits").1, FrameForm::Machine);
        assert_eq!(
            form_of("waits_through").1,
            FrameForm::Machine,
            "a caller of a machine waits through it and is one too"
        );
    }

    #[test]
    fn test_frame_form_await_in_a_loop_needs_a_stack() {
        assert_eq!(
            form_of("loops").1,
            FrameForm::NeedsStack(StackReason::UntransformableShape(ShapeBlocker::AwaitInLoop))
        );
    }

    #[test]
    fn test_frame_form_await_inside_try_finally_needs_a_stack() {
        assert_eq!(
            form_of("guarded").1,
            FrameForm::NeedsStack(StackReason::UntransformableShape(
                ShapeBlocker::AwaitInProtectedScope(ProtectedScope::TryFinally)
            ))
        );
    }

    /// The need climbs to the caller and names the callee that has it, even
    /// beside a callee that is a machine.
    #[test]
    fn test_frame_form_caller_of_a_stack_body_needs_one_and_names_it() {
        let (hir, form) = form_of("calls_loops");
        assert_eq!(name_of(&hir, form), "loops");
    }

    /// A parking native with no suspend form keeps its caller on a stack.
    #[test]
    fn test_frame_form_call_to_a_parking_native_without_a_form_needs_a_stack() {
        let (hir, form) = form_of("drains");
        assert_eq!(name_of(&hir, form), "UnboundedChannel.receive");
    }

    /// `sleep` waits through the timer its `Async.sleep` twin rides, so its
    /// caller can be a machine.
    #[test]
    fn test_frame_form_call_to_sleep_is_a_machine() {
        assert_eq!(form_of("sleeps").1, FrameForm::Machine);
    }

    /// A call the machine would turn into an `await` is a wait like one: in a
    /// loop it has no state to resume into, whether it names a native with a
    /// twin or a body that is a machine.
    #[test]
    fn test_frame_form_call_that_waits_inside_a_loop_needs_a_stack() {
        let in_a_loop =
            FrameForm::NeedsStack(StackReason::UntransformableShape(ShapeBlocker::AwaitInLoop));
        assert_eq!(form_of("sleeps_in_a_loop").1, in_a_loop);
        assert_eq!(form_of("naps_in_a_loop").1, in_a_loop);
    }

    #[test]
    fn test_frame_form_call_that_waits_inside_try_finally_needs_a_stack() {
        assert_eq!(
            form_of("sleeps_before_finally").1,
            FrameForm::NeedsStack(StackReason::UntransformableShape(
                ShapeBlocker::AwaitInProtectedScope(ProtectedScope::TryFinally)
            ))
        );
    }

    /// A `spawn`'s own call runs on the task's frame: a loop of launches waits
    /// on nothing of this frame's.
    #[test]
    fn test_frame_form_spawn_of_a_waiting_body_in_a_loop_runs_to_completion() {
        assert_eq!(form_of("spawns_in_a_loop").1, FrameForm::RunsToCompletion);
    }

    /// A class's method is one body a call names, so a machine awaits it.
    #[test]
    fn test_frame_form_wait_through_a_class_method_is_a_machine() {
        assert_eq!(form_of("naps_through_a_method").1, FrameForm::Machine);
    }

    /// A value type's method takes the address of a value its caller holds,
    /// which a machine's segment does not keep.
    #[test]
    fn test_frame_form_wait_through_a_value_method_needs_a_stack() {
        assert_eq!(
            form_of("naps_through_a_value").1,
            FrameForm::NeedsStack(StackReason::WaitsThroughAnUnawaitableCall(
                UnawaitableCall::Method
            ))
        );
    }

    /// A function value may hide a wait, so the frame keeps a stack even
    /// though nothing on it is known to suspend.
    #[test]
    fn test_frame_form_call_through_a_function_value_needs_a_stack() {
        assert_eq!(
            form_of("through_a_value").1,
            FrameForm::NeedsStack(StackReason::ReachesAnUnnameableCall)
        );
    }
}
