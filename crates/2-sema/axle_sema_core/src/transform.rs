//! The transform vocabulary — one name per HIR transform, typed.
//!
//! Apart from the toggle table (`hir_passes::config`) because it is a
//! vocabulary, not a configuration: the toggle table says what *this* run does,
//! this says what there is to talk about. A caller naming a transform — to run
//! without it, or to read a journal line about it — needs the second without
//! the first, and so does a test of a pass, which names transforms to the
//! pipeline that runs above it.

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
    /// Folds constant expressions. Optional: it carries no fact past itself, so
    /// the authored shape stays when it is absent.
    ConstFold,
    /// Local algebraic rewrites. Optional, for the reason `ConstFold` is.
    Peephole,
    /// Stamps `AllocEscape` on every allocation and closure — the fact
    /// `drop_insertion` reads to decide who owes a scope-exit release.
    ///
    /// Mandatory: once the stamp is absent the verdict is not recoverable from
    /// the shape, since a surviving `HeapAlloc` is what an escaping and a merely
    /// unpromoted allocation both look like. Reading the absence as "escaped"
    /// leaks every confined one, as "confined" double-frees the ones that escape
    /// through a `spawn`, an arena or a field store.
    EscapeAnalyse,
    /// Rewrites the confined allocations off the heap.
    ///
    /// Mandatory by position, not by a fact of its own (`EscapeAnalyse` carries
    /// that): it must precede `drop_insertion`, and every position there also
    /// precedes a verifier, so an optional pass would make a diagnostic depend on
    /// the optimisation level.
    EscapePromote,
    /// Inlines trivial functions. Optional: the call stays as authored.
    InlineTrivial,
    /// Inlines a constructor into its allocation site.
    ///
    /// Mandatory: it feeds `EscapePromote` the intra-function pattern it
    /// promotes, in the same pre-verifier stretch, so the same position argument
    /// holds for it.
    CtorInline,
    /// Splices a factory's returned allocation into its `let` binding.
    ///
    /// Mandatory for the reason `CtorInline` is: it feeds `EscapePromote` the
    /// intra-function shape that pass promotes, and rewrites what the verifiers
    /// after it read.
    FactoryInline,
    /// Dead-code elimination. Optional.
    Dce,
    /// Replaces an operation with a cheaper one. Optional: the authored shape
    /// stays.
    StrengthReduce,
    /// Common-subexpression elimination. Optional.
    Cse,
    /// Loop-invariant code motion. Optional.
    Licm,
    /// Rewrites direct self-recursion into a loop.
    ///
    /// Mandatory, not a refinement: a program written against O(1) frames
    /// exhausts the stack without it —
    /// `tests/samples/compile_pass/optimize/tre_borrow_param_deep.axle` is the
    /// one that does. Elimination is part of what the language promises about a
    /// tail call, so a level that dropped it would change which programs can
    /// run at all, which is a behaviour change and not a lost optimisation.
    SelfTailCall,
    /// Downgrades the `Alloca` slot default to `Direct`, never upgrades.
    ///
    /// Optional: it only refines a conservative default, so "did not run" and
    /// "found nothing" are the same state.
    SlotClass,
    /// Flips `uninit_ok` / `data_init` toward uninitialised, never back.
    ///
    /// Optional, for the reason `SlotClass` is.
    UnzeroedAlloc,
    /// Rewrites a counted loop into vector form. Optional: the scalar loop
    /// stays.
    AutoVectorize,
    /// The monotonic-break rewrite. Optional: it carries no fact past itself.
    MonotonicBreak,
    /// The safe field narrowing. Optional: it carries no fact past itself.
    SafeFieldNarrow,
    /// Mints a `Prefetch` leaf that reads nothing. Optional, for the reason
    /// `SlotClass` is.
    GatherPrefetch,
    /// Moves a small function's heavy branch into a function of its own.
    /// Optional.
    BranchOutline,
    /// Folds `(p as i64 + k) as ptr<T>` into one in-bounds byte GEP.
    ///
    /// Optional: it rewrites an address shape and carries no fact past itself.
    /// What it leaves is an `AddrOf(Index)` codegen lowers to a GEP, where the
    /// authored `ptrtoint`/`inttoptr` round trip lowers correctly to the same
    /// address through the integer, so removing it loses provenance, not
    /// correctness, and nothing downstream reads what it produced.
    PtrOffset,
    /// Stamps how each parameter crosses the call boundary and lends the caller's
    /// place to a by-address one.
    ///
    /// Mandatory: it stamps `HirParameter::passing`, the fact codegen declares
    /// each signature and binds each parameter from, and rewrites every argument
    /// bound to a by-address parameter into `&place`. Without it a `mut` struct
    /// parameter is read as a value by the body and passed as one by the caller:
    /// the write lands in a copy, and the checks after it (conformance, `E0281`)
    /// read a signature it never stamped. It also sits before every verifier,
    /// which refuses an optional row.
    ParamPassing,
    /// Stamps the signed `Div` / `Mod` whose divisor is a positive literal or a
    /// bounded slot with a floor of one, before the motion rows that read it.
    ///
    /// Optional: it only refines the `Checked` default of a division's guard
    /// plan. Its readers are the motion rows (`Licm`, `Cse`, `AutoVectorize`),
    /// every one optional, and `check_order`'s second tier rule refuses a
    /// mandatory row that requires it.
    DivGuard,
    /// Gives a vector function an `x86-64-v3` copy, entered when the host runs
    /// that level.
    ///
    /// Optional: the copy computes what the original computes (an exact `fma`
    /// rounds once at either level, a reduction keeps its tree, and the copy is
    /// denied the `a * b + c` contraction its FMA unit would otherwise take), so
    /// without it the original runs alone and answers the same.
    SimdMultiversion,
    /// Reads a literal vector list over one fixed-size buffer as one gather.
    ///
    /// Optional: the gather left as written evaluates the same reads, each
    /// behind the same guard.
    GatherLiteral,
    /// Reads a literal vector list of raw reads as one gather over their
    /// addresses.
    ///
    /// Optional: the gather left as written evaluates the same reads through
    /// the same addresses.
    GatherAddresses,
}

