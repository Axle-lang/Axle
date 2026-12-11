//! What an operation reports back.
//!
//! Every mutating operation on the ledger answers with a value rather than
//! with a side effect the caller is expected to have predicted: which of the
//! four verdicts a claim got, which filing a merge revoked, where a moved name
//! left its release. Two of them are `#[must_use]`, and that is the contract —
//! a caller that drops the answer has an emission stack the ledger no longer
//! agrees with.

use super::super::backing::BackingId;

/// How this body came to hold a backing's storage — the fact a release is
/// filed against.
///
/// Two arms and not a boolean, because "not acquired here" is two different
/// things: storage another owner releases, which a name here may still reach
/// and hand on, and storage nobody has said anything about. The first is an
/// origin; the second is its absence, and [`Claim::Unproven`] is what its
/// absence answers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// Obtained by this body: an allocation made here, a call proven to hand
    /// back a fresh value, a parameter transferred in. The one origin a
    /// release may be granted against.
    Acquired,
    /// Reached through a container that owns it — a field, an element. The
    /// container's teardown releases it; a name here may claim it only to say
    /// so ([`ReleaseLedger::claim`] with a plan that emits nothing), which is
    /// what lets a later alias be told it is second.
    Held,
}

/// The answer to a request to release a backing.
#[must_use = "only `Granted` files a release: a producer that drops the answer emits one the ledger refused"]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Claim {
    /// Filed: the requesting name is the one release this backing will get.
    Granted(BackingId),
    /// Refused: a release is already filed against this backing. The
    /// requesting name is an alias of one that got there first.
    Held(BackingId),
    /// Refused: the backing is released outside the ledger
    /// ([`ReleaseLedger::withhold`]).
    Withheld(BackingId),
    /// Refused: nobody stated how this body obtained the storage
    /// ([`ReleaseLedger::originate`] was never called on any name reaching it).
    /// A release granted here would be a free of storage this body may not
    /// hold, so none is filed; the plan is recorded, as for every refusal.
    Unproven(BackingId),
}

impl Claim {
    /// The backing the request was about, whatever the verdict.
    pub fn backing(self) -> BackingId {
        match self {
            Claim::Granted(b) | Claim::Held(b) | Claim::Withheld(b) | Claim::Unproven(b) => b,
        }
    }

    /// The backing when the claim was filed, `None` otherwise — the shape a
    /// caller that only proceeds on success wants.
    pub fn granted(self) -> Option<BackingId> {
        match self {
            Claim::Granted(b) => Some(b),
            Claim::Held(_) | Claim::Withheld(_) | Claim::Unproven(_) => None,
        }
    }

    /// `true` when this call filed the release.
    pub fn is_granted(self) -> bool {
        matches!(self, Claim::Granted(_))
    }
}

/// What an operation did to a release that was already filed.
///
/// Reported rather than absorbed: dropping a filing is the moment a double
/// free would otherwise have been created, and a caller keeping its own
/// side table keyed on the name needs to know which name stopped being a
/// releaser.
///
/// `#[must_use]` for that exact reason. `join_backing` dropped this value and
/// left a revoked releaser on its emission stack, which freed the storage a
/// hand-written `free` had already returned to the allocator.
#[must_use]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Displaced<K> {
    /// The backing the operation left in place.
    pub backing: BackingId,
    /// The name whose filed release was dropped, when one was. `None` when
    /// nothing was filed, which is the ordinary case.
    pub superseded: Option<K>,
}

/// What a [`ReleaseLedger::repoint`] did to the release the moved name held.
///
/// `#[must_use]` for the same reason [`Displaced`] is: the name that moved may
/// have been the one emitting a backing's release, and the release did not
/// move with it. It passed to `successor`, who must now be registered to emit
/// it where *that* name lives — or, when no name reaches the backing any
/// more, it was withdrawn and the storage is `abandoned`, which a consumer
/// that keeps an emission order has to hear about.
#[must_use]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Repointed<K> {
    /// The backing the name reached before, still intact under its other
    /// names.
    pub left: BackingId,
    /// The backing the name reaches from here on.
    pub joined: BackingId,
    /// The name the release of `left` passed to, when the moved name held it
    /// and another name still reaches `left`.
    pub successor: Option<K>,
    /// `left`, when no name reaches it any more. Its filing, if any, was
    /// withdrawn: a release nothing can name is a release nothing can emit.
    pub abandoned: Option<BackingId>,
}
