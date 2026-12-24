//! The vector operations, over the shape and the lane type of the call.
//!
//! An operation is written on the vector type when it makes a vector
//! (`i8x16::splat(x)`) and on a value when it acts on one (`v.sum()`). The
//! signature keeps the form the call has.

use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::pretty;

use super::Operation;

/// Describe `op` over operands of `shape`, called with `arguments` arguments, the
/// receiver included.
pub(super) fn describe(shape: VectorShape, op: VectorOp, arguments: usize) -> Operation {
    let call = VectorCall {
        shape,
        op,
        arguments,
    };
    Operation {
        signature: format!(
            "{}({}) : {}",
            call.name(),
            call.parameters().join(", "),
            spelled(&op.result_type(shape))
        ),
        description: meaning(op).to_string(),
    }
}

/// The type as the source writes it. No vector operation answers a declared type,
/// so there is no type table to read.
fn spelled(ty: &HirType) -> String {
    pretty::pretty_type(&[], ty)
}

struct VectorCall {
    shape: VectorShape,
    op: VectorOp,
    arguments: usize,
}

impl VectorCall {
    fn name(&self) -> String {
        let shape = self.shape.name();
        let method = self.op.method_name();
        match self.op {
            VectorOp::LiteralConstruct => shape,
            VectorOp::Splat
            | VectorOp::Load
            | VectorOp::Select
            | VectorOp::Gather
            | VectorOp::GatherAddresses
            | VectorOp::LoadInterleaved { .. } => format!("fn {shape}::{method}"),
            // A conversion is written on the type it makes, not on its operand's.
            VectorOp::Convert { .. } | VectorOp::Saturate { .. } | VectorOp::Reinterpret { .. } => {
                format!("fn {}::{method}", spelled(&self.op.result_type(self.shape)))
            }
            VectorOp::Store
            | VectorOp::Fma
            | VectorOp::Sum
            | VectorOp::Max
            | VectorOp::Min
            | VectorOp::Shuffle
            | VectorOp::Permute { .. }
            | VectorOp::Eq
            | VectorOp::Lt
            | VectorOp::Gt
            | VectorOp::Movemask
            | VectorOp::EqMovemask
            | VectorOp::Extract
            | VectorOp::Insert
            | VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::Abs
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::DotPairs
            | VectorOp::LeadingZeros
            | VectorOp::PopCount
            | VectorOp::StoreCompressed
            | VectorOp::Sqrt
            | VectorOp::Floor
            | VectorOp::Ceil
            | VectorOp::Trunc
            | VectorOp::Round => format!("fn {shape}.{method}"),
        }
    }

    /// The parameters the author fills, the receiver left out.
    fn parameters(&self) -> Vec<String> {
        let vector = self.shape.name();
        let lane = self.shape.elem.name();
        let mask = self.shape.integer_mask().name();
        let lanes = self.shape.lanes;
        match self.op {
            VectorOp::Splat => vec![format!("value: {lane}")],
            VectorOp::Load => vec![format!("buf: {lane}[]"), "i: i64".into()],
            VectorOp::Store => vec![format!("mut buf: {lane}[]"), "i: i64".into()],
            VectorOp::StoreCompressed => vec![
                format!("mut buf: {lane}[]"),
                "i: i64".into(),
                format!("mask: {mask}"),
            ],
            VectorOp::Fma => vec![format!("factor: {vector}"), format!("addend: {vector}")],
            VectorOp::Select => vec![
                format!("mask: {mask}"),
                format!("a: {vector}"),
                format!("b: {vector}"),
            ],
            VectorOp::Shuffle => vec![format!("indices: i32[{lanes}]")],
            VectorOp::Permute { lanes: picked } => self.permutation(picked),
            VectorOp::LiteralConstruct => self.literal_lanes(),
            VectorOp::Eq
            | VectorOp::Lt
            | VectorOp::Gt
            | VectorOp::EqMovemask
            | VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::DotPairs => vec![format!("other: {vector}")],
            VectorOp::Extract => vec!["lane: i32".into()],
            VectorOp::Insert => vec!["lane: i32".into(), format!("value: {lane}")],
            VectorOp::Convert { .. } | VectorOp::Saturate { .. } | VectorOp::Reinterpret { .. } => {
                vec![format!("v: {vector}")]
            }
            VectorOp::Sum
            | VectorOp::Max
            | VectorOp::Min
            | VectorOp::Movemask
            | VectorOp::Abs
            | VectorOp::LeadingZeros
            | VectorOp::PopCount
            | VectorOp::Sqrt
            | VectorOp::Floor
            | VectorOp::Ceil
            | VectorOp::Trunc
            | VectorOp::Round => Vec::new(),
            VectorOp::Gather => vec![format!("buf: {lane}[]"), format!("indices: i64[{lanes}]")],
            VectorOp::GatherAddresses => vec![format!("addresses: i64[{lanes}]")],
            VectorOp::LoadInterleaved { .. } => vec![format!("buf: {lane}[]"), "i: i64".into()],
        }
    }

