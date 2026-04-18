//! Standard library module registry.
//!
//! **Temporary hardcoded lists** — audit `AXLE_STDLIB_REFONTE.md`
//! §5 / §10 flags this file for deletion once the stdlib emits a
//! serialized `StdlibMetadata` (see `axle_hir::stdlib_metadata`)
//! that sema consumes at process start. Until phases S.5 / S.9 of
//! the refonte are done, callers still read these constants
//! directly; the values are kept in sync with
//! `crates/axle_stdlib/axle/prelude.toml` by hand.

/// Modules exposed by the stdlib. Matches the `.axle` files under
/// `crates/axle_stdlib/axle/` (audit §4.2). Sema's `StdlibLoader`
/// walks this list and tries to resolve `std/<name>.axle` against
/// the filesystem.
pub const STDLIB_MODULES: &[&str] = &[
    "std/io",
    "std/concurrent",
    "std/collections",
    "std/net",
    "std/system",
];

/// Free function names auto-imported into every user file
/// (audit §9.1, Class 1 builtins). Mirrors
/// `axle_stdlib/axle/prelude.toml` `[free_functions]`.
///
/// The parser / sema use this list to refuse user declarations
/// that would shadow a prelude symbol (audit §13.1). Once the
/// metadata pipeline lands the sema will query
/// `StdlibMetadata::prelude.free_functions` instead and this
/// const goes away.
pub const PRELUDE_FREE_FUNCTIONS: &[&str] = &["print", "println", "exit", "sleep", "now"];

/// Returns `true` if `name` is reserved as a prelude free
/// function and therefore cannot be redeclared at the top level of
/// a user file.
pub fn is_prelude_name(name: &str) -> bool {
    PRELUDE_FREE_FUNCTIONS.contains(&name)
}
