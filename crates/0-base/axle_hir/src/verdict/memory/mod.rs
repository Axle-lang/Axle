//! What an allocation, a buffer or a refcounted object is owed: whether it
//! escapes, who may reach it, and what releases it.

mod abandoned;
mod alloc_strategy;
mod async_drop;
mod confinement;
mod element_cleanup;
mod element_ownership;
mod escape;
mod last_drop;
mod refcount_atomicity;
mod sharing;
mod trait_release;

pub use abandoned::AbandonedBlockRelease;
pub use alloc_strategy::{ArrayCountCheck, ArrayCountProof, CountCeiling, HirAllocStrategy};
pub use async_drop::{ArrayRelease, AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop};
pub use confinement::FrameConfinement;
pub use element_cleanup::ArrayElementCleanup;
pub use element_ownership::{ElementOwnership, SlotOwnership};
pub use escape::AllocEscape;
pub use last_drop::LastDrop;
pub use refcount_atomicity::RefcountAtomicity;
pub use sharing::{ClassSharing, SharingSite, SharingWitness, SharingWitnessKind};
pub use trait_release::TraitReleaseBody;
