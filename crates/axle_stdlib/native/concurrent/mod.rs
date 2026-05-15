//! `std/concurrent` group — threading, locks, channels, atomics.
//!
//! Split into per-class submodules (audit V2 phase 1 #6):
//! * [`threads`]  — `Thread`, `ThreadPoolExecutor`
//! * [`locks`]    — `ReentrantLock`, `ReadWriteLock`, `Semaphore`
//! * [`channels`] — `Channel<T>` (Unbounded / Bounded, FFI `i32` payload)
//! * [`atomics`]  — `AtomicInteger`, `AtomicLong`, `AtomicBoolean`
//! * [`latch`]    — `CountDownLatch`

pub mod atomics;
pub mod channels;
pub mod latch;
pub mod locks;
pub mod threads;
