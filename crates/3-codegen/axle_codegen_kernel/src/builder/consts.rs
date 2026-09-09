//! The **value** door for an integer constant: a number, checked against the
//! type that will hold it.
//!
//! Entry: an LLVM integer type and a value. Exit: a constant of that type, or
//! a refusal naming the value and the window.
//!
//! # Two questions, and only one of them was answered
//!
//! A constant reaching LLVM is one of two things, and they want opposite
//! treatment:
//!
//! | | what it is | what a width that cannot hold it means |
//! |---|---|---|
//! | **a pattern** | bits chosen for their positions — `1 << sign_pos`, an `int_min` mask, a tag | truncation is the intent; the pattern was written *for* that width |
//! | **a value** | a number the program means — a length, an offset, a limit, a discriminant | the number is not the one that will be emitted, and nothing says so |
//!
//! [`super::FnBuilder::const_int_of`] and
//! [`super::FnBuilder::const_of_kind`] answer the first, deliberately:
//! `const_of_kind`'s doc states that two's-complement reduction is what the
//! hardware does and that sema range-checks a source literal upstream. That
//! reasoning holds, and nothing here changes it.
//!
//! The second had no door, so it went through inkwell's:
//! `IntType::const_int(value: u64, sign_extend: bool)`, which takes a `u64`
//! and a flag and checks neither against the type.
//! `i8_type().const_int(300, false)` is `44`, silently — the same loss the
//! front end refuses at a narrowing `as`, arriving instead at the site that
//! mints the constant, where no analysis is left to catch it.
//!
//! [`super::FnBuilder::const_exact`] is that door. Choosing between the two is
//! the one judgement a call site keeps, and it is the judgement it should
//! keep: only the site knows whether it wrote a number or a bit pattern.
//!
//! # Which reading the window takes
//!
//! [`IntWindow::either_reading`] — `[-128, 255]` at eight bits. An LLVM
//! integer type carries a width and no signedness, so this is the only window
//! that answers "can this type hold this value" without the caller first
//! stating a reading it may not have. `0xFF` and `-1` are both eight-bit
//! values, and a rule admitting one and refusing the other would reject
//! writing a byte pattern. It is the same union the front end's
//! provable-truncation refusal takes, so a constant the back end mints and a
//! cast the front end refuses answer to one definition of "fits".
//!
//! # About the extension flag
//!
//! It decides nothing at this call shape, and that is worth stating because a
//! parameter that does nothing everywhere is one a reader eventually believes
//! in. `value as u64` is the full two's-complement pattern, already as wide as
//! the door accepts, so LLVM truncates to the type and the flag has no bit
//! left to choose for any width up to 64.
//! `test_int_ignores_the_extension_flag_at_this_call_shape` holds that rather
//! than assuming it.
//!
//! # Which way conservative runs
//!
//! Towards **refusing**. A rejected constant is a typed error at the site that
//! asked for it, naming the value and the window; an accepted wrong one is a
//! literal in the emitted program that no later pass has any reason to
//! question. There is no third outcome to trade against.

use axle_common::{IntBits, IntKind};
use inkwell::context::Context;
use inkwell::types::{BasicTypeEnum, IntType, PointerType};
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::AddressSpace;

use super::{Cond, FnBuilder, IntWindow, IrError, IrResult};

/// The value is not one the type's width holds under either reading.
const VALUE_OUTSIDE_WIDTH: &str = "const_exact: the type's width holds no such value";

/// The width has no representable window — over 64 bits, which LLVM's
/// `u64`-taking constant door could not carry regardless.
const WIDTH_HAS_NO_WINDOW: &str = "const_exact: no window for a width past 64 bits";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `value` as a constant of `ty`, refused when the width does not hold it.
    ///
    /// The **value** door — see the module doc for the pattern one, and for
    /// why the choice between them belongs to the call site.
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
}

