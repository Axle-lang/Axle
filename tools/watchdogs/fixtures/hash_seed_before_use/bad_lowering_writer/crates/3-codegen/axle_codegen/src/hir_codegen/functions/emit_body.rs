//! The legitimate prologue: `main` stores the process-random hash key before
//! any other code can hash.

pub(crate) fn emit_main_prologue() {
    emit_hash_seed_init();
}
