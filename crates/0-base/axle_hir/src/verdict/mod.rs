//! Verdicts — proven facts, spelled as total enums the HIR node carries.
//!
//! # Pipeline role
//!
//! Every type here names one decision an `axle_sema` pass makes and
//! `axle_codegen` transcribes (CONV-001). They live in `axle_hir` because the
//! HIR is the contract between the two: a classification written on the codegen
//! side is a fact codegen derived, and a classification written on the sema side
//! with no carrier is a fact that has to travel in a side table.
//!
//! # Carried, not derived
//!
//! The name is the distinction. A **verdict** rides on the node it is about: a
//! consumer holding the node holds the answer, and the two cannot come apart.
//! A fact `axle_hir_facts` supplies is **derived** — computed by walking the
//! program, keyed by nothing, valid for the program it was built from. The two
//! fail differently, so they are not the same word: a stale verdict is
//! impossible, while a derived fact re-read after a rewrite is exactly the
//! hazard the pass schedule's invalidation domain exists to name.
//!
//! # Why an enum rather than a set of booleans or a side table
//!
//! Two failure shapes motivate the shape of this module.
//!
//! A **side table keyed by [`crate::HirNodeId`]** does not travel with a cloned
//! subtree. `inline_trivial` splices a callee body into a call site, generic
//! instantiation clones a template body per instance, and both renumber the
//! nodes they copy: the clone gets fresh ids the table has no entry for (the
//! fact is lost) while the old id may be reissued to an unrelated node (the fact
//! is transplanted onto it). A field is copied with the node, so neither can
//! happen.
//!
//! **Several orthogonal booleans** make contradictory states representable. Four
//! independent flags describing one buffer admit sixteen combinations of which
//! only five mean anything, and nothing rejects the other eleven. An enum admits
//! exactly the states that exist, and a consumer's `match` over it is total — so
//! adding a state breaks the consumers at compile time instead of falling into
//! their `_ =>` arm.
//!
//! # Defaults
//!
//! Every type whose absence must be survivable carries an explicit, documented
//! `Default`, and that default is always the **conservative** answer: the one
//! that keeps a guard, keeps a header, keeps an atomic operation, assumes a
//! fault can happen. An analysis that has not run therefore costs an
//! optimisation, never a correctness property. Each `Default` names, in its own
//! doc, the failure it protects against.

mod abandoned;
mod abi;
mod arith;
mod class;
mod confinement;
mod ctor;
mod div;
mod escape;
mod last_drop;
mod monitor;
mod range;
mod rethrow;
mod return_claim;
mod sharing;
mod trait_release;
mod writes;

pub use abandoned::AbandonedBlockRelease;
pub use abi::{PointerNullability, SelfAbiKind};
pub use arith::{ArithFit, ArithOverflow, OverflowSafety, PlainOverflow};
pub use class::{ClassOrigin, DtorOrigin, Finalization, RttiLayout};
pub use confinement::FrameConfinement;
pub use ctor::CtorDisposition;
pub use div::{DivFacts, DivGuard};
pub use escape::AllocEscape;
pub use last_drop::LastDrop;
pub use monitor::MonitorExclusion;
pub use range::{AnnouncedRange, ProvenRange};
pub use rethrow::Rethrow;
pub use return_claim::ReturnPointerClaim;
pub use sharing::{ClassSharing, SharingSite, SharingWitness, SharingWitnessKind};
pub use trait_release::TraitReleaseBody;
pub use writes::{CalleeWrites, FieldSlot};
