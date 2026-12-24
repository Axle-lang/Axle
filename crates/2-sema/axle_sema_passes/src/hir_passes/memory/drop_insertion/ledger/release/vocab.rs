//! The names and reasons a release is filed under — the vocabulary
//! `super::release`'s filing door takes and the ledger stores.
//!
//! Split from the door so the door stays about *filing*: join, state an
//! origin, claim, register. These are the labels that operation and its
//! withholdings are written against, read by the walker, the field store and
//! the audit alike.

use axle_hir_core::ids::{LocalId, ParamId};

use axle_sema_decisions::Blocker;

use crate::hir_passes::memory::drop_insertion::fields::decline::Decline;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ScopeSerial;
use crate::hir_passes::memory::drop_insertion::program::collectors::PlaceRoot;

/// A name that can reach heap storage inside one function body.
///
/// Two kinds, because a field is a name too. `let old = self.buf` parks a
/// container's storage in a local, and `drop bx.data` releases storage the
/// container's destructor also releases — neither is expressible while only
/// locals have names. Naming what each reaches, rather than reading the
/// *shape* of the initialiser, is what makes both answerable.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::hir_passes::memory::drop_insertion) enum Backed {
    /// A local binding.
    Local(LocalId),
    /// A parameter, including the `self` receiver.
    ///
    /// A parameter names storage the *caller* allocated, so it is a name this
    /// scope must be able to reach: `let b = xs` gives that storage a second
    /// name here, and without the first one there is nothing for the second to
    /// collapse onto — the ledger grants it a release of a buffer the caller
    /// also releases.
    Param(ParamId),
    /// A field of a container reached through a simple place (`self.f`, `x.f`)
    /// — the `(root, field-index)` pair
    /// [`projection_field_key`](crate::hir_passes::memory::drop_insertion::program::collectors::projection_field_key)
    /// resolves.
    Field(PlaceRoot, u32),
}

/// Why a backing is released outside this scope's cleanup.
///
/// Three facts, not one, because the strong-refcount discipline reads them
/// apart. A `Shared<T>` passed to a callee is **borrowed** — the callee never
/// decs a parameter — so the binding still owns its own strong count and keeps
/// its dec; only an `own ↔ Shared` transition, whose lowering reclaims the
/// operand's storage itself, takes the dec away. Collapsing the three into one
/// boolean is what made "released elsewhere" mean two different things at two
/// call sites.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_passes::memory::drop_insertion) enum Withheld {
    /// Passed as an `own` argument, stored into an outliving place, spawned.
    /// The new holder releases it.
    MovedOut,
    /// `drop local`, or a handle the author `close()`s by hand. A second
    /// `handles::release` on the same `i64` reconstructs a `Box`, so that is a
    /// double free rather than a no-op.
    ReleasedByHand,
    /// A stdlib handle whose registry index the body read out as a bare `i64`
    /// (`inp.rawHandle()`). Past that call the index has a holder this pass
    /// cannot name, so the scope hands nothing back — see
    /// [`axle_sema_facts::ownership::released_elsewhere`].
    HandleIndexEscaped,
    /// Consumed by an `own ↔ Shared<T>` transition (`share x` /
    /// `unshare s`), whose lowering reclaims the operand.
    TransitionConsumed,
    /// A parameter the caller kept — `xs : T[]` or `mut xs : T[]`, whose
    /// convention is documented as "caller retains ownership". The direction
    /// is the opposite of [`Withheld::MovedOut`]: nothing was handed over, so
    /// nothing here may hand it back.
    CallerOwned,
    /// A store on some paths only gives the name storage of another owner
    /// (`if (c) { b = param; }`), and no flag can say which path ran: the exit
    /// releases nothing, on either path. A store in a loop does the same to a
    /// name the body declares: the next turn binds it to a value two outer names
    /// already share.
    LentOnSomePaths(LoanCause),
    /// The value a field store displaces, left alone for this reason — see
    /// `field_store`. A decision rather than an oversight, so it is filed.
    DisplacedFieldValue(Decline),
}

impl Withheld {
    /// `true` for a withholding a drop flag can stand in for: the value leaves
    /// through a door the walk marks (`bindings::departure_doors`) — a move to
    /// a new holder, or an `own → Shared` transition at a `share` — so on the
    /// paths that skip the door the frame still owes the release, and the flag
    /// says which path ran. Every other reason names a releaser the flag cannot
    /// see, and keeps the release withheld.
    pub(in crate::hir_passes::memory::drop_insertion) fn is_answered_by_a_flag(self) -> bool {
        match self {
            Withheld::MovedOut | Withheld::TransitionConsumed => true,
            Withheld::ReleasedByHand
            | Withheld::HandleIndexEscaped
            | Withheld::CallerOwned
            | Withheld::LentOnSomePaths(_)
            | Withheld::DisplacedFieldValue(_) => false,
        }
    }
}

/// What kept a name's storage shared with an owner no walk position tells
/// apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_passes::memory::drop_insertion) enum LoanCause {
    /// A store on some paths only, and no drop flag can follow the name.
    NoFlagFollows,
    /// The name is declared again on each turn of a loop its new sharer
    /// outlives.
    SharedOnTheNextTurn,
    /// The turns of a loop left the name on either of two storages.
    LeftOnEitherStorage,
    /// A name outlives the block of the owner it reads.
    OwnerEndsFirst,
    /// The snapshot that would hold the owners apart could not be filed.
    SnapshotRefused,
    /// No snapshot can hold the owners of a loop apart.
    TurnsNotHeldApart,
}

impl LoanCause {
    /// The premise the journal files the loan under.
    pub(in crate::hir_passes::memory::drop_insertion) fn blocker(self) -> Blocker {
        match self {
            LoanCause::NoFlagFollows => Blocker::LoanNoFlagFollows,
            LoanCause::SharedOnTheNextTurn | LoanCause::LeftOnEitherStorage => {
                Blocker::LoanSharedAcrossTurns
            }
            LoanCause::OwnerEndsFirst => Blocker::LoanOwnerEndsFirst,
            LoanCause::SnapshotRefused | LoanCause::TurnsNotHeldApart => {
                Blocker::LoanTurnsNotHeldApart
            }
        }
    }

    /// What follows the name in the journal line.
    pub(in crate::hir_passes::memory::drop_insertion) fn explain(self) -> &'static str {
        match self {
            LoanCause::NoFlagFollows => "holds storage of another owner on some paths",
            LoanCause::SharedOnTheNextTurn => "reads on the next turn a value two names share",
            LoanCause::LeftOnEitherStorage => "may hold either of two storages after the loop",
            LoanCause::OwnerEndsFirst => "owns a value read past the end of its block",
            LoanCause::SnapshotRefused => "takes no snapshot to hold the owners apart",
            LoanCause::TurnsNotHeldApart => "may share its storage across the turns of a loop",
        }
    }
}

/// One local that read a container field, and the block it was declared in.
///
/// The block travels with it because the release it may later be handed is owed
/// at *that* block's exit — see `Walker::register_cleanup_in`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::hir_passes::memory::drop_insertion) struct FieldReader {
    pub(in crate::hir_passes::memory::drop_insertion) local: LocalId,
    pub(in crate::hir_passes::memory::drop_insertion) scope: ScopeSerial,
}
