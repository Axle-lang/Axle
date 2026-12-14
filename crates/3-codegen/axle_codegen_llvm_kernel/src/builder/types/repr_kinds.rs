//! What a representation answers, and the constants it mints.
//!
//! [`repr`](super::repr) names the kinds; this is everything a caller then asks
//! of one — a struct's field at an index, a bundle's lane count, an integer's
//! width — together with the constants each kind produces.
//!
//! A constant lives on its representation rather than on the builder because it
//! has no position: nothing is emitted, and demanding a positioned builder for
//! one is what sends a caller looking for the context again. `FnBuilder`'s
//! constant doors are one line over these.

use inkwell::types::BasicTypeEnum;

use crate::builder::sealed::Wraps;
use crate::builder::{
    Array, ArrayRepr, Float, FloatBits, FloatRepr, Int, IntRepr, IrError, IrResult, Packing,
    Pointer, PointerRepr, Repr, SignFill, Struct, StructRepr, Value, Vector, VectorRepr,
};

/// A float representation whose width is neither `f32` nor `f64`.
const UNSUPPORTED_FLOAT_WIDTH: &str = "the back end mints only f32 and f64";

impl<'ctx> IntRepr<'ctx> {
    /// How wide this integer is.
    #[must_use]
    pub fn bits(self) -> u32 {
        self.llvm.get_bit_width()
    }

    /// `v` as a constant of this width, LLVM truncating what does not fit.
    ///
    /// A **bit pattern** door, and the counterpart of
    /// [`FnBuilder::const_exact`](crate::builder::FnBuilder::const_exact), which refuses
    /// a width that would change the value.
    ///
    /// `fill` says what the bits above `v`'s own width take, which is the half
    /// the pattern alone cannot answer.
    #[must_use]
    pub fn const_bits(self, v: u64, fill: SignFill) -> Int<'ctx> {
        Int::wrap(self.llvm.const_int(v, fill.sign_extends()))
    }

    /// The zero of this width.
    #[must_use]
    pub fn const_zero(self) -> Int<'ctx> {
        Int::wrap(self.llvm.const_zero())
    }

    /// Every bit set — `-1` read as signed, the type maximum read as
    /// unsigned. What a divisor guard compares against and what a mask
    /// starts from.
    #[must_use]
    pub fn const_all_ones(self) -> Int<'ctx> {
        Int::wrap(self.llvm.const_all_ones())
    }
}

impl<'ctx> FloatRepr<'ctx> {
    /// How wide this float is.
    ///
    /// The counterpart of [`IntRepr::bits`], and the reason a caller needs no
    /// context: telling `f32` from `f64` by comparing against the two the
    /// context interns is a question the type can answer about itself.
    ///
    /// # Errors
    /// [`IrError::Shape`] for a width this back end never mints, which only IR
    /// read back from outside the kernel can carry; answering `f64` for it
    /// would misread an `f16` or `f128` as a double.
    pub fn bits(self) -> IrResult<FloatBits> {
        match self.llvm.get_bit_width() {
            32 => Ok(FloatBits::B32),
            64 => Ok(FloatBits::B64),
            other => Err(IrError::shape_detail(
                UNSUPPORTED_FLOAT_WIDTH,
                format!("f{other}"),
            )),
        }
    }

    /// `v` as a constant of this width. See [`IntRepr::const_bits`].
    #[must_use]
    pub fn const_value(self, v: f64) -> Float<'ctx> {
        Float::wrap(self.llvm.const_float(v))
    }

    /// The zero of this width.
    #[must_use]
    pub fn const_zero(self) -> Float<'ctx> {
        Float::wrap(self.llvm.const_zero())
    }
}

impl<'ctx> PointerRepr<'ctx> {
    /// The null address of this space.
    #[must_use]
    pub fn const_null(self) -> Pointer<'ctx> {
        Pointer::wrap(self.llvm.const_null())
    }
}

impl<'ctx> VectorRepr<'ctx> {
    /// Every lane holding `lane` — the splat a lane-wise compare's constant
    /// operand is.
    ///
    /// Built from the representation rather than from a value, because the lane
    /// count is the bundle's and a caller assembling the vector itself would be
    /// restating it beside the type that already carries it.
    #[must_use]
    pub fn splat(self, lane: Int<'ctx>) -> Vector<'ctx> {
        let lanes = vec![lane.llvm(); self.lanes() as usize];
        Vector::wrap(inkwell::types::VectorType::const_vector(&lanes))
    }

    /// The constant vector whose lane `i` holds `lanes[i]` — a `shufflevector`
    /// mask, or any other constant that varies by lane. `None` when `lanes`
    /// does not hold exactly this bundle's lane count.
    #[must_use]
    pub fn const_lanes(self, lanes: &[Int<'ctx>]) -> Option<Vector<'ctx>> {
        if lanes.len() != self.lanes() as usize {
            return None;
        }

        let raw: Vec<_> = lanes.iter().map(|lane| lane.llvm()).collect();
        Some(Vector::wrap(inkwell::types::VectorType::const_vector(&raw)))
    }

    /// The all-zero value of this lane bundle.
    #[must_use]
    pub fn const_zero(self) -> Vector<'ctx> {
        Vector::wrap(self.llvm.const_zero())
    }

    /// How many lanes it holds.
    #[must_use]
    pub fn lanes(self) -> u32 {
        self.llvm.get_size()
    }

    /// What one lane is.
    #[must_use]
    pub fn element(self) -> Repr<'ctx> {
        Repr::wrap(self.llvm.get_element_type())
    }

    /// A bundle of this shape whose lanes hold nothing yet — the start of a
    /// run of inserts that fills every one of them.
    #[must_use]
    pub fn undef(self) -> Vector<'ctx> {
        Vector::wrap(self.llvm.get_undef())
    }

