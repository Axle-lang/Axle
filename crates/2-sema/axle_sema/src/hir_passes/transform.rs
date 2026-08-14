//! The transform vocabulary — one name per HIR transform, typed.
//!
//! Split from [`super::pipeline`](crate::hir_passes::pipeline) because it is a
//! vocabulary, not a configuration: the toggle table says what *this* run does,
//! this says what there is to talk about. A caller naming a transform — to run
//! without it, or to read a journal line about it — needs the second without
//! the first.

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
