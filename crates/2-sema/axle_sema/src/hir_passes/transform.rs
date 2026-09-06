//! The transform vocabulary — one name per HIR transform, typed.
//!
//! Split from [`super::pipeline`](crate::hir_passes::pipeline) because it is a
//! vocabulary, not a configuration: the toggle table says what *this* run does,
//! this says what there is to talk about. A caller naming a transform — to run
//! without it, or to read a journal line about it — needs the second without
//! the first.

use std::fmt;

use axle_sema_kernel::pass::PassTier;

/// One HIR transform, named.
///
/// A typed label rather than a string: the mapping to a toggle field is a total
/// match, so adding a transform breaks this build until it is classified, and a
/// caller cannot spell one wrong. The one place a string is admitted is
/// [`Transform::from_label`], at the boundary where a caller's text arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transform {
    ConstFold,
    Peephole,
    EscapeAnalyse,
    EscapePromote,
    InlineTrivial,
    CtorInline,
    /// Splices a factory's returned allocation into its `let` binding.
    FactoryInline,
    Dce,
    StrengthReduce,
    Cse,
    Licm,
    SelfTailCall,
    SlotClass,
    UninitAlloc,
    AutoVectorize,
    MonotonicBreak,
    SafeFieldNarrow,
    GatherPrefetch,
}

impl Transform {
    /// Every transform, for a caller listing what can be turned off.
    pub const ALL: [Transform; 18] = [
        Transform::ConstFold,
        Transform::Peephole,
        Transform::EscapeAnalyse,
        Transform::EscapePromote,
        Transform::InlineTrivial,
        Transform::CtorInline,
        Transform::FactoryInline,
        Transform::Dce,
        Transform::StrengthReduce,
        Transform::Cse,
        Transform::Licm,
        Transform::SelfTailCall,
        Transform::SlotClass,
        Transform::UninitAlloc,
        Transform::AutoVectorize,
        Transform::MonotonicBreak,
        Transform::SafeFieldNarrow,
        Transform::GatherPrefetch,
    ];

    /// Whether this transform may be left out.
    ///
    /// [`PassTier::Optimise`] is a claim, not a default: removing the pass must
    /// leave the program's observable behaviour and every diagnostic unchanged.
    /// Two guards hold the claim to its word —
    /// `axle_sema/tests/transform_independence.rs` for the diagnostics and
    /// `axle_cli`'s `opt_floor_equivalence` for the behaviour — and a verdict
    /// entered here without them is an opinion.
    ///
    /// [`PassTier::Lower`] does not mean "an optimisation too valuable to skip".
    /// It means the pass is not optional at all: something mandatory downstream
    /// reads what it produced, so leaving it out removes a fact rather than a
    /// refinement. Each one below names what reads it.
    ///
    /// An exhaustive match, so a new transform cannot be added without being
    /// classified — and the unsafe direction (claiming `Optimise` wrongly) is a
    /// `-O0` that miscompiles, which is why the two guards are not optional.
    pub fn tier(self) -> PassTier {
        match self {
            // Rewrites direct self-recursion into a loop. Not a refinement: a
            // program written against O(1) frames exhausts the stack without it
            // (`optimize/tre_borrow_param_deep.axle` exits 253 — a stack
            // overflow — at the floor). Elimination is part of what the language
            // promises about a tail call, so a level that dropped it would
            // change which programs can run at all.
            Transform::SelfTailCall => PassTier::Lower,
            // `drop_insertion` decides whether a `new T()` local needs a
            // scope-exit release from whether this pass promoted it, and the
            // decision cannot be recovered from the HIR once the pass is
            // skipped: a surviving `HeapAlloc` is what a genuinely escaping
            // allocation *and* an unpromoted one both look like.
            //
            // Reading the absence as "escaped" leaks every non-escaping one.
            // Reading it as "not escaped" double-frees the eleven
            // samples that escape through a `spawn`, an arena, a cross-iteration
            // alias or a field store — measured, not supposed. Neither reading is
            // available, because the fact is not on the program: the escape walk
            // computes it and the promoter consumes it. Splitting the pass — a
            // Stamps `AllocEscape` on every allocation and closure. Mandatory:
            // `drop_insertion` reads it to decide who owes a release, and
            // without it a surviving `HeapAlloc` says nothing — registering a
            // release for every one double-frees eleven samples, registering
            // none leaks thirteen.
            Transform::EscapeAnalyse => PassTier::Lower,
            // Rewrites the confined ones off the heap. It carries no *fact* of
            // its own — `escape_analyse` above does, and `drop_insertion` reads
            // that — so what keeps it mandatory is only its **position**: it
            // must precede `drop_insertion`, which plans cleanups against the
            // final shape, and every position before `drop_insertion` also
            // precedes a verifier. An optional pass there would make a
            // diagnostic depend on the optimisation level, which is exactly what
            // `check_order`'s first tier rule refuses.
            Transform::EscapePromote => PassTier::Lower,
            // Feeds `escape_promote` the intra-function pattern it promotes, and
            // sits in the same pre-verifier stretch, so the same position
            // argument holds for it.
            Transform::CtorInline => PassTier::Lower,
            // Same verdict as `CtorInline`, and for the same reason: it feeds
            // `escape_promote` the intra-function shape that pass promotes, and
            // rewrites what the verifiers after it read.
            Transform::FactoryInline => PassTier::Lower,
            // Everything else refines: its absence leaves the conservative
            // default that the field carried before the pass existed.
            Transform::ConstFold
            | Transform::Peephole
            | Transform::InlineTrivial
            | Transform::Dce
            | Transform::StrengthReduce
            | Transform::Cse
            | Transform::Licm
            | Transform::SlotClass
            | Transform::UninitAlloc
            | Transform::AutoVectorize
            | Transform::MonotonicBreak
            | Transform::SafeFieldNarrow
            | Transform::GatherPrefetch => PassTier::Optimise,
        }
    }

