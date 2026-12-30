//! Scope-tagged value caches, invalidated without a hand-kept list.
//!
//! A back-end memoises SSA values it has already materialised — a loaded
//! local, a computed address, a widened cast. Each such cache is valid only
//! within a scope: an entry made in one basic block is a wrong answer in a
//! block that block does not dominate, and an entry describing memory is a
//! wrong answer after a call that may have written through an alias. So
//! every cache must be dropped at the right moment, and the moment differs
//! per cache.
//!
//! Written by hand, that is one `.clear()` per cache at every invalidation
//! point, enumerated from memory. A cache left out of one enumeration is
//! not a compile error and not a failing test — it is a stale value reused
//! across a block boundary, i.e. a silent miscompile in branchy code.
//!
//! This module makes the scope a property of the cache instead of a fact
//! about the enumeration. A cache is wrapped in [`BlockScoped`] or
//! [`FnScoped`] — which is where its scope is *written*, next to the field
//! — and registered once in a [`ScopedCacheSet`]. Invalidation then asks
//! the set, not a list: [`ScopedCacheSet::rotate_for_new_block`] drops the
//! block-scoped entries, [`ScopedCacheSet::clear_all`] drops everything.
//!
//! One list survives, and honestly: the `add` calls that build the set. It
//! sits next to the field declarations, and [`ScopedCacheSet::live_entries`]
//! makes it *testable* — a test that seeds every cache and asserts
//! `live_entries() > 0` before an invalidation and `== 0` after fails when a
//! cache was never registered, which is precisely the failure a
//! hand-written enumeration cannot detect.
//!
//! R-09: the caches hold the caller's own value type; nothing here names an
//! LLVM or a source-language concept.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash};
use std::ops::{Deref, DerefMut};

use crate::dense_map::{DenseKey, DenseMap};

/// How long a cached value stays valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheScope {
    /// Valid inside one basic block. Dropped at every block change,
    /// because a later block need not be dominated by the one that filled
    /// the entry.
    Block,
    /// Valid for the whole function — the defining site dominates every
    /// use. Survives block changes; dropped only when something may have
    /// invalidated it behind the back-end's back (a call that can write
    /// through an alias).
    Function,
}

/// A container that can be emptied and can say how much it holds.
///
/// The two operations [`ScopedCacheSet`] needs of a cache, kept as a
/// separate trait so the wrappers apply to any container the back-end
/// already uses rather than forcing one map type on it.
pub trait Clearable {
    /// Drop every entry, keeping the allocation for immediate refill.
    fn clear_entries(&mut self);
    /// Number of live entries — the measure that distinguishes "emptied"
    /// from "never filled".
    fn entry_count(&self) -> usize;
}

impl<K, V, S: BuildHasher> Clearable for HashMap<K, V, S> {
    fn clear_entries(&mut self) {
        self.clear();
    }
    fn entry_count(&self) -> usize {
        self.len()
    }
}

impl<T: Eq + Hash, S: BuildHasher> Clearable for HashSet<T, S> {
    fn clear_entries(&mut self) {
        self.clear();
    }
    fn entry_count(&self) -> usize {
        self.len()
    }
}

impl<T> Clearable for Vec<T> {
    fn clear_entries(&mut self) {
        self.clear();
    }
    fn entry_count(&self) -> usize {
        self.len()
    }
}

impl<T> Clearable for Option<T> {
    fn clear_entries(&mut self) {
        *self = None;
    }
    fn entry_count(&self) -> usize {
        usize::from(self.is_some())
    }
}

impl<K: DenseKey, T: Copy> Clearable for DenseMap<K, T> {
    fn clear_entries(&mut self) {
        self.clear();
    }
    fn entry_count(&self) -> usize {
        self.len()
    }
}

