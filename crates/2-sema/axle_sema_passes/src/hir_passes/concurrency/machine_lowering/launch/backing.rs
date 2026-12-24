//! Which spawned machines run without a stack of their own.
//!
//! A machine waits by returning from its resume, and then needs no stack. Two
//! waits do not: an `await` the segmenter left inline — a `match` guard, a
//! handler. On a task's stack such a wait parks the task. On
//! a carrier's stack it drives the loop from inside a resume, which takes
//! another launch, which waits in turn, and the nesting grows with the number of
//! launches. So a machine that holds one keeps its
//! stack, and so does every machine that can run one on its own: a machine
//! it calls runs its first segment there and is resumed by the same round.
//!
//! # Which way "conservative" runs
//!
//! Wrongly keeping a stack costs its memory; wrongly dropping one nests
//! resumes. A graph that cannot be built, and a machine this run did not
//! lower, keep the stack.
//!
//! Entry: every machine built, their call sites still plain calls. Exit: every `spawn`
//! of a machine that qualifies is stamped [`SpawnRuntime::Coroutine`], and the
//! journal says for each machine which backing it has, and why.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{SpawnRuntime, SuspensionKind};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_block_mut, walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, HirVisit,
    HirVisitMut,
};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::call::from_hir::{self, EdgeSemantics, TraitPolicy};
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_kernel::dataflow::Entry;
use axle_sema_kernel::graph::cfg::CfgError;

use super::super::frame::layout::FrameLayout;
use super::super::PASS_NAME;

/// Where a machine waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ResumeWaits {
    /// Only where it was cut: each wait returns from the resume.
    BetweenSegments,
    /// Also from inside a segment, on whatever stack resumed it.
    InsideASegment,
}

impl ResumeWaits {
    /// Where the finished `machine` over the frame `layout` waits.
    pub(in super::super) fn of(machine: &HirBlock, layout: &FrameLayout) -> Self {
        let mut walk = InlineWaits {
            layout,
            found: false,
        };
        walk_hir_block(&mut walk, machine);
        match walk.found {
            true => ResumeWaits::InsideASegment,
            false => ResumeWaits::BetweenSegments,
        }
    }

    /// Whether `f` may wait on the stack that resumes it: a machine found to,
    /// or one with a body of its own that `waits` says nothing about.
    /// A native's future is settled by the reactor, on nobody's stack.
    fn may_be_inside(f: &HirFunction, waits: &HashMap<FunctionId, ResumeWaits>) -> bool {
        match waits.get(&f.id) {
            Some(ResumeWaits::InsideASegment) => true,
            Some(ResumeWaits::BetweenSegments) => false,
            None => f.is_machine() && !f.is_native,
        }
    }
}

/// Looks for a wait no readiness guard precedes.
struct InlineWaits<'a> {
    layout: &'a FrameLayout,
    found: bool,
}

impl InlineWaits<'_> {
    /// Whether `expr` consumes a handle the machine was cut at.
    fn is_guarded(&self, expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Await(awaited) => self.layout.is_pend_read(&awaited.future),
            HirExprKind::AwaitTimeout(bounded) => self.layout.is_pend_read(&bounded.future),
            _ => false,
        }
    }
}

impl HirVisit for InlineWaits<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.found |= stmt.suspension_point() == SuspensionKind::LeavesFrame;
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.found |= expr.leaves_frame() && !self.is_guarded(expr);
        walk_hir_expr(self, expr);
    }
}

/// The machines a `spawn` can run on the stack of the carrier that takes them.
pub(in super::super) struct StacklessMachines {
    machines: HashSet<FunctionId>,
}

impl StacklessMachines {
    /// Those `waits` was filled for that neither wait inside a segment nor can
    /// run, on their own stack, a machine that does.
    ///
    /// # Errors
    ///
    /// The call graph could not be built: nothing is known to do without a stack.
    pub(in super::super) fn among(
        program: &HirProgram,
        waits: &HashMap<FunctionId, ResumeWaits>,
    ) -> Result<Self, CfgError> {
        let rows = TraitRows::of(program);
        let traits = TraitPolicy::Expand(&rows);
        let sites = from_hir::build(program, EdgeSemantics::CallerStack, traits)?;
        // The graph has one node per function, at its position in the table.
        let may_wait_inside = (0u32..)
            .zip(&program.functions)
            .filter(|(_, f)| ResumeWaits::may_be_inside(f, waits))
            .map(|(node, _)| node);
        let roads = sites.graph.roads_to(may_wait_inside, |_| true);
        let mut machines = HashSet::new();
        for (node, &machine) in (0u32..).zip(sites.graph.nodes()) {
            if !waits.contains_key(&machine) {
                continue;
            }
            let backing = LaunchBacking::at_the_end_of(roads.get(&node).copied());
            backing.file(program, machine);
            if backing == LaunchBacking::Carrier {
                machines.insert(machine);
            }
        }
        Ok(Self { machines })
    }

