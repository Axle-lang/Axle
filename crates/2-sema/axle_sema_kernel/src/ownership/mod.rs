//! Exactly-once release — the mechanism that makes a double free
//! unrepresentable rather than merely defended against.
//!
//! # Role in the pipeline
//!
//! Cleanup insertion is many producers deciding independently that some
//! storage owes a release. This module owns the two facts that decide whether
//! two such decisions collide:
//!
//! * [`backing`] — **identity**. Which names reach the same storage
//!   ([`Backings`], a union–find). `let b = a`, `a = c`, a field read parked in
//!   a local: each gives one piece of storage a second name.
//! * [`ledger`] — **arity**. That one storage carries at most one release
//!   ([`ReleaseLedger`]) — and, through [`ResourceState`], whether it carries
//!   one at all: `Unaccounted` is storage no producer decided about, which is
//!   the state a forgotten release lives in. Filed with the plan its
//!   allocation determines, and
//!   that a second filing is refused instead of created.
//!
//! * [`sharing`] — **multiplicity**. Whether a family of objects may be held by
//!   several owning places ([`SharingLedger`]), and so must be counted. The
//!   ledger above bounds releases per backing; it cannot see a slot that
//!   receives an object another place already holds.
//! * [`elements`] — **the slots of a backing**. Whether a buffer walks its live
//!   slots at teardown ([`ElementDuty::Release`]), whether they moved into
//!   another backing ([`ElementDuty::Moved`]), or whether somebody outside the
//!   ledger releases them. Kept on the backing rather than beside it, so an
//!   alias carries it and a buffer and its elements cannot disagree.
//!
//! The consumer keeps *ordering* (LIFO within a scope, before a `return`, at a
//! `break`) — the ledger answers whether and what, never when.
//!
//! Language-agnostic (L0, R-09): the name and the release plan are caller
//! generics. Nothing here names an Axle type.

pub mod backing;
pub mod close;
pub mod elements;
pub mod ledger;
pub mod resource;
pub mod sharing;

pub use backing::{BackingId, Backings, Merge, Moved};
pub use close::Closed;
pub use elements::{ElementClaim, ElementConflict, ElementDuty, ElementMove};
pub use ledger::{Claim, Displaced, Origin, ReleaseLedger, Repointed};
pub use resource::{Resource, ResourceState};
pub use sharing::{Arity, Sharing, SharingLedger, Source};
