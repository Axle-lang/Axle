//! What a `spawn` and a `Thread` launch: the arguments a task is handed, the
//! code it runs, and what is given back when nobody takes its result.
//!
//! [`spawn`] is the entry. It evaluates the arguments ([`args_plan`]), then hands
//! the runtime door ([`spawn_door`]) either a thunk and a packed block
//! ([`thunk`], [`args_block`]) or a machine's own frame ([`machine_launch`]).

pub(super) mod args_block;
pub(super) mod args_plan;
pub(super) mod constructor_launch;
pub(super) mod discard;
pub(super) mod handed_release;
pub(super) mod handover;
pub(super) mod machine_launch;
pub(super) mod refused_launch;
pub(super) mod spawn;
pub(super) mod spawn_args_layout;
pub(super) mod spawn_door;
pub(super) mod thunk;
pub(super) mod thunk_key;

#[cfg(test)]
mod handover_tests;
