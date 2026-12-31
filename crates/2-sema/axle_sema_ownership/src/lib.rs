//! Layer: L2 — Analysis — the exactly-once release engine of sema.
//! Depends on: axle_hir_core (L0).
//!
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
//!
//! * [`provenance`] — **title**. Whether a value leaves its receiver the only
//!   holder of the storage it names ([`StorageProvenance`]): made here, handed
//!   over, or unproven with the reason. A claim starts from it.
//!
//! * [`ledger`] — **arity**. That one storage carries at most one release
//!   ([`ReleaseLedger`]) — and, through [`ResourceState`], whether it carries
//!   one at all: `Unaccounted` is storage no producer decided about, which is
//!   the state a forgotten release lives in. Each filing carries the plan its
//!   allocation determines, and a second filing is refused instead of created.
//!
//! * [`sharing`] — **multiplicity**. Whether a family of objects may be held by
//!   several owning places ([`SharingLedger`]), and so must be counted. The
//!   ledger above bounds releases per backing; it cannot see a slot that
//!   receives an object another place already holds.
//!
//! * [`count`] — **giving back**. Whether a name of a counted object gives one count
//!   back when its scope ends ([`CountFacts`]). Each name settles for itself, and facts
//!   that contradict each other are refused.
//!
//! * [`reach`] — **pointing into**. Which names a value read through a name may
//!   reach ([`Reach`]): a projection parked in a local, a pattern binder, a
//!   second name for a counted object. Such a name owes no release, so an exit
//!   handing it out has to be told whose storage it points into.
//!
//! * [`exits`] — **where**. The frames a walk is inside and the regions it is
//!   under ([`ExitFrames`]), and the entries each way out of them runs: the end
//!   of a block, a `return`, a jump out of a loop, a raise. The ledger answers
//!   whether and what; this answers on which exits, in which order.
//!
//! * [`final_release`] — **after everything**. What each storage a finished body
//!   makes has become at each point of it ([`FinalReleases`]). The ledger bounds
//!   what a walk files; this reads what the body does once nothing rewrites it.
//!
//! * [`handover`] — **from whom**. Whether every caller hands a parameter a
//!   value it owned alone ([`CallerHandovers`]), solved over the call graph: a
//!   callee's body cannot know what its callers still hold.
//!
//! The name and the release plan are caller generics; the verdicts the engine
//! answers with and the program stores (`Retention`, `ResultAlias`,
//! `UnwindOwner`, `LeakReason`, `DepartureKind`) are the HIR vocabulary's, in
//! `axle_hir_core`.

pub mod backing;
pub mod close;
pub mod count;
pub mod decide;
pub mod exits;
pub mod final_release;
pub mod handover;
pub mod ledger;
pub mod provenance;
pub mod reach;
pub mod resource;
pub mod sharing;

pub use backing::{BackingId, Backings, Merge, Moved};
pub use close::Closed;
pub use count::{
    CountFacts, CountOrigin, CountPair, CountRefusal, CountResidue, CountTable, CountTaker,
    CountVerdict,
};
pub use exits::{ExitFault, ExitFrames, FrameSerial, Raise, Region};
pub use final_release::{EndCheck, FinalReleases, ReleaseCheck, Standing};
pub use handover::{CallerHandovers, Handed, HandoverRefusal, HandoverVerdict, UniqueHandovers};
pub use ledger::{Claim, Displaced, Origin, ReleaseLedger, Repointed};
pub use provenance::{MadeShape, StorageProvenance, UnprovenStorage};
pub use reach::Reach;
pub use resource::{Resource, ResourceState};
pub use sharing::{Arity, Sharing, SharingLedger, Source};
