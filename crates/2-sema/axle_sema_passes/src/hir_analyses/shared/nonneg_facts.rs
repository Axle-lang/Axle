//! The one non-negativity reader — sources deposit, a single reader decides.
//!
//! Several analyses answer "is this value `>= 0`?" from their own premise:
//! [`crate::hir_analyses::index_signedness`] from a literal seed no write
//! disturbs, [`crate::hir_analyses::range`] from a converged interval,
//! [`crate::hir_analyses::relational`] from a definition fixpoint, and a bare
//! literal ([`literal_proves_nonneg`]). Each verdict enters as a **deposit**;
//! every consumer asks [`axle_sema_kernel::bounds`], so two sources cannot drift
//! apart on the cases their arithmetics differ on. A caller keeps the premise it
//! owns (whether a widening cast is peeled first); the question has one answer,
//! here.
//!
//! # Why the reader is not `Interval::is_nonneg`
//!
//! [`Interval::is_nonneg`] answers **true on ⊥**, the empty interval: the right
//! lattice reading, not a proof. ⊥ is *arrived at* (a crossed `lo > hi`, a
//! narrowing meet against a contradicting guard), so a ⊥ standing where its
//! producer was wrong about reachability would unguard a division or an indexed
//! write that does run. [`axle_sema_kernel::bounds::is_nonneg`] refuses it by
//! contract ([`axle_sema_kernel::provenance::Why::RefusedVacuous`]); a caller that
//! knows a region is dead removes the region.
//!
//! # Where the anti-wrap argument lives
//!
//! In the **deposit rule**, never the reader. Axle's integer arithmetic wraps, so
//! a mathematical `>= 0` is not a machine `>= 0`: a depositor may claim a floor
//! only for a value it also confines (`range`'s store clamp, `index_signedness`
//! demoting a seed on any write). The reader cannot re-establish a premise a
//! depositor dropped.

use axle_interval::Interval;

use axle_sema_kernel::bounds::{self, Bound, FactStore, Index, Obligation};
use axle_sema_kernel::provenance::SourceTag;
use axle_sema_kernel::relational::{Dbc, SENTINEL_KEY};

/// The deposit tag of [`crate::hir_analyses::range`] — a converged, width-confined interval.
pub(crate) const SRC_RANGE: SourceTag = SourceTag(1);

/// The deposit tag of [`crate::hir_analyses::index_signedness`] — a literal-`>= 0` seed that
/// no write in the function disturbs.
pub(crate) const SRC_INDEX_SIGNEDNESS: SourceTag = SourceTag(2);

/// The deposit tag of a syntactic integer literal — the narrowest source there
/// is, and the one a caller reaching for [`literal_proves_nonneg`] asks about.
pub(crate) const SRC_LITERAL: SourceTag = SourceTag(3);

/// The deposit tag of [`crate::hir_analyses::relational::dataflow::nonneg`] — an interval computed from
/// the shared operator table over the locals a least fixpoint already proved.
pub(crate) const SRC_RELATIONAL: SourceTag = SourceTag(4);

/// The deposit tag of the window a bounded slot declares when nothing in the
/// function writes the slot or takes its address — the premise of
/// `axle_sema_facts::int::bounded_slots::BoundedSlots`, true at every position.
pub(crate) const SRC_DECLARED_WINDOW: SourceTag = SourceTag(5);

/// The reader's transitive-composition budget.
///
/// A deposit is restated as one κ0 edge, so a term's own floor is one hop away
/// and a second round is what lets the walk report that it converged rather than
/// ran out. Raising it only ever proves more — a hop cap removes long paths and
/// never invents short ones — so it trades compile time for reach, never
/// soundness.
const HOPS: u32 = 2;

/// The first key clear of κ0 ([`SENTINEL_KEY`], the constant zero the difference
/// domain is built around), hence the base every caller-numbered term is shifted
/// by.
const KEY_BASE: u32 = SENTINEL_KEY + 1;

/// The key a single-term question is asked under.
const LONE_TERM: u32 = KEY_BASE;

