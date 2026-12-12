//! The range guard: constrain a value to a window its own width can leave.
//!
//! [`super::bounds`] holds the index guard, whose window is `[0, len)` and
//! whose single unsigned compare covers both ends. A value narrowed into a
//! smaller type has neither property: the window is the target type's, both
//! ends can be missed independently, and which of them *can* be missed is a
//! question about the two widths — a `u32` source cannot fall below a `u8`'s
//! floor, an `i64` source can miss both ends of an `i8`.
//!
//! That question is arithmetic over two windows, not a decision about the
//! program, which is why it is answered here rather than at a lowering site
//! spelling out `const_int` and `IntPredicate` by hand. What the caller keeps
//! is what the kernel has no view on: which symbol aborts, what it is told,
//! and how cold the abort path is.

use crate::builder::SignFill;
use crate::builder::{
    FnBuilder, GuardAbort, GuardLabels, Instruction, Int, IntCmp, IrResult, OrderRel, Signedness,
    SplitLabels,
};

/// The refusal a width past 64 bits earns from a door that needs the window it
/// has none of: the bounds no longer fit the `u64`-taking constant door, so the
/// [`IntWindow`] constructors answer `None` and this is what the caller names.
pub(in crate::builder) const WIDTH_HAS_NO_WINDOW: &str = "no window for a width past 64 bits";

/// The inclusive range of values an integer type holds, at a width wide
/// enough for every one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntWindow {
    /// The lowest value the type holds.
    pub min: i128,
    /// The highest value the type holds.
    pub max: i128,
}

impl IntWindow {
    /// The window `[min, max]`.
    pub fn new(min: i128, max: i128) -> Self {
        Self { min, max }
    }

    /// Whether `self` holds every value of `other` — the pair for which a
    /// range guard emits nothing, because no value can miss a bound.
    pub fn holds_all_of(self, other: Self) -> bool {
        self.min <= other.min && self.max >= other.max
    }

    /// Whether `value` is one of the values `self` holds.
    pub fn holds(self, value: i128) -> bool {
        self.min <= value && value <= self.max
    }

    /// The values an `bits`-wide integer holds when it is read **signed**.
    ///
    /// `None` past 64 bits: the bounds no longer fit an `i128` for every
    /// width, and every consumer here mints through LLVM's `u64`-taking
    /// constant door anyway.
    pub fn signed(bits: u32) -> Option<Self> {
        (1..=64).contains(&bits).then(|| {
            let half = 1i128 << (bits - 1);
            Self::new(-half, half - 1)
        })
    }

    /// The values an `bits`-wide integer holds when it is read **unsigned**.
    pub fn unsigned(bits: u32) -> Option<Self> {
        (1..=64)
            .contains(&bits)
            .then(|| Self::new(0, (1i128 << bits) - 1))
    }

    /// The values an `bits`-wide integer holds under **either** reading —
    /// `[-128, 255]` at eight bits.
    ///
    /// An LLVM integer type carries a width and no signedness, so this is the
    /// only window that answers "can this type hold this value" without the
    /// caller first stating a reading it may not have. `0xFF` and `-1` are both
    /// eight-bit values; a rule that admitted one and refused the other would
    /// reject writing a byte.
    ///
    /// It is the same union the front end's provable-truncation refusal takes,
    /// and deliberately so: a constant codegen mints and a cast sema refuses
    /// answer to one definition of "fits", or the two disagree about a program
    /// that reached the back end.
    pub fn either_reading(bits: u32) -> Option<Self> {
        let signed = Self::signed(bits)?;
        let unsigned = Self::unsigned(bits)?;
        Some(Self::new(
            signed.min.min(unsigned.min),
            signed.max.max(unsigned.max),
        ))
    }
}

/// The names a range guard's blocks and compares carry.
///
/// Two compare names, one per bound: they land in the IR a reader is looking
/// at, and "which end did it miss" is the only thing that distinguishes them.
pub struct WindowGuardLabels<'a> {
    /// Names the compare against the window's floor.
    pub low_compare: &'a str,
    /// Names the compare against the window's ceiling.
    pub high_compare: &'a str,
    /// The two blocks, composed for [`GuardLabels`]'s reason: a guard is a
    /// split plus its compares and its call.
    pub split: SplitLabels<'a>,
    /// Names the call inside the abort block.
    pub abort_call: &'a str,
}

/// What a range guard emitted: the branch of each bound the source can miss,
/// in emission order.
///
/// The branches are handed back rather than annotated: how cold an abort path
/// is, is a judgement about the program, which this module has no view on.
/// Whether a check is *wanted* at all is settled before the call, by
/// [`IntWindow::holds_all_of`] — one reading of "this cannot fail", asked
/// where the caller can still decline, rather than a second one counted out
/// of what was emitted.
pub struct WindowGuard<'ctx> {
    /// One per bound the source can miss, in emission order.
    pub branches: Vec<Instruction<'ctx>>,
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Trap unless `value` — every value of which lies in `source` — also lies
    /// in `target`.
    ///
    /// One compare per bound `source` can actually miss, each with its own
    /// abort block, rather than one `or` of two: the abort path is cold and
    /// ends in `unreachable`, so a second branch costs nothing an execution
    /// takes, and each names the bound it caught in the IR.
    ///
    /// The compares run in `value`'s own width, against `target`'s bounds
    /// materialised into it, and take their predicates from `signed` — the
    /// source's reading, because a negative `i32` must compare *below* a
    /// `u8`'s zero, where an unsigned predicate would read it as a very large
    /// value. That case is the one a checked narrowing exists for.
    ///
    /// The builder is left where execution continues, on the path where every
    /// compare was false.
    pub fn guard_int_window(
        &self,
        value: Int<'ctx>,
        source: IntWindow,
        target: IntWindow,
        of: Signedness,
        labels: WindowGuardLabels<'_>,
        abort: GuardAbort<'ctx, '_>,
    ) -> IrResult<WindowGuard<'ctx>> {
        let width = value.repr();
        let misses = [
            // A source that starts at or above the window's floor cannot fall
            // below it: the compare would be a branch on a constant false.
            (target.min > source.min).then(|| {
                (
                    IntCmp::ordered(OrderRel::Lt, of),
                    target.min,
                    labels.low_compare,
                )
            }),
            (target.max < source.max).then(|| {
                (
                    IntCmp::ordered(OrderRel::Gt, of),
                    target.max,
                    labels.high_compare,
                )
            }),
        ];
        let mut guard = WindowGuard {
            branches: Vec::new(),
        };
        for (pred, bound, compare) in misses.into_iter().flatten() {
            // `const_int` takes the bound's bits; the sign flag only says how
            // a value narrower than the requested width is filled out, and the
            // cast from `i128` has already produced those bits.
            let bound = self.const_bits(width, bound as u64, SignFill::of_signed(bound));
            let bad = self.int_compare(pred, value, bound, compare)?;
            let emitted = self.guard_condition(
                // The guard is about `value`; the evidence it mints is
                // therefore about `value` and cannot be carried to a GEP index.
                value,
                bad,
                GuardLabels {
                    compare,
                    split: labels.split,
                    abort_call: labels.abort_call,
                },
                GuardAbort {
                    panic_fn: abort.panic_fn,
                    args: abort.args,
                },
            )?;
            guard.branches.extend(emitted.branch);
        }
        Ok(guard)
    }
}
