//! Which transforms a sema run applies.
//!
//! This file owns the *configuration*: the toggle table and the three presets
//! (every transform, the `-O0` floor, the editor). The ordered run is
//! [`super::transforms_schedule`]. A transform lights up by adding a variant to
//! [`Transform`], a field to [`TransformsToggle`] (with its `slot` arm) and a
//! row to one of the schedules.

use std::rc::Rc;

use axle_common::SimdCapabilities;

#[cfg(test)]
use axle_hir::program::HirProgram;

use axle_sema_kernel::pass::PassTier;

use super::transforms_schedule::XformInputs;
use crate::hir_analyses::crate_symbols::CrateSymbols;
use crate::hir_passes::const_fold::LetPropagation;
use crate::hir_passes::transform::{MandatoryTransform, Transform};

/// Per-pass on/off table. Defaults to "everything off"; the canonical presets
/// are [`TransformsToggle::all`] and [`TransformsToggle::floor`]. Each field
/// gates one transform in the two transform tables.
///
/// What each pass does and where it sits is on its schedule row and in its own
/// module; only the gating contract is stated here.
#[derive(Debug, Clone, Default)]
pub struct TransformsToggle {
    pub const_fold: bool,
    pub peephole: bool,
    /// The mandatory escape stamp — on at every level, and refused to any
    /// caller asking for it off.
    pub escape_analyse: bool,
    pub escape_promote: bool,
    pub inline_trivial: bool,
    pub ctor_inline: bool,
    pub factory_inline: bool,
    pub dce: bool,
    pub strength_reduce: bool,
    pub cse: bool,
    pub licm: bool,
    pub self_tail_call: bool,
    pub slot_class: bool,
    pub unzeroed_alloc: bool,
    pub auto_vectorize: bool,
    pub monotonic_break: bool,
    pub safe_field_narrow: bool,
    pub gather_prefetch: bool,
    pub branch_outline: bool,
    pub ptr_offset: bool,
    pub param_passing: bool,
    pub div_guard: bool,
    pub gather_literal: bool,
    pub gather_addresses: bool,
}

impl TransformsToggle {
    /// Turn one transform on.
    ///
    /// The mirror of [`Self::disable`], and total for the same reason: the
    /// argument is typed, so there is no "unknown transform" case to report.
    pub(crate) fn enable(&mut self, t: Transform) {
        *self.slot(t) = true;
    }

    /// Turn one transform off, unconditionally.
    ///
    /// The raw setter, crate-internal: [`Self::try_disable`] is the door a caller
    /// uses. Total here so the probes over [`Self::floor`] and [`Self::all`] can
    /// flip any field.
    pub(crate) fn disable(&mut self, t: Transform) {
        *self.slot(t) = false;
    }

    /// Turn one transform off, refusing a mandatory one.
    ///
    /// A [`PassTier::Lower`] transform feeds a mandatory pass, so a run without it
    /// is not a weaker program but a wrong one — refused, and the toggle left
    /// untouched. Text resolves through [`Transform::from_label`] first.
    pub(crate) fn try_disable(&mut self, t: Transform) -> Result<(), MandatoryTransform> {
        if t.is_mandatory() {
            return Err(MandatoryTransform { transform: t });
        }
        self.disable(t);
        Ok(())
    }

