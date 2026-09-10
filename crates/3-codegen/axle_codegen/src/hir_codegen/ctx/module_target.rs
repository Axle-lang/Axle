//! Pin a fresh module to the target it is being emitted for.
//!
//! Entry: an empty module, before a single instruction exists. Exit: its
//! triple and data layout are those of the requested target, and that
//! target's LLVM backend is registered.
//!
//! **Why this happens first and nowhere else.** LLVM reads the ABI
//! alignment of a load or store from the module's data layout *at the
//! moment the instruction is created*, not when the module is printed. A
//! layout installed later leaves every already-emitted instruction
//! carrying the alignments of whatever layout was in place when it was
//! built. `Compiler::prepare_user_module` does re-pin the target's layout
//! afterwards, and that re-pin cannot undo the alignments — which is how a
//! cross compile came to emit an x86 layout (`f80:128`, the `p270`/`p271`
//! address spaces) under an AArch64 triple, with the instructions to
//! match. `tests::with_target_sets_matching_data_layout_not_the_host_one`
//! is the guard.

use inkwell::module::Module;
use inkwell::targets::TargetMachine;

use crate::TargetSpec;

/// Install `target`'s triple and data layout on `module`, defaulting to
/// the host when the caller resolved no target (a native build, and every
/// caller that never asked for one).
pub(super) fn pin(module: &Module<'_>, target: &Option<TargetSpec>) {
    let triple = match target {
        Some(spec) => spec.triple().to_string(),
        None => TargetMachine::get_default_triple()
            .as_str()
            .to_string_lossy()
            .into_owned(),
    };
    // A cross triple needs its backend registered before LLVM can resolve
    // a layout for it; `Target::initialize_native` covers the host only.
    crate::ensure_targets_for_triple(&triple);
    crate::pin_module_layout(module, &triple);
}
