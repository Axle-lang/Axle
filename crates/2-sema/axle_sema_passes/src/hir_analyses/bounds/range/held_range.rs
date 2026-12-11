//! The ends of a range held in a binding.
//!
//! `let r = 0..4; for (i of r) { … }` lowers to loops whose headers read `r.start`
//! and `r.end`, so the interval of an end is the interval of the `lo` / `hi` the
//! binding was initialised from — as long as nothing can change `r` in between.
//! A range local the body never reassigns or takes the address of
//! ([`RangeCtx::held_ranges`]) holds one range for its whole life, and a reader
//! of one of its ends answers what that range's end was proven to be.
//!
//! Entry: the declaration's initialiser has been evaluated. Exit: the environment
//! carries one interval per end under a synthetic key (see [`RangeEnd::slot`]), so
//! the join and the widening of a loop head treat an end like any other tracked
//! value. An end that cannot be stated stays ⊤, and a key the numbering has no room
//! for is no key: the read answers nothing and the caller falls back to ⊤.

use axle_hir_core::ids::LocalId;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_facts::int::ty_range::{fit_or_top, int_type_range};

use super::env::{env_get, env_set, Env};
use super::eval_pure::eval_pure;
use super::narrow::condition_is_write_free;
use super::RangeCtx;

/// First environment key of the range-end slots: above every parameter slot
/// (`env::param_slot`), which starts at `1 << 31` and spans fewer than `1 << 30`
/// parameters, and far above any local a body declares.
const RANGE_SLOT_BASE: u32 = 3 << 30;

/// The slots a range occupies: one per end.
const ENDS_PER_RANGE: u32 = 2;

/// The position of `start` among a range value's fields
/// (`axle_hir_core::naming::RANGE_FIELD_NAMES`).
const START_FIELD: u32 = 0;

/// The position of `end` among a range value's fields.
const END_FIELD: u32 = 1;

/// One bound of a range value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RangeEnd {
    Start,
    End,
}

impl RangeEnd {
    /// The end the field `index` of a range value names; the third field,
    /// `inclusive`, is no bound.
    fn of_field(index: u32) -> Option<Self> {
        match index {
            START_FIELD => Some(RangeEnd::Start),
            END_FIELD => Some(RangeEnd::End),
            _ => None,
        }
    }

    /// The environment key holding this end of the range local `range`, or `None`
    /// when the numbering has no room for it.
    fn slot(self, range: LocalId) -> Option<LocalId> {
        let own = range.0.checked_mul(ENDS_PER_RANGE)?;
        let offset = match self {
            RangeEnd::Start => 0,
            RangeEnd::End => 1,
        };
        RANGE_SLOT_BASE
            .checked_add(own)?
            .checked_add(offset)
            .map(LocalId::new)
    }
}

impl RangeCtx {
    /// File the interval of each end of the range `init` into `env`, when `local`
    /// is a held range initialised from a `lo..hi` whose two ends are plain
    /// reads: an end that writes would be read here after its own write.
    ///
    /// An end is confined to the element type, as a store into a local is: a
    /// `lo` wider than the element would wrap on its way into the range value.
    pub(super) fn bind_held_range(&self, env: &mut Env, local: LocalId, init: &HirExpr) {
        if !self.held_ranges.contains(&local) {
            return;
        }
        let HirExprKind::RangeBinary(range) = &init.kind else {
            return;
        };
        if !condition_is_write_free(&range.lo) || !condition_is_write_free(&range.hi) {
            return;
        }
        let element = init.ty.range_elem().and_then(int_type_range);
        for (end, bound) in [(RangeEnd::Start, &range.lo), (RangeEnd::End, &range.hi)] {
            let Some(slot) = end.slot(local) else {
                continue;
            };
            let held = match eval_pure(self, env, bound) {
                interval if interval.is_empty() => Interval::top(),
                interval => fit_or_top(interval, element),
            };
            env_set(env, self, slot, held);
        }
    }

    /// The interval of the end that field `field` of `range` names, when `range`
    /// is a held range local and the field is one of its ends.
    pub(super) fn held_range_end(
        &self,
        env: &Env,
        range: &HirExpr,
        field: u32,
    ) -> Option<Interval> {
        let HirExprKind::Local(local) = range.kind else {
            return None;
        };
        if !self.held_ranges.contains(&local) {
            return None;
        }
        let slot = RangeEnd::of_field(field)?.slot(local)?;
        Some(env_get(env, self, slot))
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::naming::RANGE_INCLUSIVE_FIELD;
    use axle_hir_core::stamp::PassId;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{BoundsCheckPolicy, RangeSignedness};

    use axle_hir::expr::HirRangeBinary;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;
    use crate::tests::analyze_code_without_transforms;
    use crate::Transform;

    const RANGE: LocalId = LocalId(3);

    /// The bounds policy of every index of the one function `f`, in source order,
    /// with the pass that concluded it.
    struct Checks(Vec<(BoundsCheckPolicy, PassId)>);

    impl HirVisit for Checks {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Index(i) = &expr.kind {
                self.0.push((i.check.value, i.check.by));
            }
            walk_hir_expr(self, expr);
        }
    }

