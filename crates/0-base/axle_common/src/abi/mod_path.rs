//! Standard stdlib module path strings — single source of truth for
//! every `stdlib_symbol::mangle(module, ...)` call site.

// User-facing module paths mirror the on-disk group/stem layout
// under `axle_stdlib/axle/`. When the stem matches the group
// name (e.g. `axle/io/io.axle`), the path collapses to the
// group alone (`std/io`) — the file acts as the group's
// umbrella module. The FFI mangling keys on the stem alone
// (last segment), so changing these does not move any native
// symbol.
/// The root segment every stdlib module path starts with. Named here rather
/// than spelled at each site: a `use` path's root is what decides whether the
/// import is this library's to verify at all, and that question is asked in
/// sema, far from the paths below.
pub const STD_ROOT: &str = "std";

pub const IO: &str = "std/io";
pub const TEXT: &str = "std/text";
pub const SYSTEM: &str = "std/system";
pub const COLLECTIONS: &str = "std/collections";
pub const CONCURRENT: &str = "std/concurrent";

// Hierarchical paths whose stem differs from the group dir. The
// mangler keys on the stem (last segment), so these resolve to
// `__axle_stdlib_{hashing,random}_*` independently of the group.
/// `axle/text/hashing.axle` — keyed string-hash backend.
pub const HASHING: &str = "std/text/hashing";
/// `axle/numeric/random.axle` — xoshiro256** PRNG backend.
pub const RANDOM: &str = "std/numeric/random";
