//! One operand of the ordered walk: how it is handed over, who releases it, and what it
//! leaves behind for the operands after it.
//!
//! Entry: an expression in operand position. Exit: the facts [`super::operands`] orders
//! its lifts by.

use axle_hir::expr::HirExpr;
use axle_hir::query::BindingWrites;

use axle_sema_facts::place::addr_taken::AddressTaken;

use super::ArgsOwner;

/// One operand of an ordered sequence.
pub(super) struct Operand<'e> {
    pub(super) expr: &'e mut HirExpr,
    /// The convention the operand is handed under when it is an argument of a
    /// call or an allocation; `None` for an operand of an operator, which is
    /// consumed by the operation and owes nothing to a callee.
    pub(super) handed_to: Option<ArgsOwner>,
    pub(super) released_by: ReleasedBy,
}

/// An operand at its place in the sequence, with what the rest of the sequence does to it.
pub(super) struct Turn<'e> {
    pub(super) operand: Operand<'e>,
    /// What keeps its object alive until the operation is over.
    pub(super) hold: Hold,
    /// Who takes it when it is lifted. An operand the object made would keep is the
    /// frame's as long as a later one may raise.
    pub(super) lifted_for: Option<ArgsOwner>,
    /// What the operands after it write.
    pub(super) written_later: BindingWrites,
}

/// What has to take a name for the object behind an operand to outlive its use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    /// Nothing: the object stays where it is, or the operand is a copy.
    Nothing,
    /// The counted handle it is read through.
    ItsHandle,
    /// The operand, and the handle it is read through when there is one.
    Itself,
}

impl<'e> Operand<'e> {
    /// An operand the operation reads and takes nothing of.
    pub(super) fn read(expr: &'e mut HirExpr) -> Self {
        Operand {
            expr,
            handed_to: None,
            released_by: ReleasedBy::Caller,
        }
    }

    /// A part of a literal, which holds it from then on.
    pub(super) fn part(expr: &'e mut HirExpr) -> Self {
        Operand {
            expr,
            handed_to: None,
            released_by: ReleasedBy::Callee,
        }
    }

    /// The value a field, an element or a length is read from. It stands where
    /// the receiver of a method does: the operand evaluated first, lent for the
    /// read, and an unbound result there has no other name. `make().surface`
    /// releases what `make` allocated once `make()` is named.
    pub(super) fn receiver(expr: &'e mut HirExpr) -> Self {
        Operand {
            expr,
            handed_to: Some(ArgsOwner::Method),
            released_by: ReleasedBy::Caller,
        }
    }

    /// Whether the operand is lent, and read through a handle a place holds. A number
    /// is copied before the operation, whatever it was read from.
    pub(super) fn is_lent_through_a_stored_handle(&self) -> bool {
        let is_lent = self.handed_to.is_some() && !self.expr.ty.is_primitive_or_void();
        is_lent && reads_a_stored_handle(self.expr)
    }
}

/// Whether `read` goes through a handle that a field or an element holds.
pub(super) fn reads_a_stored_handle(read: &HirExpr) -> bool {
    let handle = read.handle_read_through();
    handle.is_some_and(|handle| handle.place_step().is_some())
}

/// Who releases an operand that owes its release.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReleasedBy {
    /// The frame that evaluates it.
    Caller,
    /// The callee that takes it for its own, or the literal it is a part of.
    Callee,
}

/// What an operand leaves behind after its own lifts, for the operands after it.
pub(super) enum Residue {
    /// Nothing observable: a lifted value may pass it.
    Inert,
    /// A plain scalar computed in place: copying it into a temp ahead of a later
    /// lift preserves the order and creates no owner.
    Spillable,
    /// An acting value that is not a plain scalar. No later operand may be lifted
    /// past it.
    Pinned,
}

impl Residue {
    /// What `operand` leaves behind, `later` being what the operands after it
    /// write. A read of such a binding, or of one whose address is taken, is
    /// never inert: a value lifted ahead of it can write the binding, so the
    /// read must keep its place (spilled when it is a scalar, pinning the walk
    /// otherwise).
    pub(super) fn of(
        operand: &HirExpr,
        address_taken: &AddressTaken,
        later: &BindingWrites,
    ) -> Residue {
        if address_taken.moves_unseen(operand, later) {
            return Residue::Inert;
        }
        match operand.ty.is_value_primitive() {
            true => Residue::Spillable,
            false => Residue::Pinned,
        }
    }
}
