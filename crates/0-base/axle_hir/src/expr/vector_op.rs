//! Vector builtin op classifier (`VectorOp`) + lane element kind
//! (`VectorElem`).
//!
//! These two tiny enums live on
//! [`super::call_target::HirCallTarget::VectorBuiltin`]. Keeping them
//! `Copy + Eq + Hash` lets the enclosing `HirCallTarget` stay
//! collection-key-friendly even though [`crate::ty::HirType`] is
//! `PartialEq`-only (the `Vec` payload only ever wraps a numeric
//! scalar, so a restricted `VectorElem` is both safer and cheaper).
//!
//! See [`crate::expr::call_target`] for how the variant fits into
//! the call-target enum, and the sema `vector_builtins` dispatch
//! module for the surface-syntax → variant rules.
//!
//! # The user-facing API this backs
//!
//! `f32x8.splat(0.0)`, `.load(arr, i)`, `.store(arr, i, v)`,
//! `.fma(a, b, c)`, `v.sum()`, `v.max()`, `v.min()`,
//! `f32x8.select(mask, a, b)`, `v.shuffle([…])`, and the literal-list
//! constructor `f32x8(1.0, 2.0, …)`. Each maps to one variant of
//! [`VectorOp`].

use crate::ty::HirType;

/// Numeric lane kind allowed for SIMD vectors. Mirrors the scalar
/// arm of [`crate::ty::HirType`] but restricted to the six types
/// `parse_simd_vec_name` accepts (`i8` / `i16` / `i32` / `i64` /
/// `f32` / `f64`). `Copy` + `Eq` + `Hash` so the enclosing
/// `HirCallTarget` stays trivially derivable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum VectorElem {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
}

/// Lane-shape descriptor: the `(element-kind, lane-count)` pair that
/// every SIMD op needs to carry around. Centralised here so the
/// dispatch path (sema + codegen) stops threading two scalar args
/// through every helper signature.
///
/// Use [`VectorShape::vec`] to construct the matching
/// [`crate::ty::HirType::Vec`], [`VectorShape::name`] for the
/// user-facing type spelling (`"f32x8"`), and the comparison helpers
/// to write `if a.shape() == b.shape()` instead of
/// `a.elem == b.elem && a.lanes == b.lanes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct VectorShape {
    pub elem: VectorElem,
    pub lanes: u32,
}

impl VectorShape {
    /// Constructor — purely for `let s = VectorShape::new(F32, 8);`
    /// ergonomics, equivalent to the struct literal.
    pub const fn new(elem: VectorElem, lanes: u32) -> Self {
        Self { elem, lanes }
    }

    /// Build the corresponding [`crate::ty::HirType::Vec`] — boxes `elem`
    /// once so callers don't repeat `Box::new`.
    pub fn vec(self) -> HirType {
        HirType::Vec {
            elem: Box::new(self.elem.to_hir_type()),
            lanes: self.lanes,
        }
    }

    /// Recover a shape from a `HirType::Vec` (the inverse of [`vec`]). `None`
    /// for any non-vector type, or a lane that is not a numeric primitive.
    pub fn from_vec_type(ty: &HirType) -> Option<Self> {
        if let HirType::Vec { elem, lanes } = ty {
            VectorElem::from_hir_type(elem).map(|e| Self::new(e, *lanes))
        } else {
            None
        }
    }

    /// Source-level type name — `"f32x8"`, `"i64x2"`, `"u8x16"`, …
    pub fn name(self) -> String {
        format!("{}x{}", self.elem.name(), self.lanes)
    }

    /// `true` when `ty` is exactly `Vec<elem, lanes>` matching this
    /// shape (lane kind incl. signedness + lane count). Used by sema's
    /// per-op arg validators.
    pub fn matches_vec(self, ty: &HirType) -> bool {
        Self::from_vec_type(ty) == Some(self)
    }