    /// A shuffle takes its indices, and a second vector to pick from when the call
    /// passes one.
    fn permutation(&self, picked: u32) -> Vec<String> {
        /// The receiver and the indices of a shuffle over one vector.
        const ONE_VECTOR: usize = 2;

        let indices = format!("indices: i32[{picked}]");
        match self.arguments > ONE_VECTOR {
            true => vec![format!("other: {}", self.shape.name()), indices],
            false => vec![indices],
        }
    }

    /// The first lane and the last: a signature listing sixty-four of them says
    /// nothing more.
    fn literal_lanes(&self) -> Vec<String> {
        let lane = self.shape.elem.name();
        let last = self.shape.lanes.saturating_sub(1);
        vec![
            format!("lane0: {lane}"),
            "…".into(),
            format!("lane{last}: {lane}"),
        ]
    }
}

fn meaning(op: VectorOp) -> &'static str {
    match op {
        VectorOp::Splat => "A vector whose every lane holds `value`.",
        VectorOp::Load => {
            "Reads consecutive elements of `buf`, one per lane, starting at `buf[i]`. The start \
             needs no alignment, and nothing checks that the elements lie inside the buffer."
        }
        VectorOp::Store => {
            "Writes the lanes into consecutive elements of `buf`, starting at `buf[i]`. The start \
             needs no alignment, and nothing checks that the elements lie inside the buffer."
        }
        VectorOp::Fma => {
            "`self * factor + addend` in each lane, rounded once instead of after the product and \
             again after the sum."
        }
        VectorOp::Sum => {
            "The sum of all lanes. On float lanes the order is fixed, so every machine gives the \
             same answer."
        }
        VectorOp::Max => "The largest lane.",
        VectorOp::Min => "The smallest lane.",
        VectorOp::Select => {
            "Picks lane by lane, without a branch: the lane of `a` where the `mask` lane is set, \
             the lane of `b` where it is `0`. A comparison (`eq`, `lt`, `gt`) makes the mask."
        }
        VectorOp::Shuffle | VectorOp::Permute { .. } => {
            "A vector made of the lanes `indices` names, in that order. With a second vector, the \
             indices past the lanes of the first pick from `other`. The indices are a literal \
             list written in the call."
        }
        VectorOp::LiteralConstruct => "A vector built lane by lane, from exactly one value each.",
        VectorOp::Eq => {
            "Compares lane by lane: `-1` (every bit set) where the lanes are equal, `0` elsewhere. \
             The answer is a mask for `select` or `movemask`."
        }
        VectorOp::Lt => {
            "Compares lane by lane: `-1` (every bit set) where this lane is smaller than the \
             other, `0` elsewhere. A NaN lane answers `0`."
        }
        VectorOp::Gt => {
            "Compares lane by lane: `-1` (every bit set) where this lane is greater than the \
             other, `0` elsewhere. A NaN lane answers `0`."
        }
        VectorOp::Movemask => {
            "Packs the top bit of each lane into one integer: bit `k` comes from lane `k`. After a \
             comparison, it is the set of the lanes that matched."
        }
        VectorOp::EqMovemask => {
            "The set of the lanes that are equal, one bit per lane: `eq` then `movemask`, in one \
             step."
        }
        VectorOp::Extract => {
            "The value of one lane. `lane` is a constant, checked when the program compiles."
        }
        VectorOp::Insert => {
            "A copy of the vector with one lane replaced by `value`; the original is unchanged. \
             `lane` is a constant, checked when the program compiles."
        }
        VectorOp::Convert { .. } => {
            "Converts each lane as `as` converts a scalar. A wider integer extends, a narrower one \
             keeps its low bits, and a float turned into an integer drops its fraction and stays \
             within range."
        }
        VectorOp::Saturate { .. } => {
            "Narrows each lane and clamps it to the range of the new type instead of wrapping."
        }
        VectorOp::Reinterpret { .. } => {
            "The same bits read as another vector type of the same total width. Nothing is \
             converted."
        }
        VectorOp::LaneMin => "The smaller of each pair of lanes.",
        VectorOp::LaneMax => "The larger of each pair of lanes.",
        VectorOp::Abs => {
            "The absolute value of each lane. The smallest signed integer has none and stays \
             itself."
        }
        VectorOp::AddSaturating => {
            "Adds lane by lane, clamping to the range of the lane instead of wrapping."
        }
        VectorOp::SubSaturating => {
            "Subtracts lane by lane, clamping to the range of the lane instead of wrapping."
        }
        VectorOp::MulHigh => {
            "Multiplies lane by lane at twice the width and keeps the high half of each product."
        }
        VectorOp::DotPairs => {
            "Multiplies lane by lane at twice the width, then adds each pair of neighbours: half \
             as many lanes, each twice as wide. The addition wraps."
        }
        VectorOp::LeadingZeros => {
            "The number of zero bits above the highest set bit of each lane. A zero lane answers \
             its width."
        }
        VectorOp::PopCount => "The number of set bits of each lane.",
        VectorOp::StoreCompressed => {
            "Writes the lanes whose `mask` lane is set, one after another from `buf[i]`, and \
             nothing else. Nothing checks that they lie inside the buffer."
        }
        VectorOp::Sqrt => "The square root of each lane; a negative lane answers NaN.",
        VectorOp::Floor => "Rounds each lane down to a whole number, kept as a float.",
        VectorOp::Ceil => "Rounds each lane up to a whole number, kept as a float.",
        VectorOp::Trunc => "Drops the fraction of each lane, kept as a float.",
        VectorOp::Round => {
            "Rounds each lane to the nearest whole number, half away from zero, kept as a float."
        }
        VectorOp::Gather => {
            "Reads one element of `buf` per lane, each at its own index and each checked against \
             the length of the buffer."
        }
        VectorOp::GatherAddresses => {
            "Reads one element per lane, each at its own address. Nothing checks the addresses."
        }
        VectorOp::LoadInterleaved { .. } => {
            "Reads the same member of consecutive records, one record per lane, starting at \
             `buf[i]`."
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::vector::VectorElem;

    use super::*;

    const RECEIVER_AND_INDICES: usize = 2;
    const TWO_VECTORS_AND_INDICES: usize = 3;

    fn signature(shape: VectorShape, op: VectorOp) -> String {
        describe(shape, op, RECEIVER_AND_INDICES).signature
    }

    fn i8x16() -> VectorShape {
        VectorShape::new(VectorElem::I8, 16)
    }

    fn f32x8() -> VectorShape {
        VectorShape::new(VectorElem::F32, 8)
    }

    #[test]
    fn test_describe_producer_is_written_on_the_type() {
        assert_eq!(
            signature(i8x16(), VectorOp::Splat),
            "fn i8x16::splat(value: i8) : i8x16"
        );
        assert_eq!(
            signature(f32x8(), VectorOp::Load),
            "fn f32x8::load(buf: f32[], i: i64) : f32x8"
        );
    }

    #[test]
    fn test_describe_method_leaves_its_receiver_out_of_the_parameters() {
        assert_eq!(signature(f32x8(), VectorOp::Sum), "fn f32x8.sum() : f32");
        assert_eq!(
            signature(f32x8(), VectorOp::Store),
            "fn f32x8.store(mut buf: f32[], i: i64) : void"
        );
    }

    /// A float comparison answers integer lanes, and `select` takes them back.
    #[test]
    fn test_describe_mask_is_the_integer_shape_of_a_float_vector() {
        assert_eq!(
            signature(f32x8(), VectorOp::Lt),
            "fn f32x8.lt(other: f32x8) : i32x8"
        );
        assert_eq!(
            signature(f32x8(), VectorOp::Select),
            "fn f32x8::select(mask: i32x8, a: f32x8, b: f32x8) : f32x8"
        );
    }

    #[test]
    fn test_describe_conversion_is_written_on_the_type_it_makes() {
        let from_i16 = VectorShape::new(VectorElem::I16, 8);
        let to = VectorElem::U8;
        assert_eq!(
            signature(from_i16, VectorOp::Saturate { to }),
            "fn u8x8::saturate(v: i16x8) : u8x8"
        );
    }

    #[test]
    fn test_describe_shuffle_shows_a_second_vector_only_when_the_call_has_one() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let op = VectorOp::Permute { lanes: 8 };
        assert_eq!(
            describe(shape, op, RECEIVER_AND_INDICES).signature,
            "fn i32x4.shuffle(indices: i32[8]) : i32x8"
        );
        assert_eq!(
            describe(shape, op, TWO_VECTORS_AND_INDICES).signature,
            "fn i32x4.shuffle(other: i32x4, indices: i32[8]) : i32x8"
        );
    }

    #[test]
    fn test_describe_literal_constructor_names_its_first_and_last_lane() {
        assert_eq!(
            signature(i8x16(), VectorOp::LiteralConstruct),
            "i8x16(lane0: i8, …, lane15: i8) : i8x16"
        );
    }
}
