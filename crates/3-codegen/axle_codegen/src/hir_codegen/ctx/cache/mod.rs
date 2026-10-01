//! The block-scoped cache family of `ProgramCodegen`: the struct that holds the
//! entries, the identity keys that address them, the registry that empties them
//! on a block change or an alias-leaking call, and the accessors that read them.
//!
//! One responsibility — a memoised value valid only within the basic block that
//! produced it. `block_cache_state` declares the shape, `block_caches` the
//! invalidation registry, `cache_keys` the key types; the three `cache_api*`
//! modules carry the accessors, split by what they hold (value / address /
//! array-argument spill).
//!
//! Entry: every cache is empty, so the first lookup rotates before it can serve
//! an entry. Exit: no entry survives a block change or an alias-leaking call —
//! `block_caches`'s two doors are the only ones that empty the set, and each
//! cache declares its own scope (`BlockScoped` / `FnScoped`) beside its field so
//! the membership is read off the declarations rather than kept by each
//! invalidation point.
//!
//! Declared `pub(crate)` so `ctx/mod.rs` can re-export the key types and
//! `block_cache_state` on its own surface: an outside caller names the key it
//! builds, not the module that declares it.

pub(crate) mod block_cache_state;
pub(crate) mod block_caches;
pub(crate) mod cache_api;
pub(crate) mod cache_api_addresses;
pub(crate) mod cache_api_array_spill;
pub(crate) mod cache_keys;
