//! Bit intrinsics — `cttz_iN` / `ctlz_iN` / `popcnt_iN` (counts),
//! `bitreverse_i64` / `bswap_i64` (permutations), `rotl_i64` /
//! `rotr_i64` (rotates).
//!
//! Each lowers to one LLVM intrinsic (`@llvm.cttz` / `ctlz` / `ctpop` /
//! `bitreverse` / `bswap` / `fshl` / `fshr`), which LLVM turns into the native
//! instruction where the target has one.
//!
//! The stdlib wrappers (`trailingZeros*`, `leadingZeros*`, `popCount*`,
//! `bitReverse64`, `byteSwap64`, `rotateLeft64`, `rotateRight64`) route through
//! these because LLVM's loop-idiom recogniser does not recover the intrinsic
//! from a pure-Axle body at -O3 (the bit-reverse loop auto-vectorises into an
//! `or`-reduction tree instead) and the body is paid in full at -O0 / -O1.
//!
//! `is_zero_poison` is `false` on `cttz` / `ctlz`, so `cttz(0)` returns the bit
//! width, as the stdlib wrapper contract documents.

use axle_common::IntBits;
use axle_hir::HirExpr;

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Context, Int, Value};
use axle_codegen_kernel::module;
use axle_codegen_kernel::types::IntRepr;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// `abs(x)` → `@llvm.abs.iN` with `is_int_min_poison = false`: the peephole
/// that synthesises this builtin fires only for `srem` by a positive literal,
/// so the range `[-(c-1), c-1]` never reaches `INT_MIN`.
pub(super) fn lower_abs<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let lowered = cg.lower_expr(&args[0])?;
    let int_v = downcast::expect_int(lowered, msg::ABS_OPERAND_IS_AN_INTEGER)?;
    let int_ty = int_v.repr();
    let bits = int_ty.bits();
    if !matches!(bits, 8 | 16 | 32 | 64) {
        return Err(internal_err(msg::SREM_ABS_UNSUPPORTED_TY));
    }
    let intrinsic_name = module::int_intrinsic_symbol(labels::LL_INTR_ABS, bits);
    let bool_ty = cg.ir().bool_type();
    let is_int_min_poison = bool_ty.const_zero();
    let call_args = CallArgs::new().and(int_v).and(is_int_min_poison);
    let signature = call_args.fn_type(int_ty)?;
    let func = cg.declare_shaped_fn(&intrinsic_name, signature)?;
    let site = cg.ir().call(func, &call_args, labels::LL_ABS)?;
    cg.call_basic_value(site, msg::LLVM_ABS_NO_VALUE)
}

/// Which bit intrinsic a lowering row asks for: a `u8` because a const generic
/// parameter cannot be an enum on stable (`adt_const_params`), named so a row
/// says which intrinsic.
pub(super) mod family {
    /// `llvm.cttz` — count trailing zeros; carries `is_zero_poison`, always
    /// passed `false` (see the module doc).
    pub(in crate::hir_codegen::builtins) const CTTZ: u8 = 0;
    /// `llvm.ctlz` — count leading zeros; `is_zero_poison` as for [`CTTZ`].
    pub(in crate::hir_codegen::builtins) const CTLZ: u8 = 1;
    /// `llvm.ctpop` — population count; takes no poison flag.
    pub(in crate::hir_codegen::builtins) const CTPOP: u8 = 2;
    /// `llvm.bitreverse` — reverse the bit order.
    pub(in crate::hir_codegen::builtins) const BITREVERSE: u8 = 3;
    /// `llvm.bswap` — reverse the byte order.
    pub(in crate::hir_codegen::builtins) const BSWAP: u8 = 4;
    /// `llvm.fshl` — funnel shift left, the rotate-left lowering.
    pub(in crate::hir_codegen::builtins) const FSHL: u8 = 5;
    /// `llvm.fshr` — funnel shift right, the rotate-right lowering.
    pub(in crate::hir_codegen::builtins) const FSHR: u8 = 6;
}

