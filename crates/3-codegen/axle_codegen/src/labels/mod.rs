//! Every name codegen hands to LLVM that is not a runtime ABI symbol.
//!
//! Three kinds live here, and the difference matters to a reader chasing one:
//!
//! * **Value and basic-block labels** — the `name` argument of a kernel
//!   builder call. Cosmetic to the linker, load-bearing to a reader of an
//!   `--emit=llvm` dump and to the IR-shape guards that assert on it, which
//!   is why two guards must never share a spelling (LLVM renames the second).
//! * **`llvm.*` intrinsic symbols** — resolved by LLVM itself, so a
//!   misspelling is an undefined symbol rather than an ugly dump. The
//!   width-parametric ones are *stems*: the call site's width is joined on by
//!   `axle_codegen_kernel::intrinsics::int_intrinsic_symbol`.
//! * **ELF section names** — read by the linker's `--gc-sections`.
//!
//! Runtime ABI symbols (`__axle_*`, `axle_*`) are **not** here: they are
//! `axle_common::abi`'s, because the runtime and the compiler must agree on
//! them (CONV-005). This module is the compiler's own vocabulary, which nothing
//! outside the back end reads.
//!
//! Submodules follow the language taxonomy `hir_codegen/`'s folders use
//! (allocation, control flow, aggregates, exceptions, concurrency, …), so a
//! subsystem's labels are found by the construct they lower, not by scanning;
//! every name is re-exported flat. Constants are named `LL_<CONTEXT>` — no
//! dots in a Rust ident, so the dots survive only inside the string, where a
//! `.ll` dump reads them.

mod access;
mod aggregates;
mod allocation;
mod builtins;
mod concurrency;
mod control_flow;
mod exceptions;
mod factories;
mod functions;
mod guards;
mod intrinsics;
mod matching;
mod object_format;
mod operators;
mod ownership;
mod simd;
mod strings;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use access::*;
pub use aggregates::*;
pub use allocation::*;
pub use builtins::*;
pub use concurrency::*;
pub use control_flow::*;
pub use exceptions::*;
pub use factories::*;
pub use functions::*;
pub use guards::*;
pub use intrinsics::*;
pub use matching::*;
pub use object_format::*;
pub use operators::*;
pub use ownership::*;
pub use simd::*;
pub use strings::*;
#[cfg(test)]
pub use testing::*;
