//! [`LoweringOptions`] — the caller's [`AnalyzeOptions`] request, carried on
//! [`LowerCtx`](super::LowerCtx) for the whole AST→HIR run.
//!
//! Pipeline role: written once by [`LoweringOptions::from_analyze`] when the
//! context is built, read everywhere afterwards. Nothing in lowering writes a
//! knob back, so every reader in the phase sees the caller's request unchanged
//! — CONV-027's write-once discipline applied to configuration rather than to
//! an id table.
//!
//! Entry invariant: the struct arrives whole or not at all, and that is what
//! the grouping buys. Copied onto the context a field at a time — once per
//! entry point, single-crate and workspace — a knob added to
//! [`AnalyzeOptions`] with no matching copy line is silently the default on one
//! of the two paths, a configuration the caller never asked for with nothing
//! red.
//!
//! A knob added to this struct is a compile error until
//! [`LoweringOptions::from_analyze`] answers for it.

use axle_common::target::TargetFacts;
use axle_common::SimdCapabilities;

use crate::hir_builder::annotation::Vocabulary;
use crate::hir_builder::AnalyzeOptions;
use crate::Transform;

/// Whether the trivial-function inliner, and every other rewrite that reshapes
/// HIR for codegen's benefit, runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrivialInlining {
    /// Compilation: calls are replaced by their substituted bodies.
    Enabled,
    /// Editor analysis: `Call` shapes survive for hover and signature help.
    Disabled,
}

impl TrivialInlining {
    /// Whether the inliner runs.
    pub fn is_enabled(self) -> bool {
        self == Self::Enabled
    }
}

/// What becomes of a body the program's entry point cannot reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnreachedBodies {
    /// Every body is analysed and emitted. The default, and what an inspection
    /// wants: `--emit=llvm` shows a function whether or not `main` calls it.
    #[default]
    Kept,
    /// The bodies no run can reach are dropped, so a build is paid for the
    /// program and not its dependencies. What a binary wants: it would not
    /// contain them anyway.
    ///
    /// The crate being built is judged whole: its unreached bodies go after
    /// the checks. A dependency's go before them, so a dependency is judged
    /// whole only by a build of its own.
    Dropped,
    /// Every unreached body goes before the checks, the built crate's too.
    ///
    /// A guard's setting, not a build's: over a program of one crate it
    /// holds the claim the dependency pruning rests on, that no step after
    /// the pruning calls a body it dropped.
    DroppedBeforeChecks,
}

/// Whether the optional passes, transforms and analyses alike, run at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionalPasses {
    /// Every optional pass the pipeline config selects.
    Enabled,
    /// The `-O0` floor: only the work the program's correctness depends on.
    Floor,
}

impl OptionalPasses {
    /// The level a caller holding a yes/no answer from the optimisation level
    /// asks for.
    pub fn from_transforms_enabled(enabled: bool) -> Self {
        if enabled {
            Self::Enabled
        } else {
            Self::Floor
        }
    }

    /// Whether the optional passes run.
    pub fn are_enabled(self) -> bool {
        self == Self::Enabled
    }
}

/// Whether a program without a top-level `main` is an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPoint {
    /// A binary: a missing `main` surfaces as a diagnostic, not a link failure.
    Required,
    /// A fragment or an in-progress edit, which naturally lacks `main`.
    Optional,
}

impl EntryPoint {
    /// Whether a missing `main` is reported.
    pub fn is_required(self) -> bool {
        self == Self::Required
    }
}

/// The configuration half of [`LowerCtx`](super::LowerCtx): what the caller
/// asked this run to do, as opposed to what the run has built so far.
#[derive(Clone)]
pub(crate) struct LoweringOptions {
    /// True when the current compilation target is a stdlib `.axle` file.
    /// Stdlib sources may reference `__`-prefixed identifiers and declare free
    /// functions with prelude names; user code may not. It also names the
    /// annotation vocabulary the source is held to ([`Self::annotations`]).
    pub is_stdlib_module: bool,

    /// The module path this source declares its types under (`"std/net"`), or
    /// `None` when the compilation carries no module identity.
    ///
    /// Stamped onto every type declared here
    /// ([`HirProgram::type_modules`](axle_hir::HirProgram::type_modules)), so a
    /// name minted into LLVM metadata still names one type after the stdlib's
    /// per-module blobs are merged.
    ///
    /// Only the stdlib build sets it: a user program is one compilation, where
    /// a bare name cannot collide.
    pub module_path: Option<String>,

    /// Whether the trivial-function HIR-level inliner runs after lowering; the
    /// editor path disables it so `Call` shapes survive for hover and
    /// signature help.
    pub trivial_inlining: TrivialInlining,

