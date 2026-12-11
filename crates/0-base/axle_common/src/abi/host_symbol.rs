//! Runtime queries about the machine *running* the program.
//!
//! These symbols answer facts that cannot be a compile-time constant without
//! writing the build machine into the language. They are implemented in
//! `axle_runtime::host` and reached by codegen through `symbol::*`-style
//! constants, in the same direct manner as [`super::symbol::SIMD_INIT`] — they
//! carry no `fn_name` key, no `RuntimeFnDef` row and no `InternalRole`, because
//! nothing in sema or in a user's source names them.
//!
//! They live apart from [`super::symbol`] because they are a distinct kind of
//! name: not a lowering detail of a language construct, but an interrogation of
//! the host.

/// `__axle_llc_bytes() -> i64` — size in bytes of the host's last-level
/// data-carrying cache, or `i64::MAX` when it could not be established.
///
/// Read by the gather prefetch's size test: a cache hint pays above the last
/// level and costs by a comparable margin below it, so the threshold belongs to
/// the executing machine. The `i64::MAX` answer makes `table_bytes >= llc`
/// false for every table, which suppresses the hint rather than misapplying it.
///
/// Called once per function, from the entry block, so no loop carries it — see
/// `axle_codegen_lowering::mem::prefetch`. Its catalogue row is `memory(inaccessiblemem:
/// rw)`: the body reads its own atomic on every call and fills it on the first.
pub const LLC_BYTES: &str = "__axle_llc_bytes";
