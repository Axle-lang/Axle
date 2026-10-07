//! The stdlib classes a native shim names in a message.
//!
//! The spelling is the one the `.axle` surface declares: it is what the
//! program's author recognises in an `invalid <Class> handle` or a
//! `<Class>: …` refusal, so each class is spelled once here and every shim
//! reads it from this table.

/// `concurrent.Channel`.
pub(crate) const CHANNEL: &str = "Channel";
/// `concurrent.CountDownLatch`.
pub(crate) const COUNT_DOWN_LATCH: &str = "CountDownLatch";
/// `concurrent.Semaphore`.
pub(crate) const SEMAPHORE: &str = "Semaphore";
/// `concurrent.ReentrantLock`.
pub(crate) const REENTRANT_LOCK: &str = "ReentrantLock";
/// `concurrent.ReadWriteLock`.
pub(crate) const READ_WRITE_LOCK: &str = "ReadWriteLock";
/// `net.Socket`.
pub(crate) const SOCKET: &str = "Socket";
/// `net.ServerSocket`.
pub(crate) const SERVER_SOCKET: &str = "ServerSocket";
/// `net.SocketInputStream`.
pub(crate) const SOCKET_INPUT_STREAM: &str = "SocketInputStream";
/// `net.SocketOutputStream`.
pub(crate) const SOCKET_OUTPUT_STREAM: &str = "SocketOutputStream";