/// The default opaque LLVM pointer type (`ptr` in textual IR).
///
/// A free function on the context because that is the only receiver every
/// caller shares: a lowerer holds a carrier, an attribute helper holds a bare
/// `&Context`, and the kernel's own type builders hold neither. One spelling
/// means the address space is chosen in one place — every open-coded
/// `ptr_type(AddressSpace::default())` is a site that would have to be found
/// again the day a target's default is not zero.
pub fn opaque_ptr_type(ctx: &Context) -> PointerType<'_> {
    ctx.ptr_type(AddressSpace::default())
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// The `i1` type, which is what a predicate is and what a `bool` local
    /// holds.
    ///
    /// Named here so a site that needs the *type* asks for it rather than
    /// reaching through the carrier to the context — the same reason
    /// [`opaque_ptr_type`] exists.
    pub fn bool_type(&self) -> IntType<'ctx> {
        self.ctx.bool_type()
    }

    /// See [`opaque_ptr_type`] — the carrier-shaped spelling of it.
    pub fn opaque_ptr_type(&self) -> PointerType<'ctx> {
        opaque_ptr_type(self.ctx)
    }

    /// An `i1` constant.
    pub fn const_bool(&self, value: bool) -> Cond<'ctx> {
        Cond::wrap(self.ctx.bool_type().const_int(u64::from(value), false))
    }

    /// An `i8` constant carrying the low 8 bits of `v` (sign-extended into
    /// the LLVM constant, so a negative `v` yields the two's-complement `i8`).
    pub fn const_i8(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i8_type(), v as u64, true)
    }

    /// The constant of `kind` denoting `value` — the one place a source
    /// literal stops being a mathematical integer and becomes machine bits.
    ///
    /// A literal is carried at the width it may *denote* (no 64-bit integer
    /// holds both `i64::MIN` and `u64::MAX`), and LLVM wants a constant of the
    /// operand's own width. [`IntKind::wrap`] is what bridges them, and it is
    /// the honest bridge: it is two's-complement reduction, which is exactly
    /// what the hardware does to a value that leaves the window, so a literal
    /// that fits produces itself and one that does not produces the value the
    /// program would compute. Sema range-checks before this point; nothing here
    /// silently accepts what it rejected.
    ///
    /// The `as u64` is safe by construction rather than by hope: `wrap` has
    /// already reduced the value into a window at most 64 bits wide, so the
    /// low 64 bits are the whole of it.
    pub fn const_of_kind(&self, kind: IntKind, value: i128) -> IntValue<'ctx> {
        let ty = self.int_type_of(kind);
        self.const_int_of(ty, kind.wrap(value) as u64, kind.is_signed())
    }

    /// The LLVM integer type `kind` lowers to.
    ///
    /// Width only: LLVM integers carry no signedness, which lives on the
    /// *instructions* (`sdiv`/`udiv`, `sext`/`zext`) rather than on the type.
    pub fn int_type_of(&self, kind: IntKind) -> inkwell::types::IntType<'ctx> {
        match kind.width() {
            IntBits::B8 => self.ctx.i8_type(),
            IntBits::B16 => self.ctx.i16_type(),
            IntBits::B32 => self.ctx.i32_type(),
            IntBits::B64 => self.ctx.i64_type(),
        }
    }

    /// An `i16` constant carrying the low 16 bits of `v` (sign-extended).
    pub fn const_i16(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i16_type(), v as u64, true)
    }

    /// An `i32` constant carrying the low 32 bits of `v` (sign-extended).
    pub fn const_i32(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i32_type(), v as u64, true)
    }

    /// An `i64` constant equal to `v` (sign-extended, which is exact at 64
    /// bits — the value round-trips).
    pub fn const_i64(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i64_type(), v as u64, true)
    }

    /// An `i64` constant equal to the unsigned `v` (zero-extended, exact at
    /// 64 bits).
    pub fn const_u64(&self, v: u64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i64_type(), v, false)
    }

    /// A null opaque pointer (`ptr null` in textual IR).
    pub fn const_null(&self) -> PointerValue<'ctx> {
        self.opaque_ptr_type().const_null()
    }

    /// The all-ones constant of `ty` (`-1` two's-complement, i.e. every bit
    /// set) — the width-agnostic bitmask a caller ANDs / XORs against.
    pub fn const_all_ones(&self, ty: IntType<'ctx>) -> IntValue<'ctx> {
        ty.const_all_ones()
    }

    /// An integer constant of the explicit width `ty` holding `v`; when
    /// `sign_extend` is set, `v`'s high bit is propagated to fill `ty` (the
    /// two's-complement encoding of a negative value narrower than `ty`).
    /// The primitive the width-named helpers above delegate to.
    pub fn const_int_of(&self, ty: IntType<'ctx>, v: u64, sign_extend: bool) -> IntValue<'ctx> {
        ty.const_int(v, sign_extend)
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
