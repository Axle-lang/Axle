//! Vector builtin op classifier (`VectorOp`).
//!
//! It lives, beside its [`VectorShape`], on
//! [`super::call_target::HirCallTarget::VectorBuiltin`]. Keeping them
//! `Copy + Eq + Hash` lets the enclosing `HirCallTarget` stay
//! collection-key-friendly even though [`axle_hir_core::ty::HirType`] is
//! `PartialEq`-only (the `Vec` payload only ever wraps a numeric
//! scalar, so a restricted `VectorElem` is both safer and cheaper).
//!
//! See [`crate::expr::call_target`] for how the variant fits into
//! the call-target enum, and the sema `vector_builtins` dispatch
//! module for the surface-syntax → variant rules.

use super::shape::{VectorElem, VectorShape};

/// The argument position of the buffer a buffer-addressing op reads or writes
/// (`T::load(buf, i)`, `v.store(buf, i)`, `v.storeCompressed(buf, i, mask)`):
/// sema assembles every one of them buffer first.
pub const BUFFER_ARGUMENT: usize = 0;

/// SIMD builtin operation. Each variant has a fixed arity and a
/// fixed result shape derived from `(elem, lanes)` at the call site:
///
/// | Op | Args | Result |
/// |----|------|--------|
/// | `Splat` | `(scalar: elem)` | `Vec<elem, lanes>` |
/// | `Load` | `(buf: elem[], idx: i64)` | `Vec<elem, lanes>` |
/// | `Store` | `(buf: elem[], idx: i64, v: Vec<elem, lanes>)` | `Unit` |
/// | `Fma` | `(a, b, c: Vec<elem, lanes>)` | `Vec<elem, lanes>` (float only) |
/// | `Sum` | `(v: Vec<elem, lanes>)` (receiver) | `elem` |
/// | `Max` | `(v: Vec<elem, lanes>)` (receiver) | `elem` |
/// | `Min` | `(v: Vec<elem, lanes>)` (receiver) | `elem` |
/// | `Select` | `(mask: Vec<int_lanewidth, lanes>, a, b: Vec<elem, lanes>)` | `Vec<elem, lanes>` |
/// | `Shuffle` | `(v: Vec<elem, lanes>, indices: i32[lanes])` | `Vec<elem, lanes>` |
/// | `LiteralConstruct` | `lanes × elem` scalars | `Vec<elem, lanes>` |
/// | `Eq` | `(a, b: Vec<elem, lanes>)` | the signed integer mask of `Vec<elem, lanes>` (`-1` / `0` per lane): `f32xN` and `u32xN` answer `i32xN` |
/// | `Movemask` | `(v: Vec<elem, lanes>)` | the mask word (`i32`, `i64` above 32 lanes): low `lanes` bits = lane MSBs |
/// | `EqMovemask` | `(a, b: Vec<elem, lanes>)` | the mask word — the fused `Eq`-then-`Movemask` pair, built by `hir_passes::peephole`, not by the surface |
/// | `Extract` | `(v: Vec<elem, lanes>, k: const int)` | `elem` |
/// | `Insert` | `(v: Vec<elem, lanes>, k: const int, x: elem)` | `Vec<elem, lanes>` |
/// | `Lt` / `Gt` | `(a, b: Vec<elem, lanes>)` | integer-mask vector (`-1` / `0` per lane) |
/// | `Convert { to }` / `Saturate { to }` | `(v: Vec<elem, lanes>)` | `Vec<to, lanes>` |
/// | `Reinterpret { to }` | `(v: Vec<elem, lanes>)` | `to` (same whole width) |
/// | `Permute { lanes: n }` | `(a, [b,] mask: Vec<i32, n>)` | `Vec<elem, n>` |
/// | `LaneMin` / `LaneMax` / `AddSaturating` / `SubSaturating` / `MulHigh` | `(a, b: Vec<elem, lanes>)` | `Vec<elem, lanes>` |
/// | `Abs` / `LeadingZeros` / `PopCount` | `(v: Vec<elem, lanes>)` | `Vec<elem, lanes>` |
/// | `DotPairs` | `(a, b: Vec<elem, lanes>)` | [`VectorShape::pair_sums`] |
/// | `StoreCompressed` | `(buf: elem[], idx, mask: integer-mask vector, v)` | `Unit` |
/// | `Gather` | `(buf: elem[N], i0, …, i{lanes-1})` | `Vec<elem, lanes>`, each lane guarded |
/// | `LoadInterleaved { stride, member }` | `(buf: elem[], idx: i64)` | `Vec<elem, lanes>`, lane `j` = `buf[idx + stride * j + member]` |
/// | `GatherAddresses` | `(a0, …, a{lanes-1}: i64)` | `Vec<elem, lanes>`, each lane a raw read at its address |
///
/// `shape` is always the **operand** shape. An op whose result has another
/// shape carries what it needs to name that shape (`Convert { to }`,
/// `Permute { lanes }`), so the result type is a function of `(shape, op)`
/// alone and codegen never re-reads an argument's type to learn it.
///
/// `Sum` / `Max` / `Min` take the receiver as their single argument
/// (built by sema; the receiver isn't physically a separate slot at
/// the AST level since the dispatch is `v.sum()`, but at HIR level
/// the receiver becomes `args[0]` for uniformity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum VectorOp {
    /// `Tx<L>.splat(v)` — broadcast scalar to every lane.
    Splat,
    /// `Tx<L>.load(buf, i)` — typed vector load at `&buf[i]`.
    Load,
    /// `Tx<L>.store(buf, i, v)` — typed vector store at `&buf[i]`.
    Store,
    /// `Tx<L>.fma(a, b, c) = a * b + c` — float lanes only.
    Fma,
    /// `v.sum()` — horizontal reduce-add.
    Sum,
    /// `v.max()` — horizontal reduce-max.
    Max,
    /// `v.min()` — horizontal reduce-min.
    Min,
    /// `Tx<L>.select(mask, a, b)` — masked blend.
    Select,
    /// `v.shuffle(indices)` — permute lanes by compile-time index array.
    Shuffle,
    /// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor.
    LiteralConstruct,
    /// `a.eq(b)` — lane-wise equality. Emits `-1` (all-bits-set) in
    /// matching lanes, `0` elsewhere; the result is the signed integer
    /// mask of the operands' lane width (see [`Self::result_type`]), so
    /// `Movemask` can take its MSB directly.
    Eq,
    /// `v.movemask()` — pack each lane's MSB into the low `lanes`
    /// bits of an `i32`. The canonical post-comparison reducer for
    /// SwissTable probing and similar bit-mask scans.
    Movemask,
    /// `a.eq(b).movemask()` as one node — the pair `hir_passes::peephole`
    /// fuses. Not spellable in source: sema builds `Eq` then `Movemask`
    /// from the surface, and the pass rewrites the composition.
    ///
    /// The pair is worth a node because it round-trips through the lane
    /// width for nothing. `Eq` owes its consumers a `-1`/`0` mask, so it
    /// `sext`s its `<lanes x i1>` up; `Movemask` takes any integer-lane
    /// vector, so it re-tests the MSB with `icmp slt v, 0` to get an
    /// `<lanes x i1>` back. Against a comparison result both steps are
    /// the identity, and the fused form drops them: `icmp eq` → `bitcast`
    /// → `zext`, three instructions where the composition emits five, in
    /// the SwissTable probe loop.
    ///
    /// Same argument shape as `Eq` (`(a, b)`), same result as `Movemask`
    /// (`i32`), integer lanes only.
    EqMovemask,
    /// `v[k]` / `v.lane(k)` — extract the scalar in lane `k`
    /// (`extractelement`). `k` is a const in `[0, lanes)` (sema-checked).
    /// Result is the lane scalar `elem`.
    Extract,
    /// `v.withLane(k, x)` — non-destructive lane insertion
    /// (`insertelement`): a NEW `Vec<elem, lanes>` equal to `v` with
    /// lane `k` replaced by `x`. `k` is a const in `[0, lanes)`.
    Insert,
    /// `a.lt(b)` — lane-wise `<`, with `Eq`'s result: `-1` where the relation
    /// holds, `0` elsewhere, in the integer-mask shape. The lane type picks
    /// the reading (`slt` on a signed lane, `ult` on an unsigned one), and a
    /// NaN lane answers `0`.
    ///
    /// `Lt` and `Gt` sit after `Insert` because bincode writes a variant
    /// index: appending moves no index a serialised stdlib blob already holds.
    Lt,
    /// `a.gt(b)` — lane-wise `>`, on the rules of [`Self::Lt`].
    Gt,
    /// `T::convert(v)` — each lane to `to`, lane count kept. A wider lane
    /// extends by the source's signedness, a narrower one keeps the low bits,
    /// an equal width reads the same bits under the other signedness.
    /// Integer lanes only.
    Convert { to: VectorElem },
    /// `T::saturate(v)` — each lane to the narrower `to`, clamped to `to`'s
    /// range instead of wrapped: the packing step of an integer kernel.
    Saturate { to: VectorElem },
    /// `T::reinterpret(v)` — the same bits read as `to`, whose whole width
    /// equals the operand's.
    Reinterpret { to: VectorShape },
    /// `a.shuffle(b, indices)`, or `a.shuffle(indices)` with a count other
    /// than `a`'s lanes — the general shuffle. Index `i` picks `a[i]` below
    /// `shape.lanes` and `b[i - shape.lanes]` from there; the index count is
    /// the result's lane count, `lanes`. Args `[a, mask]` or `[a, b, mask]`,
    /// the mask a constant `Vec<i32, lanes>`.
    Permute { lanes: u32 },
    /// `a.laneMin(b)` — the smaller of each lane pair: by the lane's
    /// signedness on integer lanes, `a < b ? a : b` on float lanes (the scalar
    /// `min`, so `b` when either is `NaN`).
    LaneMin,
    /// `a.laneMax(b)` — the larger of each lane pair; `a > b ? a : b` on float
    /// lanes.
    LaneMax,
    /// `v.abs()` — absolute value per lane: `INT_MIN` staying `INT_MIN` on
    /// signed integer lanes, the sign bit cleared on float lanes (so `-0.0`
    /// answers `+0.0` and a `NaN` stays a `NaN`).
    Abs,
    /// `a.addSaturating(b)` — lane sum clamped to the lane's range.
    AddSaturating,
    /// `a.subSaturating(b)` — lane difference clamped to the lane's range.
    SubSaturating,
    /// `a.mulHigh(b)` — the high half of each lane's double-width product,
    /// signed or unsigned by the lane.
    MulHigh,
    /// `a.dotPairs(b)` — lanes `2i` and `2i+1` multiplied at twice the width
    /// and summed into lane `i` of [`VectorShape::pair_sums`]; the sum wraps.
    /// Signed integer lanes narrower than 64 bits.
    DotPairs,
    /// `v.leadingZeros()` — leading zero bits per lane; a zero lane answers
    /// its width.
    LeadingZeros,
    /// `v.popcount()` — set bits per lane.
    PopCount,
    /// `v.storeCompressed(buf, i, mask)` — the lanes whose `mask` lane is
    /// non-zero, written consecutively from `&buf[i]` in lane order; nothing
    /// else is written. Unchecked, like `store`.
    StoreCompressed,
    /// `v.sqrt()` — the correctly rounded square root per lane, `NaN` for a
    /// negative lane. Float lanes.
    Sqrt,
    /// `v.floor()` — the largest integral value not above each lane.
    Floor,
    /// `v.ceil()` — the smallest integral value not below each lane.
    Ceil,
    /// `v.trunc()` — each lane's integral part, toward zero.
    Trunc,
    /// `v.round()` — each lane rounded to the nearest integral value, half
    /// away from zero, kept in the lane's float type (the scalar `round` goes
    /// on to an `i64`; a vector keeps its shape).
    Round,
    /// The lanes `buf[i0]`, `buf[i1]`, … of one fixed-size buffer, read in lane
    /// order and each guarded against the buffer's constant element count.
    /// Args `[buf, i0, …, i{L-1}]`; not spellable in source — the pass
    /// `hir_passes::idioms::gather_literal` builds it from a literal list whose
    /// every lane is such a read.
    ///
    /// The count the guards compare against is the one stamped on the call
    /// (`CallEffect::buffer_len`, always a constant: a buffer whose count is only
    /// in its header is never rewritten into this op).
    Gather,
    /// The lanes read through `L` independent raw addresses: lane `k` is the
    /// element `args[k]` addresses, each `args[k]` an `i64`. Args
    /// `[a0, …, a{L-1}]`; not spellable in source — the pass
    /// `hir_passes::idioms::gather_addresses` builds it from a literal list
    /// whose every lane is a call to a function whose whole body is one read
    /// through its address argument.
    ///
    /// Unguarded and unaligned, as the raw read each lane stands for: an address
    /// is the program's claim, and the op neither checks nor widens it.
    GatherAddresses,
    /// One member of each of `lanes` consecutive records of `stride` elements:
    /// lane `j` is `buf[i + stride * j + member]`, read with one wide load of
    /// the `stride * lanes` elements at `i` and a permutation that keeps the
    /// members. Args `[buf, i]`; unchecked, like `load`, and never spelled in
    /// source: `hir_passes::loops::auto_vectorize` builds it for a loop that
    /// reads every member of a record.
    ///
    /// The wide load touches the elements of the members the other lanes of
    /// the loop read, so the rewrite builds the op only for a record whose
    /// members the body reads all.
    LoadInterleaved {
        /// Elements in one record, at least two. A byte: the engine bounds a
        /// record to a few elements, and a wider field would make every
        /// expression node of the HIR larger.
        stride: u8,
        /// Which element of the record the lanes take, below `stride`.
        member: u8,
    },
}

