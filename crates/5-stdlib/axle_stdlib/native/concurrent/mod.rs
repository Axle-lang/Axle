//! `std/concurrent` group — threading, locks, channels, atomics.
//!
//! Split into per-class submodules:
//! * [`async_facade`] — `Async.sleep` (the event-loop timer awaitable)
//! * [`threads`]  — the `Thread` id counter
//! * [`locks`]    — `ReentrantLock`, `ReadWriteLock`, `Semaphore`
//! * [`channels`] — `Channel<T>` (Unbounded / Bounded, FFI `i32` payload)
//! * [`atomics`]  — `AtomicI32`, `AtomicI64`, `AtomicBoolean`
//! * [`latch`]    — `CountDownLatch`

pub mod async_facade;
pub mod atomics;
pub mod channels;
pub mod latch;
pub mod locks;
pub mod threads;
