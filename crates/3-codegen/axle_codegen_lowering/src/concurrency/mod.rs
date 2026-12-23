//! `spawn` / `Thread` launch and `await` lowering.
//!
//! One `i64` handle ABI: a launch's result crosses the handle's single slot
//! (`abi64_map` decides how each type rides it), and the arguments cross in a
//! heap struct of any shape. A result nothing consumes — a `Thread`'s — never
//! enters the slot: the worker releases it in place ([`discard`]).
//!
//! **Arguments cross eagerly.** Each is evaluated at the spawn site, before the
//! thread starts, into a fresh heap `ArgsStruct_N`; the thunk walks the same
//! layout (`struct_gep` + load) and frees the struct on return. Eager evaluation
//! is the semantics the language promises, and the struct is what makes the
//! thunk's signature a fixed `i64 (*mut u8)` whatever the callee takes.
//!
//! A composite handed-on result is boxed through `axle_spawn_args_alloc` on the
//! worker side and unboxed by the matching `await` — the handle is an `i64`
//! either way. Sample `compile_pass/concurrency/spawn_struct_return.axle`.
//!
//! Shapes a launch cannot carry are refused by sema (E0710–E0713) with a span,
//! so reaching one here is a typed internal error rather than a mis-lowering: a
//! non-call / non-`new` expression; a **builtin** (lowered as inlined IR, so it
//! has no `FunctionId` to name in the thunk); a **method or constructor of a
//! stdlib handle class** (`AtomicI32`, `UnboundedChannel`, … — native shims
//! over a registry handle, not bodies the thunk can enter); an `extern "C"`
//! function (Rust ABI does not match the thunk's GEP-based unpack); a `Lambda`
//! / `Import` target.
//!
//! [`await_op`] is named so because Rust reserves `await` and the file name
//! leaks into the module path.

mod abi64_map;
mod args_block;
mod args_plan;
mod array_drop;
mod await_op;
mod constructor_launch;
mod coro_create;
mod discard;
mod drop_table;
mod handed_release;
mod handover;
mod join_create;
mod join_narrow;
mod join_resume;
mod machine_launch;
mod raw_alloc;
mod refused_launch;
mod result_release;
mod spawn;
mod spawn_args_layout;
mod spawn_door;
mod thunk;
mod thunk_cache;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod handover_tests;
#[cfg(test)]
mod tests;

pub(crate) use array_drop::ArrayDropThunks;
pub(super) use await_op::await_expr;
pub(super) use await_op::await_timeout;
pub(super) use await_op::handle_is_alive;
pub(super) use await_op::handle_is_done;
pub(super) use coro_create::coro_create;
pub(crate) use handed_release::HandedReleases;
pub(super) use join_create::join_create;
pub(crate) use refused_launch::LaunchReclaims;
pub(super) use spawn::spawn_expr;
pub(crate) use thunk::widen_value_to_i64;
pub(crate) use thunk_cache::SpawnThunks;
