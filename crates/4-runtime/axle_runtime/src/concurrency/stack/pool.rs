//! Recycling for the task stacks of one carrier.
//!
//! A task's stack is a mapping, so a spawn/join loop that released and re-mapped
//! one per task would pay two syscalls plus a fault per page for a mapping it had
//! a moment ago. The pool keeps the last few behind, **reset to their initial
//! commit** so a shallow task does not inherit a deep one's resident set, and
//! hands the mapping out again when a task of the same shape asks.
//!
//! Matching is on the whole shape [`StackLayout`] describes — the reservation
//! *and* the initial commit — because both are fixed at mapping time, and a
//! mismatch would give the task a growth profile its spawner did not ask for.
//!
//! Entry: [`StackPool::take`] answers a reset stack or reserves a fresh one.
//! Exit: [`StackPool::give`] resets what it keeps, and releases what it cannot —
//! the pool never holds an unresettable stack. A pool is **per carrier**: it
//! lives in the carrier thread's thread-local, reached through [`take_idle`],
//! [`give_back`] and [`teardown`], so no second thread reaches it. The
//! `Stack`s it holds do cross threads inside a task's block on its way to a
//! peer — that is the injector's argument to make, not this pool's.
//!
//! # The overflow pool: where a stack goes when it finishes far from home
//!
//! A task's stack is taken on the thread that spawns it and given back on the
//! carrier that ran it, which in a distributed program is usually another. A
//! frame that spawns a burst — `main` fanning work out — would then take every
//! stack fresh while its peers' pools filled. So a carrier pool that is full
//! hands the stack on to one process-wide [`OverflowPool`] instead of releasing
//! it, and a pool with nothing of the right shape looks there before it maps.
//! Both are bounded ([`CACHE_CAP`] per carrier, [`OVERFLOW_CAP`] shared), and
//! every stack either holds is reset to its initial commit, so what they keep
//! resident is that many initial commits — the reservations are address space.
//!
//! The thread-local lives here, beside the pool, rather than with the carrier
//! that spawns tasks: the settle that ends a task and the thread's teardown
//! hand stacks back too, and a slot they reached through the carrier would make
//! each of them name the carrier back.

use crate::lazy_slot::LazySlot;
use crate::stack::block::{page_size, Stack, StackLayout};
use crate::sync::Mutex;

thread_local! {
    /// The idle stacks of this thread's carrier.
    static POOL: LazySlot<StackPool> = const { LazySlot::new() };
}

/// The stacks every carrier's full pool hands on, and every empty one asks.
static OVERFLOW: OverflowPool = OverflowPool::new();

/// A reset stack of `layout`'s shape: one this thread's pool had idle, else one
/// the overflow pool had, else a fresh reservation — `None` when the platform
/// refuses the mapping.
pub(crate) fn take_idle(layout: StackLayout) -> Option<Stack> {
    POOL.with(|slot| slot.with(StackPool::new, |pool| pool.take(layout, &OVERFLOW)))
}

/// Return a spent task stack to this thread's pool, or past its cap to the
/// overflow pool, which recycle the mapping for the next task of its shape.
pub(crate) fn give_back(stack: Stack) {
    POOL.with(|slot| slot.with(StackPool::new, |pool| pool.give(stack, &OVERFLOW)));
}

/// Release this thread's idle stacks.
///
/// Called at the end of a thread the runtime spawned, beside every other
/// per-thread cache: the pool holds mappings, and a
/// [`LazySlot`](crate::lazy_slot::LazySlot) releases nothing on its own. The
/// overflow pool is the process's, and process exit reclaims it.
pub(crate) fn teardown() {
    POOL.with(|slot| slot.clear());
}

/// Stacks one carrier's pool keeps before it hands the next to the overflow
/// pool.
///
/// A design bound on the idle stacks a carrier holds resident: wide enough for
/// a burst of tasks on one carrier to reuse its own, small enough that a
/// program with one task of each shape does not pay for a cache it never hits.
pub(crate) const CACHE_CAP: usize = 16;

/// Stacks the overflow pool keeps before it starts releasing instead.
///
/// A design bound on the idle stacks the whole process holds beyond the
/// carriers' own: the width of a fan-out whose stacks come back on peers and
/// are taken again on the frame that spawns.
pub(crate) const OVERFLOW_CAP: usize = 64;

/// An idle stack on its way between carriers.
struct IdleStack(Stack);

// SAFETY: an idle stack is a reset mapping that no context runs on — its task
// finished and its block was taken apart before the stack reached a pool — so
// nothing in it is bound to the thread that gave it back. This wrapper is the
// only capability to the mapping while the overflow pool holds it, and the
// lock hands it to exactly one taker.
unsafe impl Send for IdleStack {}

/// The process-wide pool between the carriers' own — see the module header.
pub(crate) struct OverflowPool {
    idle: Mutex<Vec<IdleStack>>,
}

impl OverflowPool {
    /// An empty pool.
    pub(crate) const fn new() -> OverflowPool {
        OverflowPool {
            idle: Mutex::new(Vec::new()),
        }
    }

    /// A reset stack of `shape`'s rounded size, if one is idle here.
    fn take(&self, shape: StackLayout) -> Option<Stack> {
        let mut idle = self.idle.lock();
        let at = idle.iter().position(|s| fits(&s.0, shape))?;
        Some(idle.swap_remove(at).0)
    }

    /// Keep a reset `stack`, or drop it — its mapping released — at
    /// [`OVERFLOW_CAP`].
    fn give(&self, stack: Stack) {
        let mut idle = self.idle.lock();
        if idle.len() < OVERFLOW_CAP {
            idle.push(IdleStack(stack));
        }
    }

