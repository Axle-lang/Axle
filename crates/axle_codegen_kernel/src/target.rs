//! Target-machine construction — the raw inkwell `TargetMachine`
//! plumbing every emit / pass / layout-scrape site repeats.
//!
//! A back-end builds a `TargetMachine` at several points: running the
//! optimisation pipeline, emitting an object / assembly file, and
//! scraping a triple's canonical data layout. Each needs the same
//! `Target::from_triple` → `create_target_machine` dance parameterised
//! by a relocation model and a code model. Centralising it here keeps
//! the relocation / code-model defaults in one place (SSOT) and hands
//! the back-end one fallible constructor instead of hand-rolled copies
//! at each site.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09), so it
//! stays reusable and testable apart from Axle's semantics.

use inkwell::targets::{CodeModel, RelocMode, Target, TargetMachine, TargetTriple};
use inkwell::OptimizationLevel;

/// Default relocation model: position-independent code. Required for
/// PIE executables and shared objects, and the portable default on
/// every platform the back-end targets. A fully static release build
/// overrides it with [`RelocMode::Static`].
pub const DEFAULT_RELOC: RelocMode = RelocMode::PIC;

/// Default code model: `Small` — the standard model for the address
/// ranges Axle binaries occupy. Shared by every machine constructor so
/// the choice lives in exactly one place.
pub const DEFAULT_CODE_MODEL: CodeModel = CodeModel::Small;

/// Why [`build_machine`] could not produce a `TargetMachine`. Carries
/// enough detail for the caller to map each case onto its own typed
/// diagnostic without the kernel knowing the back-end's error type.
#[derive(Debug)]
pub enum TargetMachineError {
    /// `Target::from_triple` failed — the linked LLVM build does not
    /// know this triple (its target was never initialised, or is
    /// unsupported). Carries LLVM's message.
    UnknownTriple(String),
    /// `create_target_machine` returned `None`: the triple resolved but
    /// the CPU / feature / model combination is unavailable in this
    /// LLVM build.
    MachineUnavailable,
}

/// Build a `TargetMachine` for `triple` with the given CPU string,
/// feature string, optimisation level, relocation model, and code
/// model. The single place the back-end constructs a machine.
///
/// The caller initialises the LLVM target for `triple` first (e.g.
/// `Target::initialize_native`, or the all-targets init for a
/// cross-compile); an uninitialised target surfaces as
/// [`TargetMachineError::UnknownTriple`].
///
/// # Errors
/// [`TargetMachineError::UnknownTriple`] when the triple cannot be
/// resolved; [`TargetMachineError::MachineUnavailable`] when a machine
/// cannot be created for it.
pub fn build_machine(
    triple: &TargetTriple,
    cpu: &str,
    features: &str,
    opt: OptimizationLevel,
    reloc: RelocMode,
    code_model: CodeModel,
) -> Result<TargetMachine, TargetMachineError> {
    let target = Target::from_triple(triple)
        .map_err(|e| TargetMachineError::UnknownTriple(e.to_string()))?;
    target
        .create_target_machine(triple, cpu, features, opt, reloc, code_model)
        .ok_or(TargetMachineError::MachineUnavailable)
}