/// The operations a method call can select by name. The others are reached
/// another way: the literal constructor has no method, a conversion is
/// resolved against its target type, and a fused or permuting form is built by
/// a pass.
pub(super) const METHOD_SELECTABLE: [VectorOp; 30] = [
    VectorOp::Splat,
    VectorOp::Fma,
    VectorOp::Load,
    VectorOp::Store,
    VectorOp::Sum,
    VectorOp::Max,
    VectorOp::Min,
    VectorOp::Select,
    VectorOp::Shuffle,
    VectorOp::Eq,
    VectorOp::Lt,
    VectorOp::Gt,
    VectorOp::Movemask,
    VectorOp::Extract,
    VectorOp::Insert,
    VectorOp::LaneMin,
    VectorOp::LaneMax,
    VectorOp::Abs,
    VectorOp::AddSaturating,
    VectorOp::SubSaturating,
    VectorOp::MulHigh,
    VectorOp::DotPairs,
    VectorOp::LeadingZeros,
    VectorOp::PopCount,
    VectorOp::StoreCompressed,
    VectorOp::Sqrt,
    VectorOp::Floor,
    VectorOp::Ceil,
    VectorOp::Trunc,
    VectorOp::Round,
];

impl VectorOp {
    /// The vector operands a lane-wise op takes, its receiver included — one
    /// for the unary ops, two for the rest — or `None`
    /// for an op that is not lane-wise. Sema checks a call's arity and codegen
    /// its lowering against this one answer.
    pub fn lanewise_operands(self) -> Option<usize> {
        match self {
            VectorOp::Abs
            | VectorOp::LeadingZeros
            | VectorOp::PopCount
            | VectorOp::Sqrt
            | VectorOp::Floor
            | VectorOp::Ceil
            | VectorOp::Trunc
            | VectorOp::Round => Some(1),
            VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::DotPairs => Some(2),
            VectorOp::Splat
            | VectorOp::Load
            | VectorOp::Store
            | VectorOp::Fma
            | VectorOp::Sum
            | VectorOp::Max
            | VectorOp::Min
            | VectorOp::Select
            | VectorOp::Shuffle
            | VectorOp::LiteralConstruct
            | VectorOp::Eq
            | VectorOp::Movemask
            | VectorOp::EqMovemask
            | VectorOp::Extract
            | VectorOp::Insert
            | VectorOp::Lt
            | VectorOp::Gt
            | VectorOp::Convert { .. }
            | VectorOp::Saturate { .. }
            | VectorOp::Reinterpret { .. }
            | VectorOp::Permute { .. }
            | VectorOp::StoreCompressed
            | VectorOp::Gather
            | VectorOp::GatherAddresses
            | VectorOp::LoadInterleaved { .. } => None,
        }
    }

