//! `llvm.assume` over an integer's proven range, stated in the value's own
//! width and reading.
//!
//! A bound is a mathematical integer; the compare LLVM sees is a bit pattern at
//! a width, read signed or unsigned. Between the two sit three ways to state a
//! falsehood that still verifies: a bound the width cannot hold truncates to a
//! different number (`200` at `i8` is `-56`); an unsigned bound compared with a
//! signed predicate flips sign above the midpoint (`u8` `255` is `-1`, so
//! `v <= 255` becomes `v <= -1`); and `assume(false)` is not an error to LLVM
//! but licence to delete every path through the call. So the bounds are checked
//! against the value's window *before* anything is emitted, and the predicate is
//! chosen from the reading the caller states.
//!
//! A bound equal to the window's own edge says nothing the type does not, and
//! emits nothing.
//!
//! Entry: a positioned builder, the declared `llvm.assume`, an integer value
//! of at most 64 bits. Exit: zero, one or two assumes, or a refusal with the
//! block untouched.

use super::window::WIDTH_HAS_NO_WINDOW;
use super::{
    CallArgs, FnBuilder, Function, IntCmp, IntWindow, IrError, IrResult, OrderRel, Signedness,
    Value,
};

/// The value is not an integer, so it has no range to assume.
const NOT_AN_INTEGER: &str = "assume_int_in_range: the value is not an integer";
/// A bound is not a value of the integer's width in the stated reading.
const BOUND_OUTSIDE_WINDOW: &str =
    "assume_int_in_range: a bound is not a value of the integer's width and reading";
/// The lower bound exceeds the upper one: the range is empty.
const EMPTY_RANGE: &str = "assume_int_in_range: the lower bound exceeds the upper bound";
/// The value is a constant the assumed bound excludes: the compare folds to
/// `false`, and `llvm.assume(false)` licenses deleting every path through it —
/// the UB this door exists to prevent.
const ASSUMED_RANGE_CONTRADICTED: &str =
    "assume_int_in_range: the value is a constant the assumed bound excludes";

/// The names the two compares of a range assumption carry.
pub struct RangeAssumeLabels<'a> {
    /// Names the compare against the lower bound.
    pub lower: &'a str,
    /// Names the compare against the upper bound.
    pub upper: &'a str,
}

/// A non-empty range of mathematical integers: a lower bound and an optional
/// upper one. Whether a value's width holds them is the door's question, since
/// only the value knows its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntBounds {
    lo: i128,
    hi: Option<i128>,
}

impl IntBounds {
    /// `lo <= value` and, when `hi` is `Some`, `value <= hi`.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `lo > hi`: the range holds no value, and
    /// assuming it would license deleting every path through the call.
    pub fn new(lo: i128, hi: Option<i128>) -> IrResult<Self> {
        match hi {
            Some(hi) if lo > hi => Err(IrError::shape_detail(EMPTY_RANGE, format!("{lo} > {hi}"))),
            _ => Ok(Self { lo, hi }),
        }
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Assume `value` lies in `bounds`, reading `value` as `reading`.
    ///
    /// `assume` is the module's declared `void(i1)` intrinsic: declaration is
    /// module state and stays with the back end, as for every other intrinsic.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `value` is not an integer, is wider than 64
    /// bits, when a bound is not a value of its width in `reading` (`200` at
    /// a signed `i8`, `-1` at an unsigned one), or when `value` is a constant
    /// the bound excludes — a folded-false compare, never a stated one.
    /// Nothing is emitted in any of those cases.
    pub fn assume_int_in_range(
        &self,
        assume: Function<'ctx>,
        value: Value<'ctx>,
        bounds: IntBounds,
        reading: Signedness,
        labels: &RangeAssumeLabels<'_>,
    ) -> IrResult<()> {
        let IntBounds { lo, hi } = bounds;
        let value = value
            .as_int()
            .ok_or_else(|| IrError::shape(NOT_AN_INTEGER))?;
        let bits = value.bits();
        let window = match reading {
            Signedness::Signed => IntWindow::signed(bits),
            Signedness::Unsigned => IntWindow::unsigned(bits),
        };
        let window =
            window.ok_or_else(|| IrError::shape_detail(WIDTH_HAS_NO_WINDOW, format!("i{bits}")))?;
        for bound in std::iter::once(lo).chain(hi) {
            if !window.holds(bound) {
                return Err(IrError::shape_detail(
                    BOUND_OUTSIDE_WINDOW,
                    format!(
                        "{bound} is not an i{bits}: {}..={} read {reading:?}",
                        window.min, window.max
                    ),
                ));
            }
        }

        let lower = (lo != window.min).then_some((OrderRel::Ge, lo, labels.lower));
        let upper = hi
            .filter(|hi| *hi != window.max)
            .map(|hi| (OrderRel::Le, hi, labels.upper));
        for (rel, bound, name) in lower.into_iter().chain(upper) {
            let holds = self.int_compare(
                IntCmp::ordered(rel, reading),
                value,
                self.const_exact(value.repr(), bound)?,
                name,
            )?;
            // A bound the value's type already satisfies states nothing the
            // type does not, and `llvm.assume(true)` is pure noise.
            if holds.is_const_true() {
                continue;
            }
            // A compare folded to `false` is a proof the bound is contradicted,
            // not a hypothesis: emitting `llvm.assume(false)` would license
            // deleting every path through the call — the UB the module `//!`
            // claims this door exists to prevent. It is refused, nothing emitted.
            if holds.is_const_false() {
                return Err(IrError::shape_detail(
                    ASSUMED_RANGE_CONTRADICTED,
                    format!("the value is proven outside {bound}"),
                ));
            }
            // The call answers nothing, so it is emitted unnamed: naming a void
            // call is what makes LLVM append `.N` suffixes to an unused value.
            self.call(assume, &CallArgs::new().and(holds.as_int()), "")?;
        }
        Ok(())
    }
}
