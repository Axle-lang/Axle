//! LLVM constants and the types they are minted at.
//!
//! Two doors for an integer constant, and the call site chooses. A **value** —
//! a length, an offset, a limit — goes through [`FnBuilder::const_exact`],
//! which refuses a width that would change it. A **bit pattern** — `1 <<
//! sign_pos`, an `int_min` mask, a tag — goes through
//! [`FnBuilder::const_int_of`] or [`FnBuilder::const_of_kind`], where LLVM
//! truncates, which is what the hardware does and what the pattern was written
//! for. Only the site knows which one it wrote.
//!
//! `const_exact` takes the window admitting **either reading** of the width —
//! `0xFF` and `-1` are both eight-bit values — because an LLVM integer type
//! carries no signedness for a caller to state. Refusing is the conservative
//! direction: a rejected constant is a typed error at the site that asked, an
//! accepted wrong one is a literal no later pass has reason to question.

use inkwell::context::Context;
use inkwell::types::{BasicTypeEnum, IntType, PointerType};
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::AddressSpace;

use axle_common::{IntBits, IntKind};

use super::{Cond, FnBuilder, IntWindow, IrError, IrResult};

/// The value is not one the type's width holds under either reading.
const VALUE_OUTSIDE_WIDTH: &str = "const_exact: the type's width holds no such value";

/// The width has no representable window — over 64 bits, which LLVM's
/// `u64`-taking constant door could not carry regardless.
const WIDTH_HAS_NO_WINDOW: &str = "const_exact: no window for a width past 64 bits";

/// The default opaque LLVM pointer type (`ptr` in textual IR).
///
/// A free function on the context because that is the only receiver every
/// caller shares: a lowerer holds a carrier, an attribute helper a bare
/// `&Context`, the kernel's own type builders neither. One spelling means the
/// address space is chosen once — an open-coded
/// `ptr_type(AddressSpace::default())` is a site to find again the day a
/// target's default is not zero.
pub fn opaque_ptr_type(ctx: &Context) -> PointerType<'_> {
    ctx.ptr_type(AddressSpace::default())
}

/// The LLVM integer type `kind` lowers to.
///
/// Width only: LLVM integers carry no signedness, which lives on the
/// *instructions* (`sdiv`/`udiv`, `sext`/`zext`) rather than on the type.
///
/// Free rather than a method alone because a carrier that holds only the
/// context — [`MdBuilder`](crate::MdBuilder) — needs the same answer, and two
/// matches over [`IntBits`] would be two places for a width to be wrong.
pub fn int_type_of(ctx: &Context, kind: IntKind) -> IntType<'_> {
    match kind.width() {
        IntBits::B8 => ctx.i8_type(),
        IntBits::B16 => ctx.i16_type(),
        IntBits::B32 => ctx.i32_type(),
        IntBits::B64 => ctx.i64_type(),
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    // ── types ───────────────────────────────────────────────────────────

    /// The `i1` type — what a predicate is, and what a `bool` local holds.
    pub fn bool_type(&self) -> IntType<'ctx> {
        self.ctx.bool_type()
    }

    /// See [`opaque_ptr_type`] — the carrier-shaped spelling of it.
    pub fn opaque_ptr_type(&self) -> PointerType<'ctx> {
        opaque_ptr_type(self.ctx)
    }

    /// See [`int_type_of`] — the carrier-shaped spelling of it.
    pub fn int_type_of(&self, kind: IntKind) -> IntType<'ctx> {
        int_type_of(self.ctx, kind)
    }

    // ── the checked door ────────────────────────────────────────────────

    /// `value` as a constant of `ty`, refused when the width does not hold it.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `ty`'s width holds no such value under either
    /// reading, or when that width is past 64 bits. The detail names the value
    /// and the window, in the order a reader needs them.
    pub fn const_exact(&self, ty: IntType<'ctx>, value: i128) -> IrResult<IntValue<'ctx>> {
        let bits = ty.get_bit_width();
        let window = IntWindow::either_reading(bits)
            .ok_or_else(|| IrError::shape_detail(WIDTH_HAS_NO_WINDOW, format!("i{bits}")))?;
        if !window.holds(value) {
            return Err(IrError::shape_detail(
                VALUE_OUTSIDE_WIDTH,
                format!(
                    "{value} is not an i{bits}: {}..={} read signed or unsigned",
                    window.min, window.max
                ),
            ));
        }
        // `value as u64` is the full two's-complement pattern, so LLVM
        // truncates it to `bits` and the extension flag has nothing left to
        // decide — see the module doc, and the test that pins it.
        Ok(ty.const_int(value as u64, value < 0))
    }

    // ── the pattern doors ───────────────────────────────────────────────

    /// An integer constant of width `ty` holding the bits of `v`; with
    /// `sign_extend`, `v`'s high bit fills `ty`. The primitive every helper
    /// below delegates to.
    pub fn const_int_of(&self, ty: IntType<'ctx>, v: u64, sign_extend: bool) -> IntValue<'ctx> {
        ty.const_int(v, sign_extend)
    }

    /// The constant of `kind` denoting `value` — where a source literal stops
    /// being a mathematical integer and becomes machine bits.
    ///
    /// A literal is carried at the width it may *denote* (no 64-bit integer
    /// holds both `i64::MIN` and `u64::MAX`), and LLVM wants a constant of the
    /// operand's own width. [`IntKind::wrap`] bridges them by two's-complement
    /// reduction, so a literal that fits produces itself and one that does not
    /// produces the value the program would compute. Sema range-checks before
    /// this point, and the `as u64` is exact: `wrap` has already reduced into a
    /// window at most 64 bits wide.
    pub fn const_of_kind(&self, kind: IntKind, value: i128) -> IntValue<'ctx> {
        let ty = self.int_type_of(kind);
        self.const_int_of(ty, kind.wrap(value) as u64, kind.is_signed())
    }

    // The four below sign-extend: `v` is signed, so the low bits of its
    // two's-complement encoding are what the narrower type holds.

    /// An `i8` constant from the low bits of `v`.
    pub fn const_i8(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i8_type(), v as u64, true)
    }

    /// An `i16` constant from the low bits of `v`.
    pub fn const_i16(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i16_type(), v as u64, true)
    }

    /// An `i32` constant from the low bits of `v`.
    pub fn const_i32(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i32_type(), v as u64, true)
    }

    /// An `i64` constant equal to `v`.
    pub fn const_i64(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i64_type(), v as u64, true)
    }

    /// An `i64` constant equal to the unsigned `v`.
    pub fn const_u64(&self, v: u64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i64_type(), v, false)
    }

    /// An `i1` constant.
    pub fn const_bool(&self, value: bool) -> Cond<'ctx> {
        Cond::wrap(self.ctx.bool_type().const_int(u64::from(value), false))
    }

    // ── whole-value constants ───────────────────────────────────────────

    /// A null opaque pointer (`ptr null` in textual IR).
    pub fn const_null(&self) -> PointerValue<'ctx> {
        self.opaque_ptr_type().const_null()
    }

    /// The all-ones constant of `ty` — the width-agnostic bitmask a caller
    /// ANDs or XORs against.
    pub fn const_all_ones(&self, ty: IntType<'ctx>) -> IntValue<'ctx> {
        ty.const_all_ones()
    }

    /// The zero / null value of an LLVM basic type.
    pub fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
        match ty {
            BasicTypeEnum::IntType(it) => it.const_zero().into(),
            BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
            BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
            BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
            BasicTypeEnum::StructType(st) => st.const_zero().into(),
            BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
            BasicTypeEnum::ScalableVectorType(vt) => vt.const_zero().into(),
        }
    }
}