    /// `true` when the op reads or writes lanes of a buffer, `args[0]`, at
    /// an element index — the ops whose access may carry the buffer's alias
    /// class.
    pub fn addresses_buffer(self) -> bool {
        matches!(
            self,
            VectorOp::Load
                | VectorOp::Store
                | VectorOp::StoreCompressed
                | VectorOp::Gather
                | VectorOp::LoadInterleaved { .. }
        )
    }

    /// `true` when each lane is guarded against the buffer's element count, so
    /// the count stamped on the call is a bound the access must honour rather
    /// than a shape hint.
    pub fn guards_each_lane(self) -> bool {
        matches!(self, VectorOp::Gather)
    }

    /// `true` when the op writes to memory (codegen must NOT treat
    /// the call as side-effect-free).
    pub fn has_side_effect(self) -> bool {
        matches!(self, VectorOp::Store | VectorOp::StoreCompressed)
    }

    /// The position of the argument whose buffer the op writes its lanes into,
    /// or `None` for an op that writes no memory. Every writing op is a
    /// buffer-addressing one, so the buffer is [`BUFFER_ARGUMENT`].
    ///
    /// What the ownership checks read to see a `v.store(buf, i)` as a write
    /// through `buf`: a vector op names no body whose `mut` parameters would
    /// say so.
    pub fn written_buffer_argument(self) -> Option<usize> {
        match self.has_side_effect() {
            true => Some(BUFFER_ARGUMENT),
            false => None,
        }
    }

