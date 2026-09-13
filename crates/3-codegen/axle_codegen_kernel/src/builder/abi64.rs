//! Transporting a value across a uniform `i64` boundary, and back.
//!
//! A runtime ABI that hands every result through one `i64` slot (a task
//! handle, a resumed coroutine result) needs two conversions that are exact
//! inverses: widen on the producing side, narrow on the consuming side. The
//! failure mode when they are written as two independent `match`es is the
//! worst kind available — a value silently corrupted across a thread
//! boundary, surfacing far from the site that encoded it, with no
//! diagnostic.
//!
//! [`Abi64Encoding`] is the fix: **one** value decides both directions.
//! [`FnBuilder::widen_to_abi64`] and [`FnBuilder::narrow_from_abi64`] are
//! two projections of the same enum, so a new encoding is a compile error
//! in both — reciprocity becomes a property of the type rather than a
//! promise in a comment.
//!
//! The kernel names no source-language type (R-09). The encoding describes
//! only what LLVM needs to know — a width, whether the width extends by
//! sign or by zero, a float bit pattern, a pointer — and the back-end
//! projects its own type system onto it in one exhaustive `match` of its
//! own. [`Abi64Encoding::Boxed`] is the escape hatch for a value too large
//! for the slot: the kernel transports the box *address*; allocating,
//! storing, loading and freeing the box stays the back-end's, since it owns
//! the allocator symbols.

use std::num::NonZeroU32;

use inkwell::types::IntType;
use inkwell::values::IntValue;

use super::sealed::Wraps;
use super::{
    expect_float, expect_int, expect_ptr, Float, FnBuilder, Int, IrError, IrResult, Pointer, Value,
};

/// Names for the intermediate values of a multi-step conversion. The caller
/// names the *result*; these name the steps, so the printed IR reads as one
/// conversion rather than three anonymous temporaries.
const F32_TO_F64: &str = "abi64.f32.ext";
const F64_FROM_BITS: &str = "abi64.f64.frombits";

/// The value handed to [`FnBuilder::widen_to_abi64`] does not have the LLVM
/// shape its encoding announces.
const WIDEN_INT_KIND: &str = "widen_to_abi64: an integer encoding needs an integer value";
/// See [`WIDEN_INT_KIND`].
const WIDEN_FLOAT_KIND: &str = "widen_to_abi64: a float encoding needs a float value";
/// See [`WIDEN_INT_KIND`].
const WIDEN_PTR_KIND: &str = "widen_to_abi64: a pointer encoding needs a pointer value";
/// Reinterpreting a float's bits must land on the integer slot.
const FLOAT_BITS_NOT_INT: &str = "widen_to_abi64: the float bit pattern must be an integer";
/// The mirror: reinterpreting the slot's bits must land on a float.
const SLOT_BITS_NOT_FLOAT: &str = "narrow_from_abi64: the slot's bits must reinterpret as a float";
/// The integer value's own width contradicts the width the encoding
/// declares — the encoding is derived from a type, so a mismatch means the
/// value and the type it is claimed to have have drifted apart.
const WIDEN_INT_WIDTH: &str = "widen_to_abi64: the value's width differs from the encoded width";
/// The slot is `i64` by definition; a narrower or wider raw value means the
/// caller read it from something other than the ABI slot.
const NARROW_NOT_I64: &str = "narrow_from_abi64: the transported value must be i64";
/// An integer encoding outside `1..=64` cannot ride a 64-bit slot.
const BAD_INT_WIDTH: &str = "abi64: an integer encoding must be 1..=64 bits wide";
/// LLVM has one float width per bit count the slot can carry; 32 and 64 are
/// the two an `i64` transports without loss.
const BAD_FLOAT_WIDTH: &str = "abi64: a float encoding must be 32 or 64 bits wide";

