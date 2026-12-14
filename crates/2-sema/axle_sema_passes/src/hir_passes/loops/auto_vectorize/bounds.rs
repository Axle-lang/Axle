//! What the vector rewrite owes each buffer's bounds guard — the HIR half.
//!
//! The vector `Load` / `Store` builtins carry no per-access guard: they are
//! `BoundsCheckPolicy::Elided` by contract. A scalar access that *was* guarded
//! therefore cannot simply be rewritten into one — the trap it would have
//! raised becomes a read or a write past the buffer, with no `unsafe`
//! anywhere. The engine decides *whether* the loop restates its guards and from
//! where; this file answers the two questions only the stamps can:
//!
//! - **was the scalar access guarded?** [`ScalarAccess::guard_owed`]: not when sema
//!   proved the index (`Elided`), the author waived it (`Waived`), the receiver
//!   names no length (`Unknown`, a bare `ptr<T>`), or the receiver is a local
//!   with a constant `new T[N]` count, or a parameter whose caller grants one,
//!   that the literal span stays inside;
//! - **what is the restated guard?** [`BufferSite::precheck`]: one
//!   `HirBoundsPrecheck` per guarded access, against the end of the whole
//!   range, emitted once after the induction is seeded. It traps when the range
//!   leaves the buffer, which is exactly when the scalar loop would have
//!   trapped inside it — raised before the first lane instead of at the
//!   offending element, the lift `loop_bounds_hoist` makes too. The relational
//!   bounds analysis discharges it when the range's end is bounded by the
//!   buffer's length.

use axle_common::span_width::SpanWidth;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, HirPrecheckWindow};
use axle_interval::RangeInclusion;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBoundsPrecheck, HirPrecheckLevel};

use axle_sema_facts::place::counts::{BufferCount, BufferCounts};
use axle_sema_kernel::vectorize::{GuardOwed, OwedAccess};

use crate::hir_analyses::loop_bounds_hoist::{self, nonneg_literal};

/// The span the vector main loop is about to cover: `[lo, hi)`, or
/// `[lo, hi]` when `inclusion` is inclusive.
#[derive(Clone, Copy)]
pub(super) struct LaneSpan<'e> {
    pub(super) lo: &'e HirExpr,
    pub(super) hi: &'e HirExpr,
    pub(super) inclusion: RangeInclusion,
}

/// One scalar access of the loop, with the stamps its guard was decided from.
pub(super) struct ScalarAccess<'e> {
    pub(super) check: BoundsCheckPolicy,
    pub(super) len_source: HirLenSource,
    pub(super) receiver: &'e HirExpr,
    /// Elements one iteration advances the access: 1 for a plain element, the
    /// record width for a member of an interleaved record.
    pub(super) stride: i64,
    /// Elements from the induction the access sits at, or the member of its
    /// record it reads.
    pub(super) offset: i64,
}

impl ScalarAccess<'_> {
    /// Whether the scalar access emitted a guard the vector lanes would drop,
    /// and when it did not, whether a literal span proves its indices in range.
    ///
    /// An `Unknown` length source owes nothing whatever `check` says: its access
    /// emits no guard, and a precheck on it aborts codegen with
    /// `HOISTED_PRECHECK_LENGTH_UNSTAMPED`.
    ///
    /// `counts` is the door
    /// [`BufferCounts::of_function`] builds for this function: the constant
    /// counts of the locals and parameters the body never re-binds. The raw
    /// `HirLocal::static_buf_count` cannot stand in for it — it names the
    /// **declaring** buffer, so a local now holding a smaller one still
    /// advertises the first one's count, which would make a literal span look
    /// covered and drop a precheck the scalar access still owes.
    pub(super) fn guard_owed(&self, span: LaneSpan<'_>, counts: &BufferCounts) -> GuardOwed {
        if matches!(self.len_source, HirLenSource::Unknown) {
            return GuardOwed::Nothing;
        }

        match self.check {
            BoundsCheckPolicy::Elided | BoundsCheckPolicy::Waived => GuardOwed::Nothing,
            BoundsCheckPolicy::Checked => match self.constant_count_covers(span, counts) {
                true => GuardOwed::Proven,
                false => GuardOwed::Precheck,
            },
        }
    }

    /// `true` when the receiver is a local with a constant `new T[N]` count, or
    /// a parameter whose caller grants one, and every index the span reaches,
    /// scaled by the stride and shifted by the offset, is inside `[0, N)` — the
    /// access lowering would have left unguarded had it asked.
    ///
    /// The first element must exist, and the one-past bound may sit at `count`.
    fn constant_count_covers(&self, span: LaneSpan<'_>, counts: &BufferCounts) -> bool {
        let Some(BufferCount::Trusted(count)) = counts.receiver_count(&self.receiver.kind) else {
            return false;
        };

        let (Some(first), Some(last)) = (nonneg_literal(span.lo), span.hi.as_int_literal()) else {
            return false;
        };

        let end = match span.inclusion {
            RangeInclusion::Inclusive => last.checked_add(1),
            RangeInclusion::Exclusive => Some(last),
        };

        let count = i128::from(count);
        let first_index = first
            .saturating_mul(i128::from(self.stride))
            .saturating_add(i128::from(self.offset));
        let first_in_range = first_index >= 0 && first_index < count;
        first_in_range && end.is_some_and(|end| self.one_past_last_read(end) <= count)
    }

    /// One past the last element the vector loop reads when the induction
    /// stops before `end`.
    ///
    /// A record member is read by one wide load covering the whole record
    /// range, whatever member the lanes name; a plain element ends at
    /// `end - 1 + offset`.
    fn one_past_last_read(&self, end: i128) -> i128 {
        match self.stride {
            1 => end.saturating_add(i128::from(self.offset)),
            record => end.saturating_mul(i128::from(record)),
        }
    }
}

