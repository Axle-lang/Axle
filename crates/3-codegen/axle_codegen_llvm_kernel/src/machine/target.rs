//! Target-machine construction — the raw LLVM `TargetMachine` plumbing every
//! emit / pass / layout-scrape site repeats.
//!
//! A back end builds a machine at several points: running the optimisation
//! pipeline, emitting an object or assembly file, and scraping a triple's
//! canonical data layout. Each needs the same `from_triple` →
//! `create_target_machine` dance parameterised by a relocation model.
//! Centralising it here keeps the relocation default in one place and hands the
//! back end one fallible constructor instead of hand-rolled copies.
//!
//! Registering a backend is `host`'s job. LLVM resolves nothing about a triple
//! whose target was never initialised, and the failure reads as "unknown
//! triple" several frames away — so `host::ensure_backends_for` is what every
//! door below calls first, and a back end never has to remember to.
//!
//! Pure LLVM mechanism — references no Axle domain type (R-09), so it stays
//! reusable and testable apart from Axle's semantics.

use inkwell::targets::{CodeModel, RelocMode, Target, TargetMachine as LlvmMachine, TargetTriple};
use inkwell::OptimizationLevel;

use axle_common::target::Arch;
pub use axle_common::target::Reloc;

use super::host::{self, ensure_backends_for};
use super::target_cpu::CpuNameFault;

/// The LLVM spelling of a relocation model. Private to this crate: a caller
/// outside states one of [`Reloc`]'s two intentions and never a third.
pub(crate) fn reloc_mode(reloc: Reloc) -> RelocMode {
    match reloc {
        Reloc::Pic => RelocMode::PIC,
        Reloc::Static => RelocMode::Static,
    }
}

/// How hard the machine's own pipeline works.
///
/// A back end's `-O` flag is its own vocabulary — `Os` and `Oz` are choices
/// about size that LLVM's machine does not name — so the mapping onto these
/// four stays with the caller, and what crosses is only what LLVM has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptLevel {
    /// No optimisation.
    None,
    /// `-O1`.
    Less,
    /// `-O2`.
    Default,
    /// `-O3`.
    Aggressive,
}

impl OptLevel {
    fn llvm(self) -> OptimizationLevel {
        match self {
            OptLevel::None => OptimizationLevel::None,
            OptLevel::Less => OptimizationLevel::Less,
            OptLevel::Default => OptimizationLevel::Default,
            OptLevel::Aggressive => OptimizationLevel::Aggressive,
        }
    }
}

/// Default relocation model: position-independent code.
pub const DEFAULT_RELOC: Reloc = Reloc::Pic;

/// The code model every machine is built with: `Small` — the standard model
/// for the address ranges these binaries occupy.
///
/// Not a parameter, because no caller has ever passed anything else: one that
/// did would be asking for a memory layout the link line knows nothing about.
const CODE_MODEL: CodeModel = CodeModel::Small;

/// The CPU the user-facing generic request names: LLVM's own `generic`
/// model, spelled so the processor table accepts it and an object stays
/// reproducible whatever the host is.
pub const GENERIC_CPU: &str = "generic";

/// No processor named at all: LLVM takes the baseline of the triple's
/// architecture. Distinct from [`GENERIC_CPU`] in how it is *asked*: it skips
/// the processor table, so it is the key of the machines that run
/// target-independent passes and have no CPU of their own to validate.
pub const UNNAMED_CPU: &str = "";

/// The feature string that enables nothing beyond the CPU's own set.
pub const NO_FEATURES: &str = "";

/// Why [`build_machine`] could not produce a machine. Carries enough detail for
/// the caller to map each case onto its own typed diagnostic without the kernel
/// knowing the back end's error type.
#[derive(Debug)]
pub enum TargetMachineError {
    /// `Target::from_triple` failed — the linked LLVM build does not know this
    /// triple (its target was never initialised, or is unsupported). Carries
    /// LLVM's message.
    UnknownTriple(String),
    /// `create_target_machine` returned `None`: the triple resolved but the CPU
    /// / feature combination is unavailable in this LLVM build.
    MachineUnavailable,
    /// The CPU name is no processor of the architecture (empty, malformed, a
    /// CPU feature, unknown, or without a 64-bit mode): LLVM would abort the
    /// process on it, so it is refused before LLVM sees it.
    InvalidCpuName {
        /// The name as the user typed it.
        name: String,
        /// Why it names no processor.
        fault: CpuNameFault,
    },
}