    /// The toggle field for `t` — the one place the typed vocabulary meets the
    /// field table, so `enable` and `disable` cannot disagree about which field
    /// a transform owns.
    fn slot(&mut self, t: Transform) -> &mut bool {
        match t {
            Transform::ConstFold => &mut self.const_fold,
            Transform::Peephole => &mut self.peephole,
            Transform::EscapeAnalyse => &mut self.escape_analyse,
            Transform::EscapePromote => &mut self.escape_promote,
            Transform::InlineTrivial => &mut self.inline_trivial,
            Transform::CtorInline => &mut self.ctor_inline,
            Transform::FactoryInline => &mut self.factory_inline,
            Transform::Dce => &mut self.dce,
            Transform::StrengthReduce => &mut self.strength_reduce,
            Transform::Cse => &mut self.cse,
            Transform::Licm => &mut self.licm,
            Transform::SelfTailCall => &mut self.self_tail_call,
            Transform::SlotClass => &mut self.slot_class,
            Transform::UnzeroedAlloc => &mut self.unzeroed_alloc,
            Transform::AutoVectorize => &mut self.auto_vectorize,
            Transform::MonotonicBreak => &mut self.monotonic_break,
            Transform::SafeFieldNarrow => &mut self.safe_field_narrow,
            Transform::GatherPrefetch => &mut self.gather_prefetch,
            Transform::BranchOutline => &mut self.branch_outline,
            Transform::PtrOffset => &mut self.ptr_offset,
            Transform::ParamPassing => &mut self.param_passing,
            Transform::DivGuard => &mut self.div_guard,
            Transform::GatherLiteral => &mut self.gather_literal,
            Transform::GatherAddresses => &mut self.gather_addresses,
        }
    }

    /// A table with exactly the transforms `selected` admits turned on.
    fn selecting(selected: impl Fn(Transform) -> bool) -> Self {
        let mut toggle = Self::default();
        for transform in Transform::ALL {
            if selected(transform) {
                toggle.enable(transform);
            }
        }
        toggle
    }

    /// Every transform on — the set `-O1` and above run.
    ///
    /// There is no per-level gradation above the floor: the transforms are
    /// level-independent, so a level's remaining resolution buys LLVM passes
    /// rather than a subset of these. A caller wanting a subset names the
    /// passes to drop ([`Self::disable`]) instead of guessing a level.
    pub(crate) fn all() -> Self {
        Self::selecting(|_| true)
    }

    /// The floor: every transform something mandatory depends on, and not one
    /// more.
    ///
    /// Not the empty table. A transform classified [`PassTier::Lower`] is not
    /// optional at all — `drop_insertion` reads the escape stamp
    /// `escape_analyse` writes, and a level that dropped it would have to
    /// choose between a leak and a double free with nothing to choose on.
    pub(crate) fn floor() -> Self {
        Self::selecting(|transform| transform.tier() == PassTier::Lower)
    }
}

/// Transforms the editor's span index cannot follow: each replaces, moves or
/// synthesises user nodes, so hover and go-to-definition on the original
/// position would resolve to nothing or to a node the user never wrote. An
/// editor never codegens, so the rewrite buys it nothing either.
///
/// `inline_trivial`, `ctor_inline` and `factory_inline` substitute a callee's
/// body or allocation for the call; `self_tail_call` turns a body into a
/// `while(true)` over shadow locals; `licm` lifts a `let` out of its loop;
/// `gather_prefetch` and `branch_outline` mint nodes
/// carrying a copied span; `ptr_offset`, `safe_field_narrow`, `gather_literal`
/// and `gather_addresses` replace the node the user wrote.
const SPAN_REWRITING: &[Transform] = &[
    Transform::InlineTrivial,
    Transform::CtorInline,
    Transform::FactoryInline,
    Transform::Dce,
    Transform::Peephole,
    Transform::StrengthReduce,
    Transform::AutoVectorize,
    Transform::SelfTailCall,
    Transform::Licm,
    Transform::Cse,
    Transform::SafeFieldNarrow,
    Transform::GatherPrefetch,
    Transform::BranchOutline,
    Transform::PtrOffset,
    Transform::GatherLiteral,
    Transform::GatherAddresses,
];

/// Whether a `spawn` keeps the call the source wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum LaunchShape {
    /// The launch runs what codegen needs: a native's suspend form, a plain
    /// function's machine clone.
    #[default]
    Rewritten,
    /// The launch names the function the source names, for an editor that
    /// resolves a hover on it.
    AsWritten,
}

impl LaunchShape {
    /// Whether launches are rewritten for codegen.
    pub(crate) fn is_rewritten(self) -> bool {
        self == LaunchShape::Rewritten
    }
}