/// How one value crosses a uniform `i64` ABI slot.
///
/// Deliberately *not* a description of a source type: a width plus an
/// extension rule is everything LLVM needs, and keeping it at that level is
/// what lets this live in the L0 kernel. The back-end owns the projection
/// from its own types onto these encodings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Abi64Encoding {
    /// No value crosses. Widening yields the conventional zero and ignores
    /// whatever it was handed; narrowing yields that zero back. A caller
    /// with its own unit representation substitutes it after narrowing.
    Unit,
    /// A `bits`-wide integer whose high bits carry meaning — widened by
    /// sign-extension so a negative value survives the slot.
    SignedInt {
        /// Width in bits, in `1..=64`.
        bits: u32,
    },
    /// A `bits`-wide integer that is never negative (a boolean, a Unicode
    /// scalar, an unsigned count) — widened by zero-extension.
    UnsignedInt {
        /// Width in bits, in `1..=64`.
        bits: u32,
    },
    /// A float transported as its **bit pattern**, not as a numeric
    /// conversion. A 32-bit float is extended to 64 bits first: `fpext`
    /// followed by `fptrunc` round-trips every finite `f32` exactly, since
    /// every `f32` is representable in `f64`.
    FloatBits {
        /// Width in bits: 32 or 64.
        bits: u32,
    },
    /// A pointer, transported by `ptrtoint` / `inttoptr`.
    Pointer,
    /// A value too large for the slot, transported as the address of a
    /// heap box holding it. At the LLVM level that is a pointer — the
    /// variant stays distinct so a back-end's `match` must decide, on the
    /// producing side, to allocate and store, and on the consuming side to
    /// load and free. The kernel moves the address; it does not own the
    /// allocator.
    Boxed,
}

impl Abi64Encoding {
    /// `true` when the caller must box the value before widening and unbox
    /// it after narrowing — the transported `i64` is an address, not the
    /// value itself.
    pub fn needs_box(self) -> bool {
        matches!(self, Abi64Encoding::Boxed)
    }