/// How an intrinsic's operand list is shaped — the one thing that differs
/// between the families beyond the symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperandShape {
    /// One operand plus the trailing `is_zero_poison` flag — `cttz` / `ctlz`.
    UnaryPoisonFlagged,
    /// One operand and nothing else — `ctpop`, `bitreverse`, `bswap`.
    Unary,
    /// Value, value, count — a rotate lowered as a funnel shift.
    FunnelRotate,
}

/// One `(family, width)` resolved: the LLVM symbol, the type its signature is
/// built at, and the operand shape — one decision, so one struct. Kept apart, a
/// symbol naming one width can sit beside a signature built at another.
struct BitIntrinsicRow<'ctx> {
    symbol: String,
    int_ty: IntRepr<'ctx>,
    shape: OperandShape,
}

impl<'ctx> BitIntrinsicRow<'ctx> {
    /// What a family constant stands for: the intrinsic's stem and operand
    /// list, `None` for a number no [`family`] constant declares. The **one**
    /// place a family is named: "resolve this pair" and "which family could not
    /// be lowered" both read it, and a second table would disagree.
    fn family_of(family: u8) -> Option<(&'static str, OperandShape)> {
        Some(match family {
            family::CTTZ => (labels::LL_INTR_CTTZ, OperandShape::UnaryPoisonFlagged),
            family::CTLZ => (labels::LL_INTR_CTLZ, OperandShape::UnaryPoisonFlagged),
            family::CTPOP => (labels::LL_INTR_CTPOP, OperandShape::Unary),
            family::BITREVERSE => (labels::LL_INTR_BITREVERSE, OperandShape::Unary),
            family::BSWAP => (labels::LL_INTR_BSWAP, OperandShape::Unary),
            family::FSHL => (labels::LL_INTR_FSHL, OperandShape::FunnelRotate),
            family::FSHR => (labels::LL_INTR_FSHR, OperandShape::FunnelRotate),
            _ => return None,
        })
    }

    /// The row for `(family, bits)`, `None` when the table names no such pair.
    ///
    /// Both matches are **total**: an unknown width or family leaves without a
    /// row rather than defaulting, which would mint `llvm.cttz.i16` against a
    /// 64-bit signature, reported only at `module.verify()` far from the row.
    ///
    /// The stem and width meet once, in the kernel's
    /// [`int_intrinsic_symbol`](axle_codegen_kernel::module::int_intrinsic_symbol),
    /// and the same `bits` builds the signature, so they cannot name different
    /// widths.
    fn of(context: &'ctx Context, family: u8, bits: u32) -> Option<Self> {
        let int_ty = match bits {
            32 => context.types().int(IntBits::B32),
            64 => context.types().int(IntBits::B64),
            _ => return None,
        };
        let (stem, shape) = Self::family_of(family)?;
        Some(Self {
            symbol: module::int_intrinsic_symbol(stem, bits),
            int_ty,
            shape,
        })
    }
}

/// One lowering for every `(family, width)` the bit builtins name, so a
/// registration row in [`super`] states both rather than encoding them in a
/// function name. Const generics because a `LowerFn` row is a plain `fn`
/// pointer with nowhere to carry data; the cost is a `u8` where an enum
/// belongs, and [`BitIntrinsicRow::of`] validates the pair once to pay it back.
///
/// # Errors
/// [`msg::bit_intrinsic_unknown_row`] when the row names a pair the table has
/// no entry for. Otherwise the shared body's: an operand whose width is not
/// `BITS` is a sema ↔ codegen drift (see [`BitIntrinsicRow::operand`]), and an
/// intrinsic call that yields no value is an internal error.
pub(super) fn lower_bit_intrinsic<'ctx, 'hir, const FAMILY: u8, const BITS: u32>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let row = BitIntrinsicRow::of(cg.context, FAMILY, BITS).ok_or_else(|| {
        // A stem means the family is named and the width is not; no stem means
        // no row declares the family.
        let stem = BitIntrinsicRow::family_of(FAMILY).map(|(stem, _)| stem);
        internal_err(msg::bit_intrinsic_unknown_row(stem, FAMILY, BITS))
    })?;
    match row.shape {
        // A funnel shift over the value twice: a different arity, a different body.
        OperandShape::FunnelRotate => row.lower_funnel_rotate(cg, args),
        // The unary shapes differ only in the trailing flag, so the shape
        // travels, not a `bool`; both are named so an added shape
        // is routed by hand.
        OperandShape::UnaryPoisonFlagged | OperandShape::Unary => row.lower_unary(cg, args),
    }
}