/// Per-term non-negativity facts: what each source proved, intersected.
///
/// Entry invariant: a key nothing has deposited on is ⊤ and proves nothing.
/// Exit invariant: a verdict is the kernel's, so it refuses ⊥ and it is the same
/// arithmetic the lower half of a bounds obligation runs on.
#[derive(Clone, Debug, Default)]
pub(crate) struct NonNegFacts {
    /// The per-term intervals sources deposited.
    facts: FactStore,
    /// The difference constraints the same keys stand in. Empty for a caller
    /// that deposits intervals only; the reader composes the two either way.
    diffs: Dbc,
}

impl NonNegFacts {
    /// An empty store: every term ⊤, nothing proven.
    pub(crate) fn new() -> Self {
        NonNegFacts::default()
    }

    /// Record that `source` proved `key` lies in `interval`, **intersecting**
    /// it with what is already known.
    ///
    /// A deposit never loosens, so the order sources run in cannot change the
    /// facts, and a floor from one source composes with a ceiling from another
    /// into a bracket neither concluded.
    pub(crate) fn deposit(&mut self, key: u32, interval: Interval, source: SourceTag) {
        self.facts.meet_in(key, interval, source);
    }

    /// `true` when the deposits **prove** `key >= 0`.
    ///
    /// `false` is "not proven", never "negative" — the caller keeps its check.
    pub(crate) fn proves_nonneg(&self, key: u32) -> bool {
        bounds::is_nonneg(key, self.facts.with(&self.diffs), HOPS)
    }

    /// `true` when the deposits **prove** `key >= 1`.
    ///
    /// The bound a signed `Div` / `Mod` guard rests on: a floor of one excludes
    /// both `0` (divide-by-zero) and `-1` (`INT_MIN / -1` overflow), the two
    /// trap inputs. A floor of *zero* excludes neither, which is why this is a
    /// distinct question and not [`NonNegFacts::proves_nonneg`] with a shrug.
    pub(crate) fn proves_positive(&self, key: u32) -> bool {
        bounds::lower_of(key, self.facts.with(&self.diffs), HOPS) >= 1
    }

    /// `true` when the deposits **prove** `0 <= key < len` — the whole
    /// obligation an indexed access poses, discharged from the same deposits.
    ///
    /// Asked here rather than off an interval because [`Interval::fits_index`]
    /// is the same vacuous reading in its third spelling: ⊥ fits every length.
    /// The conjunction is also the only form that licenses an elision — a floor
    /// alone bounds the *mathematical* index, and it is the ceiling beside it
    /// that confines the machine value to a representable window.
    pub(crate) fn proves_index_fits(&self, key: u32, len: i128) -> bool {
        bounds::discharge(
            &Obligation {
                index: Index::plain(key),
                bound: Bound::Const(len),
            },
            self.facts.with(&self.diffs),
            HOPS,
        )
    }
}

/// The opaque key of the caller's term `n`, shifted clear of κ0, or `None` when
/// the numbering has no room left.
///
/// `None` is the conservative answer: a term with no key is a term with no
/// deposit, hence nothing proven and every check kept.
pub(crate) fn term_key(n: u32) -> Option<u32> {
    n.checked_add(KEY_BASE)
}

/// `true` when `interval`, as deposited by `source`, **proves** `>= 0`.
///
/// The single-term shorthand for a caller holding one interval and one question
/// — the shape of every per-node answer in [`crate::hir_analyses::range`]. It runs the reader,
/// not a comparison: ⊥ is refused here exactly as it is in a many-term store.
pub(crate) fn interval_proves_nonneg(interval: Interval, source: SourceTag) -> bool {
    lone(interval, source).proves_nonneg(LONE_TERM)
}

/// `true` when `interval`, as deposited by `source`, **proves** `>= 1` — the
/// divisor question of [`NonNegFacts::proves_positive`], asked of one interval.
pub(crate) fn interval_proves_positive(interval: Interval, source: SourceTag) -> bool {
    lone(interval, source).proves_positive(LONE_TERM)
}

/// `true` when `interval`, as deposited by `source`, **proves** that every value
/// it admits is a valid index into a `len`-element array — the single-term form
/// of [`NonNegFacts::proves_index_fits`].
pub(crate) fn interval_fits_index(interval: Interval, len: i128, source: SourceTag) -> bool {
    lone(interval, source).proves_index_fits(LONE_TERM, len)
}

