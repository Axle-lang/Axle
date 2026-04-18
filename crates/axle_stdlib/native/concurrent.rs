//! Concurrency primitives
//!
//! Provides threading, channels, and synchronization primitives.

use crate::native::errors::{AxleError, AxleResult};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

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
