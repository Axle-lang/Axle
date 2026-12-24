//! One backing, one release — the exactly-once discipline as a data
//! structure instead of a convention.
//!
//! Entry: a consumer that states where each name's storage came from
//! ([`ReleaseLedger::originate`]) and files the release the allocation
//! determines ([`ReleaseLedger::claim`]). Exit: at most one filing per backing,
//! and [`ReleaseLedger::unaccounted`] naming the storage nobody decided about.
//!
//! Cleanup insertion is many producers deciding, each on its own evidence, that
//! some storage owes a release: a scope exit, a field teardown, a reassignment
//! reclaim, a user's `free`, a move into a callee. The defence that does not
//! scale is a skip set per producer pair — a new producer is one skip set short
//! and nothing says so, so nothing goes red and the program double-frees. Here a
//! release is filed against the **backing**, never against a spelling, and the
//! ledger is the only place a filing lives: a second filing on a backing already
//! filed returns [`Claim::Held`] rather than creating a release the caller would
//! then emit.
//!
//! Three further facts keep that answer honest, each with its own door:
//!
//! * **Provenance** — [`ReleaseLedger::claim`] grants nothing on a backing whose
//!   [`Origin`] was never stated. A release with no acquisition behind it (the
//!   result of a call handing back a field of its receiver) is what the gate
//!   refuses, as [`Claim::Unproven`]. It errs towards leaking: storage whose
//!   provenance nobody can state is left alone, never freed, and
//!   [`ReleaseLedger::unproven`] lists it so the fact can be supplied.
//! * **Identity** — [`ReleaseLedger::alias`] collapses two names onto one
//!   backing, so a filing or a withholding that applied to either applies to
//!   both. [`ReleaseLedger::repoint`] is the reassignment: it moves one name,
//!   and the release does not travel with it — it passes to the first name still
//!   reaching the backing, reported as [`Repointed::successor`] so the consumer
//!   can emit it where *that* name lives. [`ReleaseLedger::settle_leading_exchange`]
//!   is the run of reassignments after which the same owners hold the same storage
//!   in another order, and no release passes at all.
//!   [`ReleaseLedger::owners_mixed_by_turns`] names the owners a loop may leave on
//!   another's storage, which a body read once cannot see.
//! * **Withholding** — [`ReleaseLedger::withhold`] records that something
//!   outside the ledger releases the storage, and carries the caller's reason
//!   (`R`): an exactly-*balanced* discipline keeps its release through a move
//!   and drops it only on a genuine consumption. That is why the reason is data
//!   on the backing ([`ReleaseLedger::withheld_reason`]) rather than a second
//!   set beside the ledger.
//!
//! [`Claim`] names the four answers a claim can get and
//! [`ResourceState`](super::ResourceState) the three states a backing can be
//! in: the ceiling (at most one release) and the floor
//! ([`ReleaseLedger::unaccounted`], the storage no producer decided about — the
//! direction that leaks and the one no per-producer check can see, since the
//! failure is that no producer ran). A claim also carries the **release plan**
//! the allocation determined, kept on the backing rather than inside the filing:
//! a consumer reading it back cannot pick a shape from the type at emit time and
//! disagree with what was allocated.
//!
//! # What it does not own
//!
//! *Order.* Releases fire in a caller's own order (LIFO within a scope, before
//! a `return`, at a `break`). The ledger answers *whether* and *what*, never
//! *when*: a structure that owned both would have to model scopes, and scoping
//! is the caller's language.
//!
//! Language-agnostic (R-09): `K` (the name) and `P` (the plan) are caller
//! generics. Nothing here names an Axle type.

use std::collections::{BTreeMap, HashMap};

use super::backing::Backings;

mod exchange;
#[cfg(test)]
mod exchange_tests;
mod read;
mod report;
#[cfg(test)]
mod tests;
mod turns;
#[cfg(test)]
mod turns_tests;
mod write;

pub use exchange::StoredName;
pub use report::{Claim, Displaced, Origin, Repointed};
pub use turns::MixedOwner;

/// The exactly-once release registry. See the module documentation.
///
/// # Invariant
///
/// A backing is **never both filed and withheld**. `withhold` drops any
/// filing, `claim` refuses on a withheld backing, and `alias` propagates the
/// withholding to the merged backing — so the three operations cannot produce
/// a state in which two answers to "who releases this" are both live.
#[derive(Debug, Clone)]
pub struct ReleaseLedger<K, P, R = ()> {
    pub(super) backings: Backings<K>,
    /// The **shape** of the storage behind each backing, keyed on its dense
    /// index. Separate from `filed` because it answers a different question:
    /// `filed` says *who releases this*, `plans` says *what the release looks
    /// like*, and only the first has an answer that can be "nobody".
    ///
    /// It therefore survives a withholding. A buffer the author frees by hand
    /// is withheld before the walk begins, and that `drop a` is the only
    /// release it will get — it must still aim at the `[capacity|length]` base
    /// and use the tier's own deallocator, exactly as the scope-exit drop
    /// would have. A plan dropped with its filing would have the consumer keep a
    /// second table of its own, and two tables written at one site is the drift
    /// this structure exists to remove.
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
    /// *this* name", which is what a **reassignment** needs: `drop b` does not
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