/// The value of `expr` when it is an integer literal the reader **proves**
/// `>= 0`, `None` otherwise.
///
/// The one place the narrowest of all non-negativity questions is answered: a
/// caller holding an expression and asking "is this a non-negative literal"
/// asks here, and a comparison written at the call site instead would be an
/// arithmetic of its own that agrees until it does not. The literal enters as
/// the same deposit and leaves through the same reader as every wider source,
/// so it cannot stop agreeing.
///
/// No cast is peeled here: `129 as i8` is `-127`, and a caller that has proven
/// its cast value-preserving peels it itself before asking (the direction that
/// keeps a guard rather than dropping one).
pub(crate) fn literal_proves_nonneg(expr: &axle_hir::expr::HirExpr) -> Option<i128> {
    let n = expr.as_int_literal()?;
    interval_proves_nonneg(Interval::constant(n), SRC_LITERAL).then_some(n)
}

/// A store holding exactly one deposit, under [`LONE_TERM`].
fn lone(interval: Interval, source: SourceTag) -> NonNegFacts {
    let mut facts = NonNegFacts::new();
    facts.deposit(LONE_TERM, interval, source);
    facts
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;
    use axle_interval::{NEG_INF, POS_INF};

    use axle_hir::expr::HirExpr;

    use super::*;

    /// The divergence this module exists for: the lattice reading calls ⊥
    /// non-negative, the reader refuses it. A test that only checked the
    /// reader's `false` would pass against a reader that answered `false` to
    /// everything, so both halves are asserted on the same value.
    #[test]
    fn test_interval_proves_nonneg_empty_interval_is_refused() {
        assert!(
            Interval::empty().is_nonneg(),
            "the lattice reading of ⊥ is vacuously non-negative"
        );
        assert!(!interval_proves_nonneg(Interval::empty(), SRC_RANGE));
    }

    /// The same divergence on the divisor question — the one that elides a
    /// signed division's guard.
    #[test]
    fn test_interval_proves_positive_empty_interval_is_refused() {
        assert!(
            Interval::empty().is_positive(),
            "the lattice reading of ⊥ is vacuously positive"
        );
        assert!(!interval_proves_positive(Interval::empty(), SRC_RANGE));
    }

    /// A crossed range denotes no value and is the other spelling of ⊥; it is
    /// refused on the same terms, so a caller cannot get a vacuous proof by
    /// building its bound the other way round.
    #[test]
    fn test_interval_proves_positive_crossed_range_is_refused() {
        assert!(!interval_proves_positive(Interval::range(5, 3), SRC_RANGE));
    }

    /// The third spelling of the same vacuous reading, on the question whose
    /// wrong answer is an out-of-bounds write rather than a lost trap.
    #[test]
    fn test_interval_fits_index_empty_interval_is_refused() {
        assert!(
            Interval::empty().fits_index(8),
            "the lattice reading of ⊥ is vacuously in bounds"
        );
        assert!(!interval_fits_index(Interval::empty(), 8, SRC_RANGE));
    }

    /// Precision is unchanged on the index obligation too: an interval inside
    /// the array still elides, one that reaches the length does not.
    #[test]
    fn test_interval_fits_index_separates_inside_from_past_the_end() {
        assert!(interval_fits_index(Interval::range(0, 7), 8, SRC_RANGE));
        assert!(!interval_fits_index(Interval::range(0, 8), 8, SRC_RANGE));
        assert!(!interval_fits_index(Interval::range(-1, 7), 8, SRC_RANGE));
        assert!(!interval_fits_index(Interval::top(), 8, SRC_RANGE));
    }

    /// Precision is unchanged on every satisfiable interval: a proven floor
    /// still proves.
    #[test]
    fn test_interval_proves_nonneg_satisfiable_floor_still_proves() {
        assert!(interval_proves_nonneg(Interval::range(0, 100), SRC_RANGE));
        assert!(interval_proves_nonneg(
            Interval::range(0, POS_INF),
            SRC_RANGE
        ));
        assert!(interval_proves_nonneg(Interval::constant(7), SRC_RANGE));
    }

    /// The two frontiers of the divisor question: a floor of one proves, a
    /// floor of zero does not (a zero divisor is still possible).
    #[test]
    fn test_interval_proves_positive_separates_one_from_zero() {
        assert!(interval_proves_positive(Interval::range(1, 100), SRC_RANGE));
        assert!(!interval_proves_positive(
            Interval::range(0, 100),
            SRC_RANGE
        ));
    }

    /// ⊤ and a negative-reaching interval prove nothing — the error cases that
    /// keep every guard.
    #[test]
    fn test_interval_proves_nonneg_unbounded_below_proves_nothing() {
        assert!(!interval_proves_nonneg(Interval::top(), SRC_RANGE));
        assert!(!interval_proves_nonneg(
            Interval::range(NEG_INF, 0),
            SRC_RANGE
        ));
        assert!(!interval_proves_nonneg(Interval::range(-1, 9), SRC_RANGE));
    }

    /// Two sources that each prove half a bracket produce the whole bracket,
    /// which neither concluded — the composition a per-consumer proof cannot
    /// reach.
    #[test]
    fn test_deposit_two_sources_compose_into_one_verdict() {
        let key = term_key(3).expect("a small term number has a key");
        let mut facts = NonNegFacts::new();
        facts.deposit(key, Interval::range(1, POS_INF), SRC_INDEX_SIGNEDNESS);
        facts.deposit(key, Interval::range(NEG_INF, 7), SRC_RANGE);
        assert!(facts.proves_nonneg(key));
        assert!(facts.proves_positive(key));
    }

    /// Contradicting deposits meet to ⊥, and ⊥ proves nothing — a defect in one
    /// of the sources must not read as a proof of everything about the term.
    #[test]
    fn test_deposit_contradicting_sources_prove_nothing() {
        let key = term_key(1).expect("a small term number has a key");
        let mut facts = NonNegFacts::new();
        facts.deposit(key, Interval::range(0, 3), SRC_RANGE);
        facts.deposit(key, Interval::range(5, 9), SRC_INDEX_SIGNEDNESS);
        assert!(!facts.proves_nonneg(key));
        assert!(!facts.proves_positive(key));
    }

    /// A term nothing deposited on is ⊤, hence unproven — the default that
    /// keeps every check.
    #[test]
    fn test_proves_nonneg_undeposited_term_proves_nothing() {
        let facts = NonNegFacts::new();
        let key = term_key(42).expect("a small term number has a key");
        assert!(!facts.proves_nonneg(key));
    }

    /// The literal reader's two frontiers. `0` proves and `-1` does not — the
    /// exact verdict the three inline `n >= 0` comparisons it replaced gave, so
    /// the routing is a change of *who answers*, not of the answer.
    #[test]
    fn test_literal_proves_nonneg_separates_zero_from_minus_one() {
        assert_eq!(literal_proves_nonneg(&int_lit(0)), Some(0));
        assert_eq!(literal_proves_nonneg(&int_lit(7)), Some(7));
        assert_eq!(literal_proves_nonneg(&int_lit(-1)), None);
    }

    /// A non-literal proves nothing here, however non-negative it may be: this
    /// reader answers about the *literal*, and a caller wanting more asks a
    /// wider source. Reddens if the arm ever starts folding.
    #[test]
    fn test_literal_proves_nonneg_non_literal_proves_nothing() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::expr::HirExprKind;
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(3)),
        );
        assert_eq!(literal_proves_nonneg(&local), None);
    }

    /// An `i128` literal helper for the reader's tests.
    fn int_lit(n: i128) -> axle_hir::expr::HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            axle_hir::expr::HirExprKind::IntLiteral(n),
        )
    }

    /// Every term key clears κ0, whose interval is the constant zero: a term
    /// numbered onto the sentinel would read as `[0, 0]` and prove itself
    /// non-negative with no deposit behind it.
    #[test]
    fn test_term_key_never_collides_with_the_sentinel() {
        assert_ne!(term_key(0), Some(SENTINEL_KEY));
        assert!(term_key(0).is_some_and(|k| k > SENTINEL_KEY));
        assert_eq!(term_key(u32::MAX), None);
    }
}
