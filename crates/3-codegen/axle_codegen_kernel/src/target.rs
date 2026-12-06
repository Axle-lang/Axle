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
//! Registering a backend belongs here for the same reason. LLVM resolves
//! nothing about a triple whose target was never initialised, and the failure
//! reads as "unknown triple" several frames away — so [`ensure_backends_for`]
//! is what every door below calls first, and a back end never has to remember
//! to.
//!
//! Pure LLVM mechanism — references no Axle domain type (R-09), so it stays
//! reusable and testable apart from Axle's semantics.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Mutex, Once, OnceLock};

use inkwell::targets::{
    CodeModel, InitializationConfig, RelocMode, Target, TargetData, TargetMachine as LlvmMachine,
    TargetTriple,
};
use inkwell::OptimizationLevel;

use axle_common::target::Arch;
use axle_common::IntBits;

use crate::builder::Types;
use crate::ir_module::Module;
use crate::widths::SignFill;

/// The relocation models a back end may ask for.
///
/// LLVM names four; this names the two that have a linker half. The omitted
/// pair is the reason the type exists: a link line asks only *is this static*
/// and treats every other answer as position-independent, so `Default` or
/// `DynamicNoPic` would put PIC flags on a link over code that is not, and
/// nothing between LLVM and the linker would report it. Two variants make that
/// unwritable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reloc {
    /// Position-independent code — required by a PIE executable and a shared
    /// object, and the portable answer on every platform the back end targets.
    Pic,
    /// Position-dependent, for a fully static build.
    Static,
}