impl Transform {
    /// Every transform, for a caller listing what can be turned off.
    pub const ALL: [Transform; 25] = [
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
        Transform::UnzeroedAlloc,
        Transform::AutoVectorize,
        Transform::MonotonicBreak,
        Transform::SafeFieldNarrow,
        Transform::GatherPrefetch,
        Transform::BranchOutline,
        Transform::PtrOffset,
        Transform::ParamPassing,
        Transform::DivGuard,
        Transform::SimdMultiversion,
        Transform::GatherLiteral,
        Transform::GatherAddresses,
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
    /// refinement. The doc of each variant names what reads it.
    ///
    /// An exhaustive match, so a new transform cannot be added without being
    /// classified — and the unsafe direction (claiming `Optimise` wrongly) is a
    /// `-O0` that miscompiles, which is why the two guards are not optional.
    pub fn tier(self) -> PassTier {
        match self {
            Transform::SelfTailCall
            | Transform::ParamPassing
            | Transform::EscapeAnalyse
            | Transform::EscapePromote
            | Transform::CtorInline
            | Transform::FactoryInline => PassTier::Lower,
            Transform::ConstFold
            | Transform::Peephole
            | Transform::InlineTrivial
            | Transform::Dce
            | Transform::StrengthReduce
            | Transform::Cse
            | Transform::Licm
            | Transform::SlotClass
            | Transform::UnzeroedAlloc
            | Transform::AutoVectorize
            | Transform::MonotonicBreak
            | Transform::SafeFieldNarrow
            | Transform::GatherPrefetch
            | Transform::BranchOutline
            | Transform::PtrOffset
            | Transform::DivGuard
            | Transform::SimdMultiversion
            | Transform::GatherLiteral
            | Transform::GatherAddresses => PassTier::Optimise,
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
            Transform::UnzeroedAlloc => "unzeroed_alloc",
            Transform::AutoVectorize => "auto_vectorize",
            Transform::MonotonicBreak => "monotonic_break",
            Transform::SafeFieldNarrow => "safe_field_narrow",
            Transform::GatherPrefetch => "gather_prefetch",
            Transform::BranchOutline => "branch_outline",
            Transform::PtrOffset => "ptr_offset",
            Transform::ParamPassing => "param_passing",
            Transform::DivGuard => "div_guard",
            Transform::SimdMultiversion => "simd_multiversion",
            Transform::GatherLiteral => "gather_literal",
            Transform::GatherAddresses => "gather_addresses",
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
/// Illegal data, not a preference: without `escape_analyse` the two readings
/// open to `drop_insertion` are a leak on every confined allocation and a
/// double-free on every escaping one, so there is no behaviour that could
/// honour the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MandatoryTransform {
    /// The transform the request asked to leave out.
    pub transform: Transform,
}

impl fmt::Display for MandatoryTransform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is tier `Lower` — mandatory work reads what it produces, so it cannot be disabled",
            self.transform.label()
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_kernel::pass::PassTier;

    use super::Transform;

    /// The transform declared right after this one, `None` for the last.
    ///
    /// An exhaustive match with no wildcard: a variant added to the enum breaks
    /// this build until it takes its place in the chain, which lets the test
    /// below ask the enum for its own arity.
    fn declared_after(transform: Transform) -> Option<Transform> {
        match transform {
            Transform::ConstFold => Some(Transform::Peephole),
            Transform::Peephole => Some(Transform::EscapeAnalyse),
            Transform::EscapeAnalyse => Some(Transform::EscapePromote),
            Transform::EscapePromote => Some(Transform::InlineTrivial),
            Transform::InlineTrivial => Some(Transform::CtorInline),
            Transform::CtorInline => Some(Transform::FactoryInline),
            Transform::FactoryInline => Some(Transform::Dce),
            Transform::Dce => Some(Transform::StrengthReduce),
            Transform::StrengthReduce => Some(Transform::Cse),
            Transform::Cse => Some(Transform::Licm),
            Transform::Licm => Some(Transform::SelfTailCall),
            Transform::SelfTailCall => Some(Transform::SlotClass),
            Transform::SlotClass => Some(Transform::UnzeroedAlloc),
            Transform::UnzeroedAlloc => Some(Transform::AutoVectorize),
            Transform::AutoVectorize => Some(Transform::MonotonicBreak),
            Transform::MonotonicBreak => Some(Transform::SafeFieldNarrow),
            Transform::SafeFieldNarrow => Some(Transform::GatherPrefetch),
            Transform::GatherPrefetch => Some(Transform::BranchOutline),
            Transform::BranchOutline => Some(Transform::PtrOffset),
            Transform::PtrOffset => Some(Transform::ParamPassing),
            Transform::ParamPassing => Some(Transform::DivGuard),
            Transform::DivGuard => Some(Transform::SimdMultiversion),
            Transform::SimdMultiversion => Some(Transform::GatherLiteral),
            Transform::GatherLiteral => Some(Transform::GatherAddresses),
            Transform::GatherAddresses => None,
        }
    }

    /// `ALL` is what a caller lists the disableable transforms from, so one
    /// missing from it can neither be turned off nor named in a journal line.
    #[test]
    fn test_all_equals_the_enums_own_declaration_chain() {
        let mut chain = vec![Transform::ConstFold];
        while let Some(next) = chain.last().copied().and_then(declared_after) {
            chain.push(next);
            assert!(
                chain.len() <= Transform::ALL.len(),
                "the chain outgrew `ALL` or cycles: {chain:?}"
            );
        }
        assert_eq!(Transform::ALL.to_vec(), chain);
    }

    /// A schedule label that is not a transform must not read as one.
    #[test]
    fn test_from_label_unknown_label_is_refused() {
        assert_eq!(Transform::from_label("no_such_transform"), None);
    }

    /// Every transform is found again under its own label.
    #[test]
    fn test_from_label_round_trips_every_transform() {
        for transform in Transform::ALL {
            assert_eq!(Transform::from_label(transform.label()), Some(transform));
        }
    }

    /// The transforms the program is not correct without; every other one may be
    /// left out.
    const MANDATORY: [Transform; 6] = [
        Transform::SelfTailCall,
        Transform::ParamPassing,
        Transform::EscapeAnalyse,
        Transform::EscapePromote,
        Transform::CtorInline,
        Transform::FactoryInline,
    ];

    #[test]
    fn test_tier_pins_every_transform() {
        for transform in Transform::ALL {
            let expected = match MANDATORY.contains(&transform) {
                true => PassTier::Lower,
                false => PassTier::Optimise,
            };
            assert_eq!(transform.tier(), expected, "{transform:?}");
        }
    }

    #[test]
    fn test_is_mandatory_follows_the_tier() {
        for transform in Transform::ALL {
            assert_eq!(
                transform.is_mandatory(),
                MANDATORY.contains(&transform),
                "{transform:?}"
            );
        }
    }

    /// The `_cleanup` rows are the same transform run again and share its toggle.
    #[test]
    fn test_from_label_cleanup_rows_resolve_to_their_transform() {
        assert_eq!(
            Transform::from_label("const_fold_cleanup"),
            Some(Transform::ConstFold)
        );
        assert_eq!(
            Transform::from_label("peephole_cleanup"),
            Some(Transform::Peephole)
        );
    }
}