    /// How many stacks are idle here.
    #[cfg(test)]
    fn idle(&self) -> usize {
        self.idle.lock().len()
    }
}

/// Whether `stack` has the rounded shape `shape` names — the reservation and
/// the initial commit, both fixed at mapping time.
fn fits(stack: &Stack, shape: StackLayout) -> bool {
    stack.reserved() == shape.reserved && stack.initial_commit() == shape.initial_commit
}

/// The idle task stacks of one carrier.
#[derive(Debug, Default)]
pub(crate) struct StackPool {
    idle: Vec<Stack>,
}

impl StackPool {
    /// An empty pool.
    pub(crate) const fn new() -> StackPool {
        StackPool { idle: Vec::new() }
    }

    /// A reset stack of `layout`'s shape — this pool's, else `overflow`'s, else
    /// a fresh reservation — `None` when the platform refuses the mapping.
    /// Every stack either pool holds was reset on its way in, so it is handed
    /// out as it is.
    pub(crate) fn take(&mut self, layout: StackLayout, overflow: &OverflowPool) -> Option<Stack> {
        // Compared in the rounded shape `Stack::reserve` would have mapped, so a
        // caller that did not round its own sizes still hits the cache.
        let shape = layout.normalized(page_size())?;
        if let Some(at) = self.idle.iter().position(|s| fits(s, shape)) {
            return Some(self.idle.swap_remove(at));
        }
        overflow.take(shape).or_else(|| Stack::reserve(shape))
    }

    /// Return a stack, reset for the next task of its shape: to this pool, or
    /// to `overflow` once this one is at [`CACHE_CAP`].
    ///
    /// Dropped instead — its mapping released — when the platform refused the
    /// reset and the mapping no longer matches the bookkeeping, or when both
    /// pools are full.
    pub(crate) fn give(&mut self, mut stack: Stack, overflow: &OverflowPool) {
        if !stack.reset() {
            return;
        }
        if self.idle.len() < CACHE_CAP {
            self.idle.push(stack);
        } else {
            overflow.give(stack);
        }
    }

    /// How many stacks are idle.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> usize {
        self.idle.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The point of the pool: the same mapping comes back, so a spawn/join loop
    /// does not pay a map/unmap pair per task.
    #[test]
    fn test_give_then_take_reuses_the_same_mapping() {
        let overflow = OverflowPool::new();
        let mut pool = StackPool::new();
        let stack = Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack");
        let base = stack.base();
        pool.give(stack, &overflow);
        assert_eq!(pool.idle(), 1);
        let again = pool
            .take(StackLayout::DEFAULT, &overflow)
            .expect("the pooled stack");
        assert_eq!(again.base(), base, "a fresh reservation would differ");
        assert_eq!(pool.idle(), 0);
    }

    /// A stack grown by a deep task is reset before reuse, so the next task does
    /// not hold the previous one's committed resident set.
    #[test]
    fn test_give_resets_a_grown_stack() {
        let overflow = OverflowPool::new();
        let mut pool = StackPool::new();
        let mut stack = Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack");
        for _ in 0..4 {
            stack.grow_toward(stack.top() - 1);
        }
        assert!(stack.committed() > stack.initial_commit());
        pool.give(stack, &overflow);
        let again = pool
            .take(StackLayout::DEFAULT, &overflow)
            .expect("the pooled stack");
        assert_eq!(again.committed(), again.initial_commit());
    }

    /// The reservation is what a task's frames may reach; a stack of a different
    /// shape must not be handed out in its place.
    #[test]
    fn test_take_does_not_lend_a_differently_sized_stack() {
        let overflow = OverflowPool::new();
        let mut pool = StackPool::new();
        let small = StackLayout {
            reserved: 256 * 1024,
            initial_commit: 8192,
        };
        pool.give(
            Stack::reserve(small).expect("the platform maps a stack"),
            &overflow,
        );
        let other = StackLayout {
            reserved: 512 * 1024,
            initial_commit: 8192,
        };
        let got = pool
            .take(other, &overflow)
            .expect("the platform maps a stack");
        assert_eq!(got.reserved(), other.reserved);
        assert_eq!(pool.idle(), 1, "the mismatched stack stays pooled");
    }

    /// Past both caps the pools release rather than holding every stack a burst
    /// ever used: what stays resident is bounded.
    #[test]
    fn test_give_past_both_caps_releases_instead_of_growing() {
        let overflow = OverflowPool::new();
        let mut pool = StackPool::new();
        for _ in 0..CACHE_CAP + OVERFLOW_CAP + 4 {
            pool.give(
                Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack"),
                &overflow,
            );
        }
        assert_eq!(pool.idle(), CACHE_CAP);
        assert_eq!(overflow.idle(), OVERFLOW_CAP);
    }

    /// A stack that finished on one carrier, past that carrier's cap, is taken
    /// again by another — the frame that spawns a fan-out gets back the stacks
    /// its peers ran, rather than mapping a fresh one per task.
    #[test]
    fn test_a_stack_given_past_one_pools_cap_is_taken_by_another() {
        let overflow = OverflowPool::new();
        let mut runner = StackPool::new();
        for _ in 0..CACHE_CAP {
            runner.give(
                Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack"),
                &overflow,
            );
        }
        let spilled = Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack");
        let base = spilled.base();
        runner.give(spilled, &overflow);
        let mut spawner = StackPool::new();
        let again = spawner
            .take(StackLayout::DEFAULT, &overflow)
            .expect("the overflowed stack");
        assert_eq!(again.base(), base, "a fresh reservation would differ");
        assert_eq!(overflow.idle(), 0);
    }
}