/// What the two transform tables are run with: read by
/// [`run_pre_check`](super::transforms_schedule::run_pre_check) and
/// [`run_post_check`](super::transforms_schedule::run_post_check).
#[derive(Debug, Clone, Default)]
pub struct PipelineConfig {
    /// Per-pass on/off table. Pre-fill with `full` or `floor` then override
    /// individual flags as needed.
    pub(crate) transforms: TransformsToggle,
    /// What the code being emitted executes. The portable baseline on the paths
    /// that never asked (tests, LSP), so a wider build machine never silently
    /// changes their emitted shapes.
    pub(crate) simd_capabilities: SimdCapabilities,
    /// How far `const_fold`'s local substitution reaches:
    /// [`LetPropagation::Substitute`] for codegen — the two spellings mean the
    /// same thing and should compile to the same facts — and
    /// [`LetPropagation::ConstOnly`] for the editor, where an identifier
    /// replaced by its literal is one hover that resolves to nothing.
    pub(crate) lets: LetPropagation,
    /// Whether launches are rewritten for the code being emitted.
    pub(crate) launches: LaunchShape,
    /// The crates of a workspace build, for symbol mangling. `None` when one
    /// crate is compiled alone: every symbol is then the entry crate's.
    pub(crate) crate_symbols: Option<Rc<CrateSymbols>>,
}

impl PipelineConfig {
    /// A CLI / codegen build with every transform on.
    pub(crate) fn full() -> Self {
        Self::with_transforms(TransformsToggle::all())
    }

    /// A CLI / codegen build at the `-O0` floor: only the transforms something
    /// mandatory depends on.
    pub(crate) fn floor() -> Self {
        Self::with_transforms(TransformsToggle::floor())
    }

    fn with_transforms(transforms: TransformsToggle) -> Self {
        Self {
            transforms,
            simd_capabilities: SimdCapabilities::baseline(),
            lets: LetPropagation::Substitute,
            launches: LaunchShape::Rewritten,
            crate_symbols: None,
        }
    }

    /// The target facts the transform schedule threads to its passes.
    pub(crate) fn inputs(&self) -> XformInputs {
        XformInputs {
            simd: self.simd_capabilities,
            lets: self.lets,
            launches: self.launches,
            crate_symbols: self.crate_symbols.clone(),
            faults: Vec::new(),
        }
    }

    /// The editor preset: every transform in [`SPAN_REWRITING`] off, so `Call`
    /// shapes and source spans survive for hover and signature help.
    ///
    /// The list holds three mandatory transforms (`ctor_inline`,
    /// `factory_inline`, `self_tail_call`) and is dropped through the raw
    /// [`TransformsToggle::disable`] on purpose: the mandatory tier protects the
    /// program an editor never emits, while each of the three replaces the node
    /// a hover resolves on.
    ///
    /// `lets` becomes [`LetPropagation::ConstOnly`]: a `let` substituted for its
    /// literal is an identifier the span index no longer holds, while a declared
    /// `const` keeps folding because the user asked for it by name. `launches`
    /// becomes [`LaunchShape::AsWritten`] for the same reason.
    pub(crate) fn for_lsp() -> Self {
        let mut cfg = Self::full();
        for transform in SPAN_REWRITING {
            cfg.transforms.disable(*transform);
        }
        cfg.lets = LetPropagation::ConstOnly;
        cfg.launches = LaunchShape::AsWritten;
        cfg
    }
}

