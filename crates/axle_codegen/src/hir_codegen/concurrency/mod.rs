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
//!    the struct via `axle_raw_free` before returning.
//! 3. A single runtime call
//!    `axle_spawn_i64(thunk_ptr, args_ptr) -> i64` registers the
//!    thread and returns a handle.
//!
//! `await future` lowers to:
//!
//! 1. Evaluate the future expression into an `i64` handle.
//! 2. Call `axle_await_i64(handle) -> i64`.
//! 3. Coerce the result to the expression's HIR type (truncate for
//!    smaller ints, `bitcast` for floats, `inttoptr` for pointers).
//!
//! ## Argument packing
//!
//! At the spawn site, each argument is evaluated eagerly (before the
//! thread starts). The resulting values are written into a fresh
//! heap struct via `axle_raw_alloc(sizeof(ArgsStruct_N))`. The
//! matching thunk walks the same struct layout — `struct_gep` on
//! each field, then load — and passes the loaded values to the
//! target. Once the target returns, the thunk calls `axle_raw_free`
//! so no leak.
//!
//! ## Supported `spawn` shapes
//!
//! - `spawn fn(args)` — top-level free function (audit MVP).
//! - `spawn obj.method(args)` — class method (audit W5.6). The
//!   receiver is captured as `args[0]` per the method-call HIR
//!   contract and unpacked alongside the user args inside the
//!   thunk; no special receiver-capture path needed.
//! - `spawn new Class(args)` — allocates + ctor inside the thunk.
//!
//! ## Limitations surfaced as `CodegenError::Unsupported`
//!
//! - `spawn expr` where `expr` is not a call / `new` expression.
//! - `spawn builtin(args)` — see roadmap/remaining.md decision log.
//! - `spawn obj.method(args)` where `obj`'s class is a stdlib
//!   handle class (`AtomicInteger`, `UnboundedChannel`, …) —
//!   their methods use a distinct i32-handle ABI.
//! - `spawn` on a constructor / lambda / import call target.
//! - Composite return types (structs / tuples) — need boxing,
//!   currently register-only.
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

mod await_op;
mod spawn;
mod thunk;

pub(super) use await_op::await_expr;
pub(super) use spawn::spawn_expr;
