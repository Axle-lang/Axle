//! What the vector rewrite owes each buffer's bounds guard.
//!
//! The vector `Load` / `Store` builtins carry no per-access guard: they are
//! `BoundsCheckPolicy::Elided` by contract. A scalar access that *was*
//! guarded therefore cannot simply be rewritten into one — the trap it would
//! have raised becomes a read or a write past the buffer, with no `unsafe`
//! anywhere. So each buffer the loop indexes is asked what its scalar access
//! was stamped, and the answer is one of two:
//!
//! - **nothing owed** — the scalar access emitted no guard either: sema proved
//!   the index in range (`Elided`), the author waived it (`Waived`), or `hi`
//!   is a literal within the constant `malloc<T>(N)` count of a local the body
//!   never re-binds (see `counts`);
//! - **a precheck** — the vector main loop carries a `HirBoundsPrecheck`
//!   against the buffer's length, emitted once after its induction is seeded.
//!   It traps when the span the vector loop covers leaves the buffer, which is
//!   exactly when the scalar loop would have trapped inside that span; the trap
//!   is raised before the first lane instead of at the offending element, the
//!   same lift `loop_bounds_hoist` makes. The scalar tail keeps its own guards.
//!
//! A precheck bounds the span from above only, so it is admissible only when
//! the span cannot start below zero: `lo` must be a non-negative literal.
//! Anything else leaves the loop scalar.

use std::collections::HashMap;

use axle_hir::{BoundsCheckPolicy, HirBoundsPrecheck, HirExpr, HirExprKind, HirLenSource, LocalId};

/// One buffer an indexed read or write of the loop goes through, with the
/// guard policy and length source its scalar access was stamped with.
#[derive(Clone, Copy)]
pub(super) struct IndexedBuffer<'e> {
    pub(super) receiver: &'e HirExpr,
    pub(super) check: BoundsCheckPolicy,
    pub(super) len_source: HirLenSource,
}

/// The span the vector main loop is about to cover: `[lo, hi)`, or
/// `[lo, hi]` when `inclusive`.
#[derive(Clone, Copy)]
pub(super) struct LaneSpan<'e> {
    pub(super) lo: &'e HirExpr,
    pub(super) hi: &'e HirExpr,
    pub(super) inclusive: bool,
}

/// A buffer whose guard the vector main loop must restate as a precheck; the
/// bound is filled in when the loop is emitted.
#[derive(Clone)]
pub(super) struct OwedPrecheck {
    receiver: HirExpr,
    len_source: HirLenSource,
}

impl OwedPrecheck {
    /// The precheck against `bound`, the exclusive end of the vector span.
    pub(super) fn against(&self, bound: HirExpr) -> HirBoundsPrecheck {
        HirBoundsPrecheck {
            receiver: self.receiver.clone(),
            bound,
            len_source: self.len_source,
        }
    }
}

