//! The entry door: a HIR counted loop becomes the engine's description.
//!
//! Entry: the statements of one block and the position of the one the walk met.
//! Exit: an [`Entered`] — the engine's [`Loop`] and the [`LoopSite`] the exit
//! door rebuilds from — or the refusal of a statement that is not a loop this
//! pass describes. This is the only place the pass reads a loop's HIR to learn
//! what it computes; the verdict on it is the engine's, so nothing here says
//! "vectorisable".
//!
//! Two loop forms are counted: a `for … of` over a range, and a `while` that
//! steps a counter by one (`counted`), which this door reads as the same
//! `(first, bound)` range so the engine sees one vocabulary.
//!
//! What the door translates, not decides:
//!
//! ```text
//!   HIR                                   engine vocabulary
//!   d[i] = a[i] * s + b[i]          ──►   Store(Load, Invariant, Binary, Load)
//!   let t = a[i];  … t …            ──►   Let(temp) … Temp(temp) …
//!   if (c) { d[i] = x } else { … }  ──►   Store(Select(Compare, x, …))
//!   acc = acc + x[i]                ──►   Reduce(Add)
//!   if (x[i] > m) { m = x[i]; }     ──►   Reduce(Max)
//!   match k[i] { 0 => a, _ => b }   ──►   Select(Compare(Eq, k, 0), a, b)
//!   s[3 * i + 1]                    ──►   Load(member 1 of a record of 3)
//! ```

mod branch;
mod counted;
mod describer;
mod expr;
mod fold;
mod index;
mod matched;
mod stmt;

use axle_diagnostics::Span;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::{HirBlock, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind};
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::RangeSignedness;
use axle_sema_kernel::vectorize::{
    Bounds, BufferId, Counter, DistinctPair, Loop, Residual, Start, Trip,
};

use crate::hir_analyses::loop_bounds_hoist::nonneg_literal;
use crate::hir_passes::loops::auto_vectorize::bounds::{BufferSite, LaneSpan};
use crate::hir_passes::loops::auto_vectorize::refusal::{
    Refusal, NOT_A_FOR_OF_RANGE, NOT_A_RANGE, NO_COUNTER_TYPE_ON_RANGE,
    VECTORIZATION_DISABLED_BY_HINT,
};
use crate::hir_passes::loops::auto_vectorize::site::{Entered, LoopSite};
use crate::hir_passes::loops::auto_vectorize::Vectorizer;
use counted::CountedWhile;
use describer::{id_of, Describer};

/// A counted loop however it was written: the pieces the description and the
/// exit door are both built from.
struct Counted<'l> {
    induction: LocalId,
    counter_ty: &'l HirType,
    lo: &'l HirExpr,
    hi: &'l HirExpr,
    inclusive: bool,
    signedness: RangeSignedness,
    body: &'l HirBlock,
    span: Span,
    /// The local a counted `while` leaves its final value in.
    counter_after: Option<LocalId>,
}

