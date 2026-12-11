//! [`LoweringOptions`] — the part of the caller's request lowering reads,
//! carried on [`LowerCtx`](super::LowerCtx) for the whole AST→HIR run.
//!
//! Pipeline role: written once by the entry point that builds the context,
//! read everywhere afterwards. Nothing in lowering writes a knob back, so
//! every reader in the phase sees the caller's request unchanged — CONV-027's
//! write-once discipline applied to configuration rather than to an id table.
//!
//! Entry invariant: the struct arrives whole. It is built as one literal, so a
//! knob added here is a compile error until the entry point answers for it,
//! on the single-crate and the workspace path alike.

use axle_common::target::TargetFacts;
use axle_common::SimdCapabilities;

use crate::hir_builder::annotation::Vocabulary;

/// The configuration half of [`LowerCtx`](super::LowerCtx): what the caller
/// asked this run to do, as opposed to what the run has built so far.
#[derive(Clone)]
pub struct LoweringOptions {
    /// True when the current compilation target is a stdlib `.axle` file.
    /// Stdlib sources may reference `__`-prefixed identifiers and declare free
    /// functions with prelude names; user code may not. It also names the
    /// annotation vocabulary the source is held to ([`Self::annotations`]).
    pub is_stdlib_module: bool,

    /// The module path this source declares its types under (`"std/net"`), or
    /// `None` when the compilation carries no module identity.
    ///
    /// Stamped onto every type declared here
    /// ([`HirProgram::type_modules`](axle_hir::program::HirProgram::type_modules)), so a
    /// name minted into LLVM metadata still names one type after the stdlib's
    /// per-module blobs are merged.
    ///
    /// Only the stdlib build sets it: a user program is one compilation, where
    /// a bare name cannot collide.
    pub module_path: Option<String>,

    /// SIMD capabilities of the code being emitted — the target's, resolved by
    /// the driver from the same CPU and feature pair the functions are stamped
    /// with, never the machine running the compiler. The `@vectorize(width: N)`
    /// validation reads this to reject requests that target can't satisfy
    /// (E0292).
    ///
    /// A build with no target flag is the SSE2 / NEON baseline,
    /// [`SimdCapabilities::baseline`], which is also the default.
    pub simd_capabilities: SimdCapabilities,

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

    /// Every annotation a source lowered under these options may write, with
    /// its one-line description, for an editor: the vocabulary of
    /// [`Self::annotations`], so the editor proposes what the check accepts.
    pub fn described_annotations(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.annotations().described()
    }
}

impl Default for LoweringOptions {
    /// The answer for a caller that asked nothing: a user program, compiled
    /// for the host.
    fn default() -> Self {
        Self {
            is_stdlib_module: false,
            module_path: None,
            simd_capabilities: SimdCapabilities::baseline(),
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
        let mut options = LoweringOptions::default();
        assert!(!options.annotations().known_list().contains("@wait"));
        options.is_stdlib_module = true;
        assert!(options.annotations().known_list().contains("@wait"));
    }
}