    /// Transforms to run without — see
    /// [`AnalyzeOptions::disabled_transforms`]. Owned, because the context
    /// outlives the caller's slice.
    pub disabled_transforms: Vec<Transform>,

    /// Whether the optional HIR transforms run at all — see
    /// [`AnalyzeOptions::optional_passes`].
    pub optional_passes: OptionalPasses,

    /// See [`AnalyzeOptions::unreached_bodies`].
    pub unreached_bodies: UnreachedBodies,

    /// Whether the post-pipeline `main_present` checker reports a program
    /// lacking an entry point; the editor path makes it optional so mid-edit
    /// sources do not flood diagnostics.
    pub entry_point: EntryPoint,

    /// SIMD capabilities of the code being emitted — the target's, resolved by
    /// the driver from the same CPU and feature pair the functions are stamped
    /// with, never the machine running the compiler. Sema's
    /// `@vectorize(width: N)` validation reads this to reject requests that
    /// target can't satisfy (E0292).
    ///
    /// `None` means a build with no target flag — the SSE2 / NEON baseline,
    /// [`SimdCapabilities::baseline`].
    pub simd_capabilities: Option<SimdCapabilities>,

    /// What this build is compiling for.
    ///
    /// Read by `target::os` / `target::arch`, which lower to a constant of it.
    /// The same value `@target(…)` filtered the declarations with — one
    /// fallback, applied in `build_facts`, because an annotation that kept one
    /// body and a constant that named another target would be a program with no
    /// reading at all.
    pub target_facts: TargetFacts,
}

impl LoweringOptions {
    /// Copy the caller's request onto the shape lowering reads.
    ///
    /// The single point where [`AnalyzeOptions`] crosses into the context, so
    /// the single-crate and workspace entry points cannot answer a knob
    /// differently.
    ///
    /// `stdlib_meta` is deliberately not among the fields: it is a table, not a
    /// knob, and it reaches the context through
    /// [`LowerCtx::with_stdlib_metadata`](super::LowerCtx::with_stdlib_metadata).
    pub(crate) fn from_analyze(opts: &AnalyzeOptions<'_>) -> Self {
        Self {
            is_stdlib_module: opts.is_stdlib_module,
            module_path: opts.module_path.map(str::to_string),
            trivial_inlining: opts.trivial_inlining,
            disabled_transforms: opts.disabled_transforms.to_vec(),
            optional_passes: opts.optional_passes,
            unreached_bodies: opts.unreached_bodies,
            entry_point: opts.entry_point,
            simd_capabilities: opts.simd_capabilities,
            target_facts: opts.target_facts(),
        }
    }

    /// The annotations this run's source may write: the stdlib's vocabulary
    /// for a stdlib module, a program's otherwise.
    ///
    /// The one place the choice is made, for the check, every lowering, the
    /// stdlib prediscovery and the editor alike. Derived rather than stored, so
    /// it follows [`Self::is_stdlib_module`] even when set after construction.
    pub(crate) fn annotations(&self) -> Vocabulary {
        if self.is_stdlib_module {
            Vocabulary::stdlib()
        } else {
            Vocabulary::program()
        }
    }
}

impl LoweringOptions {
    /// `true` when the HIR is bound for codegen, `false` on the editor path.
    ///
    /// The editor preset is the one caller that disables trivial inlining and
    /// never emits code, and it wants source-shaped HIR: `Call` nodes for
    /// signature help, no coroutine frames.
    ///
    /// The passes that reshape a program only for codegen's benefit — inlining,
    /// async lowering — key on this answer rather than on the optimisation knob
    /// that happens to carry it.
    pub(crate) fn emits_code(&self) -> bool {
        self.trivial_inlining.is_enabled()
    }
}

impl Default for LoweringOptions {
    /// The answer for a caller that asked nothing: a user program, compiled
    /// for the host, with every optional pass on and an entry point required.
    fn default() -> Self {
        Self {
            is_stdlib_module: false,
            module_path: None,
            trivial_inlining: TrivialInlining::Enabled,
            disabled_transforms: Vec::new(),
            optional_passes: OptionalPasses::Enabled,
            unreached_bodies: UnreachedBodies::Kept,
            entry_point: EntryPoint::Required,
            simd_capabilities: None,
            target_facts: TargetFacts::host(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vocabulary follows the one option that says whose source this is —
    /// including when that option is set after the options are built.
    #[test]
    fn test_annotations_follow_is_stdlib_module() {
        let mut options = LoweringOptions::from_analyze(&AnalyzeOptions::for_user());
        assert!(!options.annotations().known_list().contains("@wait"));
        options.is_stdlib_module = true;
        assert!(options.annotations().known_list().contains("@wait"));
        let stdlib = LoweringOptions::from_analyze(&AnalyzeOptions::for_stdlib());
        assert!(stdlib.annotations().known_list().contains("@wait"));
    }
}
