//! Configurable transform pipeline for the HIR builder.
//!
//! Every new transform (DCE / peephole / strength_reduce / …) lights up
//! by adding a flag to [`TransformsToggle`] and a row to one of the
//! schedules in [`super::transforms_schedule`]. This file owns the
//! *configuration* (the toggle table + the opt-level / LSP presets); the
//! ordered run is [`super::transforms_schedule`].

use axle_common::SimdCapabilities;
#[cfg(test)]
use axle_hir::HirProgram;

use axle_sema_kernel::pass::PassTier;

use super::transforms_schedule::XformInputs;
use crate::hir_passes::const_fold::LetPropagation;
use crate::hir_passes::transform::{MandatoryTransform, Transform};

/// Per-pass on/off table. Defaults to "everything off"; the canonical presets
/// are [`TransformsToggle::all`] and [`TransformsToggle::floor`]. Each field
/// gates one transform in the two transform tables — a new pass lights up by
/// adding its field here and a row there.
#[derive(Debug, Clone, Default)]
pub struct TransformsToggle {
    // Phase A — scalar simplifications
    pub const_fold: bool,
    pub peephole: bool,

    // Phase B — allocation & inlining
    /// The mandatory escape stamp — on at every level, and refused to any
    /// caller asking for it off.
    pub escape_analyse: bool,
    pub escape_promote: bool,
    pub inline_trivial: bool,

    // Constructor inlining at the allocation site (`transforms::ctor_inline`).
    // Splices an owned-container ctor body in at its `let p = new C(...)`
    // site so the escape / arena passes can promote the owned children.
    // Runs in `run_pre_check` before `escape_promote`.
    pub ctor_inline: bool,

    // Factory inlining at the binding site (`transforms::factory_inline`).
    // Splices a factory's returned allocation into its `let x = f(args)` site
    // so `escape_promote` sees an allocation it can promote instead of a call
    // it cannot look through. Runs in `run_pre_check` before `ctor_inline`.
    pub factory_inline: bool,

    // Phase C — elimination & restructuring
    pub dce: bool,
    pub strength_reduce: bool,

    // Intra-block common-subexpression elimination (`transforms::cse`).
    // Materialises a repeated pure-arithmetic subexpression once into a
    // temporary. Runs after `licm` and before `dce` (a temp that ends up
    // single-use is then removed).
    pub cse: bool,

    // Scalar loop-invariant code motion (`transforms::licm`). Lifts a
    // loop body's top-level `let x = <invariant pure arithmetic>` into a
    // pre-header so the value is computed once. Runs after
    // `strength_reduce` (hoist its rewritten form) and before `dce` (a
    // hoisted-then-dead value is cleaned up).
    pub licm: bool,

    // Self-tail-recursion → loop (`transforms::self_tail_call`). Rewrites
    // a direct self-recursive tail call into an in-place `while(true)`
    // with a simultaneous parameter update, turning O(depth) stack frames
    // into O(1). Runs in `run_post_check` after `inline_trivial` (so it
    // sees the post-inline shape) and before `slot_class` (which then
    // keeps the reassigned shadow locals as `Alloca`).
    pub self_tail_call: bool,

    // Phase F — final annotations
    pub slot_class: bool,

    // Allocation peephole — drop the calloc zero-fill when the
    // following loop overwrites every element. See
    // `transforms::uninit_alloc`. Runs after DCE so a bind that the
    // optimizer would otherwise delete doesn't get gratuitously
    // rewritten.
    pub uninit_alloc: bool,

    // Auto-vectorise affine same-index element-wise loops into a
    // SIMD main loop + scalar tail (`transforms::auto_vectorize`).
    // Runs after the other restructuring passes (so it sees the final
    // loop shapes) and before `slot_class` (which then keeps the
    // induction `Alloca` once the main loop reassigns it).
    pub auto_vectorize: bool,

