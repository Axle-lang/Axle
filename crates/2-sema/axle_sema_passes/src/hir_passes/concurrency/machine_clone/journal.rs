//! The decision journal's record of the clones: which functions a `spawn` runs
//! as a machine, and why each other one that waits keeps its stack.
//!
//! The frame form says whether a body *can* be cut; this says whether one *is*.
//! The plan refuses for reasons the form does not see, so a line here may
//! decline a function the other calls a machine.
//!
//! Entry: the finished plan. Exit: one line per function it reached; one that
//! never waits files nothing.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::StackReason;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use crate::hir_checks::launch_check::kept_stack::KeptStack;

use super::plan::{ClonePlan, CloneRefusal};

const PASS: &str = "machine_clone";

/// File what `plan` decided for each function of `program`.
pub(super) fn file(program: &HirProgram, plan: &ClonePlan) {
    let journal = Journal { program };
    for (natural, _) in plan.pairs() {
        journal.accepted(natural);
    }
    for (function, refusal) in plan.refusals() {
        journal.refused(function, refusal);
    }
}

struct Journal<'p> {
    program: &'p HirProgram,
}

impl Journal<'_> {
    fn accepted(&self, natural: FunctionId) {
        record(|| Decision {
            pass: PASS,
            function: Some(natural),
            node: None,
            subject: Subject::MachineClone,
            outcome: Outcome::Applied(Reason::EveryWaitHasAMachineForm),
            detail: format!(
                "`{}` runs as a state machine where a `spawn` or another machine calls it",
                self.name(natural)
            ),
        });
    }

    fn refused(&self, function: FunctionId, refusal: CloneRefusal) {
        record(|| Decision {
            pass: PASS,
            function: Some(function),
            node: None,
            subject: Subject::MachineClone,
            outcome: Outcome::Declined(self.blocker(refusal)),
            detail: format!(
                "`{}` keeps its stack in a `spawn`: {}",
                self.name(function),
                self.words(refusal)
            ),
        });
    }

    fn blocker(&self, refusal: CloneRefusal) -> Blocker {
        match refusal {
            CloneRefusal::KeepsAStack(reason) => self.kept(reason).blocker(),
            CloneRefusal::CannotBeAwaited(_) => Blocker::WaitsThroughAnUnawaitableCall,
            CloneRefusal::NoBodyToCopy => Blocker::NoBodyToCopy,
            CloneRefusal::ReleaseMayWait => Blocker::ReleaseMayWait,
            CloneRefusal::HoldsScopedStorage => Blocker::HoldsScopedStorageAcrossAWait,
            CloneRefusal::AwaitsAFunctionWithoutOne(_) => Blocker::CallsABodyThatNeedsAStack,
        }
    }

    fn words(&self, refusal: CloneRefusal) -> String {
        match refusal {
            CloneRefusal::KeepsAStack(reason) => self.kept(reason).words(),
            CloneRefusal::CannotBeAwaited(call) => {
                format!(
                    "no `await` can stand in for {}",
                    KeptStack::unawaitable(call)
                )
            }
            CloneRefusal::NoBodyToCopy => "it has no body of its own to copy".to_string(),
            CloneRefusal::ReleaseMayWait => {
                "it may release an object whose destructor waits".to_string()
            }
            CloneRefusal::HoldsScopedStorage => {
                "it holds an arena or a closure's environment, which a wait would give back"
                    .to_string()
            }
            CloneRefusal::AwaitsAFunctionWithoutOne(callee) => {
                format!("it calls `{}`, which keeps one", self.name(callee))
            }
        }
    }

    fn kept(&self, reason: StackReason) -> KeptStack<'_> {
        KeptStack {
            program: self.program,
            reason,
        }
    }

    fn name(&self, function: FunctionId) -> &str {
        self.program
            .try_function(function)
            .map_or("?", |f| f.name.as_str())
    }
}
