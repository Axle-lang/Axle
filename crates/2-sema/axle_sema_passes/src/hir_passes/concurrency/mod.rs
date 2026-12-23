//! An `async fn` rewritten into a coroutine state machine — its frame, its
//! segments, and the `await` points split out — and the machine clone, which
//! gives a spawned plain function an `async` body of its own to be cut so.
//! [`lent_arguments`] settles, at each creation, who releases what is borrowed.

pub mod async_lowering;
pub(crate) mod lent_arguments;
pub(crate) mod machine_clone;
pub(crate) mod native_launch;
