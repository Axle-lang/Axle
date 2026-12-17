//! Real-call lowering for `HirCallTarget::Builtin(id)`.
//!
//! [`call::lower_builtin_call`] routes a call through the `codegen_builtins` table:
//! it reads the row's arity from the L1 `axle_hir_core::tables::builtins::BUILTINS` SSOT,
//! validates the argument count, and selects the lowering fn — one
//! `(name, lowering)` row per wired builtin, keyed by name so a `BUILTINS`
//! reorder resolves through `id_for` rather than misrouting a raw index.
//!
//! - `__print` / `__println` / `__eprint` / `__eprintln` are the bare prelude
//!   vocabulary (`BuiltinSpec::bare_prelude`; no `use`, no receiver). They
//!   lower to typed `axle_printf_*` / `axle_eprintf_*` wrappers (see [`print`]):
//!   sub-i32 ints sext to i32, `f32` promotes to `f64`, pointers go through
//!   `ptrtoint i64` so the variadic boundary stays well-defined.
//! - `abs` — synthesised by sema's `srem` peephole; lowers to `@llvm.abs.iN`.
//! - Bit-counting / string-byte / hash-key intrinsics forward to a per-area
//!   helper. SIMD lowerings live in the sibling `vector_builtins/` directory,
//!   reached via `HirCallTarget::VectorBuiltin { shape, op }`.
//!
//! [`table`] holds the rows and the dispatcher built from them; [`call`] the
//! per-call routing.
//!
//! Every extern declaration is idempotent: the helpers look the function up in
//! the current module and reuse it, creating it once per compilation unit.

mod bits;
mod call;
mod cmp3;
mod cpu_level;
mod hash;
mod print;
mod sortkey;
mod string_clone;
mod strings;
mod table;
mod widen;
mod word;

pub(crate) use hash::{define_shared_seed as define_shared_hash_seed, emit_hash_seed_init};

pub(super) use call::lower_builtin_call;
pub(crate) use table::{build_builtin_dispatcher, BuiltinRouter};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
