//! What a value that picks among several objects hands the binding it
//! initialises, and the one release that binding owes for it.
//!
//! Entry: a `?:`, `match`, `match type` or `??` initialiser. Exit: a
//! [`BranchOwnership`] naming the tier every arm allocates in, or the refusal.
//!
//! One release is filed for whichever arm ran, so it has to be right for all of
//! them: every arm is `null` or an object this body made, and the objects share
//! a tier. A borrowed arm would be released a second time by its owner, and a
//! stack arm beside a heap one would reach `free` with a frame address. Either
//! is refused here. A name whose branches differ only in who owns the value gets
//! a drop flag the branch sets (`bindings::partly_owned_choice`); any other
//! leaks, which is the direction that stays safe.

use axle_hir_core::ids::TypeId;
use axle_hir_core::stamp::Reason;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirVariableDecl;

use axle_sema_decisions::{Blocker, Outcome};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::decision::heap_site::HeapSite;
use crate::hir_passes::memory::drop_insertion::decision::journal::{
    note_name_release, ReleaseSite,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

/// The tier a branch's objects live in, as far as one release can serve them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum BranchOwnership {
    /// Every object is on the heap and this frame's to release, at `exits`:
    /// released by type, destructor then free.
    Heap { exits: ExitPaths },
    /// Every object is a stack object of one class: only its destructor runs,
    /// the frame reclaims the bytes.
    Stack(TypeId),
    /// An arm is not storage this body made, the tiers differ, or no arm makes
    /// any.
    Unowned,
}

/// What one arm of a branch yields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArmStorage {
    Nothing,
    Heap(ExitPaths),
    Stack(TypeId),
    Foreign,
}

impl ArmStorage {
    /// What two arms together yield: the meet, where `Foreign` absorbs and
    /// differing tiers cannot share one release.
    ///
    /// Heap arms owed at different exits share the narrower set when one is
    /// every exit and the other the normal ones: skipping the release on a
    /// raise leaks the arm owed there, and never frees one a task still reads.
    fn with(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nothing, kept) | (kept, Self::Nothing) => kept,
            (Self::Heap(a), Self::Heap(b)) => match (a, b) {
                _ if a == b => Self::Heap(a),
                (ExitPaths::EveryExit, ExitPaths::NormalExitsOnly)
                | (ExitPaths::NormalExitsOnly, ExitPaths::EveryExit) => {
                    Self::Heap(ExitPaths::NormalExitsOnly)
                }
                _ => Self::Foreign,
            },
            (Self::Stack(a), Self::Stack(b)) if a == b => Self::Stack(a),
            (Self::Heap(_), Self::Stack(_))
            | (Self::Stack(_), Self::Heap(_))
            | (Self::Stack(_), Self::Stack(_))
            | (Self::Foreign, _)
            | (_, Self::Foreign) => Self::Foreign,
        }
    }
}

/// File whether the name bound to `choice` releases what it holds.
fn note_ownership(choice: &HirExpr, ownership: BranchOwnership) {
    let (outcome, detail) = match ownership {
        BranchOwnership::Heap { .. } | BranchOwnership::Stack(_) => (
            Outcome::Applied(Reason::EveryBranchYieldsAnOwnedObject),
            "every branch yields an object of this frame, in one tier",
        ),
        BranchOwnership::Unowned => (
            Outcome::Declined(Blocker::ChoiceMixesOwners),
            "a branch yields an object somebody else releases",
        ),
    };
    note_choice(choice, outcome, detail);
}

fn note_choice(choice: &HirExpr, outcome: Outcome, detail: &'static str) {
    note_name_release(ReleaseSite::Initialiser(choice.id), outcome, detail);
}

