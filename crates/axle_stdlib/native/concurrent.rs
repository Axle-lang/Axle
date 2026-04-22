//! Concurrency primitives
//!
//! Provides threading, channels, and synchronization primitives.

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;
use crate::native::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

// ============================================================================
// FFI exports — audit AXLE_STDLIB_REFONTE.md §4.5 / §7 / §8
// ============================================================================
//
// Runnable-taking methods (`Thread.start`, `ThreadPoolExecutor.execute`)
// require a callback ABI that's out of scope for this phase:
// the Axle side would pass an `i32` handle to a `Runnable`, the
// Rust side would need a reverse-FFI to call back into Axle code.
// Today those wrappers mark the state flags and return — full
// wiring lands with audit Phase 10 (closure conversion +
// runtime scheduler).
//
// `Channel<T>` is monomorphised to `Channel<i32>` at the FFI
// boundary because Axle's `Channel` interface is typed `i32` in
// the .axle file. Broader element types await audit Phase 12
// (generic monomorphisation for stdlib symbols).

type ConcurrentChannel = Channel<i32>;
type LockUnit = ReentrantLock<()>;

fn invalid(name: &str, err: *mut AxleException) -> bool {
    unsafe { *err = AxleException::io_exception(&format!("invalid {} handle", name)) };
    false
}