    /// Integer-lane shape paired with this value-lane shape — the
    /// type LLVM `select` expects for the mask. `f32xN` ↔ `i32xN`,
    /// `f64xN` ↔ `i64xN`; integer shapes (signed or unsigned) map to
    /// the signed integer of the same width.
    pub fn integer_mask(self) -> Self {
        let mask_elem = match self.elem {
            VectorElem::F32 | VectorElem::I32 | VectorElem::U32 => VectorElem::I32,
            VectorElem::F64 | VectorElem::I64 | VectorElem::U64 => VectorElem::I64,
            VectorElem::I8 | VectorElem::U8 => VectorElem::I8,
            VectorElem::I16 | VectorElem::U16 => VectorElem::I16,
        };
        Self {
            elem: mask_elem,
            lanes: self.lanes,
        }
    }
}

impl VectorElem {
    /// Bit width of a single lane.
    pub fn bits(self) -> u32 {
        match self {
            VectorElem::I8 | VectorElem::U8 => 8,
            VectorElem::I16 | VectorElem::U16 => 16,
            VectorElem::I32 | VectorElem::U32 | VectorElem::F32 => 32,
            VectorElem::I64 | VectorElem::U64 | VectorElem::F64 => 64,
        }
    }

    /// `false` for the unsigned integer lanes (`u8` … `u64`); `true`
    /// for signed integers and floats. Selects the signed vs unsigned
    /// LLVM op (`smax`/`umax`, `sdiv`/`udiv`, …) where they differ.
    pub fn is_signed(self) -> bool {
        !matches!(
            self,
            VectorElem::U8 | VectorElem::U16 | VectorElem::U32 | VectorElem::U64
        )
    }

