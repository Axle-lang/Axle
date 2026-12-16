//! The horizontal reduction of a float lane bundle, as a fixed halving tree.
//!
//! The language fixes the order of a float `sum` / `max` / `min`: the low half
//! of the bundle is combined lane by lane with the high half, and the result is
//! folded again, until one lane is left. On `f32x8`:
//!
//! ```text
//! [x0 x1 x2 x3 | x4 x5 x6 x7]        lanes i and i + 4
//!   └──────────┬──────────┘
//! [x0∘x4  x1∘x5 | x2∘x6  x3∘x7]       lanes i and i + 2
//!   └──────────┬──────────┘
//! [(x0∘x4)∘(x2∘x6) | (x1∘x5)∘(x3∘x7)] lanes 0 and 1
//!   └──────────┬──────────┘
//!            answer
//! ```
//!
//! Why a tree the compiler spells out rather than an `llvm.vector.reduce.*`:
//! the ordered `fadd` reduction is a serial chain of `lanes` dependent adds,
//! the unordered one leaves the association to the back end (so the bits
//! change with the target), and the `fmax` / `fmin` reductions answer a NaN by
//! a rule the scalar `max` does not follow. Splitting halves is also the
//! cheapest sequence every vector unit has — an extract of the high half, or a
//! shuffle within one register — so the fixed order costs nothing over the
//! fastest free one.
//!
//! The pairwise `max` is `a > b ? a : b` and `min` is `a < b ? a : b`, the
//! scalar rule of `f32.max` / `f32.min`: on x86 that compare-and-select is one
//! `maxps` / `minps`, which answer exactly that.

use inkwell::types::VectorType;

use axle_common::IntBits;

use crate::builder::sealed::Wraps;
use crate::builder::{FastMath, FloatCmp, FnBuilder, IrError, IrResult, Value, Vector};

/// The pairwise combination each step of a [`FnBuilder::fold_lanes`] applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneFold {
    /// `a + b` — a horizontal sum.
    Add,
    /// `a > b ? a : b` — a horizontal maximum, by the scalar `max` rule.
    Max,
    /// `a < b ? a : b` — a horizontal minimum, by the scalar `min` rule.
    Min,
}

/// What a fold refuses to reduce. Every other bundle gets its answer.
const LANES_NOT_A_POWER_OF_TWO: &str =
    "fold_lanes: the lane count is not a power of two, so it has no halving tree";