    /// Refuse a width the slot cannot carry, before any IR is emitted.
    fn check(self) -> IrResult<()> {
        match self {
            Abi64Encoding::SignedInt { bits } | Abi64Encoding::UnsignedInt { bits } => {
                if bits == 0 || bits > 64 {
                    return Err(IrError::shape_detail(BAD_INT_WIDTH, format!("got {bits}")));
                }
                Ok(())
            }
            Abi64Encoding::FloatBits { bits } => {
                if bits != 32 && bits != 64 {
                    return Err(IrError::shape_detail(
                        BAD_FLOAT_WIDTH,
                        format!("got {bits}"),
                    ));
                }
                Ok(())
            }
            Abi64Encoding::Unit | Abi64Encoding::Pointer | Abi64Encoding::Boxed => Ok(()),
        }
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Encode `value` into the `i64` ABI slot as `encoding` describes.
    ///
    /// For [`Abi64Encoding::Boxed`], `value` is the **box address** the
    /// caller has already allocated and stored into.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the encoding declares a width the slot
    /// cannot carry, or when `value`'s LLVM shape contradicts the encoding
    /// (a float value under an integer encoding, an `i32` under an `i16`
    /// encoding); otherwise propagates an inkwell
    /// [`BuilderError`](inkwell::builder::BuilderError).
    pub fn widen_to_abi64(
        &self,
        value: Value<'ctx>,
        encoding: Abi64Encoding,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        encoding.check()?;
        let i64_ty = self.ctx.i64_type();
        match encoding {
            Abi64Encoding::Unit => Ok(self.const_i64(0)),
            Abi64Encoding::SignedInt { bits } => {
                let v = self.encoded_int(value, bits)?;
                if bits == 64 {
                    return Ok(Int::wrap(v));
                }
                self.emit(|b| b.build_int_s_extend(v, i64_ty, name))
            }
            Abi64Encoding::UnsignedInt { bits } => {
                let v = self.encoded_int(value, bits)?;
                if bits == 64 {
                    return Ok(Int::wrap(v));
                }
                self.emit(|b| b.build_int_z_extend(v, i64_ty, name))
            }
            Abi64Encoding::FloatBits { bits } => {
                let v = expect_float(value, WIDEN_FLOAT_KIND)?.llvm();
                let as_f64 = if bits == 32 {
                    self.builder
                        .build_float_ext(v, self.ctx.f64_type(), F32_TO_F64)?
                } else {
                    v
                };
                expect_int(
                    self.emit(|b| b.build_bit_cast(as_f64, i64_ty, name))?,
                    FLOAT_BITS_NOT_INT,
                )
            }
            Abi64Encoding::Pointer | Abi64Encoding::Boxed => {
                let p = expect_ptr(value, WIDEN_PTR_KIND)?.llvm();
                self.emit(|b| b.build_ptr_to_int(p, i64_ty, name))
            }
        }
    }

    /// Decode `raw` out of the `i64` ABI slot — the exact inverse of
    /// [`Self::widen_to_abi64`] for the same `encoding`.
    ///
    /// For [`Abi64Encoding::Boxed`] the result is the **box address**; the
    /// caller loads the value out of it and frees the box.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the encoding declares a width the slot
    /// cannot carry, or when `raw` is not `i64`; otherwise propagates an
    /// inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn narrow_from_abi64(
        &self,
        value: Int<'ctx>,
        encoding: Abi64Encoding,
        name: &str,
    ) -> IrResult<Value<'ctx>> {
        encoding.check()?;
        let raw = value.llvm();
        let raw_bits = value.bits();
        if raw_bits != 64 {
            return Err(IrError::shape_detail(
                NARROW_NOT_I64,
                format!("got i{raw_bits}"),
            ));
        }
        match encoding {
            Abi64Encoding::Unit => Ok(self.const_i64(0).into()),
            Abi64Encoding::SignedInt { bits } | Abi64Encoding::UnsignedInt { bits } => {
                if bits == 64 {
                    return Ok(value.into());
                }
                let narrow = self.int_type_of_width(bits)?;
                let narrowed: Int<'ctx> = self.emit(|b| b.build_int_truncate(raw, narrow, name))?;
                Ok(narrowed.into())
            }
            Abi64Encoding::FloatBits { bits } => {
                let as_f64 = expect_float(
                    Value::wrap(self.builder.build_bit_cast(
                        raw,
                        self.ctx.f64_type(),
                        F64_FROM_BITS,
                    )?),
                    SLOT_BITS_NOT_FLOAT,
                )?
                .llvm();
                if bits == 64 {
                    return Ok(Float::wrap(as_f64).into());
                }
                let narrowed: Float<'ctx> =
                    self.emit(|b| b.build_float_trunc(as_f64, self.ctx.f32_type(), name))?;
                Ok(narrowed.into())
            }
            Abi64Encoding::Pointer | Abi64Encoding::Boxed => {
                let p: Pointer<'ctx> =
                    self.emit(|b| b.build_int_to_ptr(raw, self.pointer_type().llvm(), name))?;
                Ok(p.into())
            }
        }
    }

    /// The interned LLVM integer type of `bits` bits. `Abi64Encoding::check`
    /// has already bounded the width; this maps LLVM's own refusal onto the
    /// same message rather than assuming the bound a second time.
    fn int_type_of_width(&self, bits: u32) -> IrResult<IntType<'ctx>> {
        let width = NonZeroU32::new(bits).ok_or_else(|| IrError::shape(BAD_INT_WIDTH))?;
        self.ctx
            .custom_width_int_type(width)
            .map_err(|_| IrError::shape(BAD_INT_WIDTH))
    }

    /// The integer operand an integer encoding describes, checked against
    /// the declared width. The width check is what makes the round-trip
    /// law hold: narrowing truncates to `bits`, so a value that was in fact
    /// wider would come back mutilated with nothing to signal it.
    fn encoded_int(&self, value: Value<'ctx>, bits: u32) -> IrResult<IntValue<'ctx>> {
        let v = expect_int(value, WIDEN_INT_KIND)?;
        let got = v.bits();
        if got != bits {
            return Err(IrError::shape_detail(
                WIDEN_INT_WIDTH,
                format!("encoding declares i{bits}, value is i{got}"),
            ));
        }
        Ok(v.llvm())
    }
}
