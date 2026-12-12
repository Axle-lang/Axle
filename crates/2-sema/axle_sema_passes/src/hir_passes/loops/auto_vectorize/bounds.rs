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
//!   the index in range (`Elided`), the author waived it (`Waived`), `hi` is a
//!   literal within the constant `new T[N]` count of a local the body never
//!   re-binds (see `counts`), or the receiver names no length (`Unknown`, a
//!   bare `ptr<T>`);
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

use axle_common::span_width::SpanWidth;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, HirPrecheckWindow};

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
use axle_hir::stmt::{HirBoundsPrecheck, HirPrecheckLevel};

use crate::hir_analyses::loop_bounds_hoist::{self, nonneg_literal};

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

impl<'e> LaneSpan<'e> {
    /// The span a `lo..hi` / `lo..=hi` range expression covers.
    pub(super) fn of_range(range: &'e HirRangeBinary) -> Self {
        Self {
            lo: &range.lo,
            hi: &range.hi,
            inclusive: range.inclusive,
        }
    }

    /// `true` when either bound is a bare read of `local`.
    ///
    /// The rewrite evaluates each bound more than once — the main loop's
    /// condition and trip count, then the residual the reduction appends after
    /// folding its vector sum into the accumulator — so a bound naming a local
    /// the body writes is not the value those later reads meant.
    /// [`super::reduce`] refuses a reduction whose accumulator is such a bound.
    pub(super) fn reads_binding(self, local: LocalId) -> bool {
        self.lo.is_local(local) || self.hi.is_local(local)
    }
}

/// A buffer whose guard the vector main loop must restate as a precheck; the
/// bound is filled in when the loop is emitted.
#[derive(Clone)]
pub(super) struct OwedPrecheck {
    receiver: HirExpr,
    len_source: HirLenSource,
    /// The span's literal start: an empty span (`lo == hi`) traps on nothing.
    start: i64,
}

impl OwedPrecheck {
    /// The precheck against `end`, the exclusive end of the vector span: one
    /// level from the literal start, stepping by one, the index the bare
    /// induction. `literal` mints the start's two copies, each with an id of
    /// its own.
    pub(super) fn against(
        &self,
        end: HirExpr,
        literal: &mut dyn FnMut(i128) -> HirExpr,
    ) -> HirBoundsPrecheck {
        let mut precheck = HirBoundsPrecheck {
            receiver: self.receiver.clone(),
            len_source: self.len_source,
            levels: vec![HirPrecheckLevel {
                first: literal(i128::from(self.start)),
                limit: end,
                step: 1,
                stride: 1,
            }],
            base: literal(i128::from(self.start)),
            window: HirPrecheckWindow::default(),
            extent: 1,
            // The vector body indexes by the bare induction, an exact integer.
            index_limit: None,
            width: SpanWidth::default(),
        };
        precheck.width = loop_bounds_hoist::width_of(&precheck);
        precheck
    }
}

/// The prechecks vectorising `buffers` across `span` owes, or `None` when the
/// loop must stay scalar — a guard is owed and `lo` could be negative.
///
/// `counts` is the map [`BufferCounts::trusted`](axle_sema_facts::place::counts::BufferCounts::trusted)
/// builds for this function: the constant counts of the bindings the body never
/// re-binds. The raw field cannot stand in for it — `HirLocal::static_buf_count`
/// names the **declaring** buffer, so a local now holding a smaller buffer still
/// advertises the first one's count.
/// Read raw, it makes a literal span look covered, drops the precheck the scalar
/// access still owes, and the lanes write past the buffer where the scalar loop
/// would have trapped.
pub(super) fn owed_prechecks(
    buffers: &[IndexedBuffer<'_>],
    span: LaneSpan<'_>,
    counts: &HashMap<LocalId, u64>,
) -> Option<Vec<OwedPrecheck>> {
    let owed_buffers: Vec<&IndexedBuffer<'_>> = buffers
        .iter()
        .filter(|b| owes_a_guard(b, span, counts))
        .collect();
    if owed_buffers.is_empty() {
        return Some(Vec::new());
    }
    let start = nonneg_literal(span.lo).and_then(|v| i64::try_from(v).ok())?;
    Some(
        owed_buffers
            .into_iter()
            .map(|b| OwedPrecheck {
                receiver: b.receiver.clone(),
                len_source: b.len_source,
                start,
            })
            .collect(),
    )
}

/// Whether the scalar access to `buffer` emitted a guard the vector lanes
/// would drop.
///
/// An `Unknown` length source owes nothing whatever `check` says: its access
/// emits no guard, and a precheck on it aborts codegen with
/// `HOISTED_PRECHECK_LENGTH_UNSTAMPED`.
fn owes_a_guard(
    buffer: &IndexedBuffer<'_>,
    span: LaneSpan<'_>,
    counts: &HashMap<LocalId, u64>,
) -> bool {
    if matches!(buffer.len_source, HirLenSource::Unknown) {
        return false;
    }
    match buffer.check {
        BoundsCheckPolicy::Elided | BoundsCheckPolicy::Waived => false,
        BoundsCheckPolicy::Checked => !constant_count_covers(buffer.receiver, span, counts),
    }
}

/// `true` when `receiver` is a local with a constant `new T[N]` count and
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
    nonneg_literal(span.lo).is_some() && end.is_some_and(|e| e <= count)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::{ArraySize, HirType};

    use axle_hir::expr::{HirAssignExpr, HirLValue};
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_sema_facts::place::counts::BufferCounts;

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
        BufferCounts::of(&HirBlock::new(Vec::new(), Span::dummy()), locals).trusted()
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
            len_source: HirLenSource::Header,
        }
    }

    fn span<'e>(lo: &'e HirExpr, hi: &'e HirExpr) -> LaneSpan<'e> {
        LaneSpan {
            lo,
            hi,
            inclusive: false,
        }
    }

    fn cast_i64_zero() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                expr: Box::new(lit(0)),
                to: HirType::I64,
                kind: axle_hir_core::ops::CastKind::IntWidening,
                signedness: Default::default(),
                narrowing_fit: Default::default(),
            }),
        )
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

    /// `(0 as i64)..n`, the stdlib's `i64` range: the start is read through the
    /// widening cast.
    #[test]
    fn test_owed_prechecks_widening_cast_lower_bound_is_accepted() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let n = array(HirExprKind::Param(ParamId::new(1)));
        let zero = cast_i64_zero();
        let owed = owed_prechecks(
            &[buffer(&a, BoundsCheckPolicy::Checked)],
            span(&zero, &n),
            &counts_of(&[]),
        )
        .expect("a widening-cast literal-zero start admits a precheck");
        assert_eq!(owed.len(), 1);
        assert_eq!(owed[0].start, 0);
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
        let counts = BufferCounts::of(&rebinding(0), &locals).trusted();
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

    /// A `ptr<T>` receiver has no guard to drop; a precheck on it aborts codegen.
    #[test]
    fn test_owed_prechecks_checked_ptr_receiver_owes_nothing() {
        let buf = array(HirExprKind::Local(LocalId::new(0)));
        let mut indexed = buffer(&buf, BoundsCheckPolicy::Checked);
        indexed.len_source = HirLenSource::Unknown;
        let (zero, hi) = (lit(0), lit(64));
        assert!(
            owed_prechecks(&[indexed], span(&zero, &hi), &counts_of(&[]))
                .is_some_and(|o| o.is_empty())
        );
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