impl<'ctx> BitIntrinsicRow<'ctx> {
    /// Lower a rotate to a funnel shift: `rotl(x, n) = fshl(x, x, n)`, `rotr(x, n)
    /// = fshr(x, x, n)`. The wrappers type the count `i32` and the intrinsic is
    /// monomorphic, so the count is zero-extended to the value width. The shift
    /// is taken modulo the bit width, reproducing the wrappers' `n & 63`
    /// including `rotl(x, 64) == rotl(x, 0) == x`.
    fn lower_funnel_rotate<'hir>(
        &self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        args: &[HirExpr],
    ) -> Result<Value<'ctx>, CodegenError> {
        let value = self.operand(cg.lower_int(&args[0])?)?;
        // Zero-extended: a small non-negative amount, with the intrinsic's
        // mod-width reduction handling any value.
        let raw_count = cg.lower_int(&args[1])?;
        let count = if raw_count.bits() == self.int_ty.bits() {
            raw_count
        } else {
            cg.ir()
                .int_z_extend(raw_count, self.int_ty, labels::LL_BIT_COUNT_WIDE)?
        };
        // The declaration reads the three widths off the arguments, so a count
        // at the wrong width cannot be declared away.
        self.call(cg, CallArgs::new().and(value).and(value).and(count))
    }

    /// Lower the one-operand shapes: `cttz` / `ctlz` carry a trailing
    /// `is_zero_poison` flag, the rest do not.
    fn lower_unary<'hir>(
        &self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        args: &[HirExpr],
    ) -> Result<Value<'ctx>, CodegenError> {
        let arg = self.operand(cg.lower_int(&args[0])?)?;
        let mut call_args = CallArgs::new().and(arg);
        if self.shape == OperandShape::UnaryPoisonFlagged {
            call_args.push(cg.ir().bool_type().const_zero());
        }
        self.call(cg, call_args)
    }

    /// Declare the intrinsic at the arguments' own types, so they cannot
    /// disagree with the signature about the poison flag, and call it.
    fn call<'hir>(
        &self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        call_args: CallArgs<'ctx>,
    ) -> Result<Value<'ctx>, CodegenError> {
        let signature = call_args.fn_type(self.int_ty)?;
        let func = cg.declare_shaped_fn(&self.symbol, signature)?;
        let site = cg.ir().call(func, &call_args, labels::LL_BIT_INTRINSIC)?;
        cg.call_basic_value(site, msg::bit_intrinsic_no_value(&self.symbol))
    }

    /// Verify a lowered operand's width equals the monomorphic intrinsic's and
    /// return it typed. Sema's widening brings the operand to the exact width,
    /// so a mismatch is drift, reported and never patched: a zext would inflate
    /// `ctlz`'s leading-zero count.
    fn operand(&self, value: Int<'ctx>) -> Result<Int<'ctx>, CodegenError> {
        let value_bits = value.bits();
        let intrinsic_bits = self.int_ty.bits();
        if value_bits != intrinsic_bits {
            return Err(internal_err(msg::bit_intrinsic_width_mismatch(
                &self.symbol,
                value_bits,
                intrinsic_bits,
            )));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::module::int_intrinsic_symbol;

    use super::family::{BITREVERSE, BSWAP, CTLZ, CTPOP, CTTZ, FSHL, FSHR};
    use super::{BitIntrinsicRow, OperandShape};

    /// The `(family, width)` pairs the registration rows in [`super::super`]
    /// name.
    ///
    /// Restated rather than read: a row is a `LowerFn` pointer with its const
    /// generics erased into it, so nothing can recover the pair from the table.
    /// A row added there and left out here is untested by *this* file; the
    /// exact-call-text IR test each builtin carries in [`super::super`] is the
    /// end-to-end half.
    const REGISTERED: &[(u8, u32)] = &[
        (CTTZ, 32),
        (CTTZ, 64),
        (CTLZ, 32),
        (CTLZ, 64),
        (CTPOP, 32),
        (CTPOP, 64),
        (BITREVERSE, 64),
        (BSWAP, 64),
        (FSHL, 64),
        (FSHR, 64),
    ];

    /// The symbol names the width the signature is built at.
    ///
    /// This is the property the const-generic table exists to hold, and the
    /// one a `_ => i64_type()` default silently broke: it would mint
    /// `llvm.cttz.i16` against a 64-bit signature, which LLVM reports only at
    /// `module.verify()`, far from the row that asked for it.
    #[test]
    fn test_every_registered_row_names_the_width_its_signature_is_built_at() {
        let ctx = Context::new();
        for &(family, bits) in REGISTERED {
            let row = BitIntrinsicRow::of(&ctx, family, bits)
                .unwrap_or_else(|| panic!("family {family} at i{bits} is a registered row"));
            assert_eq!(
                row.int_ty.bits(),
                bits,
                "family {family}: the signature width must be the one the row named"
            );
            let (stem, _) = BitIntrinsicRow::family_of(family)
                .unwrap_or_else(|| panic!("family {family} is a declared family"));
            assert_eq!(
                row.symbol,
                int_intrinsic_symbol(stem, bits),
                "family {family}: symbol {} must be {stem} mangled at width i{bits}",
                row.symbol
            );
        }
    }

    /// No two families answer to the same symbol at one width — the check that
    /// a copy-pasted `labels::ll_*_intrinsic` row would fail.
    #[test]
    fn test_registered_rows_have_pairwise_distinct_symbols() {
        let ctx = Context::new();
        let mut seen: Vec<String> = Vec::new();
        for &(family, bits) in REGISTERED {
            let row = BitIntrinsicRow::of(&ctx, family, bits)
                .unwrap_or_else(|| panic!("family {family} at i{bits} is a registered row"));
            assert!(
                !seen.contains(&row.symbol),
                "family {family} at i{bits} reuses symbol {}",
                row.symbol
            );
            seen.push(row.symbol);
        }
    }

    /// Only `cttz` / `ctlz` carry the `is_zero_poison` operand; threading it
    /// through `ctpop` would be an arity mismatch LLVM accepts at declaration.
    #[test]
    fn test_only_the_counting_families_carry_the_poison_operand() {
        let ctx = Context::new();
        let shape = |family: u8, bits: u32| {
            BitIntrinsicRow::of(&ctx, family, bits)
                .unwrap_or_else(|| panic!("family {family} at i{bits} is a registered row"))
                .shape
        };
        assert_eq!(shape(CTTZ, 32), OperandShape::UnaryPoisonFlagged);
        assert_eq!(shape(CTLZ, 64), OperandShape::UnaryPoisonFlagged);
        assert_eq!(shape(CTPOP, 32), OperandShape::Unary);
        assert_eq!(shape(BITREVERSE, 64), OperandShape::Unary);
        assert_eq!(shape(BSWAP, 64), OperandShape::Unary);
        assert_eq!(shape(FSHL, 64), OperandShape::FunnelRotate);
        assert_eq!(shape(FSHR, 64), OperandShape::FunnelRotate);
    }

    /// A width the table does not name yields no row at all.
    ///
    /// Defaulting an unnamed width to a named one would mint a symbol (`.i16`)
    /// against a signature of another width.
    #[test]
    fn test_an_unnamed_width_yields_no_row() {
        let ctx = Context::new();
        for bits in [1, 8, 16, 128] {
            assert!(
                BitIntrinsicRow::of(&ctx, CTTZ, bits).is_none(),
                "i{bits} is not a width this table names — it must refuse, not default"
            );
        }
    }

    /// A family constant the table does not name yields no row.
    ///
    /// A wildcard family arm would lower any unnamed constant as a rotate.
    #[test]
    fn test_an_unnamed_family_yields_no_row() {
        let ctx = Context::new();
        for family in [7u8, 9, 200, u8::MAX] {
            assert!(
                BitIntrinsicRow::of(&ctx, family, 64).is_none(),
                "family {family} is not one this table names — it must refuse, not default"
            );
        }
    }
}
