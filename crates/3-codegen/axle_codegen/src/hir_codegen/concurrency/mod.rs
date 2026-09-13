//! Thread-based `spawn` / `await` lowering.
//!
//! Pragmatic subset: one OS thread per `spawn`, a unified `i64`
//! task-handle ABI, register-sized argument / return types. Full
//! state-machine async (event loop + scheduler) is a follow-up.
//!
//! ## Shape
//!
//! `spawn expr` lowers to:
//!
//! 1. An internal LLVM thunk with signature
//!    `i64 (*mut u8)` that calls the target function and coerces the
//!    return to `i64`.
//! 2. If the callee takes arguments, the thunk also unpacks them
//!    from a heap `ArgsStruct_N` passed via the pointer, and frees
//!    the struct via `axle_spawn_args_free` before returning.
//! 3. A single runtime call
//!    `axle_thread_spawn(thunk_ptr, args_ptr) -> i64`
//!    (`symbol::THREAD_SPAWN`) registers the thread and returns a
//!    handle.
//!
//! `await future` / `task.join()` lowers to:
//!
//! 1. Evaluate the future expression into an `i64` handle.
//! 2. Call `axle_coro_await(handle) -> i64` (for `Future<T>`,
//!    `symbol::CORO_AWAIT`) or `axle_thread_await(handle) -> i64`
//!    (for `Task<T>`, `symbol::THREAD_AWAIT`).
//! 3. Coerce the result to the expression's HIR type (truncate for
//!    smaller ints, `bitcast` for floats, `inttoptr` for pointers).
//!
//! ## Argument packing
//!
//! At the spawn site, each argument is evaluated eagerly (before the
//! thread starts). The resulting values are written into a fresh
//! heap struct via `axle_spawn_args_alloc(sizeof(ArgsStruct_N))`. The
//! matching thunk walks the same struct layout — `struct_gep` on
//! each field, then load — and passes the loaded values to the
//! target. Once the target returns, the thunk calls `axle_spawn_args_free`
//! so no leak.
//!
//! ## Supported `spawn` shapes
//!
//! - `spawn fn(args)` — top-level free function (MVP).
//! - `spawn obj.method(args)` — class method. The
//!   receiver is captured as `args[0]` per the method-call HIR
//!   contract and unpacked alongside the user args inside the
//!   thunk; no special receiver-capture path needed.
//! - `spawn new Class(args)` — allocates + ctor inside the thunk.
//!
//! ## Limitations surfaced as `CodegenError::Unsupported`
//!
//! - `spawn expr` where `expr` is not a call / `new` expression.
//! - `spawn builtin(args)` — by design; builtins lower as inlined
//!   IR and have no FunctionId to capture in the thunk.
//! - `spawn obj.method(args)` where `obj`'s class is a stdlib
//!   handle class (`AtomicI32`, `UnboundedChannel`, …) —
//!   their methods use a distinct i32-handle ABI.
//! - `spawn` on an `extern "C"` function — Rust ABI doesn't match the
//!   thunk's GEP-based unpack convention.
//! - `spawn` on a `Lambda` / `Import` call target — closure /
//!   import lowering is the upstream gap.
//!
//! Composite return types (structs / tuples) **are** supported:
//! the thunk boxes the result via
//! `axle_spawn_args_alloc`, ptrtoints to i64, and the matching `await`
//! inttoptrs + loads + `axle_spawn_args_free`. Sample
//! `compile_pass/concurrency/spawn_struct_return.axle`.
//!
//! ## Module split
//!
//! * [`spawn`]    — `spawn_expr` (the entry point), target
//!                  resolution, arg packing. Owns [`spawn::SpawnKind`]
//!                  and [`spawn::SpawnArgsPlan`].
//! * [`thunk`]    — the internal thread function: arg unpacking,
//!                  target dispatch, args-struct free, return
//!                  widening to the i64 handle ABI.
//! * [`await_op`] — `await_expr` (named `await_op` because Rust
//!                  reserves `await` as a keyword and the file
//!                  name leaks into the module path).
//! * [`join_create`] — `Async::all` / `await all`'s mint half: synthesises
//!                  a per-call-site "join-resume" function and registers it
//!                  via `axle_coro_create`, exactly like an ordinary async
//!                  call. No dedicated consume lowering — the resulting
//!                  handle is awaited through the ordinary `await_op` path.

mod abi64_map;
mod await_op;
mod coro_create;
mod join_create;
mod join_narrow;
mod join_resume;
mod raw_alloc;
mod spawn;
mod spawn_args_layout;
mod thunk;

#[cfg(test)]
mod tests;

pub(super) use await_op::await_expr;
pub(super) use await_op::task_is_alive;
pub(super) use await_op::{await_timeout, future_is_done};
pub(super) use coro_create::coro_create;
pub(super) use join_create::join_create;
pub(super) use spawn::spawn_expr;
pub(in crate::hir_codegen) use thunk::widen_value_to_i64;
