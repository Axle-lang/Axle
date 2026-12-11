//! SIMD lane kinds (`VectorElem`) and lane shapes (`VectorShape`).
//!
//! The `(elem, lanes)` pair every SIMD op is typed by, shared by sema's
//! `vector_builtins` dispatch and codegen's lowering so the two agree on a
//! shape. `Copy + Eq + Hash`, so the enclosing
//! [`super::call_target::HirCallTarget::VectorBuiltin`] stays a collection
//! key even though [`axle_hir_core::ty::HirType`] is `PartialEq`-only.

use crate::ty::HirType;

/// Numeric lane kind allowed for SIMD vectors. Mirrors the scalar
/// arm of [`axle_hir_core::ty::HirType`] but restricted to the ten numeric types
/// `parse_simd_vec_name` accepts (`i8`…`i64`, `u8`…`u64`, `f32`, `f64`).
/// `Copy` + `Eq` + `Hash` so the enclosing `HirCallTarget` stays trivially
/// derivable.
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
/// [`axle_hir_core::ty::HirType::Vec`], [`VectorShape::name`] for the
/// user-facing type spelling (`"f32x8"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct VectorShape {
    pub elem: VectorElem,
    pub lanes: u32,
}

/// Width of the `i32` a `movemask` packs up to this many lane bits into; also the
/// lane count above which one `i32` no longer holds a bit per lane.
const MASK_NARROW_WORD_BITS: u32 = 32;
/// Width of the `i64` a `movemask` of more than [`MASK_NARROW_WORD_BITS`] lanes packs into.
const MASK_WIDE_WORD_BITS: u32 = 64;

impl VectorShape {
    /// Constructor — purely for `let s = VectorShape::new(F32, 8);`
    /// ergonomics, equivalent to the struct literal.
    pub const fn new(elem: VectorElem, lanes: u32) -> Self {
        Self { elem, lanes }
    }

    /// Build the corresponding [`axle_hir_core::ty::HirType::Vec`] — boxes `elem`
    /// once so callers don't repeat `Box::new`.
    pub fn vec(self) -> HirType {
        HirType::Vec {
            elem: Box::new(self.elem.to_hir_type()),
            lanes: self.lanes,
        }
    }

    /// Recover a shape from a `HirType::Vec` (the inverse of [`Self::vec`]).
    /// `None` for any non-vector type, or a lane that is not a numeric
    /// primitive.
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

    /// Whole width in bits — `lanes × lane bits`, `None` past `u32`.
    pub fn bits(self) -> Option<u32> {
        self.elem.bits().checked_mul(self.lanes)
    }

    /// `true` when a source program can name this shape: a whole
    /// [nameable width](Self::is_nameable_width). An op whose result lane
    /// count is chosen by its operands (a shuffle into a different width)
    /// must land on one of these.
    pub fn is_representable(self) -> bool {
        self.bits().is_some_and(Self::is_nameable_width)
    }

    /// `true` for a vector width a program can name, in bits: 64, 128, 256 or
    /// 512, the widths the SIMD register files hold. The one list the type
    /// parser and the ops that choose a width both read.
    pub const fn is_nameable_width(bits: u32) -> bool {
        matches!(bits, 64 | 128 | 256 | 512)
    }

    /// Width of the integer `movemask` packs this shape's lane bits into:
    /// `i32` up to 32 lanes, `i64` above: a 64-lane `u8x64` mask needs every
    /// bit of an `i64`, and a narrower shape packs into an `i32`.
    pub fn mask_word_bits(self) -> u32 {
        if self.lanes > MASK_NARROW_WORD_BITS {
            MASK_WIDE_WORD_BITS
        } else {
            MASK_NARROW_WORD_BITS
        }
    }

    /// `true` when `movemask` packs this shape into an `i64` rather than an `i32`.
    pub fn mask_word_is_wide(self) -> bool {
        self.mask_word_bits() == MASK_WIDE_WORD_BITS
    }

