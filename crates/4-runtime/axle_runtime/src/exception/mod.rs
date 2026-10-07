//! Exception runtime — thread-local exception slot + propagation
//! primitives.
//!
//! `setjmp`/`longjmp`-based `try_enter`/`try_leave` are incompatible with
//! LLVM-generated code on Windows MSVC (setjmp needs SEH unwind metadata
//! LLVM doesn't emit automatically) and with Rust stack frames on any
//! platform (setjmp must be in the caller's frame — wrapping it is UB
//! once the wrapper returns). LLVM's native invoke/landingpad/resume is
//! also blocked: inkwell 0.9 (and every later release) does not expose
//! the MSVC SEH funclet primitives that LLVM IR needs to emit
//! `catchpad`/`catchswitch`/`cleanuppad`, and Itanium-style EH on a MSVC
//! linker has no personality-function support.
//!
//! The current model is **post-call polling**, split by responsibility:
//!
//! - [`slot`] — the thread-local `(ptr, class_id)` slot and the throw /
//!   poll / take primitives (`__axle_throw`, `axle_has_exception`,
//!   `axle_take_exception`, `axle_current_exception_class_id`,
//!   `take_exception_full` — the merged read-both-and-clear form for a
//!   caller that always wants both halves).
//! - [`registry`] — the process-wide `class_name → class_id` table
//!   (`axle_register_exception_class`).
//! - [`native_throw`] — the `#[axle_native]` throw bridge
//!   (`axle_native_throw` for C-ABI callers, `throw_native_str` for
//!   same-crate callers that already own `(class, message)` as `&str`).
//! - [`payload`] — the per-thread `ExceptionPayload` placeholder and its
//!   recycled message buffer: the storage a native throw writes into.
//! - [`free`] — the single owner of a caught / discarded exception object's
//!   heap allocation (`axle_exception_free` for the codegen catch binding;
//!   `free_exception` for the runtime discard paths).
//! - [`panic`] — the terminal abort paths (`axle_unhandled_exception`,
//!   `axle_panic_msg`, `axle_panic_oob`).
//! - [`verbose`] — the `AXLE_VERBOSE` gate the throw diagnostics read.

mod free;
pub(crate) mod native_throw;
mod panic;
pub(crate) mod payload;
mod registry;
mod slot;
pub(crate) mod verbose;

// Public C-ABI surface. The `#[no_mangle]` symbols are exported by the
// linker regardless of module path; these re-exports keep the
// `exception::*` Rust paths stable for in-crate callers and tests.
pub use free::axle_exception_free;
pub(crate) use free::free_exception;
pub use native_throw::{axle_native_throw, axle_raise_timeout};
pub(crate) use native_throw::{capture_native, restash_native, throw_native_str};
pub use panic::{axle_panic_msg, axle_panic_oob, axle_unhandled_exception};
pub use registry::{axle_register_exception_class, axle_register_exception_classes};
pub(crate) use slot::take_exception_full;
pub use slot::{
    __axle_throw, axle_current_exception_class_id, axle_has_exception, axle_take_exception,
};
