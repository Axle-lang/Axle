//! `std/concurrent` group — threading, locks, channels, atomics.
//!
//! Split into per-class submodules:
//! * [`async_facade`] — `Async.sleep` (the event-loop timer awaitable)
//! * [`locks`]    — `ReentrantLock`, `ReadWriteLock`, `Semaphore`
//! * [`channels`] — `Channel<T>` (Unbounded / Bounded, FFI `i32` payload)
//! * [`atomics`]  — `AtomicI32`, `AtomicI64`, `AtomicBoolean`
//! * [`latch`]    — `CountDownLatch`
//! * [`thread`]   — `Thread` (the OS-thread handle class)
//! * [`waiting`]  — the try-then-share path every waiting native takes

pub mod async_facade;
pub mod atomics;
pub mod channels;
pub mod latch;
pub mod locks;
pub mod thread;
mod waiting;
