//! The regression the gate must catch: the prologue no longer stores the
//! seed, so every hash keys against zero.

pub(crate) fn emit_main_prologue() {
    emit_arena_init();
}