/// A cache carrying its invalidation scope, as [`ScopedCacheSet`] sees it.
pub trait ScopedCache {
    /// The scope this cache's entries are valid in.
    fn scope(&self) -> CacheScope;
    /// Drop every entry.
    fn clear(&mut self);
    /// Number of live entries.
    fn len(&self) -> usize;
    /// `true` when the cache holds nothing.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Wraps a cache whose entries die at the next basic block.
///
/// Transparent by [`Deref`] / [`DerefMut`], so the wrapped container's own
/// API (`insert` / `get` / `entry`) reads unchanged at the call sites, and
/// [`Default`] when the container is, so a struct of caches still derives
/// its own `Default`.
#[derive(Debug, Default, Clone)]
pub struct BlockScoped<C> {
    /// The wrapped container.
    pub entries: C,
}

/// Wraps a cache whose entries stay valid for the whole function. See
/// [`BlockScoped`] for the transparency this shares with it.
#[derive(Debug, Default, Clone)]
pub struct FnScoped<C> {
    /// The wrapped container.
    pub entries: C,
}

impl<C> Deref for BlockScoped<C> {
    type Target = C;
    fn deref(&self) -> &C {
        &self.entries
    }
}

impl<C> DerefMut for BlockScoped<C> {
    fn deref_mut(&mut self) -> &mut C {
        &mut self.entries
    }
}

impl<C> Deref for FnScoped<C> {
    type Target = C;
    fn deref(&self) -> &C {
        &self.entries
    }
}

impl<C> DerefMut for FnScoped<C> {
    fn deref_mut(&mut self) -> &mut C {
        &mut self.entries
    }
}

impl<C: Clearable> ScopedCache for BlockScoped<C> {
    fn scope(&self) -> CacheScope {
        CacheScope::Block
    }
    fn clear(&mut self) {
        self.entries.clear_entries();
    }
    fn len(&self) -> usize {
        self.entries.entry_count()
    }
}

impl<C: Clearable> ScopedCache for FnScoped<C> {
    fn scope(&self) -> CacheScope {
        CacheScope::Function
    }
    fn clear(&mut self) {
        self.entries.clear_entries();
    }
    fn len(&self) -> usize {
        self.entries.entry_count()
    }
}

/// A borrow-projection over a group of caches of mixed key and value
/// types, built at each invalidation point and dropped immediately.
///
/// It owns nothing: the caches stay where they live (typically fields of
/// the back-end's per-function state), and the set holds one exclusive
/// borrow of each for the duration of the invalidation.
pub struct ScopedCacheSet<'a> {
    caches: Vec<&'a mut dyn ScopedCache>,
}

impl<'a> Default for ScopedCacheSet<'a> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ScopedCacheSet<'a> {
    /// An empty set. Register the caches with [`Self::add`].
    pub fn new() -> Self {
        Self { caches: Vec::new() }
    }

    /// Register `cache`. Chainable, so the whole registration reads as one
    /// expression next to the fields it names.
    pub fn add(&mut self, cache: &'a mut dyn ScopedCache) -> &mut Self {
        self.caches.push(cache);
        self
    }

    /// Drop the entries of every [`CacheScope::Block`] cache, leaving the
    /// function-scoped ones intact — their entries are dominator-stable and
    /// re-earning them at every block change is pure loss.
    pub fn rotate_for_new_block(&mut self) {
        for cache in &mut self.caches {
            if cache.scope() == CacheScope::Block {
                cache.clear();
            }
        }
    }

    /// Drop the entries of every registered cache, whatever its scope —
    /// the invalidation for an event that can have changed memory behind an
    /// alias the back-end never saw.
    pub fn clear_all(&mut self) {
        for cache in &mut self.caches {
            cache.clear();
        }
    }

    /// Total live entries across the registered caches.
    ///
    /// This is what makes an invalidation test honest: assert it is
    /// non-zero *before* the invalidation and zero after. A cache that was
    /// never registered contributes nothing to the count, so the
    /// before-assertion fails and names the omission — the failure mode a
    /// hand-written `.clear()` list cannot produce.
    pub fn live_entries(&self) -> usize {
        self.caches.iter().map(|c| c.len()).sum()
    }

    /// How many caches are registered. Pairs with [`Self::live_entries`]
    /// for a test that pins the *membership* count, so adding a field
    /// without registering it fails a count assertion even before it can
    /// hold an entry.
    pub fn registered(&self) -> usize {
        self.caches.len()
    }
}
