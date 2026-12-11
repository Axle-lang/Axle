//! The regression the gate must catch: a pre-main constructor can reach a
//! hash before the prologue stores the seed.

pub(crate) fn register_static_initialiser() {
    let _ = "llvm.global_ctors";
}