/// A target machine, and what it can be asked to do.
///
/// Held by the back end across a compilation — the pass pipeline and the object
/// emit both take one — so it is a type rather than something rebuilt at each
/// site. It is `!Send`, `!Sync` and `!Clone` in LLVM, which is why
/// [`MachineCache`] hands out [`Rc`]s of one construction.
pub struct Machine {
    llvm: LlvmMachine,
}

impl Machine {
    /// The machine behind the handle, for the kernel's own emission.
    pub(crate) fn llvm(&self) -> &LlvmMachine {
        &self.llvm
    }

    /// The data layout this machine imposes, in LLVM's own spelling.
    #[must_use]
    pub fn data_layout(&self) -> String {
        self.llvm
            .get_target_data()
            .get_data_layout()
            .as_str()
            .to_string_lossy()
            .into_owned()
    }
}

/// Build a machine for `triple`, tuned for `cpu` with `features` enabled,
/// driving its pipeline at `opt` under the `reloc` model.
///
/// The backend for `triple` is registered first, so an uninitialised target is
/// not a failure a caller has to pre-empt.
///
/// # Errors
/// [`TargetMachineError::UnknownTriple`] when the triple cannot be resolved;
/// [`TargetMachineError::MachineUnavailable`] when a machine cannot be created
/// for it; [`TargetMachineError::InvalidCpuName`] when `cpu` cannot be a
/// processor.
pub fn build_machine(
    triple: &str,
    cpu: &str,
    features: &str,
    opt: OptLevel,
    reloc: Reloc,
) -> Result<Machine, TargetMachineError> {
    refuse_unusable_cpu(triple, cpu)?;
    ensure_backends_for(triple);
    let triple = TargetTriple::create(triple);
    let target = Target::from_triple(&triple)
        .map_err(|e| TargetMachineError::UnknownTriple(e.to_string()))?;
    target
        .create_target_machine(
            &triple,
            cpu,
            features,
            opt.llvm(),
            reloc_mode(reloc),
            CODE_MODEL,
        )
        .map(|llvm| Machine { llvm })
        .ok_or(TargetMachineError::MachineUnavailable)
}

/// Refuse a `cpu` LLVM would end the process on for `triple`.
///
/// An empty name is the generic request and is always taken. A triple outside
/// the architectures the processor tables hold is asked for the spelling only.
/// The host's own CPU on the host's own architecture is taken whatever the table
/// holds: LLVM named it, so it exists, and a table older than the LLVM at
/// hand must not refuse the machine the compiler runs on.
fn refuse_unusable_cpu(triple: &str, cpu: &str) -> Result<(), TargetMachineError> {
    refuse_unusable_cpu_on_host(triple, cpu, &HostIdentity::current())
}

/// The architecture and CPU name of the machine the compiler runs on.
///
/// The architecture rather than the triple: the host's CPU name is a processor
/// of that architecture whatever operating system the build targets, and a
/// triple spelled differently for the same host must not lose the admission.
struct HostIdentity {
    arch: Option<Arch>,
    cpu: String,
}

impl HostIdentity {
    fn current() -> Self {
        Self {
            arch: Arch::from_triple(host::host_triple()),
            cpu: host::host_cpu().0,
        }
    }

    /// Whether `cpu` on `triple` is this host asking for its own processor.
    fn is(&self, triple: &str, cpu: &str) -> bool {
        self.arch.is_some() && self.arch == Arch::from_triple(triple) && cpu == self.cpu
    }
}

/// [`refuse_unusable_cpu`] against an explicit host, so the admission of the
/// host's own name is testable on any machine.
fn refuse_unusable_cpu_on_host(
    triple: &str,
    cpu: &str,
    running_on: &HostIdentity,
) -> Result<(), TargetMachineError> {
    let fault = match (cpu.is_empty(), Arch::from_triple(triple)) {
        (true, _) => None,
        (false, Some(arch)) => CpuNameFault::as_processor_of(cpu, arch),
        (false, None) => CpuNameFault::in_spelling(cpu),
    };

    let fault = match fault {
        Some(CpuNameFault::UnknownProcessor { .. }) if running_on.is(triple, cpu) => None,
        other => other,
    };

    match fault {
        None => Ok(()),
        Some(fault) => Err(TargetMachineError::InvalidCpuName {
            name: cpu.to_string(),
            fault,
        }),
    }
}