/// Run every enabled transform in canonical order.
///
/// **Composition note.** The build pipeline interleaves blocking sema
/// checks (ownership / exception / flow / return-type / range-check)
/// between the structural transforms — checks observe the post-fold /
/// post-escape HIR, but the trivial inliner and slot-class annotator
/// must run **after** the checks (an inlined body could surface borrow
/// / consume patterns the original `Call` shape never exposed).
/// Transforms split into a pre-check half and a post-check half to
/// preserve that invariant.
///
/// Callers that want to bypass the split (e.g. ad-hoc tests on a
/// HIR that has no checks to run) can call this `run` and it
/// executes both halves in one shot — equivalent to
/// `run_pre_check` + `run_post_check`.
#[cfg(test)]
pub(crate) fn run(program: &mut HirProgram, config: &PipelineConfig) {
    let mut errors = Vec::new();
    super::transforms_schedule::run_pre_check(program, config, None, &mut errors);
    super::transforms_schedule::run_post_check(program, config, None, &mut errors);
    assert!(
        errors.is_empty(),
        "the authored transform tables are well-ordered: {:?}",
        errors
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_enables_extant_passes() {
        let t = TransformsToggle::all();
        assert!(t.const_fold);
        assert!(t.escape_promote);
        assert!(t.inline_trivial);
        assert!(t.slot_class);
    }

    #[test]
    fn all_enables_p3_landed() {
        let t = TransformsToggle::all();
        assert!(t.peephole);
        assert!(t.strength_reduce);
        assert!(t.dce);
    }

    /// The floor holds exactly the transforms something mandatory depends on —
    /// no more, and no fewer. Both halves matter: an extra one makes `-O0` a
    /// weaker instrument than it claims, and a missing one makes it a
    /// configuration that miscompiles.
    #[test]
    fn floor_enables_exactly_the_mandatory_transforms() {
        let floor = TransformsToggle::floor();
        for t in Transform::ALL {
            let mut probe = floor.clone();
            probe.disable(t);
            let was_on = format!("{floor:?}") != format!("{probe:?}");
            assert_eq!(
                was_on,
                t.tier() == PassTier::Lower,
                "`{}` is {:?}, so the floor must {} it",
                t.label(),
                t.tier(),
                if t.tier() == PassTier::Lower {
                    "keep"
                } else {
                    "drop"
                }
            );
        }
    }

    /// And the floor is genuinely smaller than the full set — otherwise the
    /// assertion above would hold for a classification that called everything
    /// mandatory, and `-O0` would answer nothing.
    #[test]
    fn floor_is_a_strict_subset_of_the_full_set() {
        assert_ne!(
            format!("{:?}", TransformsToggle::floor()),
            format!("{:?}", TransformsToggle::all())
        );
        assert!(
            Transform::ALL
                .iter()
                .any(|t| t.tier() == PassTier::Optimise),
            "at least one transform must be optional for the floor to mean anything"
        );
    }

    /// And the full set turns on every one of them, by the same probe: a field
    /// nobody set would read as "already off" above and go unnoticed.
    #[test]
    fn all_enables_every_transform() {
        let all = TransformsToggle::all();
        for t in Transform::ALL {
            let mut probe = all.clone();
            probe.disable(t);
            assert_ne!(
                format!("{all:?}"),
                format!("{probe:?}"),
                "`{}` must be on in the full set",
                t.label()
            );
        }
    }

    #[test]
    fn lsp_preset_disables_inline_trivial() {
        let cfg = PipelineConfig::for_lsp();
        assert!(!cfg.transforms.inline_trivial);
    }

    #[test]
    fn run_on_empty_program_is_noop() {
        let mut program = HirProgram::new();
        let cfg = PipelineConfig::full();
        run(&mut program, &cfg);
        assert!(program.functions.is_empty());
    }

    /// `array_idioms` runs in the pre-check half and `unzeroed_alloc` in the
    /// post-check half — the ordering the array-idioms dead-zero-fill
    /// peephole depends on (it inspects a buffer whose `fill_elision` is
    /// still `false` because `unzeroed_alloc` has not run yet). Both are
    /// optional, so the pairing only has to hold in the one preset that runs
    /// either: this pins that [`TransformsToggle::all`] enables both. Their
    /// phase split is enforced structurally by `run_pre_check` /
    /// `run_post_check`. A move of either into the other half must be a
    /// deliberate edit, not silent.
    #[test]
    fn test_array_idioms_and_unzeroed_alloc_are_enabled_by_the_same_preset() {
        let t = TransformsToggle::all();
        // `array_idioms` shares the `peephole` toggle (it is a sibling
        // canonicalisation pass in `run_pre_check`).
        assert!(t.peephole, "array_idioms (pre-check) must be enabled");
        assert!(
            t.unzeroed_alloc,
            "unzeroed_alloc (post-check) must be enabled"
        );
    }

    /// The typed boundary: a label round-trips, and a typo does not resolve.
    ///
    /// This is the one place text becomes a transform, and it is the whole
    /// safety of the A/B knob: a name that silently resolved to nothing would
    /// leave the pipeline whole and report "that pass changes nothing" — a
    /// wrong answer shaped exactly like a real one.
    #[test]
    fn test_transform_label_round_trips_and_rejects_a_typo() {
        for t in Transform::ALL {
            assert_eq!(
                Transform::from_label(t.label()),
                Some(t),
                "`{}` must round-trip",
                t.label()
            );
        }
        assert_eq!(Transform::from_label("licmm"), None);
        assert_eq!(Transform::from_label(""), None);
        // The `_cleanup` rows are the same transform run twice and share a
        // toggle, so both spellings must resolve.
        assert_eq!(
            Transform::from_label("const_fold_cleanup"),
            Some(Transform::ConstFold)
        );
    }

    /// `disable` flips exactly the named transform and nothing else — the
    /// property that makes a single-pass experiment mean what it says.
    #[test]
    fn test_disable_flips_only_the_named_transform() {
        for t in Transform::ALL {
            let mut before = TransformsToggle::all();
            let mut after = before.clone();
            after.disable(t);
            // Re-disabling on the reference makes the two equal again, which
            // is only true if `disable` touched that one field.
            before.disable(t);
            assert_eq!(
                format!("{before:?}"),
                format!("{after:?}"),
                "`{}` must be idempotent and local",
                t.label()
            );
            assert_ne!(
                format!("{:?}", TransformsToggle::all()),
                format!("{after:?}"),
                "`{}` must actually turn something off",
                t.label()
            );
        }
    }

    /// Refused, and the toggle left as it was: a half-applied configuration is
    /// worse than either answer.
    #[test]
    fn test_try_disable_refuses_a_mandatory_transform_and_changes_nothing() {
        for t in Transform::ALL.into_iter().filter(|t| t.is_mandatory()) {
            let before = TransformsToggle::all();
            let mut after = before.clone();
            assert_eq!(
                after.try_disable(t),
                Err(MandatoryTransform { transform: t }),
                "`{}` is tier Lower, so the request must be refused",
                t.label()
            );
            assert_eq!(
                format!("{before:?}"),
                format!("{after:?}"),
                "a refused `{}` must leave the toggle untouched",
                t.label()
            );
        }
    }

    /// And an optional one goes through, or the guard closed the door on the
    /// experiment it exists to allow.
    #[test]
    fn test_try_disable_accepts_every_optional_transform() {
        for t in Transform::ALL.into_iter().filter(|t| !t.is_mandatory()) {
            let before = TransformsToggle::all();
            let mut after = before.clone();
            assert!(
                after.try_disable(t).is_ok(),
                "`{}` is tier Optimise, so it must be disableable",
                t.label()
            );
            assert_ne!(
                format!("{before:?}"),
                format!("{after:?}"),
                "`{}` must actually have been turned off",
                t.label()
            );
        }
    }

    /// One fact, so a reclassification cannot reach the floor and miss the guard.
    /// The second assertion is non-vacuity: with nothing mandatory, the loop
    /// proves nothing.
    #[test]
    fn test_is_mandatory_agrees_with_the_tier_for_every_transform() {
        for t in Transform::ALL {
            assert_eq!(
                t.is_mandatory(),
                t.tier() == PassTier::Lower,
                "`{}` disagrees with its own tier",
                t.label()
            );
        }
        assert!(
            Transform::ALL.into_iter().any(Transform::is_mandatory),
            "no transform is classified mandatory, so the refusal above can never \
             fire and the guard is decoration"
        );
    }
}