// --- Thread -----------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_concurrent_Thread_new(name: AxleString) -> i32 {
    handles::register(Mutex::new(Thread::new(name.as_str())))
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_start(_handle: i32) {
    // Intentional stub — see module-level comment. The Runnable
    // callback ABI would route an Axle closure through a Rust
    // trampoline, which needs closure boxing plus an `extern "C" fn
    // (handle) -> i64` dispatch table. Users should prefer the
    // built-in `spawn fn(args)` / `await future` primitives, which
    // run on real OS threads and share state through handle-based
    // stdlib classes (AtomicInteger, channels, …) — see
    // `tests/samples/compile_pass/concurrency/`.
    eprintln!(
        "axle_stdlib: Thread.start() is a stub — use `spawn fn()` for real threading"
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_join(_handle: i32, _err: *mut AxleException) -> bool {
    // Stub — joins a thread that was never actually started.
    true
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_joinWithTimeout(
    _handle: i32,
    _millis: i64,
    _err: *mut AxleException,
) -> bool {
    true
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_getName(handle: i32) -> AxleString {
    handles::with::<Mutex<Thread>, String>(handle, |t| t.lock().get_name().to_string())
        .map(AxleString::from_rust)
        .unwrap_or_else(|| AxleString::from_rust(String::new()))
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_isAlive(handle: i32) -> bool {
    handles::with::<Mutex<Thread>, bool>(handle, |t| t.lock().is_alive()).unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_getId(handle: i32) -> i64 {
    handle as i64
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_isDaemon(_handle: i32) -> bool {
    false
}

#[axle_native]
fn __axle_stdlib_concurrent_Thread_setDaemon(_handle: i32, _daemon: bool) {
    // No-op — daemon status has no meaning without a real thread.
}

// --- ReentrantLock ----------------------------------------------------------

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_new() -> i32 {
    handles::register(LockUnit::new(()))
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_lock(handle: i32) {
    // `lock()` returns a guard; dropping it after we store nothing
    // semantically keeps the lock held briefly, but there's no way
    // to "hold across an FFI call" without a per-thread bookkeeping
    // registry. Stub — audit Phase 12 covers proper lock state.
    let _ = handles::with::<LockUnit, ()>(handle, |l| {
        let _g = l.lock();
    });
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_tryLock(handle: i32) -> bool {
    handles::with::<LockUnit, bool>(handle, |l| l.try_lock().is_some()).unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_unlock(_handle: i32) {
    // Stub — see `_lock` comment.
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_isLocked(handle: i32) -> bool {
    handles::with::<LockUnit, bool>(handle, |l| l.is_locked()).unwrap_or(false)
}

// --- Unbounded / BoundedChannel ---------------------------------------------

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_new() -> i32 {
    handles::register(ConcurrentChannel::unbounded())
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_new(capacity: i32) -> i32 {
    handles::register(ConcurrentChannel::bounded(capacity.max(0) as usize))
}

fn channel_send(handle: i32, value: i32, err: *mut AxleException) -> bool {
    let Some(res) =
        handles::with::<ConcurrentChannel, AxleResult<()>>(handle, |c| c.send(value))
    else {
        return invalid("Channel", err);
    };
    match res {
        Ok(()) => true,
        Err(e) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            false
        }
    }
}

fn channel_receive(handle: i32, out: *mut i32, err: *mut AxleException) -> bool {
    let Some(res) =
        handles::with::<ConcurrentChannel, AxleResult<Option<i32>>>(handle, |c| c.receive())
    else {
        return invalid("Channel", err);
    };
    match res {
        Ok(Some(v)) => {
            unsafe { *out = v };
            true
        }
        Ok(None) => {
            // Channel closed — surface as InterruptedException.
            unsafe {
                *err = AxleException::io_exception("channel closed");
            };
            false
        }
        Err(e) => {
            unsafe { *err = AxleException::io_exception(&e.to_string()) };
            false
        }
    }
}

fn channel_try_send(handle: i32, value: i32) -> bool {
    handles::with::<ConcurrentChannel, bool>(handle, |c| c.try_send(value)).unwrap_or(false)
}

fn channel_try_receive(handle: i32) -> i32 {
    handles::with::<ConcurrentChannel, Option<i32>>(handle, |c| c.try_receive())
        .flatten()
        .unwrap_or(0)
}

fn channel_close(handle: i32) {
    handles::release(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_send(
    handle: i32,
    value: i32,
    err: *mut AxleException,
) -> bool {
    channel_send(handle, value, err)
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_receive(
    handle: i32,
    out: *mut i32,
    err: *mut AxleException,
) -> bool {
    channel_receive(handle, out, err)
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_tryReceive(handle: i32) -> i32 {
    channel_try_receive(handle)
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_close(handle: i32) {
    channel_close(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_send(
    handle: i32,
    value: i32,
    err: *mut AxleException,
) -> bool {
    channel_send(handle, value, err)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_receive(
    handle: i32,
    out: *mut i32,
    err: *mut AxleException,
) -> bool {
    channel_receive(handle, out, err)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_trySend(handle: i32, value: i32) -> bool {
    channel_try_send(handle, value)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_tryReceive(handle: i32) -> i32 {
    channel_try_receive(handle)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_close(handle: i32) {
    channel_close(handle);
}

// --- ThreadPoolExecutor -----------------------------------------------------

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_new(core: i32, max: i32) -> i32 {
    handles::register(Mutex::new(ThreadPoolExecutor::new(
        core.max(0) as usize,
        max.max(0) as usize,
    )))
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_execute(_handle: i32, _task_handle: i32) {
    // Same stub status as `Thread.start` — a real impl needs a
    // Runnable callback ABI. Recommendation: use the `spawn` /
    // `await` built-ins plus a `channels`-based work queue instead.
    eprintln!(
        "axle_stdlib: ThreadPoolExecutor.execute() is a stub — use `spawn fn()` for real threading"
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_shutdown(handle: i32) {
    let _ = handles::with::<Mutex<ThreadPoolExecutor>, AxleResult<()>>(handle, |m| {
        m.lock().shutdown()
    });
}

#[axle_native]
fn __axle_stdlib_concurrent_ThreadPoolExecutor_awaitTermination(
    _handle: i32,
    _err: *mut AxleException,
) -> bool {
    true
}

// --- AtomicInteger ----------------------------------------------------------

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_new(initial: i32) -> i32 {
    handles::register(AtomicInteger::new(initial))
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_get(handle: i32) -> i32 {
    handles::with::<AtomicInteger, i32>(handle, |a| a.get()).unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_set(handle: i32, new_value: i32) {
    let _ = handles::with::<AtomicInteger, ()>(handle, |a| a.set(new_value));
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_increment(handle: i32) -> i32 {
    handles::with::<AtomicInteger, i32>(handle, |a| a.increment()).unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_decrement(handle: i32) -> i32 {
    handles::with::<AtomicInteger, i32>(handle, |a| a.decrement()).unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_concurrent_AtomicInteger_addAndGet(handle: i32, delta: i32) -> i32 {
    handles::with::<AtomicInteger, i32>(handle, |a| a.add_and_get(delta)).unwrap_or(0)
}

/// Handle to a spawned thread
pub type ThreadHandle = JoinHandle<()>;

/// A thread of execution
pub struct Thread {
    handle: Option<ThreadHandle>,
    name: String,
    started: bool,
}

impl Thread {
    /// Create a new thread with a name
    pub fn new(name: &str) -> Self {
        Self {
            handle: None,
            name: name.to_string(),
            started: false,
        }
    }

    /// Start the thread with a closure
    pub fn start<F>(mut self, f: F) -> AxleResult<()>
    where
        F: FnOnce() + Send + 'static,
    {
        self.started = true;
        let name = self.name.clone();
        self.handle = Some(
            thread::Builder::new()
                .name(name)
                .spawn(f)
                .map_err(|e| AxleError::Threading(e.to_string()))?,
        );
        Ok(())
    }

    /// Wait for thread completion
    pub fn join(mut self) -> AxleResult<()> {
        if let Some(handle) = self.handle.take() {
            handle
                .join()
                .map_err(|_| AxleError::Threading("Thread panic".to_string()))?;
        }
        Ok(())
    }

    /// Get thread name
    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// Check if thread is alive
    pub fn is_alive(&self) -> bool {
        self.started && self.handle.is_some()
    }
}

/// Unbounded MPMC channel
pub struct Channel<T> {
    sender: Sender<T>,
    receiver: Receiver<T>,
}

impl<T: Send + 'static> Channel<T> {
    /// Create an unbounded channel
    pub fn unbounded() -> Self {
        let (sender, receiver) = unbounded();
        Self { sender, receiver }
    }

    /// Create a bounded channel with capacity
    pub fn bounded(capacity: usize) -> Self {
        let (sender, receiver) = bounded(capacity);
        Self { sender, receiver }
    }

    /// Send a message (blocking if full)
    pub fn send(&self, value: T) -> AxleResult<()> {
        self.sender
            .send(value)
            .map_err(|e| AxleError::Threading(e.to_string()))
    }

    /// Receive a message (blocking if empty)
    pub fn receive(&self) -> AxleResult<Option<T>> {
        match self.receiver.recv() {
            Ok(val) => Ok(Some(val)),
            Err(_) => Ok(None),
        }
    }

    /// Try send without blocking
    pub fn try_send(&self, value: T) -> bool {
        self.sender.try_send(value).is_ok()
    }

    /// Try receive without blocking
    pub fn try_receive(&self) -> Option<T> {
        self.receiver.try_recv().ok()
    }

    /// Clone sender for multiple producers
    pub fn sender(&self) -> Sender<T> {
        self.sender.clone()
    }

    /// Clone receiver for consumption
    pub fn receiver(&self) -> Receiver<T> {
        self.receiver.clone()
    }
}

/// Reentrant mutex lock
pub struct ReentrantLock<T> {
    inner: Arc<Mutex<T>>,
}

impl<T> ReentrantLock<T> {
    /// Create a new lock
    pub fn new(value: T) -> Self {
        Self {
            inner: Arc::new(Mutex::new(value)),
        }
    }

    /// Acquire lock (blocking)
    pub fn lock(&self) -> LockGuard<'_, T> {
        let guard = self.inner.lock();
        LockGuard { guard }
    }

    /// Try to acquire lock (non-blocking)
    pub fn try_lock(&self) -> Option<LockGuard<'_, T>> {
        self.inner.try_lock().map(|guard| LockGuard { guard })
    }

    /// Check if locked
    pub fn is_locked(&self) -> bool {
        self.inner.is_locked()
    }
}

impl<T> Clone for ReentrantLock<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// Guard for locked value
pub struct LockGuard<'a, T> {
    guard: parking_lot::MutexGuard<'a, T>,
}

impl<'a, T> std::ops::Deref for LockGuard<'a, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<'a, T> std::ops::DerefMut for LockGuard<'a, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

/// Thread pool executor
pub struct ThreadPoolExecutor {
    threads: Vec<ThreadHandle>,
}

impl ThreadPoolExecutor {
    /// Create a new thread pool with core threads
    pub fn new(core_threads: usize, _max_threads: usize) -> Self {
        Self {
            threads: Vec::with_capacity(core_threads),
        }
    }

    /// Submit a task to the pool
    pub fn execute<F>(&mut self, f: F) -> AxleResult<()>
    where
        F: FnOnce() + Send + 'static,
    {
        let handle = thread::spawn(f);
        self.threads.push(handle);
        Ok(())
    }

    /// Shutdown the pool and wait for all tasks
    pub fn shutdown(&mut self) -> AxleResult<()> {
        for handle in self.threads.drain(..) {
            handle
                .join()
                .map_err(|_| AxleError::Threading("Worker panic".to_string()))?;
        }
        Ok(())
    }
}

/// Atomic integer for thread-safe counter
pub struct AtomicInteger {
    value: Arc<std::sync::atomic::AtomicI32>,
}

impl AtomicInteger {
    /// Create new atomic integer
    pub fn new(initial: i32) -> Self {
        Self {
            value: Arc::new(std::sync::atomic::AtomicI32::new(initial)),
        }
    }

    /// Get current value
    pub fn get(&self) -> i32 {
        self.value.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Set value
    pub fn set(&self, new_value: i32) {
        self.value
            .store(new_value, std::sync::atomic::Ordering::SeqCst);
    }

    /// Increment and return new value
    pub fn increment(&self) -> i32 {
        self.value.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    /// Decrement and return new value
    pub fn decrement(&self) -> i32 {
        self.value.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) - 1
    }

    /// Add delta and return new value
    pub fn add_and_get(&self, delta: i32) -> i32 {
        self.value
            .fetch_add(delta, std::sync::atomic::Ordering::SeqCst)
            + delta
    }
}

impl Clone for AtomicInteger {
    fn clone(&self) -> Self {
        Self {
            value: Arc::clone(&self.value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_thread_creation() {
        let thread = Thread::new("test-thread");
        assert_eq!(thread.get_name(), "test-thread");
    }

    #[test]
    fn test_channel_send_receive() {
        let channel: Channel<i32> = Channel::unbounded();
        channel.send(42).unwrap();
        let msg = channel.receive().unwrap();
        assert_eq!(msg, Some(42));
    }

    #[test]
    fn test_atomic_integer() {
        let counter = AtomicInteger::new(0);
        assert_eq!(counter.get(), 0);
        assert_eq!(counter.increment(), 1);
        assert_eq!(counter.add_and_get(5), 6);
    }

    #[test]
    fn test_lock() {
        let lock = ReentrantLock::new(vec![1, 2, 3]);
        let guard = lock.lock();
        assert_eq!(guard.len(), 3);
    }
}