const LANES_NOT_FLOAT: &str = "fold_lanes: the lanes are not floats";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Reduce the float bundle `v` to one lane by the halving tree, stamping
    /// `flags` on every add and compare it emits.
    ///
    /// Refuses a lane count that is not a power of two and an integer bundle,
    /// as values: sema admits neither on a float reduction, so a refusal is a
    /// back end handed a shape it never asked for.
    pub fn fold_lanes(
        &self,
        v: Vector<'ctx>,
        fold: LaneFold,
        flags: FastMath,
        name: &str,
    ) -> IrResult<Value<'ctx>> {
        let lanes = v.repr().lanes();

        if !lanes.is_power_of_two() {
            return Err(IrError::shape(LANES_NOT_A_POWER_OF_TWO));
        }

        if v.repr().element().as_float().is_none() {
            return Err(IrError::shape(LANES_NOT_FLOAT));
        }

        let mut bundle = v;
        let mut width = lanes;
        while width > 1 {
            let half = width / 2;
            let low = self.lane_run(bundle, 0, half, name)?;
            let high = self.lane_run(bundle, half, half, name)?;
            bundle = self.combine_lanes(low, high, fold, flags, name)?;
            width = half;
        }

        let first = self.const_int(IntBits::B32, 0)?;
        self.extract_element(bundle, first, name)
    }

    /// The `count` lanes of `v` starting at `start`, as their own bundle.
    fn lane_run(
        &self,
        v: Vector<'ctx>,
        start: u32,
        count: u32,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        let picks = (start..start + count)
            .map(|lane| {
                self.const_int(IntBits::B32, i128::from(lane))
                    .map(|index| index.llvm())
            })
            .collect::<IrResult<Vec<_>>>()?;
        let mask = Vector::wrap(VectorType::const_vector(&picks));
        self.shuffle_vector(v, v, mask, name)
    }

    /// `fold` applied lane by lane to `low` and `high`: one step of the tree,
    /// and the whole of a lane-wise float min or max, which pairs two bundles
    /// by the same scalar rule the reduction does.
    ///
    /// Refuses an integer bundle, as [`Self::fold_lanes`] does: the pairing
    /// is the float `max` / `min` rule, and an integer lane has its own.
    pub fn combine_lanes(
        &self,
        low: Vector<'ctx>,
        high: Vector<'ctx>,
        fold: LaneFold,
        flags: FastMath,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        if low.repr().element().as_float().is_none() {
            return Err(IrError::shape(LANES_NOT_FLOAT));
        }

        match fold {
            LaneFold::Add => {
                let sum = self.float_add(low, high, name)?;
                Value::from(sum).stamp_fast_math(flags);
                Ok(sum)
            }
            LaneFold::Max => self.select_lanes(FloatCmp::Gt, low, high, flags, name),
            LaneFold::Min => self.select_lanes(FloatCmp::Lt, low, high, flags, name),
        }
    }

    /// `low` where `picked` holds lane by lane, `high` elsewhere: the pairwise
    /// float max or min, one ordered compare and one select.
    fn select_lanes(
        &self,
        picked: FloatCmp,
        low: Vector<'ctx>,
        high: Vector<'ctx>,
        flags: FastMath,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        let low_wins = self.vector_float_compare(picked, low, high, name)?;
        Value::from(low_wins).stamp_fast_math(flags);
        self.blend(low_wins, low, high, name)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::LaneFold;
    use crate::builder::{with_fn_builder, FastMath, FloatBits, IrError};

    const LANES: u32 = 8;
    const STEPS: usize = 3;

    fn count(ir: &str, needle: &str) -> usize {
        ir.matches(needle).count()
    }

    /// Eight lanes fold in three halving steps — two half-extracting shuffles
    /// and one add per step — and the answer is lane 0 of the last bundle. No
    /// `llvm.vector.reduce` survives, so the order is the one written here.
    #[test]
    fn test_fold_lanes_add_of_eight_lanes_is_three_halving_steps() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().float(FloatBits::B32), LANES)
                .expect("f32x8 is a vector");
            let v = fb.load(bundle, base, "v").expect("load emits");
            fb.fold_lanes(v, LaneFold::Add, FastMath::NONE, "sum")
                .expect("an f32x8 folds");
            let ir = module.ir_text();
            assert_eq!(count(&ir, "fadd <"), STEPS, "{ir}");
            assert_eq!(count(&ir, "shufflevector"), 2 * STEPS, "{ir}");
            assert!(
                ir.contains(
                    "shufflevector <8 x float> %v, <8 x float> %v, <4 x i32> <i32 4, i32 5, i32 6, i32 7>"
                ),
                "{ir}"
            );
            assert!(ir.contains("extractelement <1 x float>"), "{ir}");
            assert!(!ir.contains("llvm.vector.reduce"), "{ir}");
        });
    }

    /// The pairwise max is `a > b ? a : b`, lane by lane: an ordered `ogt`
    /// compare and a `select` taking the low half where it wins.
    #[test]
    fn test_fold_lanes_max_is_an_ordered_greater_compare_and_a_select() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().float(FloatBits::B64), 4)
                .expect("f64x4 is a vector");
            let v = fb.load(bundle, base, "v").expect("load emits");
            fb.fold_lanes(v, LaneFold::Max, FastMath::NONE, "max")
                .expect("an f64x4 folds");
            let ir = module.ir_text();
            assert_eq!(count(&ir, "fcmp ogt"), 2, "{ir}");
            assert_eq!(count(&ir, "select <"), 2, "{ir}");
            assert!(!ir.contains("fcmp olt"), "{ir}");
        });
    }

    #[test]
    fn test_fold_lanes_min_is_an_ordered_less_compare_and_a_select() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().float(FloatBits::B32), 4)
                .expect("f32x4 is a vector");
            let v = fb.load(bundle, base, "v").expect("load emits");
            fb.fold_lanes(v, LaneFold::Min, FastMath::NONE, "min")
                .expect("an f32x4 folds");
            let ir = module.ir_text();
            assert_eq!(count(&ir, "fcmp olt"), 2, "{ir}");
            assert!(!ir.contains("fcmp ogt"), "{ir}");
        });
    }

    /// The flags reach every step, not only the last: under `@float(fast)`
    /// each add of the tree carries them.
    #[test]
    fn test_fold_lanes_stamps_the_flags_on_every_step() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().float(FloatBits::B32), LANES)
                .expect("f32x8 is a vector");
            let v = fb.load(bundle, base, "v").expect("load emits");
            fb.fold_lanes(v, LaneFold::Add, FastMath::ALL, "sum")
                .expect("an f32x8 folds");
            let ir = module.ir_text();
            assert_eq!(count(&ir, "fadd fast <"), STEPS, "{ir}");
        });
    }

    #[test]
    fn test_fold_lanes_refuses_an_integer_bundle() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().int(IntBits::B32), 4)
                .expect("i32x4 is a vector");
            let v = fb.load(bundle, base, "v").expect("load emits");
            let refused = fb.fold_lanes(v, LaneFold::Add, FastMath::NONE, "sum");
            assert!(matches!(refused, Err(IrError::Shape { .. })), "{refused:?}");
            assert!(!module.ir_text().contains("shufflevector"));
        });
    }

    #[test]
    fn test_fold_lanes_refuses_a_lane_count_with_no_halving_tree() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().float(FloatBits::B32), 3)
                .expect("a three-lane bundle is a vector");
            let v = fb.load(bundle, base, "v").expect("load emits");
            let refused = fb.fold_lanes(v, LaneFold::Max, FastMath::NONE, "max");
            assert!(matches!(refused, Err(IrError::Shape { .. })), "{refused:?}");
        });
    }

    /// Two bundles paired lane by lane is one step of the tree and nothing
    /// else: one ordered compare and one select, no shuffle.
    #[test]
    fn test_combine_lanes_min_of_two_bundles_is_one_compare_and_one_select() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().float(FloatBits::B32), LANES)
                .expect("f32x8 is a vector");
            let a = fb.load(bundle, base, "a").expect("load emits");
            let b = fb.load(bundle, base, "b").expect("load emits");
            fb.combine_lanes(a, b, LaneFold::Min, FastMath::NONE, "min")
                .expect("two f32x8 pair");
            let ir = module.ir_text();
            assert_eq!(count(&ir, "fcmp olt"), 1, "{ir}");
            assert_eq!(count(&ir, "select <"), 1, "{ir}");
            assert!(!ir.contains("shufflevector"), "{ir}");
        });
    }

    #[test]
    fn test_combine_lanes_refuses_an_integer_bundle() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let bundle = ctx
                .types()
                .vector(ctx.types().int(IntBits::B32), 4)
                .expect("i32x4 is a vector");
            let a = fb.load(bundle, base, "a").expect("load emits");
            let refused = fb.combine_lanes(a, a, LaneFold::Max, FastMath::NONE, "max");
            assert!(matches!(refused, Err(IrError::Shape { .. })), "{refused:?}");
            assert!(!module.ir_text().contains("select <"));
        });
    }
}
