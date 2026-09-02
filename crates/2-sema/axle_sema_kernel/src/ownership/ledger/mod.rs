//! One backing, one release — the exactly-once discipline as a data
//! structure instead of a convention.
//!
//! # Role
//!
//! Cleanup insertion is many independent producers deciding, each on its own
//! evidence, that some storage owes a release: a scope exit, a class's field
//! teardown, a reassignment reclaim, a user's explicit free, a move into a
//! callee. A double free is two of them deciding it about the **same**
//! storage. The usual defence is a skip set per producer pair — "an explicitly
//! freed local must not also get a scope-exit drop", "a moved-out local must
//! not also get a `DropOwnedObject`" — and it fails the same way every time: a
//! new producer is one skip set short, and nothing says so. Nothing goes red;
//! the program double-frees.
//!
//! [`ReleaseLedger`] inverts that. A release is **filed against the backing**,
//! never against a spelling, and the ledger is the only place a filing lives.
//! Filing a second release on a backing that already has one returns
//! [`Claim::Held`] — the second release is not created, so it cannot be
//! emitted, and the caller is told rather than silently obeyed. Aliasing two
//! names ([`ReleaseLedger::alias`]) collapses them onto one backing, so every
//! filing and every withholding that applied to either applies to both from
//! then on, retroactively and in advance.
//!
//! # The first link: a release is filed against an acquisition
//!
//! Identity says which names reach one storage and arity says it is released
//! once. Neither says the storage is this body's to release at all. A name a
//! producer mints for a value it did not obtain — the result of a call whose
//! body hands back a field of its receiver — reaches a backing nothing else
//! names, and a ledger that grants the first claim on any unclaimed backing
//! grants that one: the object's own buffer, freed by its caller. That was not
//! a missing alias; it was a release with no acquisition behind it.
//!
//! So a backing carries an [`Origin`] — how this body came to hold the storage
//! — and [`ReleaseLedger::claim`] grants nothing on a backing that has none.
//! [`Origin::Acquired`] is storage this body obtained: an allocation made here,
//! a call proven to hand back a fresh value, an `own` parameter transferred in.
//! [`Origin::Held`] is storage another owner releases — a field or element of a
//! container, reached through a projection — which a name here may reach and
//! may hand on, but never releases itself. A producer states the origin when it
//! declares the name ([`ReleaseLedger::originate`]); a claim on a backing with
//! no stated origin is [`Claim::Unproven`], and no release is filed. That is the
//! gate every producer passes through, so a producer that forgets the question
//! gets the refusal rather than the double free.
//!
//! # The four answers, and why they are four
//!
//! * [`Claim::Granted`] — this name is the releaser. Exactly one name per
//!   backing ever gets this.
//! * [`Claim::Held`] — the backing already has a releaser. Not an error: it is
//!   the answer an alias should get, and the whole point is that the caller
//!   need not have known it was an alias.
//! * [`Claim::Withheld`] — the storage is released by something outside the
//!   ledger's reach (a user's own `free`, a move into a callee, a transition
//!   that consumes the operand). No release is filed, and a later
//!   [`ReleaseLedger::claim`] on the same backing keeps getting this answer,
//!   whichever order the two facts were discovered in.
//! * [`Claim::Unproven`] — nobody said how this body obtained the storage. No
//!   release is filed, which leaks where it cannot prove and never frees what
//!   it cannot prove it holds. The one answer of the four that names a
//!   *missing fact* rather than a decision, and [`ReleaseLedger::unproven`]
//!   enumerates it so the fact can be supplied.
//!
//! # Declaration and reassignment are two operations
//!
//! `let b = a` makes `b` a second name for `a`'s storage: [`ReleaseLedger::alias`]
//! merges the two, and every name already collapsed onto `a` comes along, which
//! is right. `a = c` makes `a` — and only `a` — reach `c`'s storage; `b` still
//! names the buffer `a` held. A union there carries `b` onto `c`'s backing, and
//! from then on every question about the old buffer is answered with the new
//! one's facts, while nobody releases the old one. [`ReleaseLedger::repoint`] is
//! the reassignment: it moves one name, and when that name held the backing's
//! release the release passes to the first name still reaching it, reported as
//! [`Repointed::successor`] so the consumer can emit it where that name lives.
//!
//! # The ceiling, and the floor
//!
//! Those three answers bound a backing at **at most one** release: the
//! ceiling, and the direction that corrupts. They say nothing about a backing
//! that gets **none** — the direction that leaks, and the one no per-producer
//! check can see, because the failure is that no producer ran.
//!
//! [`ResourceState`] names that state ([`ResourceState::Unaccounted`]) instead
//! of leaving it as the absence of two lookups, and [`ReleaseLedger::unaccounted`]
//! enumerates it. A deliberate leak is not in it: a producer that means to
//! leave storage alone [`ReleaseLedger::withhold`]s it, which is a decision and
//! is recorded as one. What remains is storage nobody decided about — which is
//! what a forgotten release actually is.
//!
//! A withholding carries the caller's **reason** (`R`), because not every
//! producer treats every reason alike: a discipline that is exactly-*balanced*
//! rather than exactly-*once* keeps its release through a move — the callee
//! borrows — and drops it only when the storage was genuinely consumed.
//! [`ReleaseLedger::withheld_reason`] is how that distinction is asked, so it
//! stays data on the backing instead of a second set beside the ledger.
//!
//! # Filed with the plan, at the allocation
//!
//! A claim carries the **release plan** the allocation determines — the tier,
//! the header, the per-element disposition. Filing the plan where the backing
//! is declared is what keeps the free synchronised with the alloc: a consumer
//! that reads the plan back off the ledger cannot pick a shape from the type
//! at emit time and disagree with what was allocated.
//!
//! # What it does not own
//!
//! *Order.* Releases fire in a caller's own order (LIFO within a scope, before
//! a `return`, at a `break`). The ledger answers *whether* and *what*, never
//! *when*: a structure that owned both would have to model scopes, and scoping
//! is the caller's language.
//!
//! Language-agnostic (L0, R-09): `K` (the name) and `P` (the plan) are caller
//! generics. Nothing here names an Axle type.

