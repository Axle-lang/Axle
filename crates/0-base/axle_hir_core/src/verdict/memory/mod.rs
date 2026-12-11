//! What an allocation, a buffer or a refcounted object is owed: whether it
//! escapes, who may reach it, and what releases it.

mod abandoned;
mod alloc_strategy;
mod allocation_shape;
mod async_drop;
mod body_keep;
mod caller_elements;
mod confinement;
mod container_move;
mod element_cleanup;
mod element_ownership;
mod escape;
mod handed_release;
mod last_drop;
mod refcount_atomicity;
mod sharing;
mod store_shape;
mod trait_release;

pub use abandoned::AbandonedBlockRelease;
pub use alloc_strategy::{ArrayCountCheck, ArrayCountProof, CountCeiling, HirAllocStrategy};
pub use allocation_shape::AllocationShape;
pub use async_drop::{ArrayRelease, AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop};
pub use body_keep::BodyKeep;
pub use caller_elements::CallerElements;
pub use confinement::FrameConfinement;
pub use container_move::ContainerMove;
pub use element_cleanup::ArrayElementCleanup;
pub use element_ownership::{ElementOwnership, SlotOwnership};
pub use escape::AllocEscape;
pub use handed_release::{CountSource, HandedRelease};
pub use last_drop::LastDrop;
pub use refcount_atomicity::RefcountAtomicity;
pub use sharing::{ClassSharing, SharingSite, SharingWitness, SharingWitnessKind};
pub use store_shape::StoreShape;
pub use trait_release::TraitReleaseBody;
