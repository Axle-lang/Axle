//! Standard stdlib module path strings — single source of truth for
//! every `stdlib_symbol::mangle(module, ...)` call site.

// User-facing module paths mirror the on-disk group/stem layout
// under `axle_stdlib/axle/`. When the stem matches the group
// name (e.g. `axle/io/io.axle`), the path collapses to the
// group alone (`std/io`) — the file acts as the group's
// umbrella module. The FFI mangling keys on the stem alone
// (last segment), so changing these does not move any native
// symbol.
pub const IO: &str = "std/io";
pub const TEXT: &str = "std/text";
pub const SYSTEM: &str = "std/system";
pub const COLLECTIONS: &str = "std/collections";
pub const CONCURRENT: &str = "std/concurrent";
