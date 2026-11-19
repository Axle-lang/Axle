//! The counting side of the module-release door: how a measured build tallies
//! a block the module allocated and the runtime releases.
//!
//! A child of `alloc_stats`, so it counts through the same private notes the
//! shims use; [`crate::module_release`] itself names no counter.

use std::sync::atomic::Ordering;

use super::{note_free, note_string_release, FREED_BYTES};
use crate::alloc_track::{is_live, track_free};
use crate::marshal::PoolBlock;
use crate::module_release::ModuleRelease;

/// Count a release the runtime makes of a block the module allocated, for the
/// door in [`module_release`](crate::module_release).
///
/// Counted only for a block a shim counted out, the rule every other release in
/// this file follows, so a block the module never counted (an allocation made
/// before the redirect applied, or inside the staticlib) adds nothing on its way
/// back. Runs before the release itself, while the block is still readable.
pub(super) fn record_module_release(release: ModuleRelease) {
    match release {
        ModuleRelease::Block(ptr) => {
            if is_live(ptr) {
                note_free();
                track_free(ptr);
            }
        }
        ModuleRelease::SizedBlock { base, bytes } => {
            if is_live(base) {
                note_free();
                FREED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
                track_free(base);
            }
        }
        ModuleRelease::String(ptr) => {
            // SAFETY: the door's contract — null or an owned-string data
            // pointer, still unreleased.
            if let Some(block) = unsafe { PoolBlock::behind(ptr) } {
                note_string_release(block.base, block.total);
            }
        }
    }
}
