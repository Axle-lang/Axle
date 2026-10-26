//! SIMD lane kinds (`VectorElem`) and lane shapes (`VectorShape`).
//!
//! The `(elem, lanes)` pair every SIMD op is typed by, shared by sema's
//! `vector_builtins` dispatch and codegen's lowering so the two agree on a
//! shape. `Copy + Eq + Hash`, so the enclosing
//! [`super::call_target::HirCallTarget::VectorBuiltin`] stays a collection
//! key even though [`crate::ty::HirType`] is `PartialEq`-only.

use crate::ty::HirType;

/// Numeric lane kind allowed for SIMD vectors. Mirrors the scalar
/// arm of [`crate::ty::HirType`] but restricted to the ten numeric types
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
/// [`crate::ty::HirType::Vec`], [`VectorShape::name`] for the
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