/// One buffer the loop reads or writes: the place and where its length is read.
pub(super) struct BufferSite {
    pub(super) receiver: HirExpr,
    pub(super) len_source: HirLenSource,
}

impl BufferSite {
    /// The guard of the access `owed`, restated against `end`, the
    /// exclusive end of the whole range: one level from the literal
    /// `start`, stepping by one and moving the index by the access's stride.
    /// `literal` mints the start's two copies, each with an id of its own.
    pub(super) fn precheck(
        &self,
        owed: OwedAccess,
        start: i64,
        end: HirExpr,
        literal: &mut dyn FnMut(i128) -> HirExpr,
    ) -> HirBoundsPrecheck {
        let first_index = i128::from(start) * i128::from(owed.stride) + i128::from(owed.offset);
        let mut precheck = HirBoundsPrecheck {
            receiver: self.receiver.clone(),
            len_source: self.len_source,
            levels: vec![HirPrecheckLevel {
                first: literal(i128::from(start)),
                limit: end,
                step: 1,
                stride: i64::from(owed.stride),
            }],
            base: literal(first_index),
            window: HirPrecheckWindow::default(),
            extent: owed.elements_read(),
            // The vector body indexes by the induction plus a literal, an exact
            // integer.
            index_limit: None,
            width: SpanWidth::default(),
        };
        precheck.width = loop_bounds_hoist::width_of(&precheck);
        precheck
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::{ArraySize, HirType};

    use axle_hir::expr::{HirAssignExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirFunction, HirLocal};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_sema_facts::place::counts::BufferCounts;
    use axle_sema_kernel::vectorize::BufferId;

    use super::*;

    /// The elements a caller grants the array parameter the fixtures read.
    const GRANTED_COUNT: u64 = 64;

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
    fn counts_of(locals: &[HirLocal]) -> BufferCounts {
        BufferCounts::of(&HirBlock::new(Vec::new(), Span::dummy()), locals)
    }

    /// A body that assigns `target`.
    fn writing(target: HirLValue) -> HirBlock {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(lit(0)),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        )
    }

    /// A body that re-binds local `id`.
    fn rebinding(id: u32) -> HirBlock {
        writing(HirLValue::Local(LocalId::new(id)))
    }

    /// A function whose caller grants parameter 0 [`GRANTED_COUNT`] elements.
    fn granted_function(body: HirBlock) -> HirFunction {
        HirFunction {
            body,
            entry_buffer_counts: BTreeMap::from([(ParamId::new(0), GRANTED_COUNT)]),
            ..Default::default()
        }
    }

