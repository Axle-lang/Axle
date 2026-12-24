//! Which waiting frames need a stack of their own, and why.
//!
//! A frame needs one in its own right when it parks with no suspend form, holds
//! a wait a machine cannot be cut at (`uncuttable_wait`), or reaches a call
//! this program cannot name. A frame that calls one needs one too, so the
//! reasons climb the caller edges. Every other waiting frame can be a machine.
//!
//! # Which way "conservative" runs
//!
//! Wrongly keeping a stack costs the stack's memory; wrongly cutting a machine
//! puts a native frame under a resume, which cannot park. Every undecided case
//! answers "needs a stack".

use std::collections::{BTreeMap, HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{StackReason, Wait};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::dataflow::Entry;
use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::call::from_hir::TraitPolicy;

use super::site_wait::twin_of;
use super::waits::FrameWaits;

/// What the search for the frames that need a stack reads.
pub(super) struct StackNeeds<'a> {
    pub(super) program: &'a HirProgram,
    /// The caller edges; a node is a position in `program.functions`.
    pub(super) graph: &'a CfgGraph<FunctionId>,
    pub(super) traits: TraitPolicy<'a>,
    /// The functions known to park beside what each declares.
    pub(super) known_to_park: &'a HashSet<FunctionId>,
    pub(super) waits: &'a FrameWaits,
}

