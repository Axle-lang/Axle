//! Program-emitted FFI symbols — single source of truth for the operations a
//! *program* hands the runtime, as opposed to the ones it imports.
//!
//! [`super::symbol`] and [`super::stdlib_symbol`] name functions the runtime or
//! the stdlib export and the program calls. This module names the reverse
//! direction: functions the program defines, which the runtime reaches through
//! a table the program registers once at start-up.
//!
//! Nothing links them by name: the definitions are `internal` and the runtime
//! learns each address from the registration call, so a drift between the two
//! sides has no link error to announce it. One definition is the only guard.
//!
//! Every name carries [`ARENA_OPS_PREFIX`], so no program can reach one from
//! source.

/// Shared prefix of the arena-ops family — the program symbols the runtime
/// reaches through `axle_arena_ops_register`.
pub const ARENA_OPS_PREFIX: &str = "__axle_program_arena_";

/// `ptr __axle_program_arena_ops_blob_new() -> ptr` — reserve one arena-ops
/// blob, zeroed, aborting rather than answering null.
///
/// One blob holds the five arena globals of one execution context; the runtime
/// mints one per task and one for the thread's own frame. Zero-init is what
/// makes a resting blob a valid "empty arena" for the context it belongs to
/// rather than a copy of whoever allocated before it.
pub const ARENA_OPS_BLOB_NEW: &str = "__axle_program_arena_ops_blob_new";

/// `void __axle_program_arena_ops_save(ptr blob) -> void` — move the live arena
/// globals into `blob`.
///
/// The context being left runs this just before it yields, so the next one
/// starts at an empty arena instead of the position of the one that parked.
pub const ARENA_OPS_SAVE: &str = "__axle_program_arena_ops_save";

/// `void __axle_program_arena_ops_load(ptr blob) -> void` — move `blob`'s arena
/// globals back into the live state. The inverse of [`ARENA_OPS_SAVE`], and the
/// pair is an involution: each restores the other's context to what it held.
pub const ARENA_OPS_LOAD: &str = "__axle_program_arena_ops_load";

/// `void __axle_program_arena_ops_blob_release(ptr blob) -> void` — hand one
/// blob back. The runtime runs it when a task's context is dropped, and never
/// for a blob still installed as a live context.
pub const ARENA_OPS_BLOB_RELEASE: &str = "__axle_program_arena_ops_blob_release";

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [&str; 4] = [
        ARENA_OPS_BLOB_NEW,
        ARENA_OPS_SAVE,
        ARENA_OPS_LOAD,
        ARENA_OPS_BLOB_RELEASE,
    ];

    /// A name built without the prefix would be a symbol a program could call.
    #[test]
    fn test_program_symbols_all_carry_the_internal_prefix() {
        for s in ALL {
            assert!(
                s.starts_with(ARENA_OPS_PREFIX),
                "symbol must use the prefix: {s}"
            );
        }
    }

    /// Two names for one slot would make the registration table ambiguous.
    #[test]
    fn test_program_symbols_are_distinct() {
        let mut seen = std::collections::HashSet::new();
        for s in ALL {
            assert!(seen.insert(s), "duplicate symbol: {s}");
        }
    }
}