    /// Result shape of `dotPairs`: each pair of adjacent lanes becomes one
    /// lane of twice the width, so the whole width is unchanged.
    /// `None` for a lane with no wider signed integer to widen into.
    pub fn pair_sums(self) -> Option<Self> {
        let wide = match self.elem {
            VectorElem::I8 => VectorElem::I16,
            VectorElem::I16 => VectorElem::I32,
            VectorElem::I32 => VectorElem::I64,
            VectorElem::I64
            | VectorElem::U8
            | VectorElem::U16
            | VectorElem::U32
            | VectorElem::U64
            | VectorElem::F32
            | VectorElem::F64 => return None,
        };
        Some(Self::new(wide, self.lanes / 2))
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
    /// [`Self::name`], which is the user-facing source spelling (`"u8"`).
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
    /// The one mapping all three read, so they cannot spell a lane apart.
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

    /// Smallest and largest value a lane holds, for an integer lane — the
    /// bounds a saturating conversion clamps to. `None` for a float lane.
    pub fn int_range(self) -> Option<(i128, i128)> {
        if self.is_float() {
            return None;
        }
        let bits = self.bits();
        Some(if self.is_signed() {
            (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
        } else {
            (0, (1i128 << bits) - 1)
        })
    }

    /// Project to the equivalent [`axle_hir_core::ty::HirType`] scalar — a bijection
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
    /// before choosing a shape, so the lane kind agrees with the array the
    /// loop actually reads rather than being assumed.
    pub fn from_hir_type(ty: &HirType) -> Option<Self> {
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
            // A window narrows values, not the lane the integer is laid out as.
            HirType::Bounded { base, .. } => Self::from_hir_type(base),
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
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const I8_MIN: i128 = i8::MIN as i128;
    const I8_MAX: i128 = i8::MAX as i128;
    const U8_MAX: i128 = u8::MAX as i128;
    const I64_MIN: i128 = i64::MIN as i128;
    const I64_MAX: i128 = i64::MAX as i128;
    const U64_MAX: i128 = u64::MAX as i128;
    const F32X8_BITS: u32 = 256;
    const SHAPE_LANES: u32 = 8;
    const WIDE_LANES: u32 = 16;
    const NARROW_MASK_LANES: u32 = 32;
    const WIDE_MASK_LANES: u32 = NARROW_MASK_LANES + 1;
    /// Lanes of 64-bit elements whose total width is exactly 2^32 bits, one past
    /// what a `u32` width holds.
    const LANES_PAST_U32_BITS: u32 = 1 << 26;

    #[test]
    fn test_vector_elem_bits_is_the_lane_width() {
        let widths = [
            (VectorElem::I8, 8),
            (VectorElem::U8, 8),
            (VectorElem::I16, 16),
            (VectorElem::U16, 16),
            (VectorElem::I32, 32),
            (VectorElem::U32, 32),
            (VectorElem::F32, 32),
            (VectorElem::I64, 64),
            (VectorElem::U64, 64),
            (VectorElem::F64, 64),
        ];
        for (elem, width) in widths {
            assert_eq!(elem.bits(), width, "{elem:?}");
        }
    }

    /// Signedness is false only for the unsigned integer lanes; floats answer
    /// true, which is what the signed-vs-unsigned opcode selection relies on.
    #[test]
    fn test_vector_elem_is_signed_is_false_only_for_unsigned_lanes() {
        for elem in [
            VectorElem::I8,
            VectorElem::I16,
            VectorElem::I32,
            VectorElem::I64,
            VectorElem::F32,
            VectorElem::F64,
        ] {
            assert!(elem.is_signed(), "{elem:?}");
        }
        for elem in [
            VectorElem::U8,
            VectorElem::U16,
            VectorElem::U32,
            VectorElem::U64,
        ] {
            assert!(!elem.is_signed(), "{elem:?}");
        }
    }

    /// The intrinsic mangling tag is the bit type: an unsigned lane mangles as
    /// its signed-width counterpart, because LLVM types carry no signedness.
    #[test]
    fn test_vector_elem_bit_tag_drops_signedness_and_keeps_the_width() {
        assert_eq!(VectorElem::U8.bit_tag(), "i8");
        assert_eq!(VectorElem::U64.bit_tag(), "i64");
        assert_eq!(VectorElem::I32.bit_tag(), "i32");
        assert_eq!(VectorElem::F32.bit_tag(), "f32");
        assert_eq!(VectorElem::F64.bit_tag(), "f64");
    }

    #[test]
    fn test_vector_elem_int_range_spans_the_window_of_its_width_and_is_none_for_floats() {
        assert_eq!(VectorElem::I8.int_range(), Some((I8_MIN, I8_MAX)));
        assert_eq!(VectorElem::U8.int_range(), Some((0, U8_MAX)));
        assert_eq!(VectorElem::I64.int_range(), Some((I64_MIN, I64_MAX)));
        assert_eq!(VectorElem::U64.int_range(), Some((0, U64_MAX)));
        assert_eq!(VectorElem::F32.int_range(), None);
    }

    #[test]
    fn test_vector_elem_hir_type_round_trips_every_lane_with_its_signedness() {
        let every_lane = [
            VectorElem::I8,
            VectorElem::I16,
            VectorElem::I32,
            VectorElem::I64,
            VectorElem::U8,
            VectorElem::U16,
            VectorElem::U32,
            VectorElem::U64,
            VectorElem::F32,
            VectorElem::F64,
        ];
        for elem in every_lane {
            assert_eq!(
                VectorElem::from_hir_type(&elem.to_hir_type()),
                Some(elem),
                "{elem:?}"
            );
        }
        assert_eq!(VectorElem::U8.to_hir_type(), HirType::U8);
    }

    #[test]
    fn test_vector_elem_from_hir_type_refuses_non_numeric_scalars() {
        for ty in [HirType::Bool, HirType::Char, HirType::String, HirType::Unit] {
            assert_eq!(VectorElem::from_hir_type(&ty), None, "{ty:?}");
        }
    }

    #[test]
    fn test_vector_shape_name_spells_the_element_and_the_lane_count() {
        assert_eq!(VectorShape::new(VectorElem::U8, WIDE_LANES).name(), "u8x16");
    }

    #[test]
    fn test_vector_shape_bits_is_the_lane_count_times_the_lane_width() {
        assert_eq!(
            VectorShape::new(VectorElem::F32, SHAPE_LANES).bits(),
            Some(F32X8_BITS)
        );
    }

    #[test]
    fn test_vector_shape_bits_past_u32_is_none_and_unrepresentable() {
        let shape = VectorShape::new(VectorElem::F64, LANES_PAST_U32_BITS);
        assert_eq!(shape.bits(), None);
        assert!(!shape.is_representable());
    }

    #[test]
    fn test_vector_shape_is_nameable_width_accepts_register_widths_and_refuses_others() {
        for bits in [64, 128, 256, 512] {
            assert!(VectorShape::is_nameable_width(bits), "{bits}");
        }
        for bits in [0, 32, 96, 1024] {
            assert!(!VectorShape::is_nameable_width(bits), "{bits}");
        }
    }

    #[test]
    fn test_vector_shape_is_representable_follows_the_width_it_occupies() {
        assert!(VectorShape::new(VectorElem::F32, SHAPE_LANES).is_representable());
        assert!(!VectorShape::new(VectorElem::F32, 3).is_representable());
    }

    /// A `movemask` packs one bit per lane into an `i32` up to 32 lanes, and
    /// needs an `i64` from 33 lanes on.
    #[test]
    fn test_vector_shape_mask_word_bits_widens_past_thirty_two_lanes() {
        let narrow = VectorShape::new(VectorElem::U8, NARROW_MASK_LANES);
        let wide = VectorShape::new(VectorElem::U8, WIDE_MASK_LANES);
        assert_eq!(narrow.mask_word_bits(), 32);
        assert_eq!(wide.mask_word_bits(), 64);
    }

    #[test]
    fn test_vector_shape_pair_sums_widens_each_signed_lane_and_keeps_the_width() {
        let pairs = [
            (
                VectorShape::new(VectorElem::I8, WIDE_LANES),
                VectorShape::new(VectorElem::I16, WIDE_LANES / 2),
            ),
            (
                VectorShape::new(VectorElem::I16, SHAPE_LANES),
                VectorShape::new(VectorElem::I32, SHAPE_LANES / 2),
            ),
            (
                VectorShape::new(VectorElem::I32, 4),
                VectorShape::new(VectorElem::I64, 2),
            ),
        ];
        for (shape, widened) in pairs {
            assert_eq!(shape.pair_sums(), Some(widened), "{shape:?}");
            assert_eq!(widened.bits(), shape.bits(), "{shape:?}");
        }
    }

    #[test]
    fn test_vector_shape_pair_sums_refuses_a_lane_with_no_wider_signed_integer() {
        for elem in [
            VectorElem::I64,
            VectorElem::U8,
            VectorElem::U32,
            VectorElem::F32,
            VectorElem::F64,
        ] {
            assert_eq!(
                VectorShape::new(elem, SHAPE_LANES).pair_sums(),
                None,
                "{elem:?}"
            );
        }
    }

    #[test]
    fn test_vector_shape_integer_mask_maps_each_lane_to_its_integer_twin() {
        let twins = [
            (VectorElem::F32, VectorElem::I32),
            (VectorElem::F64, VectorElem::I64),
            (VectorElem::U8, VectorElem::I8),
            (VectorElem::U16, VectorElem::I16),
            (VectorElem::U32, VectorElem::I32),
            (VectorElem::U64, VectorElem::I64),
            (VectorElem::I16, VectorElem::I16),
        ];
        for (lane, mask) in twins {
            assert_eq!(
                VectorShape::new(lane, SHAPE_LANES).integer_mask(),
                VectorShape::new(mask, SHAPE_LANES),
                "{lane:?}"
            );
        }
    }

    #[test]
    fn test_vector_shape_vec_round_trips_through_from_vec_type() {
        let shape = VectorShape::new(VectorElem::I64, 2);
        assert_eq!(
            shape.vec(),
            HirType::Vec {
                elem: Box::new(HirType::I64),
                lanes: 2,
            }
        );
        assert_eq!(VectorShape::from_vec_type(&shape.vec()), Some(shape));
    }

    #[test]
    fn test_vector_shape_from_vec_type_refuses_a_scalar_and_a_non_numeric_lane() {
        assert_eq!(VectorShape::from_vec_type(&HirType::I32), None);
        let string_lanes = HirType::Vec {
            elem: Box::new(HirType::String),
            lanes: SHAPE_LANES,
        };
        assert_eq!(VectorShape::from_vec_type(&string_lanes), None);
    }

    /// The lane signedness is part of the shape: a `u8x16` value is not the
    /// `i8x16` vector that shares its bit pattern.
    #[test]
    fn test_vector_shape_matches_vec_distinguishes_lane_signedness() {
        let unsigned = VectorShape::new(VectorElem::U8, WIDE_LANES);
        assert!(unsigned.matches_vec(&unsigned.vec()));
        let signed_twin = HirType::Vec {
            elem: Box::new(HirType::I8),
            lanes: WIDE_LANES,
        };
        assert!(!unsigned.matches_vec(&signed_twin));
    }
}
