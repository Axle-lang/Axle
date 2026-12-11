//! Every name codegen hands to LLVM that is not a runtime ABI symbol.
//!
//! Three kinds live here:
//!
//! * **Value and basic-block labels** — the `name` argument of a kernel
//!   builder call. Cosmetic to the linker, load-bearing to a reader of an
//!   `--emit=llvm` dump and to the IR-shape guards that assert on it, so two
//!   guards must never share a spelling (LLVM renames the second).
//! * **`llvm.*` intrinsic symbols** — resolved by LLVM itself, so a
//!   misspelling is an undefined symbol rather than an ugly dump. The
//!   width-parametric ones are *stems*, joined with the call site's width by
//!   `axle_codegen_llvm_kernel::module::int_intrinsic_symbol`.
//! * **ELF section names** — read by the linker's `--gc-sections`.
//!
//! Runtime ABI symbols (`__axle_*`, `axle_*`) are not here: they belong to
//! `axle_common::abi`, which the runtime and the compiler must agree on. This
//! module is the compiler's own vocabulary and nothing outside the back end
//! reads it.
//!
//! Each submodule is one family, named for the language construct it lowers
//! (the taxonomy of `hir_codegen/`'s folders), and every name is re-exported
//! flat. Constants are `LL_<CONTEXT>` (a Rust ident has no dots) holding the
//! text a `.ll` dump shows; a numbered name comes from an `ll_*` factory in
//! `factories`.

mod access;
mod aggregates;
mod allocation;
mod builtins;
mod concurrency;
mod control_flow;
mod conversions;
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
pub use conversions::*;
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
