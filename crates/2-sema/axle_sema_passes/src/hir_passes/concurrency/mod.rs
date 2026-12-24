//! A machine rewritten into a coroutine state machine — its frame, its
//! segments, and the `await` points split out — and the machine clone, which
//! gives a spawned plain function a machine of its own to be cut so.
//! [`lent_arguments`] settles, at each creation, who releases what is borrowed.

pub(crate) mod lent_arguments;
pub(crate) mod machine_clone;
pub mod machine_lowering;
pub(crate) mod native_launch;
