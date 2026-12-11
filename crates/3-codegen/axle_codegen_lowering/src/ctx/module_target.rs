//! Pin a fresh module to the target it is being emitted for.
//!
//! Entry: an empty module, before a single instruction exists. Exit: its
//! triple and data layout are those of the requested target, and that target's
//! LLVM backend is registered.
//!
//! **Why this happens first and nowhere else.** A layout installed after an
//! instruction exists cannot correct it —
//! [`axle_codegen_llvm_kernel::machine::target::pin_to_triple`] carries the mechanism.
//! `Compiler::prepare_user_module` re-pins the target's layout afterwards, and
//! that re-pin does not undo the alignments the empty module was built without.
//! `tests::with_target_sets_matching_data_layout_not_the_host_one` is the guard.

use axle_codegen_llvm_kernel::machine;
use axle_codegen_llvm_kernel::module::Module;

use axle_common::target::Target;

/// Install `target`'s triple and data layout on `module`, defaulting to the
/// host when the caller resolved no target (a native build, and every caller
/// that never asked for one).
pub(super) fn pin(module: &Module<'_>, target: &Option<Target>) {
    let triple = match target {
        Some(spec) => spec.triple(),
        None => machine::host_triple(),
    };
    machine::pin_to_triple(module, triple);
}
