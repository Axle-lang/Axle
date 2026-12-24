//! The counting side of the module-release door: how a measured build tallies
//! a block the module allocated and the runtime releases.
//!
//! A child of `alloc_stats`, so it counts through the same private notes the
//! shims use; [`crate::module_release`] itself names no counter.

use core::sync::atomic::Ordering;

use super::released_fill::BlockExtent;
use super::{note_free, note_string_release, FREED_BYTES};
use crate::alloc_track::take_live;
use crate::module_release::ModuleRelease;

/// Count a release the runtime makes of a block the module allocated, for the
/// door in [`module_release`](crate::module_release).
///
/// Counted only for a block a shim counted out, the rule every other release in
/// this file follows, so a block the module never counted (an allocation made
/// before the redirect applied, or inside the staticlib) adds nothing on its way
/// back. Runs before the release itself, while the block is still writable: a
/// counted one is filled here.
pub(super) fn record_module_release(release: ModuleRelease) {
    match release {
        ModuleRelease::Block(ptr) => {
            if let Some(tracked) = take_live(ptr) {
                note_free();
                // SAFETY: the door reports a live libc block before freeing it.
                unsafe { BlockExtent::Allocator.fill_released(ptr, tracked) };
            }
        }
        ModuleRelease::SizedBlock { base, bytes } => {
            if let Some(tracked) = take_live(base) {
                note_free();
                FREED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
                // SAFETY: the door reports a live huge-tier block of `bytes`
                // before freeing it.
                unsafe { BlockExtent::Stated(bytes).fill_released(base, tracked) };
            }
        }
        ModuleRelease::StringBlock { base, total } => note_string_release(base, total),
    }
}