/// The inputs that select a distinct machine — **every** argument
/// [`build_machine`] takes, so two configurations that differ in any of them
/// are two keys.
///
/// `cpu` and `features` are part of the identity, not incidental: a machine
/// built for `-C target-cpu=skylake` emits instructions and reports a subtarget
/// a `generic` build must never inherit. Leaving them out of the key hands the
/// second caller the first caller's machine — a silent override of the options
/// the caller asked for, visible only as the wrong instructions in the object
/// file.
///
/// Named fields rather than a tuple because three of them are `String`:
/// positionally, `(triple, cpu, features)` invites exactly the inversion this
/// type exists to prevent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineKey {
    /// The target triple.
    pub triple: String,
    /// The CPU to tune for (`""` = generic).
    pub cpu: String,
    /// The LLVM feature string (`""` = the CPU's defaults).
    pub features: String,
    /// The optimisation level the machine drives its pipeline at.
    pub opt: OptLevel,
    /// The relocation model (see [`DEFAULT_RELOC`]).
    pub reloc: Reloc,
}

/// Build the machine a [`MachineKey`] describes — the constructor a
/// [`MachineCache`] consumer passes to
/// [`get_or_try_build`](MachineCache::get_or_try_build).
///
/// Reading *every* parameter off the key is the point: a closure that captured
/// `cpu` / `features` from its environment instead could build a machine the
/// key does not describe, and the cache would then serve it to a later,
/// differently-tuned caller. Going through here makes that inexpressible.
///
/// # Errors
/// As [`build_machine`].
pub fn build_machine_for_key(key: &MachineKey) -> Result<Machine, TargetMachineError> {
    build_machine(&key.triple, &key.cpu, &key.features, key.opt, key.reloc)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST_TRIPLE: &str = "x86_64-unknown-linux-gnu";
    const OTHER_TRIPLE: &str = "aarch64-unknown-linux-gnu";
    const HOST_ONLY_CPU: &str = "futurelake";

    fn host_with_unlisted_cpu() -> HostIdentity {
        HostIdentity {
            arch: Arch::from_triple(HOST_TRIPLE),
            cpu: HOST_ONLY_CPU.to_string(),
        }
    }

    /// The host's own CPU name is admitted though the processor table lacks it;
    /// without the admission the native path refuses the machine it runs on.
    #[test]
    fn test_refuse_unusable_cpu_admits_the_hosts_own_unlisted_name() {
        let admitted =
            refuse_unusable_cpu_on_host(HOST_TRIPLE, HOST_ONLY_CPU, &host_with_unlisted_cpu());
        assert!(admitted.is_ok(), "{admitted:?}");
    }

    /// The admission is the host's own and nobody else's: another user-given
    /// unknown name, and the host's name on another triple, stay refused.
    #[test]
    fn test_refuse_unusable_cpu_keeps_refusing_an_unlisted_name_that_is_not_the_hosts() {
        let host = host_with_unlisted_cpu();
        for (triple, cpu) in [
            (HOST_TRIPLE, "no-such-processor-at-all"),
            (OTHER_TRIPLE, HOST_ONLY_CPU),
        ] {
            let refused = refuse_unusable_cpu_on_host(triple, cpu, &host);
            assert!(
                matches!(refused, Err(TargetMachineError::InvalidCpuName { .. })),
                "{triple} {cpu}: {refused:?}"
            );
        }
    }

    /// Each level the back end can ask for drives LLVM's pipeline at the level of the
    /// same name; a swapped arm builds a machine at another level with no error.
    #[test]
    fn test_opt_level_maps_each_variant_to_the_llvm_level_of_its_name() {
        assert!(matches!(OptLevel::None.llvm(), OptimizationLevel::None));
        assert!(matches!(OptLevel::Less.llvm(), OptimizationLevel::Less));
        assert!(matches!(
            OptLevel::Default.llvm(),
            OptimizationLevel::Default
        ));
        assert!(matches!(
            OptLevel::Aggressive.llvm(),
            OptimizationLevel::Aggressive
        ));
    }
}