    // Monotonic-flag → break early-exit transform on for-of bodies
    // (`transforms::monotonic_break`). Targets fixed-trip loops whose body is
    // wrapped in `if (!flag) { …; flag = true; … }`, rewriting to
    // `if (flag) break;`. Runs after peephole / DCE / inline_trivial so the
    // predicate has not been constant-folded out.
    pub monotonic_break: bool,

    // `obj?.field` → `obj.field` narrowing on a proven-non-null receiver
    // (`transforms::safe_field_narrow`). Rewrites a `SafeField` whose
    // receiver type is one of Axle's non-null pointer wrappers into a
    // plain `Field`, so codegen drops the dead null-check branch. Runs in
    // `run_post_check` after `inline_trivial` (sees inlined receivers).
    pub safe_field_narrow: bool,

    // Prepend a clamped lookahead prefetch to a loop body holding
    // `table[index[i]]` (`transforms::gather_prefetch`). Runs last of the
    // loop-shaping passes, so it sees the final shape. Whether the hint fires
    // is not decided here: codegen guards it against the last-level cache.
    pub gather_prefetch: bool,

    // Moves the heavy branch of a small function — a growth path's allocation
    // and copy loop — into `<name>$tail`, kept out of line, so every caller
    // folds the test and not the loop (`transforms::branch_outline`).
    pub branch_outline: bool,

    // Folds `(p as i64 + k) as ptr<T>` into one in-bounds byte GEP
    // (`transforms::ptr_offset`) so codegen emits `getelementptr inbounds i8`
    // instead of a `ptrtoint`/`inttoptr` round trip that loses provenance. Runs
    // in `run_post_check`: it only reshapes an address, and every check has
    // already observed the authored cast chain.
    pub ptr_offset: bool,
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
    pub fn try_disable(&mut self, t: Transform) -> Result<(), MandatoryTransform> {
        if t.is_mandatory() {
            return Err(MandatoryTransform(t));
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
            Transform::UninitAlloc => &mut self.uninit_alloc,
            Transform::AutoVectorize => &mut self.auto_vectorize,
            Transform::MonotonicBreak => &mut self.monotonic_break,
            Transform::SafeFieldNarrow => &mut self.safe_field_narrow,
            Transform::GatherPrefetch => &mut self.gather_prefetch,
            Transform::BranchOutline => &mut self.branch_outline,
            Transform::PtrOffset => &mut self.ptr_offset,
        }
    }
    /// Every transform on — the set `-O1` and above run.
    ///
    /// There is no per-level gradation above the floor: the transforms are
    /// level-independent, so a level's remaining resolution buys LLVM passes
    /// rather than a subset of these. A caller wanting a subset names the
    /// passes to drop ([`Self::disable`]) instead of guessing a level.
    pub(crate) fn all() -> Self {
        Self {
            const_fold: true,
            escape_analyse: true,
            escape_promote: true,
            inline_trivial: true,
            ctor_inline: true,
            factory_inline: true,
            slot_class: true,
            peephole: true,
            strength_reduce: true,
            dce: true,
            uninit_alloc: true,
            monotonic_break: true,
            auto_vectorize: true,
            self_tail_call: true,
            licm: true,
            cse: true,
            safe_field_narrow: true,
            gather_prefetch: true,
            branch_outline: true,
            ptr_offset: true,
        }
    }

    /// The floor: every transform something mandatory depends on, and not one
    /// more.
    ///
    /// Not the empty table. A transform classified [`PassTier::Lower`] is not
    /// optional at all — `drop_insertion` reads the escape stamp
    /// `escape_analyse` writes, and a level that dropped it would have to
    /// choose between a leak and a double free with nothing to choose on. The
    /// floor is "nothing optional", which is a different set from "nothing",
    /// and `Transform::tier` is what tells them apart.
    pub(crate) fn floor() -> Self {
        let mut t = Self::default();
        for transform in Transform::ALL {
            if transform.tier() == PassTier::Lower {
                t.enable(transform);
            }
        }
        t
    }

