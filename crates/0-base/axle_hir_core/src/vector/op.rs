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

use crate::ty::HirType;

use super::shape::{VectorElem, VectorShape};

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
    /// `T.convert(v)` — each lane to `to`, lane count kept. A wider lane
    /// extends by the source's signedness, a narrower one keeps the low bits,
    /// an equal width reads the same bits under the other signedness.
    /// Integer lanes only.
    Convert { to: VectorElem },
    /// `T.saturate(v)` — each lane to the narrower `to`, clamped to `to`'s
    /// range instead of wrapped: the packing step of an integer kernel.
    Saturate { to: VectorElem },
    /// `T.reinterpret(v)` — the same bits read as `to`, whose whole width
    /// equals the operand's.
    Reinterpret { to: VectorShape },
    /// `a.shuffle(b, indices)`, or `a.shuffle(indices)` with a count other
    /// than `a`'s lanes — the general shuffle. Index `i` picks `a[i]` below
    /// `shape.lanes` and `b[i - shape.lanes]` from there; the index count is
    /// the result's lane count, `lanes`. Args `[a, mask]` or `[a, b, mask]`,
    /// the mask a constant `Vec<i32, lanes>`.
    Permute { lanes: u32 },
    /// `a.laneMin(b)` — the smaller of each lane pair, by the lane's
    /// signedness. Integer lanes.
    LaneMin,
    /// `a.laneMax(b)` — the larger of each lane pair. Integer lanes.
    LaneMax,
    /// `v.abs()` — absolute value per lane, `INT_MIN` staying `INT_MIN`.
    /// Signed integer lanes.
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
}

/// The operations a method call can select by name. The others are reached
/// another way: the literal constructor has no method, a conversion is
/// resolved against its target type, and a fused or permuting form is built by
/// a pass.
const METHOD_SELECTABLE: [VectorOp; 25] = [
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
];

impl VectorOp {
    /// The vector operands a lane-wise op takes, its receiver included — one
    /// for `abs`, `leadingZeros` and `popcount`, two for the rest — or `None`
    /// for an op that is not lane-wise. Sema checks a call's arity and codegen
    /// its lowering against this one answer.
    pub fn lanewise_operands(self) -> Option<usize> {
        match self {
            VectorOp::Abs | VectorOp::LeadingZeros | VectorOp::PopCount => Some(1),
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
            | VectorOp::StoreCompressed => None,
        }
    }

    /// `true` when the op reads or writes lanes of a buffer, `args[0]`, at
    /// an element index — the ops whose access may carry the buffer's alias
    /// class.
    pub fn addresses_buffer(self) -> bool {
        matches!(
            self,
            VectorOp::Load | VectorOp::Store | VectorOp::StoreCompressed
        )
    }

    /// `true` when the op writes to memory (codegen must NOT treat
    /// the call as side-effect-free).
    pub fn has_side_effect(self) -> bool {
        matches!(self, VectorOp::Store | VectorOp::StoreCompressed)
    }

    /// `true` when the op is restricted to floating-point lanes
    /// (`Fma`).
    pub fn requires_float(self) -> bool {
        matches!(self, VectorOp::Fma)
    }