impl Reloc {
    /// The LLVM spelling. Crate-private: the point of the type is that a
    /// caller outside states one of two intentions and never a fourth.
    pub(crate) fn llvm(self) -> RelocMode {
        match self {
            Reloc::Pic => RelocMode::PIC,
            Reloc::Static => RelocMode::Static,
        }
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

/// The CPU string that means "assume nothing beyond the baseline".
const GENERIC_CPU: &str = "generic";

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
/// for it.
pub fn build_machine(
    triple: &str,
    cpu: &str,
    features: &str,
    opt: OptLevel,
    reloc: Reloc,
) -> Result<Machine, TargetMachineError> {
    ensure_backends_for(triple);
    let triple = TargetTriple::create(triple);
    let target = Target::from_triple(&triple)
        .map_err(|e| TargetMachineError::UnknownTriple(e.to_string()))?;
    target
        .create_target_machine(&triple, cpu, features, opt.llvm(), reloc.llvm(), CODE_MODEL)
        .map(|llvm| Machine { llvm })
        .ok_or(TargetMachineError::MachineUnavailable)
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

/// A per-owner memo of the machines already built, keyed by [`MachineKey`].
/// Constructing one re-scrapes LLVM's subtarget info (not free), so an owner
/// driving many same-config compiles (a test harness, a long-running LSP)
/// amortises the scrape here.
///
/// A linear-scan `Vec`, not a [`HashMap`]: the key carries `String`s, and an
/// owner's distinct-config count stays tiny — a handful ever flow through one
/// cache.
///
/// It holds [`Rc`]s because the LLVM handle is `!Clone`, so sharing one
/// construction hands out reference-counted clones and never the machine
/// itself — which also keeps the cache `!Send`, matching the machine's own
/// thread affinity.
#[derive(Default)]
pub struct MachineCache {
    entries: Vec<(MachineKey, Rc<Machine>)>,
}

impl MachineCache {
    /// An empty cache. `const` so an owner can hold it directly in a
    /// `thread_local! { … const { … } }` with no lazy initialiser.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Return the cached machine for `key`, or build it with `build`, store the
    /// [`Rc`], and hand back a clone. A later call with an equal `key` returns
    /// the very allocation the first built, so `build` runs at most once per
    /// distinct key.
    ///
    /// `build` receives the key and must derive the machine from it alone
    /// ([`build_machine_for_key`] is that constructor): a machine built from
    /// anything the key does not carry would be served to every later caller
    /// whose key happens to match.
    ///
    /// # Errors
    /// Propagates whatever `build` returns on a first miss; a cache hit never
    /// re-invokes `build`, so it never errors.
    pub fn get_or_try_build(
        &mut self,
        key: MachineKey,
        build: impl FnOnce(&MachineKey) -> Result<Machine, TargetMachineError>,
    ) -> Result<Rc<Machine>, TargetMachineError> {
        if let Some((_, machine)) = self.entries.iter().find(|(k, _)| k == &key) {
            return Ok(Rc::clone(machine));
        }
        let machine = Rc::new(build(&key)?);
        self.entries.push((key, Rc::clone(&machine)));
        Ok(machine)
    }
}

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
/// resolves the triple answers [`TargetMachineError::UnknownTriple`] with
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

/// Pin `module` to `triple`, giving it that target's data layout.
///
/// LLVM reads the ABI alignment of a load or store from the module's data
/// layout **at the moment the instruction is created**, not when the module is
/// printed. A layout installed later leaves every already-emitted instruction
/// carrying the alignments of whatever layout was in place when it was built —
/// which is how an x86 layout comes to sit under an AArch64 triple with the
/// instructions to match. So this runs on an empty module, before a single
/// instruction exists.
///
/// A module that already carries a layout keeps it while the triple is
/// unchanged: repeated pins over one compilation are a no-op rather than a
/// re-scrape. A pin to another triple installs that triple's layout, because a
/// kept layout would sit under a triple it was not made for.
///
/// A triple LLVM cannot resolve leaves the module on LLVM's default layout
/// rather than failing: every triple that reaches here was validated upstream,
/// so a miss means the linked LLVM lacks that backend — and the emit still
/// gates the output.
pub fn pin_to_triple(module: &Module<'_>, triple: &str) {
    let module = module.llvm();
    let same_target = module.get_triple().as_str().to_bytes() == triple.as_bytes();
    module.set_triple(&TargetTriple::create(triple));
    if same_target && !module.get_data_layout().as_str().to_bytes().is_empty() {
        return;
    }
    if let Some(layout) = layout_of(triple) {
        module.set_data_layout(&TargetData::create(&layout).get_data_layout());
    }
}

/// LLVM's names for the two module flags that record a position-independent
/// build, and the level clang emits under `-fPIC -fPIE`.
///
/// Fixed LLVM vocabulary rather than an Axle concept, and read by the backend
/// rather than by anything this crate emits — so they live beside the machine
/// whose relocation model they have to agree with.
const FLAG_PIC_LEVEL: &str = "PIC Level";
const FLAG_PIE_LEVEL: &str = "PIE Level";
const PIC_PIE_LEVEL: u64 = 2;

/// Record on `module` the relocation policy `reloc` names, so what the module
/// says and what the machine emitting it was built for cannot disagree.
///
/// Stamped **only** for [`Reloc::Pic`]: a static build is position-*dependent*,
/// and the flags would contradict the absolute relocations codegen emits —
/// which is how a linker comes to choose PIE for an object that is not.
///
/// Separate from [`pin_to_triple`] because it runs later: the triple and layout
/// are pinned on an empty module, before the first instruction exists, while
/// the relocation model is only known once the emission driver has read the
/// compiler's options. Idempotent, because a module flag is write-once and a
/// second write is what `verify()` rejects.
pub fn pin_reloc_flags<'ctx>(module: &Module<'ctx>, reloc: Reloc, types: Types<'ctx>) {
    if reloc != Reloc::Pic {
        return;
    }
    let level = types
        .int(IntBits::B32)
        .const_bits(PIC_PIE_LEVEL, SignFill::Zeroed);
    module.set_flag_once(FLAG_PIC_LEVEL, level);
    module.set_flag_once(FLAG_PIE_LEVEL, level);
}

/// `true` when `module` records a position-independent build.
#[must_use]
pub fn records_pic(module: &Module<'_>) -> bool {
    module.has_flag(FLAG_PIC_LEVEL)
}

/// The data layout `triple` imposes, cached process-wide.
///
/// Canonical per triple — CPU, features, optimisation level and relocation
/// model do not influence it — so the scrape uses a generic machine, and the
/// first miss (a machine construction) is paid once.
fn layout_of(triple: &str) -> Option<String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    // A poisoned lock is recovered rather than propagated: the map carries no
    // cross-key invariant, so a panic in another thread leaves it coherent, and
    // degrading to a permanent miss would rebuild a machine at every pin for
    // the rest of the process.
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.get(triple) {
            return cached.clone();
        }
    }
    let layout = build_machine(triple, GENERIC_CPU, "", OptLevel::None, DEFAULT_RELOC)
        .ok()
        .map(|m| m.data_layout());
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(triple.to_string(), layout.clone());
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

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