    fn checks_of(source: &str) -> Vec<(BoundsCheckPolicy, PassId)> {
        let program = analyze_code_without_transforms(
            source,
            &[Transform::AutoVectorize, Transform::InlineTrivial],
        )
        .expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "f")
            .expect("the fixture declares `f`");
        let mut checks = Checks(Vec::new());
        checks.visit_block(&f.body);
        checks.0
    }

    #[test]
    fn test_for_of_over_a_held_range_elides_the_bounds_check_it_proves() {
        let checks = checks_of(
            "fn f() : i32 { let a = [1, 2, 3, 4]; let r = 0..4; var s : i32 = 0; \
             for (i of r) { s += a[i]; } return s; }",
        );
        assert!(
            checks.contains(&(BoundsCheckPolicy::Elided, PassId::Range)),
            "the exclusive arm indexes within [0, 4): {checks:?}"
        );
    }

    #[test]
    fn test_for_of_over_a_held_range_one_past_the_array_keeps_the_check() {
        let checks = checks_of(
            "fn f() : i32 { let a = [1, 2, 3, 4]; let r = 0..5; var s : i32 = 0; \
             for (i of r) { s += a[i]; } return s; }",
        );
        assert!(
            !checks.contains(&(BoundsCheckPolicy::Elided, PassId::Range)),
            "the range proof must not clear an index that reaches 4 into four cells: {checks:?}"
        );
    }

    #[test]
    fn test_for_of_over_a_reassigned_range_keeps_the_check() {
        let checks = checks_of(
            "fn f() : i32 { let a = [1, 2, 3, 4]; var r = 0..4; r = 0..9; var s : i32 = 0; \
             for (i of r) { s += a[i]; } return s; }",
        );
        assert!(
            !checks.contains(&(BoundsCheckPolicy::Elided, PassId::Range)),
            "a range written after its declaration is not the one it was declared with: \
             {checks:?}"
        );
    }

    fn int(n: i128) -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::FIRST,
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        ))
    }

    /// `lo..hi` typed as a range over `i32`.
    fn range_of(lo: Box<HirExpr>, hi: Box<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::FIRST,
            Span::dummy(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo,
                hi,
                signedness: RangeSignedness::MixedSigned,
            }),
        )
    }

    fn reading_of(local: LocalId) -> HirExpr {
        HirExpr::new(
            HirNodeId::FIRST,
            Span::dummy(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::Local(local),
        )
    }

    fn holding(local: LocalId) -> RangeCtx {
        RangeCtx {
            held_ranges: [local].into_iter().collect(),
            ..RangeCtx::for_test(Default::default())
        }
    }

    #[test]
    fn test_bind_held_range_files_each_end_of_a_literal_range() {
        let ctx = holding(RANGE);
        let mut env = Env::new();
        ctx.bind_held_range(&mut env, RANGE, &range_of(int(0), int(4)));
        let read = reading_of(RANGE);
        assert_eq!(
            ctx.held_range_end(&env, &read, START_FIELD),
            Some(Interval::constant(0))
        );
        assert_eq!(
            ctx.held_range_end(&env, &read, END_FIELD),
            Some(Interval::constant(4))
        );
    }

    #[test]
    fn test_held_range_end_inclusive_flag_is_no_bound() {
        let ctx = holding(RANGE);
        let mut env = Env::new();
        ctx.bind_held_range(&mut env, RANGE, &range_of(int(0), int(4)));
        assert_eq!(
            ctx.held_range_end(&env, &reading_of(RANGE), RANGE_INCLUSIVE_FIELD),
            None
        );
    }

    #[test]
    fn test_bind_held_range_local_not_held_is_not_bound() {
        let ctx = RangeCtx::for_test(Default::default());
        let mut env = Env::new();
        ctx.bind_held_range(&mut env, RANGE, &range_of(int(0), int(4)));
        assert_eq!(
            ctx.held_range_end(&env, &reading_of(RANGE), END_FIELD),
            None
        );
    }

    #[test]
    fn test_held_range_end_of_another_local_reads_nothing() {
        let ctx = holding(RANGE);
        let mut env = Env::new();
        ctx.bind_held_range(&mut env, RANGE, &range_of(int(0), int(4)));
        let other = LocalId::new(RANGE.0 + 1);
        assert_eq!(
            ctx.held_range_end(&env, &reading_of(other), END_FIELD),
            None
        );
    }

    #[test]
    fn test_bind_held_range_end_wider_than_the_element_is_top() {
        let ctx = holding(RANGE);
        let mut env = Env::new();
        let past_i32 = i128::from(i32::MAX) + 1;
        ctx.bind_held_range(&mut env, RANGE, &range_of(int(0), int(past_i32)));
        let read = reading_of(RANGE);
        assert_eq!(
            ctx.held_range_end(&env, &read, START_FIELD),
            Some(Interval::constant(0))
        );
        assert_eq!(
            ctx.held_range_end(&env, &read, END_FIELD),
            Some(Interval::top())
        );
    }

    #[test]
    fn test_slot_of_an_unnumberable_local_is_none() {
        assert_eq!(RangeEnd::End.slot(LocalId::new(u32::MAX)), None);
        assert!(RangeEnd::Start.slot(RANGE).is_some());
        assert_ne!(RangeEnd::Start.slot(RANGE), RangeEnd::End.slot(RANGE));
    }
}