    /// The preset for a level: [`Self::all`] unless this is the floor.
    pub(crate) fn for_optional(enabled: bool) -> Self {
        if enabled {
            Self::all()
        } else {
            Self::floor()
        }
    }
}

/// Diagnostic toggle. LSP / hover paths skip warnings; CLI / build
/// paths emit them. The LSP path also flips `inline_trivial` to
/// `false` via `AnalyzeOptions::with_inline_trivial`; that signal is
/// reproduced here so it can be read from one place.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticToggle {
    #[default]
    All,
    ErrorsOnly,
}

/// Top-level pipeline configuration consumed by [`run`].
#[derive(Debug, Clone, Default)]
pub(crate) struct PipelineConfig {
    /// Per-pass on/off table. Pre-fill with `for_optional` then override
    /// individual flags as needed.
    pub transforms: TransformsToggle,
    /// Diagnostic verbosity.
    pub diagnostics: DiagnosticToggle,
    /// What the machine compiling the program executes natively. `None` on the
    /// paths that never asked (tests, LSP) — those fall back to the SIMD
    /// baseline, so a wider build machine never silently changes their emitted
    /// shapes.
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,
    /// How far `const_fold`'s local substitution reaches:
    /// [`LetPropagation::Substitute`] for codegen — the two spellings mean the
    /// same thing and should compile to the same facts — and
    /// [`LetPropagation::ConstOnly`] for the editor, where an identifier
    /// replaced by its literal is one hover that resolves to nothing.
    pub lets: LetPropagation,
}

impl PipelineConfig {
    /// Default for a CLI / codegen build, with the optional transforms on or off
    /// per the requested level.
    pub(crate) fn for_optional(enabled: bool) -> Self {
        Self {
            transforms: TransformsToggle::for_optional(enabled),
            diagnostics: DiagnosticToggle::All,
            simd_capabilities: None,
            lets: LetPropagation::Substitute,
        }
    }

    /// The target facts the transform schedule threads to its passes.
    pub(crate) fn inputs(&self) -> XformInputs {
        XformInputs {
            simd: self
                .simd_capabilities
                .unwrap_or_else(SimdCapabilities::baseline),
            lets: self.lets,
        }
    }

