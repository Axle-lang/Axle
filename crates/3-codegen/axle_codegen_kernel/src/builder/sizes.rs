//! ABI size / alignment of an LLVM type, as an `i64` SSA operand.
//!
//! Every runtime allocator signature takes its byte count in `i64`, while
//! inkwell's `Type::size_of()` yields the target's index width — `i64` on a
//! 64-bit target, `i32` on a 32-bit one. A call site that passes the raw
//! `size_of()` through is therefore correct on one target and rejected by
//! `verify()` on another, and a call site that normalises it by hand is one
//! more copy of a conversion that must match every other copy.
//!
//! This module is that conversion, once. It is the *value* counterpart of
//! [`AbiLayout`](crate::layout::AbiLayout), which answers the same question
//! as a Rust `u64` for a caller that needs the number at compile time
//! (a `dereferenceable(n)` operand); these return an SSA value ready to
//! pass as a call argument.
//!
//! Both read LLVM's target-independent `size_of` / `getAlignOf` constant
//! expressions, so the number is the one the datalayout in force will
//! produce — the kernel never estimates a layout itself.

use inkwell::types::BasicType;
use inkwell::values::IntValue;

use super::{FnBuilder, IrError, IrResult};

/// An unsized type has no `size_of` constant: an opaque struct (declared,
/// never defined) and a function type are the two shapes that reach here.
const UNSIZED_TYPE: &str = "type_size_i64: the type has no statically known size";

/// A measure wider than `i64` cannot be normalised without losing bits, so
/// it is refused rather than silently truncated. No LLVM target produces
/// one today; the guard names the assumption instead of relying on it.
const WIDER_THAN_I64: &str = "type_size_i64: the measure is wider than i64";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// ABI size of `ty` in bytes, normalised to `i64`.
    ///
    /// This is the single normalisation: a site that calls `ty.size_of()`
    /// directly and widens it itself reopens the drift channel between two
    /// call sites feeding the *same* allocator signature.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when `ty` has no statically known size (an opaque
    /// struct), or when the measure is wider than `i64`; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError)(inkwell::builder::BuilderError).
    pub fn type_size_i64<T: BasicType<'ctx>>(&self, ty: T, name: &str) -> IrResult<IntValue<'ctx>> {
        let size = ty.size_of().ok_or_else(|| IrError::shape(UNSIZED_TYPE))?;
        self.normalize_measure_to_i64(size, name)
    }

    /// ABI alignment of `ty` in bytes, normalised to `i64` — the operand
    /// form of the same fact [`AbiLayout::abi_alignment`](crate::layout::AbiLayout::abi_alignment)
    /// returns as a Rust `u32`. Every sized LLVM type has an alignment, so
    /// only the width normalisation can fail.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the measure is wider than `i64`; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError)(inkwell::builder::BuilderError).
    pub fn type_align_i64<T: BasicType<'ctx>>(
        &self,
        ty: T,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        let align = ty.get_alignment();
        self.normalize_measure_to_i64(align, name)
    }

    /// Widen a target-width measure to `i64`. Zero-extension is the correct
    /// direction for both measures: a size and an alignment are unsigned
    /// byte counts, so no sign bit exists to preserve.
    fn normalize_measure_to_i64(
        &self,
        measure: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        let width = measure.get_type().get_bit_width();
        if width == 64 {
            return Ok(measure);
        }
        if width > 64 {
            return Err(IrError::shape(WIDER_THAN_I64));
        }
        Ok(self
            .builder
            .build_int_z_extend_or_bit_cast(measure, self.ctx.i64_type(), name)?)
    }
}