use std::collections::{BTreeMap, HashMap};

use super::backing::Backings;

mod read;
mod report;
#[cfg(test)]
mod tests;
mod write;

pub use report::{Claim, Displaced, Origin, Repointed};

/// The exactly-once release registry. See the module documentation.
///
/// # Invariant
///
/// A backing is **never both filed and withheld**. `withhold` drops any
/// filing, `claim` refuses on a withheld backing, and `alias` propagates the
/// withholding to the merged backing — so the three operations cannot produce
/// a state in which two answers to "who releases this" are both live.
pub struct ReleaseLedger<K, P, R = ()> {
    pub(super) backings: Backings<K>,
    /// The **shape** of the storage behind each backing, keyed on its dense
    /// index. Separate from `filed` because it answers a different question:
    /// `filed` says *who releases this*, `plans` says *what the release looks
    /// like*, and only the first has an answer that can be "nobody".
    ///
    /// It therefore survives a withholding. A buffer the author frees by hand
    /// is withheld before the walk begins, and that `free(a)` is the only
    /// release it will get — it must still aim at the `[capacity|length]` base
    /// and use the tier's own deallocator, exactly as the scope-exit drop
    /// would have. Dropping the plan with the filing is what forced the
    /// consumer to keep a second table of its own, and two tables written at
    /// one site is the drift this structure exists to remove.
    pub(super) plans: BTreeMap<usize, P>,
    /// The name that owes each backing's release. A `BTreeMap`, not a hash map:
    /// [`ReleaseLedger::claims`] iterates it, and a compiler's output must not
    /// depend on hash order.
    pub(super) filed: BTreeMap<usize, K>,
    /// The backings released outside the ledger, each with the caller's reason.
    pub(super) withheld: BTreeMap<usize, R>,
    /// The **names** a withholding was written against, each with its reason.
    ///
    /// The same facts as `withheld`, indexed the other way, and the pair is not
    /// redundant: a withholding is about storage *and* about the name the
    /// caller wrote it against, and after `let b = a` those two names share one
    /// backing. `withheld` answers "does this storage still owe a scope-exit
    /// release" — one answer for every name that reaches it, which is what a
    /// claim needs. This answers "did the caller write the release against
    /// *this* name", which is what a **reassignment** needs: `free(b)` does not
    /// move when `a` does, and carrying it onto `a`'s new storage would withhold
    /// a buffer nothing releases.
    ///
    /// Kept here rather than beside the consumer for the reason
    /// [`ReleaseLedger::withheld_reason`] gives for its own existence: a
    /// producer that has to keep a set of its own is a producer whose set can
    /// disagree with the ledger.
    pub(super) withheld_by_name: HashMap<K, R>,
    /// How this body obtained each backing's storage, keyed on its dense
    /// index. A backing absent here has no stated origin, and no claim on it
    /// is granted: this is the first link, and the other three maps hang off
    /// it.
    pub(super) origins: BTreeMap<usize, Origin>,
}

impl<K, P, R> Default for ReleaseLedger<K, P, R> {
    fn default() -> Self {
        ReleaseLedger {
            backings: Backings::default(),
            plans: BTreeMap::new(),
            filed: BTreeMap::new(),
            withheld: BTreeMap::new(),
            withheld_by_name: HashMap::new(),
            origins: BTreeMap::new(),
        }
    }
}
