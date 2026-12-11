//! What an allocation, a buffer or a refcounted object is owed: whether it
//! escapes, who may reach it, and what releases it.

mod allocation;
mod handover;
mod refcount;
mod release;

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

use allocation::{abandoned, alloc_strategy, allocation_shape, confinement, escape};

use release::{
    async_drop, element_cleanup, element_ownership, handed_release, last_drop, trait_release,
};

use refcount::{refcount_atomicity, sharing};

use handover::{body_keep, caller_elements, container_move, store_shape};
