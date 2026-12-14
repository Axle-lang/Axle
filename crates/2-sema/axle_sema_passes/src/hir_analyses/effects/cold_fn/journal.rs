//! The decision journal's record of the coldness `cold_fn` concludes.
//!
//! Entry: the [`Coldness`] of one user function, and the [`ArmVerdict`] of one
//! `if`. Exit: a line for a function declared or proven cold, and for a warm
//! one whose body throws on some path (the near miss a reader asks about); a
//! function that never throws is no candidate and files nothing. An `if` files
//! when one arm is cold, or both are; an `if` with no cold arm files nothing.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::ColdArm;

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};

use super::verdict::{ArmVerdict, ColdWhy, Coldness, NormalExit};

const PASS: &str = "cold_fn";

impl Coldness {
    /// File the verdict for the function `function`.
    pub(super) fn file(self, function: &HirFunction) {
        if !recording() {
            return;
        }
        let (outcome, detail) = match self {
            Coldness::Declared => (
                Outcome::Applied(Reason::SourceAnnotationDecides),
                "the source declares `@heat(cold)`".to_string(),
            ),
            Coldness::EveryPathThrows => (
                Outcome::Applied(Reason::EveryPathThrows),
                "every path of the body leaves by `throw`".to_string(),
            ),
            Coldness::Leaves(exit) => {
                if !ThrowFinder::holds_throw(&function.body) {
                    return;
                }
                (
                    Outcome::Declined(Blocker::SomePathLeavesNormally),
                    exit.words(),
                )
            }
        };
        record(|| Decision {
            pass: PASS,
            function: Some(function.id),
            node: None,
            subject: Subject::ColdFunction,
            outcome,
            detail,
        });
    }
}

impl NormalExit {
    fn words(self) -> String {
        match self {
            NormalExit::Returns => {
                "the body throws on some path, but another path leaves by `return`, `break` or `continue`"
                    .to_string()
            }
            NormalExit::FallsThrough => {
                "the body throws on some path, but control can reach its end without throwing"
                    .to_string()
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
        let (outcome, detail) = match self {
            ArmVerdict::NotACandidate => return,
            ArmVerdict::BothCold => (
                Outcome::Declined(Blocker::BothArmsLeaveColdly),
                "both arms leave by `throw`, so a branch weight would favour neither side"
                    .to_string(),
            ),
            ArmVerdict::Cold { arm, why } => (Outcome::Applied(why.reason()), why.words(arm)),
        };
        record(|| Decision {
            pass: PASS,
            function,
            node: Some(condition),
            subject: Subject::ColdBranchArm,
            outcome,
            detail,
        });
    }
}

impl ColdWhy {
    fn reason(self) -> Reason {
        match self {
            ColdWhy::FaultGuard => Reason::LeadingFaultGuardArm,
            ColdWhy::LeavesByThrow => Reason::ArmAlwaysLeavesByThrow,
        }
    }

    fn words(self, arm: ColdArm) -> String {
        match self {
            ColdWhy::FaultGuard => {
                "the `if` is the function's leading fault guard: its then-arm is the fault path, whatever it returns"
                    .to_string()
            }
            ColdWhy::LeavesByThrow => format!(
                "the {} arm leaves by `throw`, or by a call to a function that always throws, on every path",
                Self::arm_name(arm)
            ),
        }
    }

    fn arm_name(arm: ColdArm) -> &'static str {
        match arm {
            ColdArm::Then => "then",
            ColdArm::Else => "else",
            ColdArm::Neither => "neither",
        }
    }
}