    /// The LLVM *bit*-type tag used in intrinsic / runtime-symbol
    /// mangling (`llvm.fma.v8f32`, `llvm.vector.reduce.umax.v16i8`).
    /// Unsigned lanes mangle as their signed-width counterpart (`u8 →
    /// "i8"`) — LLVM integer types are sign-agnostic; the op opcode
    /// carries the signedness, not the type tag. Distinct from
    /// [`name`], which is the user-facing source spelling (`"u8"`).
    pub fn bit_tag(self) -> &'static str {
        match self {
            VectorElem::I8 | VectorElem::U8 => "i8",
            VectorElem::I16 | VectorElem::U16 => "i16",
            VectorElem::I32 | VectorElem::U32 => "i32",
            VectorElem::I64 | VectorElem::U64 => "i64",
            VectorElem::F32 => "f32",
            VectorElem::F64 => "f64",
        }
    }

    /// Canonical source-level name of the lane scalar — `"i8"`,
    /// `"f32"`, etc. Used by:
    /// - sema diagnostics composing the `<elem>x<lanes>` form
    ///   (`f32x8`, `i64x2`, …);
    /// - codegen as the suffix tag for LLVM intrinsic mangling
    ///   (`llvm.fma.v8f32`, `llvm.vector.reduce.fadd.v4f64`);
    /// - the runtime SIMD-dispatch trampoline symbols
    ///   (`__axle_simd_fma_f32x8`).
    ///
    /// Centralising this single mapping kills three downstream
    /// duplicates that diverged independently — `elem_name`
    /// (sema), `elem_symbol_tag` and `scalar_tag_for` (codegen).
    pub fn name(self) -> &'static str {
        match self {
            VectorElem::I8 => "i8",
            VectorElem::I16 => "i16",
            VectorElem::I32 => "i32",
            VectorElem::I64 => "i64",
            VectorElem::U8 => "u8",
            VectorElem::U16 => "u16",
            VectorElem::U32 => "u32",
            VectorElem::U64 => "u64",
            VectorElem::F32 => "f32",
            VectorElem::F64 => "f64",
        }
    }

    /// Pretty user-facing vector type name — `"f32x8"`, `"i64x2"`. The
    /// spelling a source program writes, so it is also what a diagnostic shows.
    pub fn vec_type_name(self, lanes: u32) -> String {
        format!("{}x{}", self.name(), lanes)
    }

    /// `true` for `f32` / `f64`.
    pub fn is_float(self) -> bool {
        matches!(self, VectorElem::F32 | VectorElem::F64)
    }

    /// `true` for every integer lane — signed `i8` / `i16` / `i32` /
    /// `i64` and their unsigned `u8` / `u16` / `u32` / `u64`
    /// counterparts (the complement of the float lanes).
    pub fn is_integer(self) -> bool {
        !self.is_float()
    }

    /// Project to the equivalent [`crate::ty::HirType`] scalar — a bijection
    /// with [`from_hir_type`](Self::from_hir_type), signedness included.
    ///
    /// The scalar type carries everything the lane kind carries, signedness
    /// included. Answering the *bit* type (`U8 → I8`) and leaving signedness
    /// to a flag on the enclosing `Vec` makes the projection lossy and the
    /// lane's identity a pair of fields free to disagree.
    pub fn to_hir_type(self) -> HirType {
        match self {
            VectorElem::I8 => HirType::I8,
            VectorElem::I16 => HirType::I16,
            VectorElem::I32 => HirType::I32,
            VectorElem::I64 => HirType::I64,
            VectorElem::U8 => HirType::U8,
            VectorElem::U16 => HirType::U16,
            VectorElem::U32 => HirType::U32,
            VectorElem::U64 => HirType::U64,
            VectorElem::F32 => HirType::F32,
            VectorElem::F64 => HirType::F64,
        }
    }

    /// The lane kind a scalar element type names, on its own — `None` for
    /// non-numeric or non-primitive types.
    ///
    /// A bijection with [`to_hir_type`](Self::to_hir_type): an unsigned
    /// scalar type answers for itself, so a `u8[]` gives `U8` with no flag to
    /// consult. It is what `auto_vectorize` asks of an array's element
    /// before choosing a shape, and `VectorShape::vec` then derives the
    /// enclosing `signed` from the kind — so the flag agrees with the array
    /// the loop actually reads rather than being assumed.
    pub fn from_hir_type(ty: &HirType) -> Option<Self> {
        use crate::ty::HirType;
        match ty {
            HirType::I8 => Some(VectorElem::I8),
            HirType::I16 => Some(VectorElem::I16),
            HirType::I32 => Some(VectorElem::I32),
            HirType::I64 => Some(VectorElem::I64),
            HirType::U8 => Some(VectorElem::U8),
            HirType::U16 => Some(VectorElem::U16),
            HirType::U32 => Some(VectorElem::U32),
            HirType::U64 => Some(VectorElem::U64),
            HirType::F32 => Some(VectorElem::F32),
            HirType::F64 => Some(VectorElem::F64),
            HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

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
/// | `Eq` | `(a, b: Vec<elem, lanes>)` | `Vec<elem, lanes>` (`-1` / `0` per lane) |
/// | `Movemask` | `(v: Vec<elem, lanes>)` | `i32` (low `lanes` bits = lane MSBs) |
/// | `EqMovemask` | `(a, b: Vec<elem, lanes>)` | `i32` — the fused `Eq`-then-`Movemask` pair, built by `hir_passes::peephole`, not by the surface |
/// | `Extract` | `(v: Vec<elem, lanes>, k: const int)` | `elem` |
/// | `Insert` | `(v: Vec<elem, lanes>, k: const int, x: elem)` | `Vec<elem, lanes>` |
/// | `Lt` / `Gt` | `(a, b: Vec<elem, lanes>)` | integer-mask vector (`-1` / `0` per lane) |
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
    /// matching lanes, `0` elsewhere; result shape matches the
    /// operands so `Movemask` can take its MSB directly.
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
}

impl VectorOp {
    /// `true` when the op writes to memory (codegen must NOT treat
    /// the call as side-effect-free).
    pub fn has_side_effect(self) -> bool {
        matches!(self, VectorOp::Store)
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
        }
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
            | VectorOp::Gt => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::HirType;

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
    fn test_vector_op_ordered_compares_are_appended_after_insert() {
        let index = |op: VectorOp| op as u32;
        assert_eq!(index(VectorOp::Insert), 14);
        assert_eq!(index(VectorOp::Lt), 15);
        assert_eq!(index(VectorOp::Gt), 16);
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
}
