//! Who receives the arguments of a call, and whether an owning rvalue handed
//! there still owes its caller a release.
//!
//! Entry: the argument-bearing expression `own_arg_temps` is about to hoist
//! from. Exit: a yes or no per argument — the pass decides nothing about
//! ownership itself, only whether a value without a name needs one.

use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};

/// What receives the arguments an expression carries, which decides whether an
/// owning rvalue handed there still owes its caller a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ArgsOwner {
    /// A function or method. It may only borrow what it is handed, so an owning
    /// rvalue outlives the call and its temporary owes the release.
    Call,
    /// A method. Owns like [`Self::Call`], and additionally its first argument
    /// is the receiver: a `Shared<T>` handle seen as its payload, whose
    /// underlying handle is named when it is an unbound rvalue.
    Method,
    /// A `new T(…)` argument its constructor keeps. A constructor that parks
    /// what it is handed makes an owning allocation the object's from that
    /// point, and a temporary named for it would be released a second time — by
    /// the temp, then by the field's own teardown.
    Constructor,
}

impl ArgsOwner {
    /// What receives the arguments of a call to `target`.
    pub(super) fn of_target(target: &HirCallTarget) -> Self {
        match target {
            HirCallTarget::Method { .. } | HirCallTarget::TraitMethod { .. } => Self::Method,
            HirCallTarget::Function(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => Self::Call,
        }
    }

    /// `true` for an argument that owns a reference the caller owes a release
    /// for, and has no name to file it under.
    ///
    /// Two halves, and both are necessary. The **type** must be one whose count
    /// the caller holds: an owning allocation `drop_insertion` reclaims by naming
    /// it, and a strong `Shared` (nullable or not: `list.get(i)` hands back a
    /// count whether or not the slot may be empty), whose discipline is
    /// exactly-*balanced* — a balance needs both ends named, and an rvalue
    /// handed straight to a **co-owning** callee is the case that proves it: the
    /// container inc's what it stores, so the caller's count is left with no
    /// owner, the count never returns to zero, and the element is never
    /// destructed. Naming the temp balances both — a borrowing callee leaves the
    /// temp's count to its scope exit, a co-owning one has already raised it.
    ///
    /// A closure on the heap owns its environment, which a name releases as long as no
    /// callee keeps it.
    ///
    /// And the expression must not already have an owner: [`HirExpr::already_has_an_owner`] for
    /// the names and views, and a value **assigned somewhere** is owned by that
    /// destination — `depth(self.a = share new Node(1))` stores a count into a
    /// field, and naming the store's value again would file a second release for
    /// it.
    ///
    /// The **receiver** settles the rest. A function may borrow, so an owning
    /// rvalue outlives the call and its temporary owes the release; a constructor
    /// that keeps its argument takes an owning allocation as the object's from
    /// that point. Only the balanced discipline still owes the caller an end
    /// there, which is why the `Constructor` arm is `Shared`-only.
    pub(super) fn owes_release_for(self, arg: &HirExpr) -> bool {
        let strong = arg.ty.is_strong_refcounted();
        // A `T | null` over an owning `T` owns what `T` owns while it is not
        // null, and its release skips a null.
        let owned = strong
            || matches!(
                arg.ty.peel_nullable(),
                HirType::Array {
                    size: ArraySize::Dynamic,
                    ..
                } | HirType::HeapOwned(_)
            )
            || arg.may_be_an_unnamed_environment();
        let holds_nothing = matches!(arg.peel_casts().kind, HirExprKind::NullLiteral);
        if !owned || holds_nothing || arg.already_has_an_owner() {
            return false;
        }
        self != ArgsOwner::Constructor || strong
    }
}

#[cfg(test)]
#[path = "arg_owner_tests.rs"]
mod tests;