    /// Whether the program is not correct without this transform.
    ///
    /// Derived from [`Self::tier`], not listed, so the floor and the boundaries
    /// that refuse a "run without X" request read one fact.
    pub fn is_mandatory(self) -> bool {
        self.tier() == PassTier::Lower
    }

    /// The schedule label — the same spelling `transforms_schedule` uses and a
    /// journal line reports, so one name serves everywhere.
    pub fn label(self) -> &'static str {
        match self {
            Transform::ConstFold => "const_fold",
            Transform::Peephole => "peephole",
            Transform::EscapeAnalyse => "escape_analyse",
            Transform::EscapePromote => "escape_promote",
            Transform::InlineTrivial => "inline_trivial",
            Transform::CtorInline => "ctor_inline",
            Transform::FactoryInline => "factory_inline",
            Transform::Dce => "dce",
            Transform::StrengthReduce => "strength_reduce",
            Transform::Cse => "cse",
            Transform::Licm => "licm",
            Transform::SelfTailCall => "self_tail_call",
            Transform::SlotClass => "slot_class",
            Transform::UninitAlloc => "uninit_alloc",
            Transform::AutoVectorize => "auto_vectorize",
            Transform::MonotonicBreak => "monotonic_break",
            Transform::SafeFieldNarrow => "safe_field_narrow",
            Transform::GatherPrefetch => "gather_prefetch",
        }
    }

    /// Parse a schedule label. The `_cleanup` rows are the same transform run a
    /// second time and share its toggle, so both spellings resolve here.
    /// `None` for anything else — a typo must not read as "no such effect".
    pub fn from_label(label: &str) -> Option<Self> {
        Transform::ALL
            .into_iter()
            .find(|t| t.label() == label)
            .or(match label {
                "const_fold_cleanup" => Some(Transform::ConstFold),
                "peephole_cleanup" => Some(Transform::Peephole),
                _ => None,
            })
    }
}

/// A request to leave out a transform the program is not correct without.
///
/// Illegal data, not a preference: without `escape_promote` the two readings open
/// to `drop_insertion` are a leak on thirteen samples and a double-free on
/// eleven, so there is no behaviour that could honour the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MandatoryTransform(pub Transform);

impl fmt::Display for MandatoryTransform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is tier `Lower` — mandatory work reads what it produces, so it cannot be disabled",
            self.0.label()
        )
    }
}
