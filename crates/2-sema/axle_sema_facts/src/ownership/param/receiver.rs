//! What each constructor does with the object it builds — the walk the
//! ownership kernel's [`RetentionTable`] solves over the program's
//! constructors.
//!
//! Two readers rest on the answer and must read the same one, or one frees what
//! the other left standing:
//!
//! - the escape analysis, which keeps an allocation off the stack and the arena
//!   when its constructor parks the receiver somewhere that survives the frame
//!   (a field of an argument, a global, a collection): neither is memory any
//!   holder may release;
//! - the allocation lowering, which frees the block a raising constructor
//!   abandoned only when no copy of it can remain.
//!
//! Both read `HirFunction::receiver_retention`, which `hir_passes::memory::retention`
//! stamps from this solve once, before any transform rewrites a constructor body.
//!
//! The question is "does a copy of `self` leave the constructor", which
//! [`super::capture`] already answers for the `nocapture` stamp: a field, an
//! element, a global, a closure, a launch, a returned or thrown value, or any
//! call argument it cannot clear counts as a copy. This walk relaxes two
//! positions `nocapture` must keep refusing, because the callee writes through
//! the receiver there:
//!
//! - `super(…)`, the shape every exception class has, cleared only when the
//!   base constructor the node names is itself contained in the solve so far.
//!   The verdict is a greatest fixpoint over the base chain: the kernel starts
//!   every constructor contained and moves one to kept whenever its walk finds
//!   the receiver leaving.
//! - a call that only lends the receiver ([`OwnershipFacts::lends_address`]):
//!   no party holds the argument once the call returns, and the call's value
//!   cannot carry an object address. `self.fill(i)` in a constructor is that
//!   call; counted as a copy, it would keep every object whose constructor
//!   calls one of its own methods off the stack, with no holder left to
//!   release it. The address of a place inside the receiver is lent the same
//!   way, which is how `self.install.root()` reaches a struct method: the
//!   callee's `self` is a pointer into the object either way.
//!
//! The value half asks about the object's address, not about the storage its
//! fields own: a `string` read back from a field is a buffer of its own, never
//! a pointer into the object, so a getter returning one lends its receiver. A
//! value that can carry an address (a class, a pointer, a closure) keeps it.
//!
//! A constructor the walk cannot read — native, body-less, `async` — is outside
//! the solve and answers [`Retention::Unread`]: the release reader refuses it
//! (absence costs a leak on the throwing path), the escape reader leaves it
//! where it was, since a native constructor builds a handle the runtime owns.
//! A verdict that was wrong in the contained direction would cost a
//! use-after-free, so every unmodelled position in a readable body is a keep.
//!
//! Entry: the program. Exit: one [`Retention`] per readable constructor, or the
//! kernel's [`Unconverged`] refusal.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{KeptAt, Retention};

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirSuperCall;

use axle_sema_ownership::decide::{CaptureWalk, RetentionTable, Unconverged};

use super::capture::{capture_channels_policy, CapturePolicy, LentPlaceAddress, PassedArgument};
use crate::ownership::retention::OwnershipFacts;

/// The receiver walk over one program's constructors.
pub struct ReceiverWalk<'a> {
    program: &'a HirProgram,
    /// Who keeps an argument past a call: what clears a call that lends `self`.
    facts: OwnershipFacts,
}

impl<'a> ReceiverWalk<'a> {
    /// The walk over `program`.
    pub fn of(program: &'a HirProgram) -> Self {
        Self {
            program,
            facts: OwnershipFacts::build(program),
        }
    }

    /// The constructors this walk can read, in id order: the solve's domain.
    pub fn constructors(&self) -> impl Iterator<Item = FunctionId> + 'a {
        self.program
            .functions
            .iter()
            .filter(|f| is_analysable_constructor(f))
            .map(|f| f.id)
    }

    /// Solve every readable constructor's retention of its receiver.
    pub fn solve(&self) -> Result<RetentionTable<FunctionId>, Unconverged> {
        RetentionTable::solve(self.constructors(), self)
    }
}

impl CaptureWalk<FunctionId> for ReceiverWalk<'_> {
    /// A constructor with no receiver parameter has nothing the walk can follow,
    /// which is read as keeping it, never as containing it.
    fn capture(&self, ctor: &FunctionId, current: &RetentionTable<FunctionId>) -> Retention {
        let Some(f) = self.program.functions.get(ctor.0 as usize) else {
            return Retention::Unread;
        };
        let Some(receiver) = f.receiver_param() else {
            return Retention::Kept {
                at: KeptAt::Unmodelled,
            };
        };
        let base_keeps_nothing = |call: &HirSuperCall| {
            call.base_ctor
                .is_some_and(|base| current.get(&base) == Retention::Contained)
        };
        let call_lends = |arg: PassedArgument<'_>| {
            let result = self.program.object_address_in(arg.call_value);
            self.facts.lends_address(arg.target, arg.slot, result)
        };
        let policy = CapturePolicy {
            arg_is_read_through: &call_lends,
            lent_place_address: LentPlaceAddress::IsRead,
            super_call_is_read_through: &base_keeps_nothing,
            ..CapturePolicy::default()
        };
        match capture_channels_policy(&f.body, Some(receiver.0), policy).get(&receiver.0) {
            None => Retention::Contained,
            Some(channel) => Retention::Kept {
                at: channel.kept_at(),
            },
        }
    }
}

/// A constructor with a body this walk can read: a native one runs code the HIR
/// does not show, and an `async` body is a state machine whose receiver is a
/// frame field.
fn is_analysable_constructor(f: &HirFunction) -> bool {
    f.is_constructor() && f.holds_a_body() && !f.is_async && f.async_frame.is_none()
}
