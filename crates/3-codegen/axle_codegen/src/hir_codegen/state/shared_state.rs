//! The module-scope globals a whole binary shares: the arena fast path's five
//! thread-locals and the two hash-key words.
//!
//! These are *state*, not data: an allocator cursor and a hash key. There is
//! one copy per binary, so a split build gives them `external` linkage with a
//! single owning unit; two `internal` copies would bump two cursors over one
//! chunk pool and hash against two keys, with valid IR and no diagnostic.
//!
//! Each site sets its own linkage
//! (`crate::hir_codegen::alloc::arena_inline::arena_globals`,
//! `crate::hir_codegen::builtins`'s hash seed); this module names the set and
//! materialises it in the owner.

use axle_common::abi::symbol;

use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::{builtins, ProgramCodegen};
use crate::labels::{LL_HASH_SEED_HI, LL_HASH_SEED_LO};

/// Every symbol in the set, for the post-link pass that must not internalise
/// them: `globaldce` would delete the owner's definition, and the link would
/// fail naming a symbol unrelated to the program.
pub(crate) const SYMBOLS: [&str; 7] = [
    symbol::ARENA_CURSOR,
    symbol::ARENA_CHUNK_BASE,
    symbol::ARENA_CHUNK_END,
    symbol::ARENA_CHUNKS_LEN,
    symbol::ARENA_BIGS_LEN,
    LL_HASH_SEED_LO,
    LL_HASH_SEED_HI,
];

/// Defines all seven in the unit that owns them, whether or not its own bodies
/// allocate or hash: the owner is chosen before the partition is known, and the
/// other units' declarations must resolve against something.
pub(in crate::hir_codegen) fn define_owned(
    cg: &mut ProgramCodegen<'_, '_>,
) -> Result<(), CodegenError> {
    arena_inline::define_shared_state(cg)?;
    builtins::define_shared_hash_seed(cg)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;

    use super::SYMBOLS;

    /// The post-link pass protects each owned global by name, so a name listed
    /// twice would be protected twice and a missing one not at all.
    #[test]
    fn test_shared_state_symbols_name_each_global_once() {
        for (index, name) in SYMBOLS.iter().enumerate() {
            assert!(
                !SYMBOLS[index + 1..].contains(name),
                "`{name}` is listed twice in the shared-state set"
            );
        }
    }

    #[test]
    fn test_shared_state_symbols_include_the_arena_cursor() {
        assert!(SYMBOLS.contains(&symbol::ARENA_CURSOR));
    }
}
