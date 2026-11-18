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
//! is refused and the binding leaks, which is the direction that stays safe.

use axle_hir::{AllocEscape, HirExpr, HirExprKind, HirVariableDecl, TypeId};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::decision::heap_site::HeapSite;
use crate::hir_passes::memory::drop_insertion::decision::table::exits_owed_by;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;

/// The tier a branch's objects live in, as far as one release can serve them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum BranchOwnership {
    /// Every object is on the heap and confined to this scope: released by
    /// type, destructor then free.
    Heap,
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
    Heap,
    Stack(TypeId),
    Foreign,
}

impl ArmStorage {
    /// What two arms together yield: the meet, where `Foreign` absorbs and
    /// differing tiers cannot share one release.
    fn with(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nothing, kept) | (kept, Self::Nothing) => kept,
            (Self::Heap, Self::Heap) => Self::Heap,
            (Self::Stack(a), Self::Stack(b)) if a == b => Self::Stack(a),
            (Self::Heap, Self::Stack(_))
            | (Self::Stack(_), Self::Heap)
            | (Self::Stack(_), Self::Stack(_))
            | (Self::Foreign, _)
            | (_, Self::Foreign) => Self::Foreign,
        }
    }
}

impl Walker<'_> {
    /// The ownership a branching `value` hands whatever binds it.
    pub(in super::super) fn branch_ownership(&self, value: &HirExpr) -> BranchOwnership {
        let storage = value
            .value_leaves()
            .into_iter()
            .map(|arm| self.arm_storage(arm))
            .fold(ArmStorage::Nothing, ArmStorage::with);
        match storage {
            ArmStorage::Heap => BranchOwnership::Heap,
            ArmStorage::Stack(class) => BranchOwnership::Stack(class),
            ArmStorage::Nothing | ArmStorage::Foreign => BranchOwnership::Unowned,
        }
    }

    /// The release `decl` owes for a branching initialiser, or `None` when it
    /// owes none or the initialiser is not a branch.
    pub(super) fn branch_release_plan(&self, decl: &HirVariableDecl) -> Option<ReleasePlan> {
        let init = decl.init.as_ref()?.peel_casts();
        if !init.is_branching_value() || self.owned_object_drop(&decl.ty).is_none() {
            return None;
        }
        match self.branch_ownership(init) {
            BranchOwnership::Heap => Some(ReleasePlan::ByType),
            BranchOwnership::Stack(class) => self.stack_branch_plan(decl, class),
            BranchOwnership::Unowned => None,
        }
    }

    /// A stack object owes its destructor, and only when the class has one and
    /// the local still names what it was bound to: a rebound or container-elided
    /// local would run it over storage another declaration made.
    fn stack_branch_plan(&self, decl: &HirVariableDecl, class: TypeId) -> Option<ReleasePlan> {
        let owes_destructor = self.destructors.contains(&class)
            && !self.rebound_locals.contains(&decl.local)
            && !self.dtor_elided_containers.contains(&decl.local);
        owes_destructor.then_some(ReleasePlan::StackDtor(class))
    }

    /// Does the frame release the heap object `arm` allocates? Asked of the
    /// decision the arm's facts earn, so a branch and a binding read one rule.
    fn frame_owns_arm(&self, arm: &HirExpr, escape: AllocEscape) -> bool {
        let decision = HeapSite::arm(arm.id, escape).decision();
        exits_owed_by(&decision.normal).is_some()
    }

    fn arm_storage(&self, arm: &HirExpr) -> ArmStorage {
        let arm = arm.peel_casts();
        match &arm.kind {
            HirExprKind::NullLiteral => ArmStorage::Nothing,
            HirExprKind::StackAlloc(alloc) => ArmStorage::Stack(alloc.ty),
            HirExprKind::HeapAlloc(alloc) if self.frame_owns_arm(arm, alloc.escape) => {
                ArmStorage::Heap
            }
            HirExprKind::Call(_) if self.call_returns_fresh_owned(Some(arm)) => ArmStorage::Heap,
            // An escaping or unproven heap object is somebody else's to
            // release, an arena object is rewound rather than released, and
            // every other shape reads storage that already existed.
            _ => ArmStorage::Foreign,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::HirStmtKind;

    use crate::tests;

    const NODE: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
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
