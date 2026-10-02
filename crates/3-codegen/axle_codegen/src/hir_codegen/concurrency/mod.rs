//! Thread-based `spawn` / `await` lowering.
//!
//! Pragmatic subset: one OS thread per `spawn`, a unified `i64` task-handle
//! ABI, register-sized argument / return types.
//!
//! **Arguments cross eagerly.** Each is evaluated at the spawn site, before the
//! thread starts, into a fresh heap `ArgsStruct_N`; the thunk walks the same
//! layout (`struct_gep` + load) and frees the struct on return. Eager evaluation
//! is the semantics the language promises, and the struct is what makes the
//! thunk's signature a fixed `i64 (*mut u8)` whatever the callee takes.
//!
//! A composite return type is boxed through `axle_spawn_args_alloc` on the
//! thread side and unboxed by the matching `await` — the handle is an `i64`
//! either way. Sample `compile_pass/concurrency/spawn_struct_return.axle`.
//!
//! Shapes a `spawn` cannot carry, surfaced as `CodegenError::Unsupported`
//! rather than mis-lowered: a non-call / non-`new` expression; a **builtin**
//! (lowered as inlined IR, so it has no `FunctionId` to name in the thunk); a
//! **method of a stdlib handle class** (`AtomicI32`, `UnboundedChannel`, … —
//! their methods use a distinct i32-handle ABI, not the `i64` one the thunk
//! returns); an `extern "C"` function (Rust ABI does not match the thunk's
//! GEP-based unpack); a `Lambda` / `Import` target.
//!
//! [`await_op`] is named so because Rust reserves `await` and the file name
//! leaks into the module path.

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
