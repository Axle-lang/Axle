//! The host the compiler runs on and the LLVM backends a triple needs.
//!
//! Entry: a triple or an architecture. Exit: the host's triple and CPU, the
//! portable baseline CPU of an architecture, and the one-time registration of
//! the backends a machine for a triple requires.
//!
//! Pure LLVM mechanism: it names no source-language type.

use std::sync::{Once, OnceLock};

use inkwell::targets::{InitializationConfig, Target, TargetMachine as LlvmMachine};

use axle_common::target::Arch;

/// The triple of the machine the compiler is running on.
#[must_use]
pub fn host_triple() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        LlvmMachine::get_default_triple()
            .as_str()
            .to_string_lossy()
            .into_owned()
    })
}

/// The host CPU's name and its LLVM feature string — what tunes a build for the
/// machine it is compiled on.
#[must_use]
pub fn host_cpu() -> (String, String) {
    (
        LlvmMachine::get_host_cpu_name().to_string(),
        LlvmMachine::get_host_cpu_features().to_string(),
    )
}

/// The portable CPU name for `arch`, and the tuning feature the name must be
/// corrected for.
///
/// Tuning for the host is not the default: a binary built for one machine's CPU
/// dies with `SIGILL` elsewhere. `x86-64-v2` is the floor a plain build targets;
/// `x86-64-v3` (AVX2, FMA) and the host stay explicit requests. AArch64 uses
/// the architecture's `generic` model.
///
/// `x86-64-v2` is a virtual CPU whose tuning model enables
/// `+fast-shld-rotate`, lowering every rotation to `shld`; withdrawing that bit
/// changes no guaranteed instruction, only the tuning.
#[must_use]
pub fn baseline_cpu(arch: Arch) -> (String, String) {
    match arch {
        Arch::X86_64 => (
            X86_64_BASELINE_CPU.to_string(),
            X86_64_BASELINE_FEATURES.to_string(),
        ),
        Arch::Aarch64 => (AARCH64_BASELINE_CPU.to_string(), String::new()),
    }
}

/// The CPU name a plain x86-64 build targets: SSE4.2 and POPCNT, no AVX.
pub(crate) const X86_64_BASELINE_CPU: &str = "x86-64-v2";

/// The CPU name a plain AArch64 build targets: the architecture's own model.
pub(crate) const AARCH64_BASELINE_CPU: &str = "generic";

/// The tuning bit `x86-64-v2` carries that its real hardware does not: LLVM's
/// virtual model turns a `rol` into `shld`.
pub const X86_64_BASELINE_FEATURES: &str = "-fast-shld-rotate";

/// Register whichever LLVM backends `triple` needs, once per process.
///
/// The host alone when the triple is the host's — a short-lived build cannot
/// amortise registering every backend LLVM was configured with — and the two a
/// cross triple can name otherwise.
///
/// A registration failure is deliberately not reported: the next step that
/// resolves the triple answers [`TargetMachineError::UnknownTriple`](super::target::TargetMachineError::UnknownTriple) with
/// LLVM's own message, which says more than a failure raised here and says it
/// where the caller can phrase it.
pub fn ensure_backends_for(triple: &str) {
    static HOST: Once = Once::new();
    static CROSS: Once = Once::new();
    if triple == host_triple() {
        HOST.call_once(|| {
            let _ = Target::initialize_native(&InitializationConfig::default());
        });
    } else {
        CROSS.call_once(|| {
            let config = InitializationConfig::default();
            Target::initialize_x86(&config);
            Target::initialize_aarch64(&config);
        });
    }
}