    /// Stamp every `spawn` of one of these machines.
    ///
    /// Bodies only: a launch copied into an unwind-cleanup list keeps the
    /// stack it was built with, which runs the same machine.
    pub(in super::super) fn stamp_launches(&self, program: &mut HirProgram) {
        let mut stamper = LaunchStamper { stackless: self };
        for f in &mut program.functions {
            walk_hir_block_mut(&mut stamper, &mut f.body);
        }
    }
}

/// The stack a `spawn` of one machine runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchBacking {
    /// The carrier's own: every wait returns to it.
    Carrier,
    /// A task's: the machine waits inside a segment.
    WaitsInside,
    /// A task's: the machine calls this function, which needs one.
    Calls(FunctionId),
}

impl LaunchBacking {
    /// What `road` leads to: a wait inside a segment, the machine's own or a
    /// callee's, or none.
    fn at_the_end_of(road: Option<Entry>) -> Self {
        match road {
            None => LaunchBacking::Carrier,
            Some(Entry::Seed) => LaunchBacking::WaitsInside,
            Some(Entry::From(callee)) => LaunchBacking::Calls(FunctionId::new(callee)),
        }
    }

    /// File this verdict on `machine`.
    fn file(self, program: &HirProgram, machine: FunctionId) {
        record(|| Decision {
            pass: PASS_NAME,
            function: Some(machine),
            node: None,
            subject: Subject::LaunchBacking,
            outcome: self.outcome(),
            detail: format!("`{}` {}", name_of(program, machine), self.words(program)),
        });
    }

    fn outcome(self) -> Outcome {
        match self {
            LaunchBacking::Carrier => Outcome::Applied(Reason::EveryWaitHasAMachineForm),
            LaunchBacking::WaitsInside => Outcome::Declined(Blocker::WaitWhereAMachineCannotResume),
            LaunchBacking::Calls(_) => Outcome::Declined(Blocker::CallsABodyThatNeedsAStack),
        }
    }

    fn words(self, program: &HirProgram) -> String {
        match self {
            LaunchBacking::Carrier => {
                "needs no stack: every wait returns to the carrier that resumed it".to_string()
            }
            LaunchBacking::WaitsInside => {
                "runs on a task's stack: it waits in a `catch` or in the guard of a `match`"
                    .to_string()
            }
            LaunchBacking::Calls(callee) => format!(
                "runs on a task's stack: it calls `{}`, which needs one",
                name_of(program, callee)
            ),
        }
    }
}

fn name_of(program: &HirProgram, function: FunctionId) -> &str {
    program
        .try_function(function)
        .map_or("?", |f| f.name.as_str())
}

struct LaunchStamper<'a> {
    stackless: &'a StacklessMachines,
}