impl Walker<'_> {
    /// The ownership a branching `value` hands whatever binds it.
    pub(in super::super) fn branch_ownership(&self, value: &HirExpr) -> BranchOwnership {
        let storage = value
            .value_leaves_through_carriers()
            .into_iter()
            .map(|arm| self.arm_storage(arm))
            .fold(ArmStorage::Nothing, ArmStorage::with);
        match storage {
            ArmStorage::Heap(exits) => BranchOwnership::Heap { exits },
            ArmStorage::Stack(class) => BranchOwnership::Stack(class),
            ArmStorage::Nothing | ArmStorage::Foreign => BranchOwnership::Unowned,
        }
    }

    /// The release `decl` owes for a branching initialiser and the exits it
    /// runs at, or `None` when it owes none or the initialiser is not a branch.
    pub(super) fn branch_release_plan(
        &self,
        decl: &HirVariableDecl,
    ) -> Option<(ReleasePlan, ExitPaths)> {
        let init = decl.init.as_ref()?.peel_casts();
        if !init.is_branching_value() || self.owned_object_drop(&decl.ty).is_none() {
            return None;
        }
        // The branch that runs says who releases the value, and the flag of the
        // name answers for it.
        if self.foreign_choice.is_some() {
            note_choice(
                init,
                Outcome::Applied(Reason::TheBranchTakenSaysWhoReleases),
                "one branch yields an object of this frame, another somebody else's",
            );
            return None;
        }
        let ownership = self.branch_ownership(init);
        note_ownership(init, ownership);
        match ownership {
            BranchOwnership::Heap { exits } => Some((ReleasePlan::ByType, exits)),
            BranchOwnership::Stack(class) => self
                .stack_branch_plan(decl, class)
                .map(|plan| (plan, ExitPaths::EveryExit)),
            BranchOwnership::Unowned => None,
        }
    }

    /// A stack object owes its destructor, and only when the class has one and
    /// the local still names what it was bound to: a rebound or container-elided
    /// local would run it over storage another declaration made.
    fn stack_branch_plan(&self, decl: &HirVariableDecl, class: TypeId) -> Option<ReleasePlan> {
        let owes_destructor = self.tables.destructors.contains(&class)
            && !self.rebound_locals.contains(&decl.local)
            && !self.dtor_elided_containers.contains(&decl.local);
        owes_destructor.then_some(ReleasePlan::StackDtor(class))
    }

    fn arm_storage(&self, arm: &HirExpr) -> ArmStorage {
        let arm = arm.peel_casts();
        match &arm.kind {
            HirExprKind::NullLiteral => ArmStorage::Nothing,
            HirExprKind::StackAlloc(alloc) => ArmStorage::Stack(alloc.ty),
            HirExprKind::HeapAlloc(alloc) => {
                let site = HeapSite::in_place(
                    arm.id,
                    alloc.escape,
                    self.departures.in_place(arm.id).departures(),
                );
                site.exits_owed()
                    .map_or(ArmStorage::Foreign, ArmStorage::Heap)
            }
            HirExprKind::Call(_) | HirExprKind::Await(_)
                if self.callee_returns().hands_over_value(arm) =>
            {
                ArmStorage::Heap(ExitPaths::EveryExit)
            }
            // An escaping or unproven heap object is somebody else's to
            // release, an arena object is rewound rather than released, and
            // every other shape reads storage that already existed.
            _ => ArmStorage::Foreign,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::stmt::HirStmtKind;

    use crate::tests;

    const NODE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() {}
}
";

    /// How many scope-exit releases of an object `function` of `source` ends
    /// with, whichever tier the object landed in.
    fn object_releases(source: &str, function: &str) -> usize {
        let program = tests::analyze_code_uninlined(&format!("{NODE}{source}"));
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        f.body
            .stmts
            .iter()
            .filter(|stmt| {
                matches!(
                    stmt.kind,
                    HirStmtKind::StackDtor { .. } | HirStmtKind::DropOwnedObject { .. }
                )
            })
            .count()
    }

    #[test]
    fn test_branch_release_a_ternary_of_fresh_objects_owes_one_release() {
        let source = "fn scenario(c : bool) : void {
    let n : Node = c ? new Node(1) : new Node(2);
}
";
        assert_eq!(object_releases(source, "scenario"), 1);
    }

    #[test]
    fn test_branch_release_a_match_of_fresh_objects_owes_one_release() {
        let source = "fn scenario(k : i32) : void {
    let n : Node = match k { 1 => new Node(1), _ => new Node(2) };
}
";
        assert_eq!(object_releases(source, "scenario"), 1);
    }

    /// The arm names the object the call reads in a block of its own, and the
    /// call's result is still what the arm yields.
    #[test]
    fn test_branch_release_an_arm_that_names_a_temporary_owes_one_release() {
        let source = "fn after(n : Node) : Node { return new Node(n.v + 1); }
fn scenario(c : bool) : void {
    let n : Node = c ? after(new Node(1)) : new Node(2);
}
";
        assert_eq!(object_releases(source, "scenario"), 1);
    }

    #[test]
    fn test_branch_release_a_borrowed_arm_owes_none() {
        let source = "fn scenario(p : Node, c : bool) : void {
    let n : Node = c ? p : new Node(2);
}
";
        assert_eq!(object_releases(source, "scenario"), 0);
    }

    #[test]
    fn test_branch_release_a_null_coalesce_over_a_place_owes_none() {
        let source = "fn scenario(p : Node | null) : void {
    let n : Node = p ?? new Node(2);
}
";
        assert_eq!(object_releases(source, "scenario"), 0);
    }
}
