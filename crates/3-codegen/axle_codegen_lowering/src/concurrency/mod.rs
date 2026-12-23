//! `spawn` / `Thread` launch and `await` lowering.
//!
//! One `i64` handle ABI: a launch's result crosses the handle's single slot
//! (`abi64_map` decides how each type rides it), and the arguments cross in a
//! heap struct of any shape. A result nothing consumes — a `Thread`'s — never
//! enters the slot: the worker releases it in place ([`launch::discard`]).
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
mod await_op;
mod frame;
mod join;
mod launch;
mod raw_alloc;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod tests;

pub(super) use await_op::await_expr;
pub(super) use await_op::await_timeout;
pub(super) use await_op::handle_is_alive;
pub(super) use await_op::wait_is_over;
pub(super) use frame::coro_create::coro_create;
pub(super) use join::create::join_create;
pub(crate) use launch::args_plan::ArgsShape;
pub(super) use launch::spawn::spawn_expr;
pub(crate) use launch::thunk::widen_value_to_i64;
pub(crate) use launch::thunk_key::ThunkKey;
