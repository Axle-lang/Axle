//! The decision journal's record of the coldness `cold_fn` concludes.
//!
//! Entry: the [`Coldness`] of one user function, and the [`ArmVerdict`] of one
//! `if`. Exit: a line for a function declared or proven cold, and for a warm
//! one whose body holds a literal `throw` (the near miss a reader asks about);
//! a function that holds no literal `throw` is no candidate and files nothing.
//! An `if` files when one arm is cold, or both are; an `if` with no cold arm
//! files nothing.

use std::borrow::Cow;

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::ColdArm;

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};

use super::verdict::{ArmVerdict, ColdWhy, Coldness, NormalExit};
use super::PASS_NAME;

impl Coldness {
    /// File the verdict for the function `function`.
    pub(super) fn file(self, function: &HirFunction) {
        if !recording() {
            return;
        }
        let (outcome, detail): (_, Cow<'static, str>) = match self {
            Coldness::Declared => (
                Outcome::Applied(Reason::SourceAnnotationDecides),
                Cow::Borrowed("the source declares `@heat(cold)`"),
            ),
            Coldness::EveryPathThrows => (
                Outcome::Applied(Reason::EveryPathThrows),
                Cow::Borrowed("every path of the body leaves by `throw`"),
            ),
            Coldness::Leaves(exit) => {
                if !ThrowFinder::holds_throw(&function.body) {
                    return;
                }
                (
                    Outcome::Declined(Blocker::SomePathLeavesNormally),
                    Cow::Borrowed(exit.words()),
                )
            }
        };
        record(|| Decision {
            pass: PASS_NAME,
            function: Some(function.id),
            node: None,
            subject: Subject::ColdFunction,
            outcome,
            detail: detail.into(),
        });
    }
}

impl NormalExit {
    fn words(self) -> &'static str {
        match self {
            NormalExit::Returns => {
                "the body throws on some path, but another path leaves by `return`, `break` or `continue`"
            }
            NormalExit::FallsThrough => {
                "the body throws on some path, but control can reach its end without throwing"
            }
        }
    }
}

/// Finds whether a body holds a `throw` anywhere, however deep.
#[derive(Default)]
struct ThrowFinder {
    found: bool,
}

impl ThrowFinder {
    fn holds_throw(body: &HirBlock) -> bool {
        let mut finder = ThrowFinder::default();
        walk_hir_block(&mut finder, body);
        finder.found
    }
}

impl HirVisit for ThrowFinder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Throw(_)) {
            self.found = true;
        }
        walk_hir_stmt(self, stmt);
    }
}

impl ArmVerdict {
    /// File the verdict for the `if` whose condition is `condition`, inside
    /// `function`.
    pub(super) fn file(self, function: Option<FunctionId>, condition: HirNodeId) {
        if !recording() {
            return;
        }
        let (outcome, detail): (_, Cow<'static, str>) = match self {
            ArmVerdict::NotACandidate => return,
            ArmVerdict::BothCold => (
                Outcome::Declined(Blocker::BothArmsLeaveColdly),
                Cow::Borrowed(
                    "both arms leave by `throw`, so a branch weight would favour neither side",
                ),
            ),
            ArmVerdict::Cold { arm, why } => (Outcome::Applied(why.reason()), why.words(arm)),
        };
        record(|| Decision {
            pass: PASS_NAME,
            function,
            node: Some(condition),
            subject: Subject::ColdBranchArm,
            outcome,
            detail: detail.into(),
        });
    }
}

/// The clause a `LeavesByThrow` line states, shared by the arm wordings.
const LEAVES_BY_THROW: &str =
    "leaves by `throw`, or by a call to a function that always throws, on every path";

impl ColdWhy {
    fn reason(self) -> Reason {
        match self {
            ColdWhy::FaultGuard => Reason::LeadingFaultGuardArm,
            ColdWhy::LeavesByThrow => Reason::ArmAlwaysLeavesByThrow,
        }
    }

    fn words(self, arm: ColdArm) -> Cow<'static, str> {
        match self {
            ColdWhy::FaultGuard => Cow::Borrowed(
                "the `if` is the function's leading fault guard: its then-arm is the fault path, whatever it returns",
            ),
            ColdWhy::LeavesByThrow => match arm {
                ColdArm::Then => Cow::Owned(format!("the then arm {LEAVES_BY_THROW}")),
                ColdArm::Else => Cow::Owned(format!("the else arm {LEAVES_BY_THROW}")),
                ColdArm::Neither => Cow::Owned(format!("neither arm {LEAVES_BY_THROW}")),
            },
        }
    }
}