impl StackNeeds<'_> {
    /// The reason each frame that needs a stack does: its own, or the callee
    /// through which it reaches a frame that has one.
    pub(super) fn reasons(&self) -> HashMap<FunctionId, StackReason> {
        let own = self.own_reasons();
        let roads = self
            .graph
            .roads_to(own.keys().copied(), |caller| self.may_wait(caller));

        roads
            .into_iter()
            .filter_map(|(node, entry)| {
                let reason = match entry {
                    Entry::Seed => *own.get(&node)?,
                    Entry::From(callee) => {
                        StackReason::CallsABodyThatNeedsAStack(self.function_at(callee)?)
                    }
                };
                Some((self.function_at(node)?, reason))
            })
            .collect()
    }

    /// The nodes that need a stack whatever they call, ordered so that a caller
    /// of two of them names the same one on every run.
    fn own_reasons(&self) -> BTreeMap<u32, StackReason> {
        self.program
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| self.waits.lets_another_task_run(f.id))
            .filter_map(|(position, f)| Some((u32::try_from(position).ok()?, self.own_reason(f)?)))
            .collect()
    }

    fn function_at(&self, node: u32) -> Option<FunctionId> {
        self.graph.nodes().get(node as usize).copied()
    }

    fn may_wait(&self, node: u32) -> bool {
        self.function_at(node)
            .is_some_and(|fid| self.waits.lets_another_task_run(fid))
    }

    /// Why `f` needs a stack before anything it calls is asked.
    fn own_reason(&self, f: &HirFunction) -> Option<StackReason> {
        let parks = f.wait == Wait::Parks || self.known_to_park.contains(&f.id);
        if parks && twin_of(self.program, f).is_none() {
            return Some(StackReason::ParksWithoutASuspendForm);
        }
        self.waits
            .first_uncuttable_wait(self.program, self.traits, &f.body)
            .or_else(|| {
                self.waits
                    .unnameable
                    .contains(&f.id)
                    .then_some(StackReason::ReachesAnUnnameableCall)
            })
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
    const PROGRAM: &str = "use std::concurrent::UnboundedChannel;\n\
        use std::net::isReachable;\n\
        fn tick() : i32 { sleep(1); return 1; }\n\
        fn waits() : i32 { return await spawn tick(); }\n\
        fn waits_through() : i32 { return waits(); }\n\
        fn loops() : i32 { var s : i32 = 0; for (i of 0..3) { s = s + await spawn tick(); } return s; }\n\
        fn calls_guarded() : i32 { return guarded() + waits(); }\n\
        fn guarded() : i32 { var r : i32 = 0; try { r = await spawn tick(); } finally { r = r + 1; } return r; }\n\
        fn sleeps() : i32 { sleep(1); return 1; }\n\
        fn sleeps_in_a_loop() : i32 { for (i of 0..3) { sleep(1); } return 1; }\n\
        fn naps_in_a_loop() : i32 { var s : i32 = 0; for (i of 0..3) { s = s + sleeps(); } return s; }\n\
        fn whiles() : i32 { var i : i32 = 0; while (i < 3) { i = i + sleeps(); } return i; }\n\
        fn whiles_in_the_test() : i32 { var i : i32 = 0; while (i < sleeps()) { i = i + 1; } return i; }\n\
        fn does() : i32 { var i : i32 = 0; do { i = i + sleeps(); } while (i < 3); return i; }\n\
        fn fors() : i32 { var s : i32 = 0; for (var i : i32 = 0; i < 3; i = i + sleeps()) { s = s + i; } return s; }\n\
        fn for_of_in_a_while() : i32 { var i : i32 = 0; while (i < 3) { for (k of 0..2) { i = i + sleeps(); } } return i; }\n\
        fn sleeps_before_finally() : i32 { var r : i32 = 0; try { r = sleeps(); } finally { r = r + 1; } return r; }\n\
        fn spawns_in_a_loop() : i32 { for (i of 0..3) { let f : Future<i32> = spawn sleeps(); } return 1; }\n\
        class Napper { pub(file) n : i32; constructor() { self.n = 1; } pub(file) fn nap(self) : i32 { sleep(1); return self.n; } }\n\
        fn naps_through_a_method(p : Napper) : i32 { return p.nap(); }\n\
        struct Pause { pub ms : i32; pub fn nap(self) : i32 { sleep(1); return self.ms; } }\n\
        fn naps_through_a_value(p : Pause) : i32 { return p.nap(); }\n\
        fn bumps_after_a_nap(mut p : Pause) : void { sleep(1); p.ms = p.ms + 1; }\n\
        fn lends_a_struct() : i32 { var p = Pause { ms : 1 }; bumps_after_a_nap(mut p); return p.ms; }\n\
        fn finds(n : i32) : Napper | null { sleep(1); if (n > 0) { return null; } return new Napper(); }\n\
        fn waits_for_a_nullable() : i32 { let p : Napper | null = finds(1); return 0; }\n\
        fn drains(ch : UnboundedChannel) : i32 ! InterruptedException { return ch.receive(); }\n\
        fn probes() : bool { return isReachable(\"host\", 80, 5); }\n\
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
        let (hir, form) = form_of("calls_guarded");
        assert_eq!(name_of(&hir, form), "guarded");
    }

    /// A native that waits on a worker has a twin a machine awaits instead.
    #[test]
    fn test_frame_form_call_to_a_blocking_native_is_a_machine() {
        assert_eq!(form_of("probes").1, FrameForm::Machine);
    }

    /// A primitive's wait goes through the twin its verb declares.
    #[test]
    fn test_frame_form_call_to_a_channel_receive_is_a_machine() {
        assert_eq!(form_of("drains").1, FrameForm::Machine);
    }

    /// Each verb of `std/concurrent` that parks, with what a program calls it
    /// through and what it raises.
    const PRIMITIVE_WAITS: [(&str, &str, &str); 11] = [
        ("Thread", "join()", "IllegalStateException"),
        ("ReentrantLock", "lock()", ""),
        ("ReadWriteLock", "readLock()", ""),
        ("ReadWriteLock", "writeLock()", ""),
        ("Semaphore", "acquire()", "InterruptedException"),
        ("CountDownLatch", "waitFor()", "InterruptedException"),
        (
            "CountDownLatch",
            "waitForMillis(5 as i64)",
            "InterruptedException, TimeoutException",
        ),
        ("UnboundedChannel", "receive()", "InterruptedException"),
        ("BoundedChannel", "receive()", "InterruptedException"),
        ("BoundedChannel", "send(1)", "InterruptedException"),
        ("ReentrantLock", "tryLock()", ""),
    ];

    /// Where a wait may stand, `{}` being the call.
    const POSITIONS: [(&str, FrameForm); 7] = [
        ("p.{};", FrameForm::Machine),
        ("for (i of 0..3) { p.{}; }", FrameForm::Machine),
        (
            "var i : i32 = 0; while (i < 3) { p.{}; i = i + 1; }",
            FrameForm::Machine,
        ),
        (
            "if (n > 0) { p.{}; } else { sleep(1); }",
            FrameForm::Machine,
        ),
        ("{ { p.{}; } }", FrameForm::Machine),
        ("p.{}; p.{};", FrameForm::Machine),
        (
            "try { p.{}; } finally { n = n + 1; }",
            FrameForm::NeedsStack(StackReason::UntransformableShape(
                ShapeBlocker::AwaitInProtectedScope(ProtectedScope::TryFinally),
            )),
        ),
    ];

    /// The form of `waits`, whose body puts `verb` of `class` at `position`.
    fn form_with(class: &str, verb: &str, raises: &str, position: &str) -> FrameForm {
        let body = position.replace("{}", verb);
        let throws = match raises {
            "" => String::new(),
            raised => format!(" ! {raised}"),
        };
        let source = format!(
            "use std::concurrent::{class};\n\
             fn waits(p : {class}) : void{throws} {{ var n : i32 = 1; {body} }}\n\
             fn main() : i32 {{ return 0; }}\n"
        );
        let hir = analyze_code(&source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
        let frames = derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        let waits = hir
            .functions
            .iter()
            .find(|f| f.name == "waits")
            .expect("the program declares `waits`");
        frames.frame_form(waits.id)
    }

    /// Every parking verb in every place: a machine takes it wherever it can be
    /// cut, and only the place decides otherwise. `tryLock` waits nowhere.
    #[test]
    fn test_frame_form_every_primitive_wait_in_every_position() {
        for (class, verb, raises) in PRIMITIVE_WAITS {
            for (position, form) in POSITIONS {
                let expected = match (verb, position.contains("sleep")) {
                    ("tryLock()", false) => FrameForm::RunsToCompletion,
                    ("tryLock()", true) => FrameForm::Machine,
                    _ => form,
                };
                let found = form_with(class, verb, raises, position);
                assert_eq!(found, expected, "{class}.{verb} in `{position}`");
            }
        }
    }

    /// `sleep` waits through the timer its twin mints, so its caller can be a
    /// machine.
    #[test]
    fn test_frame_form_call_to_sleep_is_a_machine() {
        assert_eq!(form_of("sleeps").1, FrameForm::Machine);
    }

    /// A machine goes back to a loop's header, wherever in the loop it waits.
    #[test]
    fn test_frame_form_wait_in_a_loop_is_a_machine() {
        for name in [
            "whiles",
            "whiles_in_the_test",
            "does",
            "fors",
            "loops",
            "sleeps_in_a_loop",
            "naps_in_a_loop",
            "for_of_in_a_while",
        ] {
            assert_eq!(form_of(name).1, FrameForm::Machine, "{name}");
        }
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
                UnawaitableCall::BorrowsCallersValue
            ))
        );
    }

    /// A `mut` struct parameter is the caller's storage, so the callee runs on
    /// the stack that holds it.
    #[test]
    fn test_frame_form_wait_through_a_mut_struct_parameter_needs_a_stack() {
        assert_eq!(
            form_of("lends_a_struct").1,
            FrameForm::NeedsStack(StackReason::WaitsThroughAnUnawaitableCall(
                UnawaitableCall::BorrowsCallersValue
            ))
        );
    }

    /// No handle slot carries a nullable, and the call is not an `await` its
    /// author wrote: the caller keeps a stack rather than being refused.
    #[test]
    fn test_frame_form_wait_for_a_nullable_needs_a_stack() {
        assert_eq!(
            form_of("waits_for_a_nullable").1,
            FrameForm::NeedsStack(StackReason::WaitsThroughAnUnawaitableCall(
                UnawaitableCall::ResultCrossesNoHandle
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
