//! What an allocation, a buffer or a refcounted object is owed: whether it
//! escapes, who may reach it, and what releases it.
//!
//! `input_flow/` holds what a call does with its inputs — what a function keeps
//! of one, which one its result names — and `release/` the way a value leaves
//! its frame and who releases the block a constructor abandons by raising.

mod allocation;
mod handover;
mod input_flow;
mod refcount;
mod release;

pub use abandoned::AbandonedBlockRelease;
pub use alloc_strategy::{ArrayCountCheck, ArrayCountProof, CountCeiling, HirAllocStrategy};
pub use allocation_shape::AllocationShape;
pub use body_keep::BodyKeep;
pub use caller_elements::CallerElements;
pub use confinement::FrameConfinement;
pub use container_move::ContainerMove;
pub use departure_kind::DepartureKind;
pub use element_cleanup::ArrayElementCleanup;
pub use element_ownership::{ElementOwnership, SlotOwnership};
pub use escape::AllocEscape;
pub use fill_elision::FillElision;
pub use frame_drop::{ArrayRelease, FrameArrayDrop, FrameFieldDrop, SlotClaim, SlotDropKind};
pub use handed_release::{CountSource, HandedRelease};
pub use inline_slots::{InlineSlots, SlotContent};
pub use last_drop::LastDrop;
pub use refcount_atomicity::RefcountAtomicity;
pub use release_shape::ReleaseShape;
pub use result_alias::ResultAlias;
pub use retention::{KeptAt, Retention};
pub use returned_storage::ReturnedStorage;
pub use sharing::{ClassSharing, SharingSite, SharingWitness, SharingWitnessKind};
pub use store_shape::StoreShape;
pub use trait_release::TraitReleaseBody;
pub use unwind_owner::{LeakReason, UnwindOwner};
pub use value_release::{UnconsumedArray, ValueRelease};

use allocation::{abandoned, alloc_strategy, allocation_shape, confinement, escape, fill_elision};

use release::{
    departure_kind, element_cleanup, element_ownership, frame_drop, handed_release, inline_slots,
    last_drop, release_shape, returned_storage, trait_release, unwind_owner, value_release,
};

use input_flow::{result_alias, retention};

use refcount::{refcount_atomicity, sharing};

use handover::{body_keep, caller_elements, container_move, store_shape};