    fn access(receiver: &HirExpr, check: BoundsCheckPolicy) -> ScalarAccess<'_> {
        ScalarAccess {
            check,
            len_source: HirLenSource::Header,
            receiver,
            stride: 1,
            offset: 0,
        }
    }

    fn span<'e>(lo: &'e HirExpr, hi: &'e HirExpr) -> LaneSpan<'e> {
        LaneSpan {
            lo,
            hi,
            inclusion: RangeInclusion::Exclusive,
        }
    }

    /// `fn sum(a : i32[], n : i32)` indexing `a[i]` for `i of 0..n`: the
    /// scalar read is guarded and nothing bounds `n` by `a.length`, so the
    /// vector loop owes a guard. A parameter read as unguarded would let the
    /// lanes read past a short array.
    #[test]
    fn test_guard_owed_checked_param_buffer_owes_a_precheck() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let n = array(HirExprKind::Param(ParamId::new(1)));
        let zero = lit(0);
        let owed =
            access(&a, BoundsCheckPolicy::Checked).guard_owed(span(&zero, &n), &counts_of(&[]));
        assert_eq!(owed, GuardOwed::Precheck);
    }

    /// A local with no constant count is guarded like any other buffer.
    #[test]
    fn test_guard_owed_checked_local_without_count_owes_a_precheck() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, None)];
        let (zero, hi) = (lit(0), lit(16));
        let owed = access(&a, BoundsCheckPolicy::Checked)
            .guard_owed(span(&zero, &hi), &counts_of(&locals));
        assert_eq!(owed, GuardOwed::Precheck);
    }

    /// A literal span inside the constant count is the access lowering leaves
    /// unguarded, so nothing is owed; one past it is guarded.
    #[test]
    fn test_guard_owed_constant_count_covers_a_literal_span() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, Some(8))];
        let counts = counts_of(&locals);
        let zero = lit(0);
        let scalar = access(&a, BoundsCheckPolicy::Checked);
        let (eight, ten) = (lit(8), lit(10));
        assert_eq!(
            scalar.guard_owed(span(&zero, &eight), &counts),
            GuardOwed::Proven
        );
        assert_eq!(
            scalar.guard_owed(span(&zero, &ten), &counts),
            GuardOwed::Precheck
        );
        let inclusive = LaneSpan {
            lo: &zero,
            hi: &eight,
            inclusion: RangeInclusion::Inclusive,
        };
        assert_eq!(scalar.guard_owed(inclusive, &counts), GuardOwed::Precheck);
    }

    /// A member of a record reads `stride * i + member`: the last index of eight
    /// records of three is `3 * 7 + 2`, so twenty-four elements cover it and
    /// twenty-three do not.
    #[test]
    fn test_guard_owed_a_strided_access_is_covered_by_its_last_record() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let (zero, eight) = (lit(0), lit(8));
        let mut scalar = access(&a, BoundsCheckPolicy::Checked);
        scalar.stride = 3;
        scalar.offset = 2;
        let whole = [local_with_count(0, Some(24))];
        assert_eq!(
            scalar.guard_owed(span(&zero, &eight), &counts_of(&whole)),
            GuardOwed::Proven
        );
        let short = [local_with_count(0, Some(23))];
        assert_eq!(
            scalar.guard_owed(span(&zero, &eight), &counts_of(&short)),
            GuardOwed::Precheck
        );
    }

    /// A member below the last one does not shorten the read: one wide load
    /// covers the whole record range, so eight records of three need `3 * 8`
    /// elements whatever member the lanes name. Twenty-three leaves the last
    /// record's tail unread by the scalar access and read by the wide load.
    #[test]
    fn test_guard_owed_a_low_member_still_reads_to_the_last_record() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let (zero, eight) = (lit(0), lit(8));
        let mut scalar = access(&a, BoundsCheckPolicy::Checked);
        scalar.stride = 3;
        scalar.offset = 0;
        let short = [local_with_count(0, Some(23))];
        assert_eq!(
            scalar.guard_owed(span(&zero, &eight), &counts_of(&short)),
            GuardOwed::Precheck
        );
        let whole = [local_with_count(0, Some(24))];
        assert_eq!(
            scalar.guard_owed(span(&zero, &eight), &counts_of(&whole)),
            GuardOwed::Proven
        );
    }

    /// A precheck's `extent` reaches the last element the access reads, not the
    /// index it names: a record member is loaded as one record-wide vector, so
    /// the guard covers `stride - member` elements past it.
    #[test]
    fn test_precheck_extent_reaches_the_last_element_of_a_record() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let site = BufferSite {
            receiver: a,
            len_source: HirLenSource::Header,
        };
        let record = OwedAccess {
            buffer: BufferId(0),
            stride: 3,
            offset: 1,
        };
        let precheck = site.precheck(record, 0, lit(8), &mut |n| lit(n));
        assert_eq!(precheck.extent, 2, "3 - 1 elements past the member");

        let element = OwedAccess {
            buffer: BufferId(0),
            stride: 1,
            offset: -2,
        };
        let precheck = site.precheck(element, 0, lit(8), &mut |n| lit(n));
        assert_eq!(precheck.extent, 1);
    }

    /// An access shifted past the end is no longer covered by the count.
    #[test]
    fn test_guard_owed_an_offset_past_the_constant_count_owes_a_precheck() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, Some(8))];
        let counts = counts_of(&locals);
        let (zero, eight) = (lit(0), lit(8));
        let mut scalar = access(&a, BoundsCheckPolicy::Checked);
        scalar.offset = 1;
        assert_eq!(
            scalar.guard_owed(span(&zero, &eight), &counts),
            GuardOwed::Precheck
        );
    }

    /// A local the body re-binds keeps the *declaring* buffer's count on the
    /// field: trusting it here reads a literal span as covered by a buffer the
    /// local no longer names and drops the precheck — the vector lanes then
    /// write past the shorter buffer, where the scalar access still traps
    /// against its header.
    #[test]
    fn test_guard_owed_rebound_local_owes_a_precheck() {
        let a = array(HirExprKind::Local(LocalId::new(0)));
        let locals = [local_with_count(0, Some(64))];
        let counts = BufferCounts::of(&rebinding(0), &locals);
        assert_eq!(counts.count(LocalId::new(0)), Some(BufferCount::Rebound));
        let (zero, hi) = (lit(0), lit(32));
        let owed = access(&a, BoundsCheckPolicy::Checked).guard_owed(span(&zero, &hi), &counts);
        assert_eq!(owed, GuardOwed::Precheck);
    }

    /// A parameter whose caller grants a count reads like a declared local: a
    /// literal span inside it owes nothing, one past it still does.
    #[test]
    fn test_guard_owed_granted_param_count_covers_a_literal_span() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let counts = BufferCounts::of_function(&granted_function(HirBlock::empty(Span::dummy())));
        let zero = lit(0);
        let scalar = access(&a, BoundsCheckPolicy::Checked);
        let (inside, past) = (
            lit(i128::from(GRANTED_COUNT)),
            lit(i128::from(GRANTED_COUNT) + 1),
        );
        assert_eq!(
            scalar.guard_owed(span(&zero, &inside), &counts),
            GuardOwed::Proven
        );
        assert_eq!(
            scalar.guard_owed(span(&zero, &past), &counts),
            GuardOwed::Precheck
        );
    }

    /// The grant is true at entry only: a body that re-binds the parameter may
    /// hold a shorter buffer by the time the lanes run.
    #[test]
    fn test_guard_owed_rebound_param_owes_a_precheck() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let body = writing(HirLValue::Param(ParamId::new(0)));
        let counts = BufferCounts::of_function(&granted_function(body));
        assert_eq!(
            counts.param_count(ParamId::new(0)),
            Some(BufferCount::Rebound)
        );
        let (zero, hi) = (lit(0), lit(8));
        let owed = access(&a, BoundsCheckPolicy::Checked).guard_owed(span(&zero, &hi), &counts);
        assert_eq!(owed, GuardOwed::Precheck);
    }

    /// A guard sema already proved away, or one the author waived, is not owed.
    #[test]
    fn test_guard_owed_elided_and_waived_owe_nothing() {
        let a = array(HirExprKind::Param(ParamId::new(0)));
        let n = array(HirExprKind::Param(ParamId::new(1)));
        for check in [BoundsCheckPolicy::Elided, BoundsCheckPolicy::Waived] {
            let owed = access(&a, check).guard_owed(span(&n, &n), &counts_of(&[]));
            assert_eq!(owed, GuardOwed::Nothing);
        }
    }

    /// A `ptr<T>` receiver has no guard to drop; a precheck on it aborts codegen.
    #[test]
    fn test_guard_owed_checked_ptr_receiver_owes_nothing() {
        let buf = array(HirExprKind::Local(LocalId::new(0)));
        let mut scalar = access(&buf, BoundsCheckPolicy::Checked);
        scalar.len_source = HirLenSource::Unknown;
        let (zero, hi) = (lit(0), lit(64));
        assert_eq!(
            scalar.guard_owed(span(&zero, &hi), &counts_of(&[])),
            GuardOwed::Nothing
        );
    }
}
