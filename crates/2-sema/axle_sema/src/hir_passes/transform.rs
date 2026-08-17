//! The transform vocabulary — one name per HIR transform, typed.
//!
//! Split from [`super::pipeline`](crate::hir_passes::pipeline) because it is a
//! vocabulary, not a configuration: the toggle table says what *this* run does,
//! this says what there is to talk about. A caller naming a transform — to run
//! without it, or to read a journal line about it — needs the second without
//! the first.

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
    EscapePromote,
    InlineTrivial,
    CtorInline,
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
}

impl Transform {
    /// Every transform, for a caller listing what can be turned off.
    pub const ALL: [Transform; 15] = [
        Transform::ConstFold,
        Transform::Peephole,
        Transform::EscapePromote,
        Transform::InlineTrivial,
        Transform::CtorInline,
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
            // `drop_insertion` reads the promotion: a local it left as a heap
            // allocation gets neither a destructor call nor a free, so the
            // user's `drop()` silently does not fire and the object leaks
            // (`memory/drop_user_destructor.axle`, exit 1 without it, and ten
            // sibling refcount / teardown samples). The dependency is the
            // defect — the heap path should drop correctly on its own — but
            // until it does, the pass that hides it is mandatory.
            Transform::EscapePromote => PassTier::Lower,
            // Splices an owned-container constructor body into its allocation
            // site, which is what gives `escape_promote` an intra-function
            // pattern to promote. Mandatory for the same reason and one step
            // further back.
            Transform::CtorInline => PassTier::Lower,
            // Rewrites direct self-recursion into a loop. Not a refinement: a
            // program written against O(1) frames exhausts the stack without it
            // (`optimize/tre_borrow_param_deep.axle` exits 253 — a stack
            // overflow — at the floor). Elimination is part of what the language
            // promises about a tail call, so a level that dropped it would
            // change which programs can run at all.
            Transform::SelfTailCall => PassTier::Lower,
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
            | Transform::SafeFieldNarrow => PassTier::Optimise,
        }
    }

    /// The schedule label — the same spelling `transforms_schedule` uses and a
    /// journal line reports, so one name serves everywhere.
    pub fn label(self) -> &'static str {
        match self {
            Transform::ConstFold => "const_fold",
            Transform::Peephole => "peephole",
            Transform::EscapePromote => "escape_promote",
            Transform::InlineTrivial => "inline_trivial",
            Transform::CtorInline => "ctor_inline",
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
