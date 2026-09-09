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

use std::rc::Rc;

use inkwell::targets::{CodeModel, RelocMode, Target, TargetMachine, TargetTriple};
use inkwell::OptimizationLevel;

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
    pub(crate) fn to_llvm(self) -> RelocMode {
        match self {
            Reloc::Pic => RelocMode::PIC,
            Reloc::Static => RelocMode::Static,
        }
    }
}

/// Default relocation model: position-independent code.
pub const DEFAULT_RELOC: Reloc = Reloc::Pic;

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
    reloc: Reloc,
    code_model: CodeModel,
) -> Result<TargetMachine, TargetMachineError> {
    let target = Target::from_triple(triple)
        .map_err(|e| TargetMachineError::UnknownTriple(e.to_string()))?;
    target
        .create_target_machine(triple, cpu, features, opt, reloc.to_llvm(), code_model)
        .ok_or(TargetMachineError::MachineUnavailable)
}

/// The inputs that select a distinct `TargetMachine` — **every** argument
/// [`build_machine`] takes, so two configurations that differ in any of
/// them are two keys.
///
/// `cpu` and `features` are part of the identity, not incidental: a machine
/// built for `-C target-cpu=skylake` emits instructions and reports a
/// subtarget a `generic` build must never inherit. Leaving them out of the
/// key hands the second caller the first caller's machine — a silent
/// override of the options the caller asked for, visible only as the wrong
/// instructions in the object file.
///
/// Named fields rather than a tuple because three of the six components are
/// `String`: positionally, `(triple, cpu, features)` invites exactly the
/// inversion this type exists to prevent. Every component is an inkwell type
/// or a plain `String` (R-09: the kernel names no Axle domain type), so the
/// memo below stays reusable, testable mechanism.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineKey {
    /// The target triple, in the spelling `TargetTriple::create` accepts.
    pub triple: String,
    /// The CPU to tune for (`""` = generic).
    pub cpu: String,
    /// The LLVM feature string (`""` = the CPU's defaults).
    pub features: String,
    /// The optimisation level the machine drives its pipeline at.
    pub opt: OptimizationLevel,
    /// The relocation model (see [`DEFAULT_RELOC`]).
    pub reloc: Reloc,
    /// The code model (see [`DEFAULT_CODE_MODEL`]).
    pub code_model: CodeModel,
}

/// Build the `TargetMachine` a [`MachineKey`] describes — the constructor a
/// [`MachineCache`] consumer passes to
/// [`get_or_try_build`](MachineCache::get_or_try_build).
///
/// Reading *every* parameter off the key is the point: a closure that
/// captured `cpu` / `features` from its environment instead could build a
/// machine the key does not describe, and the cache would then serve it to a
/// later, differently-tuned caller. Going through here makes that
/// inexpressible.
///
/// The caller still initialises the LLVM target for `key.triple` first (see
/// [`build_machine`]).
///
/// # Errors
/// As [`build_machine`].
pub fn build_machine_for_key(key: &MachineKey) -> Result<TargetMachine, TargetMachineError> {
    let triple = TargetTriple::create(&key.triple);
    build_machine(
        &triple,
        &key.cpu,
        &key.features,
        key.opt,
        key.reloc,
        key.code_model,
    )
}

/// A per-owner memo of the `TargetMachine`s already built, keyed by
/// [`MachineKey`]. Constructing a machine re-scrapes LLVM's subtarget
/// info (not free), so an owner driving many same-config compiles (a
/// test harness, a long-running LSP) amortises the scrape here.
///
/// A linear-scan `Vec`, not a `HashMap`: none of `OptimizationLevel` /
/// `RelocMode` / `CodeModel` derives `Hash`, and the u32-keyed
/// [`DenseMap`](crate::dense_map::DenseMap) needs a `Copy` u32 id — which
/// a `String`-bearing key is not — while an owner's distinct-config count
/// stays tiny (a handful of [`MachineKey`]s ever flow through one cache).
/// Holds `Rc`, not the bare machine: the
/// LLVM handle is `!Clone`, so sharing one construction hands out
/// reference-counted clones, never the machine itself — and `Rc` keeps
/// the cache `!Send`, matching `TargetMachine`'s own thread-affinity.
#[derive(Default)]
pub struct MachineCache {
    entries: Vec<(MachineKey, Rc<TargetMachine>)>,
}

impl MachineCache {
    /// An empty cache. `const` so an owner can hold it directly in a
    /// `thread_local! { … const { … } }` with no lazy initialiser.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Return the cached machine for `key`, or build it with `build`,
    /// store the `Rc`, and hand back a clone. A later call with an equal
    /// `key` returns the very allocation the first built, so `build` runs
    /// at most once per distinct key.
    ///
    /// `build` receives the key and must derive the machine from it alone
    /// ([`build_machine_for_key`] is that constructor): a machine built from
    /// anything the key does not carry would be served to every later caller
    /// whose key happens to match.
    ///
    /// # Errors
    /// Propagates whatever `build` returns on a first miss; a cache hit
    /// never re-invokes `build`, so it never errors.
    pub fn get_or_try_build(
        &mut self,
        key: MachineKey,
        build: impl FnOnce(&MachineKey) -> Result<TargetMachine, TargetMachineError>,
    ) -> Result<Rc<TargetMachine>, TargetMachineError> {
        if let Some((_, machine)) = self.entries.iter().find(|(k, _)| k == &key) {
            return Ok(Rc::clone(machine));
        }
        let machine = Rc::new(build(&key)?);
        self.entries.push((key, Rc::clone(&machine)));
        Ok(machine)
    }
}