impl HirVisitMut for LaunchStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Spawn(spawn) = &mut expr.kind else {
            return;
        };
        let HirExprKind::CoroCreate(create) = &spawn.call.kind else {
            return;
        };
        if spawn.runtime.is_pooled() && self.stackless.machines.contains(&create.resume) {
            spawn.set_runtime(SpawnRuntime::Coroutine);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming::machine_clone_name;
    use axle_hir_core::verdict::MachineForm;

    use axle_sema_decisions::recorder;

    use super::*;
    use crate::tests::analyze_code;

    const PROGRAM: &str = "use std::lang::TimeoutException;\n\
        fn tick() : i32 { sleep(1); return 1; }\n\
        fn cut() : i32 { return tick(); }\n\
        fn inline_wait(b : i32) : i32 { return match b { k if tick() > 0 => k, _ => 0 }; }\n\
        fn calls_inline_wait() : i32 { return inline_wait(1); }\n\
        fn spawns_inline_wait() : i32 { return await spawn inline_wait(1); }\n\
        fn gives_up() : i32 { let f : Future<i32> = spawn tick(); return await f.timeout(5); }\n\
        fn main() : i32 {\n\
          return (await spawn cut()) + (await spawn inline_wait(1))\n\
            + (await spawn calls_inline_wait()) + (await spawn spawns_inline_wait());\n\
        }\n";

    /// The backing each `spawn` in `main` was stamped with, by the machine it
    /// launches.
    fn backings(source: &str) -> HashMap<String, SpawnRuntime> {
        struct Launches<'a> {
            program: &'a HirProgram,
            found: HashMap<String, SpawnRuntime>,
        }
        impl HirVisit for Launches<'_> {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Spawn(spawn) = &expr.kind {
                    if let HirExprKind::CoroCreate(create) = &spawn.call.kind {
                        let name = &self.program.functions[create.resume.0 as usize].name;
                        self.found.insert(name.clone(), spawn.runtime);
                    }
                }
                walk_hir_expr(self, expr);
            }
        }
        let program = analyze_code(source).expect("the guard program must compile");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the guard program has a main");
        let mut launches = Launches {
            program: &program,
            found: HashMap::new(),
        };
        walk_hir_block(&mut launches, &main.body);
        launches.found
    }

    /// A machine whose every wait is a cut runs without a stack, and one that
    /// only *launches* an inline wait does too: the launch has its own.
    #[test]
    fn test_spawn_of_a_machine_that_waits_between_segments_has_no_stack() {
        let found = backings(PROGRAM);
        assert_eq!(
            found.get(&machine_clone_name("cut")),
            Some(&SpawnRuntime::Coroutine)
        );
        assert_eq!(
            found.get(&machine_clone_name("spawns_inline_wait")),
            Some(&SpawnRuntime::Coroutine)
        );
    }

    /// A wait left in a guard would drive the loop from inside a resume,
    /// in the machine that holds it and in one that calls it.
    #[test]
    fn test_spawn_of_a_machine_that_waits_inside_a_segment_keeps_its_stack() {
        let found = backings(PROGRAM);
        assert_eq!(
            found.get(&machine_clone_name("inline_wait")),
            Some(&SpawnRuntime::Task)
        );
        assert_eq!(
            found.get(&machine_clone_name("calls_inline_wait")),
            Some(&SpawnRuntime::Task)
        );
    }

    /// A machine the segmenter has not read may wait anywhere; a native runs on
    /// no stack at all.
    #[test]
    fn test_may_be_inside_doubts_an_unread_machine_and_not_a_native() {
        let unread = HirFunction {
            machine: MachineForm::Unlowered,
            ..HirFunction::default()
        };
        let native = HirFunction {
            is_native: true,
            ..unread.clone()
        };
        let plain = HirFunction::default();
        let nothing_read = HashMap::new();
        assert!(ResumeWaits::may_be_inside(&unread, &nothing_read));
        assert!(!ResumeWaits::may_be_inside(&native, &nothing_read));
        assert!(!ResumeWaits::may_be_inside(&plain, &nothing_read));
    }

    #[test]
    fn test_spawn_of_a_machine_that_times_a_wait_out_has_no_stack() {
        let source = PROGRAM.replace(
            "return (await spawn cut())",
            "try { return await spawn gives_up(); } catch e : TimeoutException { }\n\
             return (await spawn cut())",
        );
        assert_eq!(
            backings(&source).get(&machine_clone_name("gives_up")),
            Some(&SpawnRuntime::Coroutine)
        );
    }

    /// Each machine files which stack it runs on, and names the wait or the
    /// callee that keeps a task's.
    #[test]
    fn test_journal_names_the_stack_each_machine_runs_on() {
        let recording = recorder().expect("a fresh thread is not recording");
        analyze_code(PROGRAM).expect("the guard program must compile");
        let lines: Vec<Decision> = recording
            .take()
            .into_iter()
            .filter(|decision| decision.subject == Subject::LaunchBacking)
            .collect();
        for (name, outcome) in [
            ("cut", Outcome::Applied(Reason::EveryWaitHasAMachineForm)),
            (
                "inline_wait",
                Outcome::Declined(Blocker::WaitWhereAMachineCannotResume),
            ),
            (
                "calls_inline_wait",
                Outcome::Declined(Blocker::CallsABodyThatNeedsAStack),
            ),
            (
                "spawns_inline_wait",
                Outcome::Applied(Reason::EveryWaitHasAMachineForm),
            ),
        ] {
            let opening = format!("`{}` ", machine_clone_name(name));
            let filed: Vec<Outcome> = lines
                .iter()
                .filter(|line| line.detail.starts_with(&opening))
                .map(|line| line.outcome)
                .collect();
            assert_eq!(filed, [outcome], "{name}: {lines:#?}");
        }
    }
}