/// The prechecks vectorising `buffers` across `span` owes, or `None` when the
/// loop must stay scalar — a guard is owed and `lo` could be negative.
///
/// `counts` is the map [`axle_hir_facts::place::counts::trusted_buf_counts`]
/// builds for this function: the constant counts of the bindings the body never
/// re-binds. The raw field cannot stand in for it — `HirLocal::static_buf_count`
/// names the **declaring** buffer, and the analysis that clears it on a local
/// the body re-binds (`hir_analyses::buf_count`) runs after every transform, so
/// a local now holding a smaller buffer still advertises the first one's count.
/// Read raw, it makes a literal span look covered, drops the precheck the scalar
/// access still owes, and the lanes write past the buffer where the scalar loop
/// would have trapped.
pub(super) fn owed_prechecks(
    buffers: &[IndexedBuffer<'_>],
    span: LaneSpan<'_>,
    counts: &HashMap<LocalId, u64>,
) -> Option<Vec<OwedPrecheck>> {
    let owed: Vec<OwedPrecheck> = buffers
        .iter()
        .filter(|b| owes_a_guard(b, span, counts))
        .map(|b| OwedPrecheck {
            receiver: b.receiver.clone(),
            len_source: b.len_source,
        })
        .collect();
    if owed.is_empty() || non_negative_literal(span.lo) {
        Some(owed)
    } else {
        None
    }
}

/// Whether the scalar access to `buffer` emitted a guard the vector lanes
/// would drop.
fn owes_a_guard(
    buffer: &IndexedBuffer<'_>,
    span: LaneSpan<'_>,
    counts: &HashMap<LocalId, u64>,
) -> bool {
    match buffer.check {
        BoundsCheckPolicy::Elided | BoundsCheckPolicy::Waived => false,
        BoundsCheckPolicy::Checked => !constant_count_covers(buffer.receiver, span, counts),
    }
}

/// `true` when `receiver` is a local with a constant `malloc<T>(N)` count and
/// the span is literal and inside `[0, N)` — the access lowering would have
/// left unguarded had it asked.
fn constant_count_covers(
    receiver: &HirExpr,
    span: LaneSpan<'_>,
    counts: &HashMap<LocalId, u64>,
) -> bool {
    let HirExprKind::Local(id) = &receiver.kind else {
        return false;
    };
    let Some(count) = counts.get(id).copied() else {
        return false;
    };
    let Some(hi) = span.hi.as_int_literal().and_then(|h| u64::try_from(h).ok()) else {
        return false;
    };
    let end = if span.inclusive {
        hi.checked_add(1)
    } else {
        Some(hi)
    };
    non_negative_literal(span.lo) && end.is_some_and(|e| e <= count)
}

fn non_negative_literal(e: &HirExpr) -> bool {
    e.as_int_literal().is_some_and(|v| v >= 0)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, HirAssignExpr, HirBlock, HirLValue, HirLocal, HirNodeId, HirStmt, HirStmtKind,
        HirType, LocalId, ParamId,
    };

    use axle_hir_facts::place::counts::trusted_buf_counts;

    use super::*;

    fn lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn array(kind: HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            kind,
        )
    }

    fn local_with_count(id: u32, count: Option<u64>) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            static_buf_count: count,
            ..HirLocal::default()
        }
    }

    /// The counts of a body that writes nothing — the single-assignment case.
    fn counts_of(locals: &[HirLocal]) -> HashMap<LocalId, u64> {
        trusted_buf_counts(&HirBlock::new(Vec::new(), Span::dummy()), locals)
    }

    /// A body that re-binds local `id`.
    fn rebinding(id: u32) -> HirBlock {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(lit(0)),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        )
    }

    fn buffer(receiver: &HirExpr, check: BoundsCheckPolicy) -> IndexedBuffer<'_> {
        IndexedBuffer {
            receiver,
            check,
            len_source: HirLenSource::default(),
        }
    }

    fn span<'e>(lo: &'e HirExpr, hi: &'e HirExpr) -> LaneSpan<'e> {
        LaneSpan {
            lo,
            hi,
            inclusive: false,
        }
    }

    /// `fn sum(a : i32[], n : i32)` indexing `a[i]` for `i of 0..n`: the
    /// scalar read is guarded and nothing bounds `n` by `a.length`, so the
    /// vector loop owes a precheck. Treating a parameter as "unguarded" was
    /// the premise that read `a[0..96]` of a four-element array.
    #[test]
    fn test_owed_prechecks_checked_param_buffer_owes_a_precheck() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let n = array(HirExprKind::Param(ParamId::new(1)));
        let zero = lit(0);
        let owed = owed_prechecks(
            &[buffer(&a, BoundsCheckPolicy::Checked)],
            span(&zero, &n),
            &counts_of(&[]),
        )
        .expect("a literal-zero start admits a precheck");
        assert_eq!(owed.len(), 1);
    }

    /// A local with no constant count is guarded like any other buffer.
    #[test]
    fn test_owed_prechecks_checked_local_without_count_owes_a_precheck() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, None)];
        let (zero, hi) = (lit(0), lit(16));
        let owed = owed_prechecks(
            &[buffer(&a, BoundsCheckPolicy::Checked)],
            span(&zero, &hi),
            &counts_of(&locals),
        )
        .expect("a literal-zero start admits a precheck");
        assert_eq!(owed.len(), 1);
    }

    /// A literal span inside the constant count is the access lowering leaves
    /// unguarded, so nothing is owed; one past it is guarded.
    #[test]
    fn test_owed_prechecks_constant_count_covers_a_literal_span() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, Some(8))];
        let counts = counts_of(&locals);
        let zero = lit(0);
        let within = [buffer(&a, BoundsCheckPolicy::Checked)];
        let (eight, ten) = (lit(8), lit(10));
        assert!(owed_prechecks(&within, span(&zero, &eight), &counts).is_some_and(|o| o.is_empty()));
        assert!(owed_prechecks(&within, span(&zero, &ten), &counts).is_some_and(|o| o.len() == 1));
        let inclusive = LaneSpan {
            lo: &zero,
            hi: &eight,
            inclusive: true,
        };
        assert!(owed_prechecks(&within, inclusive, &counts).is_some_and(|o| o.len() == 1));
    }

    /// A local the body re-binds keeps the *declaring* buffer's count on the
    /// field: the repair that clears it is an analysis, and every transform
    /// runs before every analysis. Trusting it here reads a literal span as
    /// covered by a buffer the local no longer names and drops the precheck —
    /// the vector lanes then write past the shorter buffer, where the scalar
    /// access still traps against its header.
    #[test]
    fn test_owed_prechecks_rebound_local_owes_a_precheck() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, Some(64))];
        let counts = trusted_buf_counts(&rebinding(0), &locals);
        assert_eq!(counts.get(&LocalId::new(0)), None);
        let (zero, hi) = (lit(0), lit(32));
        let owed = owed_prechecks(
            &[buffer(&a, BoundsCheckPolicy::Checked)],
            span(&zero, &hi),
            &counts,
        )
        .expect("a literal-zero start admits a precheck");
        assert_eq!(owed.len(), 1);
    }

    /// A guard sema already proved away, or one the author waived, is not owed.
    #[test]
    fn test_owed_prechecks_elided_and_waived_owe_nothing() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let n = array(HirExprKind::Param(ParamId::new(1)));
        for check in [BoundsCheckPolicy::Elided, BoundsCheckPolicy::Waived] {
            assert!(
                owed_prechecks(&[buffer(&a, check)], span(&n, &n), &counts_of(&[]))
                    .is_some_and(|o| o.is_empty())
            );
        }
    }

    /// A precheck bounds the span from above only: with a start that could
    /// be negative, an owed guard leaves the loop scalar.
    #[test]
    fn test_owed_prechecks_runtime_start_with_an_owed_guard_stays_scalar() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let lo = array(HirExprKind::Param(ParamId::new(1)));
        let hi = lit(64);
        assert!(owed_prechecks(
            &[buffer(&a, BoundsCheckPolicy::Checked)],
            span(&lo, &hi),
            &counts_of(&[])
        )
        .is_none());
    }
}