    /// `true` when the op is restricted to floating-point lanes: `fma` and
    /// the rounding family, which have no integer meaning.
    pub fn requires_float(self) -> bool {
        matches!(
            self,
            VectorOp::Fma
                | VectorOp::Sqrt
                | VectorOp::Floor
                | VectorOp::Ceil
                | VectorOp::Trunc
                | VectorOp::Round
        )
    }

    /// Whether the op builds its vector from scalar operands alone: no buffer,
    /// no other vector.
    pub fn builds_from_scalars(self) -> bool {
        match self {
            VectorOp::Splat | VectorOp::LiteralConstruct => true,
            VectorOp::Load
            | VectorOp::Store
            | VectorOp::Fma
            | VectorOp::Sum
            | VectorOp::Max
            | VectorOp::Min
            | VectorOp::Select
            | VectorOp::Shuffle
            | VectorOp::Eq
            | VectorOp::Movemask
            | VectorOp::EqMovemask
            | VectorOp::Extract
            | VectorOp::Insert
            | VectorOp::Lt
            | VectorOp::Gt
            | VectorOp::Convert { .. }
            | VectorOp::Saturate { .. }
            | VectorOp::Reinterpret { .. }
            | VectorOp::Permute { .. }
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
            | VectorOp::Round
            | VectorOp::Gather
            | VectorOp::GatherAddresses
            | VectorOp::LoadInterleaved { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::HirType;

    /// Every operation a method can select is found again from the name it
    /// prints as, and two of them never share a name: a lookup that answered
    /// the first of two homonyms would silently lower one call as the other.
    #[test]
    fn test_from_method_name_round_trips_every_selectable_operation() {
        for op in METHOD_SELECTABLE {
            assert_eq!(VectorOp::from_method_name(op.method_name()), Some(op));
        }
    }

    /// An operation no method call selects stays unreachable by name, and so
    /// does a name no operation prints.
    #[test]
    fn test_from_method_name_refuses_what_no_method_call_selects() {
        assert_eq!(VectorOp::from_method_name("literal"), None);
        assert_eq!(VectorOp::from_method_name("eq.movemask"), None);
        assert_eq!(VectorOp::from_method_name("convert"), None);
        assert_eq!(VectorOp::from_method_name("noSuchOperation"), None);
    }

    #[test]
    fn elem_roundtrip_through_hir_type() {
        for e in [
            VectorElem::I8,
            VectorElem::I16,
            VectorElem::I32,
            VectorElem::I64,
            VectorElem::F32,
            VectorElem::F64,
        ] {
            let t = e.to_hir_type();
            assert_eq!(VectorElem::from_hir_type(&t), Some(e));
        }
    }

    #[test]
    fn elem_bits_match_widths() {
        assert_eq!(VectorElem::I8.bits(), 8);
        assert_eq!(VectorElem::F32.bits(), 32);
        assert_eq!(VectorElem::F64.bits(), 64);
    }

    #[test]
    fn elem_from_non_numeric_is_none() {
        assert_eq!(VectorElem::from_hir_type(&HirType::Bool), None);
        assert_eq!(VectorElem::from_hir_type(&HirType::String), None);
        assert_eq!(VectorElem::from_hir_type(&HirType::Unit), None);
    }

    #[test]
    fn store_is_side_effecting_others_pure() {
        assert!(VectorOp::Store.has_side_effect());
        assert!(VectorOp::StoreCompressed.has_side_effect());
        for op in [
            VectorOp::Splat,
            VectorOp::Load,
            VectorOp::Fma,
            VectorOp::Sum,
            VectorOp::Max,
            VectorOp::Min,
            VectorOp::Select,
            VectorOp::Shuffle,
            VectorOp::LiteralConstruct,
            VectorOp::Eq,
            VectorOp::Movemask,
            VectorOp::EqMovemask,
            VectorOp::Extract,
            VectorOp::Insert,
            VectorOp::Lt,
            VectorOp::Gt,
        ] {
            assert!(!op.has_side_effect(), "{:?}", op);
        }
    }

    #[test]
    fn shape_name_matches_user_syntax() {
        assert_eq!(VectorShape::new(VectorElem::F32, 8).name(), "f32x8");
        assert_eq!(VectorShape::new(VectorElem::I64, 2).name(), "i64x2");
        assert_eq!(VectorShape::new(VectorElem::I8, 16).name(), "i8x16");
    }

    #[test]
    fn shape_vec_round_trips_via_hir_type() {
        let s = VectorShape::new(VectorElem::F64, 4);
        let ty = s.vec();
        assert!(s.matches_vec(&ty));
        let other = VectorShape::new(VectorElem::F32, 4);
        assert!(!other.matches_vec(&ty));
    }

    #[test]
    fn integer_mask_shape_pairs_widths() {
        assert_eq!(
            VectorShape::new(VectorElem::F32, 8).integer_mask(),
            VectorShape::new(VectorElem::I32, 8),
        );
        assert_eq!(
            VectorShape::new(VectorElem::F64, 4).integer_mask(),
            VectorShape::new(VectorElem::I64, 4),
        );
        // Integer shapes mask to themselves.
        let i16x8 = VectorShape::new(VectorElem::I16, 8);
        assert_eq!(i16x8.integer_mask(), i16x8);
    }

    #[test]
    fn op_method_name_matches_user_syntax() {
        assert_eq!(VectorOp::Splat.method_name(), "splat");
        assert_eq!(VectorOp::Fma.method_name(), "fma");
        assert_eq!(VectorOp::Sum.method_name(), "sum");
        assert_eq!(VectorOp::LiteralConstruct.method_name(), "literal");
        assert_eq!(VectorOp::Lt.method_name(), "lt");
        assert_eq!(VectorOp::Gt.method_name(), "gt");
    }

    /// The ordered comparisons are appended, not inserted: a variant index a
    /// serialised stdlib blob already holds must still name the same op.
    #[test]
    fn test_vector_op_new_variants_are_appended_after_the_serialised_ones() {
        // The stdlib blob stores a variant by its index, which the standard
        // bincode config writes as a single byte below 251.
        let index = |op: VectorOp| {
            bincode::serde::encode_to_vec(op, bincode::config::standard()).expect("encode")[0]
        };
        assert_eq!(index(VectorOp::Insert), 14);
        assert_eq!(index(VectorOp::Lt), 15);
        assert_eq!(index(VectorOp::Gt), 16);
        assert_eq!(
            index(VectorOp::Convert {
                to: VectorElem::I16
            }),
            17
        );
        assert_eq!(index(VectorOp::Permute { lanes: 8 }), 20);
        assert_eq!(index(VectorOp::StoreCompressed), 30);
        assert_eq!(index(VectorOp::Round), 35);
        assert_eq!(index(VectorOp::Gather), 36);
        assert_eq!(index(VectorOp::GatherAddresses), 37);
        assert_eq!(
            index(VectorOp::LoadInterleaved {
                stride: 3,
                member: 1
            }),
            38
        );
    }

    /// The record read addresses a buffer like a load, checks no lane of its
    /// own (the rewrite restates the scalar guards) and writes nothing.
    #[test]
    fn test_load_interleaved_addresses_a_buffer_and_writes_none() {
        let op = VectorOp::LoadInterleaved {
            stride: 3,
            member: 0,
        };
        assert!(op.addresses_buffer());
        assert!(!op.guards_each_lane());
        assert!(!op.has_side_effect());
        assert_eq!(op.lanewise_operands(), None);
        assert_eq!(VectorOp::from_method_name("loadInterleaved"), None);
    }

    /// The raw-address gather reads no buffer and checks no lane: it is neither
    /// buffer-addressing nor guarded, and it writes nothing.
    #[test]
    fn test_gather_addresses_addresses_no_buffer_and_guards_no_lane() {
        assert!(!VectorOp::GatherAddresses.addresses_buffer());
        assert!(!VectorOp::GatherAddresses.guards_each_lane());
        assert!(!VectorOp::GatherAddresses.has_side_effect());
        assert_eq!(VectorOp::from_method_name("gatherAddresses"), None);
    }

    /// Only the gather bounds every lane, and it addresses a buffer like a load.
    #[test]
    fn test_gather_addresses_a_buffer_and_guards_each_lane() {
        assert!(VectorOp::Gather.addresses_buffer());
        assert!(VectorOp::Gather.guards_each_lane());
        assert!(!VectorOp::Gather.has_side_effect());
        assert!(!VectorOp::Load.guards_each_lane());
        assert_eq!(VectorOp::from_method_name("gather"), None);
    }

    #[test]
    fn test_requires_float_marks_fma_and_the_rounding_family_only() {
        assert!(VectorOp::Fma.requires_float());
        for op in [
            VectorOp::Sqrt,
            VectorOp::Floor,
            VectorOp::Ceil,
            VectorOp::Trunc,
            VectorOp::Round,
        ] {
            assert!(op.requires_float(), "{:?}", op);
        }
        for op in [
            VectorOp::Splat,
            VectorOp::Load,
            VectorOp::Store,
            VectorOp::Sum,
            VectorOp::Max,
            VectorOp::Min,
            VectorOp::Select,
            VectorOp::Shuffle,
            VectorOp::LiteralConstruct,
            VectorOp::Eq,
            VectorOp::Movemask,
            VectorOp::EqMovemask,
            VectorOp::Extract,
            VectorOp::Insert,
            VectorOp::Lt,
            VectorOp::Gt,
        ] {
            assert!(!op.requires_float(), "{:?}", op);
        }
    }

    /// Lanes of the shape the result-type tests ask about.
    const LANES: u32 = 4;
    /// A lane count past which the mask no longer fits a 32-bit word.
    const WIDE_MASK_LANES: u32 = 64;

    #[test]
    fn test_result_type_lane_wise_op_keeps_the_shape() {
        let shape = VectorShape::new(VectorElem::F32, LANES);
        assert_eq!(VectorOp::Fma.result_type(shape), shape.vec());
        assert_eq!(VectorOp::Abs.result_type(shape), shape.vec());
    }

    #[test]
    fn test_result_type_reduction_answers_the_lane_scalar() {
        let shape = VectorShape::new(VectorElem::F32, LANES);
        assert_eq!(VectorOp::Sum.result_type(shape), HirType::F32);
        assert_eq!(VectorOp::Extract.result_type(shape), HirType::F32);
    }

    /// A float comparison cannot answer a float vector: the mask is integer.
    #[test]
    fn test_result_type_float_comparison_answers_the_integer_mask() {
        let shape = VectorShape::new(VectorElem::F32, LANES);
        assert_eq!(
            VectorOp::Lt.result_type(shape),
            VectorShape::new(VectorElem::I32, LANES).vec()
        );
    }

    #[test]
    fn test_result_type_every_comparison_answers_the_integer_mask() {
        let float_shape = VectorShape::new(VectorElem::F32, LANES);
        let unsigned_shape = VectorShape::new(VectorElem::U32, LANES);
        let mask = VectorShape::new(VectorElem::I32, LANES).vec();
        for op in [VectorOp::Eq, VectorOp::Lt, VectorOp::Gt] {
            assert_eq!(op.result_type(float_shape), mask);
            assert_eq!(op.result_type(unsigned_shape), mask);
        }
    }

    /// A signed integer comparison already answers its own shape.
    #[test]
    fn test_result_type_signed_comparison_keeps_the_shape() {
        let shape = VectorShape::new(VectorElem::I32, LANES);
        assert_eq!(VectorOp::Eq.result_type(shape), shape.vec());
    }

    #[test]
    fn test_result_type_store_answers_unit() {
        let shape = VectorShape::new(VectorElem::I32, LANES);
        assert_eq!(VectorOp::Store.result_type(shape), HirType::Unit);
    }

    #[test]
    fn test_result_type_movemask_widens_with_the_lane_count() {
        let narrow = VectorShape::new(VectorElem::I8, LANES);
        let wide = VectorShape::new(VectorElem::I8, WIDE_MASK_LANES);
        assert_eq!(VectorOp::Movemask.result_type(narrow), HirType::I32);
        assert_eq!(VectorOp::Movemask.result_type(wide), HirType::I64);
    }
}