impl Vectorizer<'_> {
    /// Translate the loop at `stmts[at]` into the engine's vocabulary.
    ///
    /// The one door in: nothing else of the pass reads a loop's HIR to ask what
    /// it computes. A `while` is read with the statement before it, which seeds
    /// its counter.
    pub(super) fn enter_at(&mut self, stmts: &[HirStmt], at: usize) -> Result<Entered, Refusal> {
        let stmt = stmts.get(at).ok_or_else(Refusal::inconsistent)?;

        if matches!(stmt.kind, HirStmtKind::While(_)) {
            return self.enter_counted_while(stmts, at);
        }
        self.enter(stmt)
    }

    /// The `while` at `stmts[at]` as the range its counter walks, over an
    /// induction of its own: the counter stays an ordinary local, which the exit
    /// door sets once the loops have run.
    fn enter_counted_while(&mut self, stmts: &[HirStmt], at: usize) -> Result<Entered, Refusal> {
        let counted = CountedWhile::of(stmts, at)?;
        let induction = self.fresh_induction().ok_or_else(Refusal::exhausted)?;
        let counted = counted.with_induction(induction);
        Ok(self.describe(Counted {
            induction,
            counter_ty: &counted.counter_ty,
            lo: &counted.lo,
            hi: &counted.hi,
            inclusive: counted.inclusive,
            signedness: RangeSignedness::default(),
            body: &counted.body,
            span: counted.span,
            counter_after: Some(counted.counter),
        }))
    }

    /// An id for an induction no `HirLocal` backs, as a `for … of` binds its own.
    /// `None` when the `u32` id space is exhausted.
    fn fresh_induction(&mut self) -> Option<LocalId> {
        self.fresh_local_id()
    }

    /// Translate a `for … of` over a range.
    fn enter(&self, stmt: &HirStmt) -> Result<Entered, Refusal> {
        let HirStmtKind::ForOf(HirForOfStmt {
            pattern,
            iterable,
            body,
            meta,
            ..
        }) = &stmt.kind
        else {
            return Err(Refusal::shape(NOT_A_FOR_OF_RANGE));
        };

        if meta.forbids_vectorization() {
            return Err(Refusal::shape(VECTORIZATION_DISABLED_BY_HINT));
        }

        let induction = match pattern {
            HirForPattern::Identifier(id) => *id,
            HirForPattern::Destructure(_) => return Err(Refusal::names_no_induction()),
        };

        let HirExprKind::RangeBinary(range) = &iterable.kind else {
            return Err(Refusal::shape(NOT_A_RANGE));
        };

        let HirType::Range(counter_ty) = &iterable.ty else {
            return Err(Refusal::shape(NO_COUNTER_TYPE_ON_RANGE));
        };

        Ok(self.describe(Counted {
            induction,
            counter_ty,
            lo: &range.lo,
            hi: &range.hi,
            inclusive: range.inclusive,
            signedness: range.signedness,
            body,
            span: stmt.span,
            counter_after: None,
        }))
    }

    /// The engine's description of a counted loop and the pieces the exit door
    /// rebuilds it from.
    fn describe(&self, counted: Counted<'_>) -> Entered {
        let Counted {
            induction,
            counter_ty,
            lo,
            hi,
            inclusive,
            signedness,
            body,
            span,
            counter_after,
        } = counted;
        let written = body.binding_writes();
        let bounds = bounds_of(lo, hi, &written);

        let mut describer = Describer::new(
            induction,
            written,
            LaneSpan { lo, hi, inclusive },
            &self.counts,
            self.locals.as_slice(),
        );
        describer.describe_body(body);
        let distinct = self.distinct_buffers(&describer.buffers);

        let description = Loop {
            trip: trip_of(lo, hi, RangeEnd::of(inclusive)),
            start: start_of(lo),
            counter: counter_of(counter_ty),
            bounds,
            residual: Residual::MayOverlap,
            nodes: describer.nodes,
            stmts: describer.stmts,
            distinct,
        };

        let site = LoopSite {
            induction,
            counter_ty: counter_ty.clone(),
            lo: lo.clone(),
            hi: hi.clone(),
            inclusive,
            range_signedness: signedness,
            body: body.clone(),
            span,
            invariants: describer.invariants,
            buffers: describer.buffers,
            accumulators: describer.accumulator_sites,
            counter_after,
            prechecked: describer.prechecked,
        };
        Entered { description, site }
    }

    /// The buffer pairs provably backed by different allocations. Two buffers
    /// are distinct only when both are bare locals the function's alias map
    /// traces to different fresh allocations; any other pair may overlap.
    fn distinct_buffers(&self, buffers: &[BufferSite]) -> Vec<DistinctPair> {
        let locals: Vec<Option<LocalId>> = buffers
            .iter()
            .map(|site| site.receiver.reads_local())
            .collect();
        let mut pairs = Vec::new();

        for (first, a) in locals.iter().enumerate() {
            for (second, b) in locals.iter().enumerate().skip(first + 1) {
                let (Some(a), Some(b)) = (a, b) else {
                    continue;
                };

                if self.aliases.provably_distinct(*a, *b) {
                    pairs.push(DistinctPair {
                        first: BufferId(id_of(first)),
                        second: BufferId(id_of(second)),
                    });
                }
            }
        }
        pairs
    }
}

/// Whether the last value of a range is one the loop visits.
#[derive(Clone, Copy)]
enum RangeEnd {
    /// `lo..hi`: `hi` is not visited.
    Exclusive,
    /// `lo..=hi`: `hi` is visited.
    Inclusive,
}

impl RangeEnd {
    /// The end a range's `inclusive` flag names.
    fn of(inclusive: bool) -> Self {
        match inclusive {
            true => RangeEnd::Inclusive,
            false => RangeEnd::Exclusive,
        }
    }
}

/// The iteration count, when both bounds are literals.
fn trip_of(lo: &HirExpr, hi: &HirExpr, end: RangeEnd) -> Trip {
    let inclusive = match end {
        RangeEnd::Inclusive => true,
        RangeEnd::Exclusive => false,
    };

    match axle_hir::query::trip_count::const_trip_count(lo, hi, inclusive) {
        Some(count) => Trip::Constant(count),
        None => Trip::Runtime,
    }
}

/// The counter's type as the engine reasons about the arithmetic of an index
/// built from it: only a signed integer carries a no-overflow claim.
fn counter_of(counter_ty: &HirType) -> Counter {
    match counter_ty.int_kind() {
        Some(kind) if kind.is_signed() => Counter::Signed { bits: kind.bits() },
        Some(_) | None => Counter::Other,
    }
}

/// The first value, when it is a non-negative literal a guard can name.
fn start_of(lo: &HirExpr) -> Start {
    match nonneg_literal(lo).and_then(|value| i64::try_from(value).ok()) {
        Some(value) => Start::Literal(value),
        None => Start::Unknown,
    }
}

/// Whether the bounds may be read again: the rewrite reads each in the vector
/// loop's condition, its guards and the remainder, so each is a plain read of a
/// literal, a local or a parameter the body never writes.
fn bounds_of(lo: &HirExpr, hi: &HirExpr, written: &BindingWrites) -> Bounds {
    let bounds: [&HirExpr; 2] = [lo, hi];
    let mut verdict = Bounds::Stable;

    for bound in bounds {
        let pure = bound.reads_local().is_some()
            || bound.reads_param().is_some()
            || bound.as_int_literal().is_some();
        if !pure {
            return Bounds::NotDuplicable;
        }

        if written.rewrites(bound) {
            verdict = Bounds::WrittenByLoop;
        }
    }
    verdict
}