    /// A bundle of this shape no lane of which is ever read: the base of an
    /// insert chain that overwrites every lane, or the unused operand of a
    /// one-source shuffle.
    ///
    /// `poison` rather than [`Self::undef`] there: an `undef` lane still names
    /// "some value", which keeps it alive through folds, while `poison` states
    /// that nothing depends on it, the operand LLVM's own canonical forms use.
    #[must_use]
    pub fn poison(self) -> Vector<'ctx> {
        Vector::wrap(self.llvm.get_poison())
    }
}

impl<'ctx> ArrayRepr<'ctx> {
    /// The all-zero value of this run.
    #[must_use]
    pub fn const_zero(self) -> Array<'ctx> {
        Array::wrap(self.llvm.const_zero())
    }

    /// What one element of this run is.
    #[must_use]
    pub fn element(self) -> Repr<'ctx> {
        Repr::wrap(self.llvm.get_element_type())
    }

    /// How many elements it holds.
    #[must_use]
    pub fn len(self) -> u32 {
        self.llvm.len()
    }

    /// `true` when it holds none.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// A run of this shape holding nothing yet.
    #[must_use]
    pub fn undef(self) -> Array<'ctx> {
        Array::wrap(self.llvm.get_undef())
    }
}

impl<'ctx> StructRepr<'ctx> {
    /// Whether a value of this shape has a statically known size.
    ///
    /// An opaque struct — declared and never defined — is the one shape that
    /// says no, which is why the question is answered here as well as on
    /// [`Repr`]: a caller holding the struct does not have to widen it to ask.
    #[must_use]
    pub fn is_sized(self) -> bool {
        self.llvm.size_of().is_some()
    }

    /// The representation field `index` holds, or `None` when the struct
    /// declares no such field — out of range, or still opaque.
    #[must_use]
    pub fn field(self, index: u32) -> Option<Repr<'ctx>> {
        self.llvm.get_field_type_at_index(index).map(Repr::wrap)
    }

    /// Whether its fields sit end to end rather than at their natural
    /// alignment — the question a caller handed a type it did not build has,
    /// because the two layouts put the same field at different offsets.
    #[must_use]
    pub fn is_packed(self) -> bool {
        self.llvm.is_packed()
    }

    /// How many fields this struct declares.
    #[must_use]
    pub fn field_count(self) -> u32 {
        self.llvm.count_fields()
    }

    /// Its name, or `None` for an anonymous aggregate.
    #[must_use]
    pub fn name(self) -> Option<String> {
        self.llvm
            .get_name()
            .map(|n| n.to_string_lossy().into_owned())
    }

    /// State the fields of a named struct declared without them.
    ///
    /// The second half of the two-step definition [`Types::named_struct`]
    /// opens, and the only way a type that refers to itself can be built: the
    /// name has to resolve before the field list can mention it.
    pub fn set_body(self, fields: &[Repr<'ctx>], packing: Packing) {
        let fields: Vec<BasicTypeEnum<'ctx>> = fields.iter().map(|f| f.llvm).collect();
        self.llvm.set_body(&fields, packing == Packing::Packed);
    }

    /// The all-zero value of this aggregate.
    #[must_use]
    pub fn const_zero(self) -> Struct<'ctx> {
        Struct::wrap(self.llvm.const_zero())
    }

    /// An aggregate of this shape whose fields hold nothing yet — the start of
    /// a run of inserts that fills every one of them.
    #[must_use]
    pub fn undef(self) -> Struct<'ctx> {
        Struct::wrap(self.llvm.get_undef())
    }

    /// This aggregate built from constant `fields`, with no instruction
    /// emitted.
    ///
    /// The fold of a run of inserts: where every field is already a constant,
    /// the whole aggregate is one, and a caller with no builder in reach can
    /// mint it.
    #[must_use]
    pub fn const_fields(self, fields: &[Value<'ctx>]) -> Struct<'ctx> {
        let fields: Vec<inkwell::values::BasicValueEnum<'ctx>> =
            fields.iter().map(|f| f.llvm()).collect();
        Struct::wrap(self.llvm.const_named_struct(&fields))
    }
}