    /// User-facing method name — the spelling that appears after
    /// the receiver dot (`f32x8.<name>(…)`). Centralises the
    /// `"splat"` / `"fma"` / `"load"` / … literals that sema's
    /// dispatcher and diagnostics would otherwise duplicate.
    ///
    /// `LiteralConstruct` returns `"literal"` — there's no method
    /// for it (it's the bare `f32x8(…)` constructor) but the name
    /// keeps diagnostics readable.
    pub fn method_name(self) -> &'static str {
        match self {
            VectorOp::Splat => "splat",
            VectorOp::Load => "load",
            VectorOp::Store => "store",
            VectorOp::Fma => "fma",
            VectorOp::Sum => "sum",
            VectorOp::Max => "max",
            VectorOp::Min => "min",
            VectorOp::Select => "select",
            VectorOp::Shuffle => "shuffle",
            VectorOp::LiteralConstruct => "literal",
            VectorOp::Eq => "eq",
            VectorOp::Movemask => "movemask",
            // Never parsed from source — the pass builds it. The name is
            // the composition it stands for, so a diagnostic or an
            // `--emit=hir` dump reads as the code the user wrote.
            VectorOp::EqMovemask => "eq.movemask",
            VectorOp::Extract => "lane",
            VectorOp::Insert => "withLane",
            VectorOp::Lt => "lt",
            VectorOp::Gt => "gt",
            VectorOp::Convert { .. } => "convert",
            VectorOp::Saturate { .. } => "saturate",
            VectorOp::Reinterpret { .. } => "reinterpret",
            VectorOp::Permute { .. } => "shuffle",
            VectorOp::LaneMin => "laneMin",
            VectorOp::LaneMax => "laneMax",
            VectorOp::Abs => "abs",
            VectorOp::AddSaturating => "addSaturating",
            VectorOp::SubSaturating => "subSaturating",
            VectorOp::MulHigh => "mulHigh",
            VectorOp::DotPairs => "dotPairs",
            VectorOp::LeadingZeros => "leadingZeros",
            VectorOp::PopCount => "popcount",
            VectorOp::StoreCompressed => "storeCompressed",
        }
    }

    /// The operation a method name written after a vector receiver selects
    /// (`v.<name>(…)`, `f32x8.<name>(…)`), or `None` for a name that selects
    /// none.
    ///
    /// Derived from [`Self::method_name`] over [`METHOD_SELECTABLE`], so the two
    /// directions cannot disagree on a spelling: a name is written once.
    pub fn from_method_name(name: &str) -> Option<VectorOp> {
        METHOD_SELECTABLE
            .iter()
            .copied()
            .find(|op| op.method_name() == name)
    }

    /// Runtime-symbol "op tag" for ops that have a multi-versioned
    /// kernel in `axle_runtime::simd_dispatch`. `Sum` → `"fadd"`,
    /// `Max` → `"fmax"`, `Min` → `"fmin"`; everything else returns
    /// `None` (those either inline LLVM or have no runtime
    /// trampoline).
    pub fn reduce_op_tag(self) -> Option<&'static str> {
        match self {
            VectorOp::Sum => Some("fadd"),
            VectorOp::Max => Some("fmax"),
            VectorOp::Min => Some("fmin"),
            VectorOp::Splat
            | VectorOp::Load
            | VectorOp::Store
            | VectorOp::Fma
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
            | VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::Abs
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::DotPairs
            | VectorOp::LeadingZeros
            | VectorOp::PopCount
            | VectorOp::StoreCompressed => None,
        }
    }

    /// The type a call to this builtin over `shape` evaluates to.
    ///
    /// The one table of per-op result shape: lowering stamps the call type
    /// from it and the auto-vectoriser types the nodes it builds from it, so
    /// the stamped type and the emitted instruction cannot come apart.
    ///
    /// A lane-wise comparison answers the integer-mask shape — for float
    /// lanes the bit-equivalent integer vector (`f32xN` → `i32xN`) — because a
    /// `sext` into a float vector is illegal IR.
    pub fn result_type(self, shape: VectorShape) -> HirType {
        match self {
            VectorOp::Splat
            | VectorOp::Load
            | VectorOp::Fma
            | VectorOp::Select
            | VectorOp::Shuffle
            | VectorOp::LiteralConstruct
            | VectorOp::Insert => shape.vec(),
            VectorOp::Eq | VectorOp::Lt | VectorOp::Gt => shape.integer_mask().vec(),
            VectorOp::Sum | VectorOp::Max | VectorOp::Min | VectorOp::Extract => {
                shape.elem.to_hir_type()
            }
            VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::Abs
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::LeadingZeros
            | VectorOp::PopCount => shape.vec(),
            VectorOp::Convert { to } | VectorOp::Saturate { to } => {
                VectorShape::new(to, shape.lanes).vec()
            }
            VectorOp::Reinterpret { to } => to.vec(),
            VectorOp::Permute { lanes } => VectorShape::new(shape.elem, lanes).vec(),
            // A shape with no pair sums never passes sema's `dotPairs` check; the
            // operand shape stands in so a recovery node still has a type.
            VectorOp::DotPairs => shape.pair_sums().unwrap_or(shape).vec(),
            VectorOp::Store | VectorOp::StoreCompressed => HirType::Unit,
            VectorOp::Movemask | VectorOp::EqMovemask => {
                if shape.mask_word_is_wide() {
                    HirType::I64
                } else {
                    HirType::I32
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn op_reduce_tag_only_for_reductions() {
        assert_eq!(VectorOp::Sum.reduce_op_tag(), Some("fadd"));
        assert_eq!(VectorOp::Max.reduce_op_tag(), Some("fmax"));
        assert_eq!(VectorOp::Min.reduce_op_tag(), Some("fmin"));
        for op in [
            VectorOp::Splat,
            VectorOp::Load,
            VectorOp::Store,
            VectorOp::Fma,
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
            assert_eq!(op.reduce_op_tag(), None, "{:?}", op);
        }
    }

    #[test]
    fn only_fma_requires_float() {
        assert!(VectorOp::Fma.requires_float());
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