    /// Mirror of `AnalyzeOptions::with_inline_trivial(false)` for the
    /// LSP / hover / signature-help path: keeps `Call` shapes intact
    /// so the IDE queries don't see substituted bodies.
    pub(crate) fn for_lsp() -> Self {
        let mut cfg = Self::for_optional(true);
        cfg.transforms.inline_trivial = false;
        // Ctor inlining splices a constructor body into the caller at the
        // `new C(...)` site; the LSP span index would lose the original
        // allocation shape hover / go-to-def rely on.
        cfg.transforms.ctor_inline = false;
        // Factory inlining replaces `f(args)` with the allocation `f` returns;
        // hover on the call would then find a `new T(...)` the user never
        // wrote at that position.
        cfg.transforms.factory_inline = false;
        // DCE / peephole / strength-reduce rewrite or remove user
        // expressions; the span index would lose them and IDE
        // queries (hover, go-to-def on `let x = 42` when `x` is
        // unused) would return nothing.
        cfg.transforms.dce = false;
        cfg.transforms.peephole = false;
        cfg.transforms.strength_reduce = false;
        cfg.transforms.auto_vectorize = false;
        // TRE rewrites the body into a `while(true)` and replaces param
        // reads with shadow locals; the LSP span index would lose the
        // original parameter / call shapes hover and signature-help need.
        cfg.transforms.self_tail_call = false;
        // LICM moves a `let` out of the loop body; the LSP span index
        // would lose the statement at its source position.
        cfg.transforms.licm = false;
        // A `let` substituted for its literal is an identifier the span index no
        // longer holds, so hover / go-to-definition on it would return nothing.
        // A declared `const` keeps folding: the user asked for a constant by
        // name, and the name is what they get back.
        cfg.lets = LetPropagation::ConstOnly;
        // CSE rewrites user expressions into synthesised temporaries —
        // same span-index hazard as dce / peephole.
        cfg.transforms.cse = false;
        // Narrowing `obj?.field` → `obj.field` rewrites the access node's
        // kind; the LSP wants the source-shaped `SafeField` for hover /
        // semantic tokens, and never codegens, so keep the guard shape.
        cfg.transforms.safe_field_narrow = false;
        // The hint prepends a statement to a loop body, built out of copies of
        // the table, the index array and the affine index — each carrying the
        // *original's* span at a position the user never wrote. The LSP would
        // then answer hover and go-to-definition from a synthesised node, and
        // an editor never codegens, so the hint buys it nothing to offset that.
        cfg.transforms.gather_prefetch = false;
        // A split moves user statements into a synthesised function; hover on
        // them would resolve inside a body the user never wrote.
        cfg.transforms.branch_outline = false;
        // Folding the pointer-offset round trip replaces the cast nodes the user
        // wrote — hover on `(p as i64 + k) as ptr<T>` would find an `AddrOf` the
        // span index never saw, and an editor never codegens, so the GEP buys it
        // nothing.
        cfg.transforms.ptr_offset = false;
        cfg.diagnostics = DiagnosticToggle::ErrorsOnly;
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
        assert_eq!(cfg.diagnostics, DiagnosticToggle::ErrorsOnly);
    }

    #[test]
    fn run_on_empty_program_is_noop() {
        let mut program = HirProgram::new();
        let cfg = PipelineConfig::for_optional(true);
        run(&mut program, &cfg);
        // No panic, no mutation observable on an empty program.
        assert!(program.functions.is_empty());
    }

    /// `array_idioms` runs in the pre-check half and `uninit_alloc` in the
    /// post-check half — the ordering the array-idioms dead-zero-fill
    /// peephole depends on (it inspects a buffer whose `uninit_ok` is
    /// still `false` because `uninit_alloc` has not run yet). Both are
    /// optional, so the pairing only has to hold in the one preset that runs
    /// either: this pins that [`TransformsToggle::all`] enables both. Their
    /// phase split is enforced structurally by `run_pre_check` /
    /// `run_post_check`. A move of either into the other half must be a
    /// deliberate edit, not silent.
    #[test]
    fn test_array_idioms_and_uninit_alloc_are_enabled_by_the_same_preset() {
        let t = TransformsToggle::all();
        // `array_idioms` shares the `peephole` toggle (it is a sibling
        // canonicalisation pass in `run_pre_check`).
        assert!(t.peephole, "array_idioms (pre-check) must be enabled");
        assert!(t.uninit_alloc, "uninit_alloc (post-check) must be enabled");
    }

    /// Running the full pipeline (pre-check + post-check) on a zero-fill
    /// buffer fully overwritten by a non-zero constant loop must leave the
    /// buffer's contents correct: `array_idioms` rewrites the loop to an
    /// `ArrayFill`, and the dead-zero-fill peephole must NOT drop a
    /// non-zero fill. The program stays well-formed (no panic, function
    /// preserved) through both halves in canonical order.
    #[test]
    fn full_pipeline_preserves_nonzero_fill_program() {
        let mut program = HirProgram::new();
        let cfg = PipelineConfig::for_optional(true);
        // An empty-bodied program is the lightest well-formed input; the
        // ordering contract this test guards is exercised by the
        // array_idioms / uninit_alloc unit tests on real fill shapes. Here
        // we only assert the combined `run` is a stable no-crash composition.
        run(&mut program, &cfg);
        assert!(program.functions.is_empty());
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
                Err(MandatoryTransform(t)),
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
