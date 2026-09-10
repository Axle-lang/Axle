//! The module-scope globals a whole binary shares: the arena fast path's five
//! thread-locals and the two hash-key words.
//!
//! These are *state*, not data — an allocator cursor and a hash key. One copy
//! per binary, so a split build gives them `external` linkage with a single
//! owning unit; two `internal` copies would bump two cursors over one chunk
//! pool and hash against two keys, with valid IR and no diagnostic. The linkage
//! itself is each site's ([`super::alloc::arena_inline::arena_globals`],
//! `super::builtins`'s hash seed); this module names the set and materialises
//! it in the owner.
//!
//! See `.claude/docs/codegen/binary/codegen-units.md`.

use axle_common::abi::symbol;

use super::alloc::arena_inline;
use super::{builtins, ProgramCodegen};
use crate::error::CodegenError;
use crate::labels::{LL_HASH_SEED_HI, LL_HASH_SEED_LO};

/// Every symbol in the set, for the post-link pass that must not internalise
/// them: `globaldce` would delete the owner's definition, and the link fails
/// naming a symbol whose absence has nothing to do with the program.
pub(crate) const SYMBOLS: [&str; 7] = [
    symbol::ARENA_CURSOR,
    symbol::ARENA_CHUNK_BASE,
    symbol::ARENA_CHUNK_END,
    symbol::ARENA_CHUNKS_LEN,
    symbol::ARENA_BIGS_LEN,
    LL_HASH_SEED_LO,
    LL_HASH_SEED_HI,
];

/// Materialise all seven in the unit that owns them, whether or not its own
/// bodies allocate or hash: the owner is chosen before the partition is known,
/// and the other units' declarations must resolve against something.
pub(in crate::hir_codegen) fn define_owned(
    cg: &mut ProgramCodegen<'_, '_>,
) -> Result<(), CodegenError> {
    arena_inline::define_shared_state(cg)?;
    builtins::define_shared_hash_seed(cg)
}
