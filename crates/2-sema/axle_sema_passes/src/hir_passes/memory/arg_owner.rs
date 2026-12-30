//! Who receives the arguments of a call, and whether an owning rvalue handed
//! there still owes its caller a release.
//!
//! Entry: the argument-bearing expression `own_arg_temps` is about to hoist
//! from, and for a constructor what the constructor it runs does with each
//! argument. Exit: a yes or no per argument — the pass decides nothing about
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

/// What the constructor a `new T(…)` runs does with one of its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CtorArgument {
    /// It parks the value in the object, or declares the parameter `own`.
    Kept,
    /// It reads the value and lets go, exactly as a function borrowing it.
    Lent,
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

    /// The receiver as one argument sees it: a constructor that only borrows
    /// an argument is a call for that argument.
    pub(super) fn seen_by(self, argument: Option<CtorArgument>) -> Self {
        match (self, argument) {
            (Self::Constructor, Some(CtorArgument::Lent)) => Self::Call,
            (Self::Constructor | Self::Call | Self::Method, _) => self,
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
    /// And the expression must not already have an owner: [`has_an_owner`] for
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
            );
        let holds_nothing = matches!(arg.peel_casts().kind, HirExprKind::NullLiteral);
        if !owned || holds_nothing || has_an_owner(arg) {
            return false;
        }
        self != ArgsOwner::Constructor || strong
    }
}

/// Whether the expression's value already has an owner — a place the program
/// holds it under, or a view of one.
///
/// A name (a local, a parameter, a global, a value a lambda captured), a
/// projection naming storage its container owns, a `Shared<T>` handle seen as its
/// payload (the handle's object lent for one call, whose count the handle keeps),
/// and a **store** — an `Assign`'s value belongs to its lvalue, and that store is what files the
/// acquisition. Naming any of them again would file a second release for one
/// value. The address of such a place (`&a`, a struct lent to a by-address
/// parameter) is a view of it, owned by whoever owns the place; the address of an
/// unowned value (`&make()`) is not.
///
/// A block hands on what it yields: a name declared around it is the owner of the
/// value still, where a name of the block's own gives it away with the block.
///
/// A cast retypes its operand and moves nothing, so it has the operand's owner:
/// `h as Holder`, the non-null view of a nullable `h` an `if (h != null)` arm
/// reads, is `h`'s, and naming it would file a second release beside `h`'s own.
fn has_an_owner(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::Cast(c) => c.kind.is_shared_payload() || has_an_owner(&c.expr),
        HirExprKind::AddrOf(place) => has_an_owner(place),
        HirExprKind::Block(block) => block.yields_a_name_from_outside(),
        kind => matches!(
            kind,
            HirExprKind::Local(_)
                | HirExprKind::Param(_)
                | HirExprKind::SelfExpr
                | HirExprKind::Field(_)
                | HirExprKind::SafeField(_)
                | HirExprKind::TupleAccess { .. }
                | HirExprKind::Index(_)
                | HirExprKind::Global(_)
                | HirExprKind::EnvCapture(_)
                | HirExprKind::Assign(_)
        ),
    }
}
