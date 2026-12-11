//! Tag-first aggregates — the constant form of a `{ tag, payload… }` struct.
//!
//! A *tag-first* struct is the classic discriminated-union layout: field 0 is
//! an integer selector, and whatever follows is the payload the selector
//! chooses between. A back-end reaches for it wherever a value carries which
//! of several shapes it is — a language enum, a variant record, a tagged
//! pointer pair.
//!
//! This module builds the case that needs no instruction: a **constant** whose
//! selector is known and whose payload is not written. It exists as a
//! primitive rather than as three lines at each call site because those lines
//! encode the layout — that the selector is field 0, that the rest is zeroed
//! rather than undef — and a layout spelled at N sites is a layout that can
//! disagree with itself at the N+1st.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09). What the
//! selector *means* is the caller's convention; the kernel only assembles the
//! aggregate and refuses one whose selector does not fit the slot it declares.

use inkwell::values::BasicValueEnum;

use crate::builder::sealed::Wraps;
use crate::builder::{Int, IrError, IrResult, Struct, StructRepr};

/// A struct with no fields has no field 0 to carry a selector, so there is no
/// aggregate to build and the caller was handed the wrong type.
const NO_TAG_FIELD: &str = "tag_first_constant: the struct declares no tag field";

/// Field 0 holding something other than an integer means the layout this
/// function assumes is not the layout the caller has.
const TAG_NOT_INT: &str = "tag_first_constant: field 0 of the struct is not an integer";

/// A selector narrower or wider than its slot cannot be stored into it. LLVM
/// would refuse the constant, and refusing here names *which* of the two
/// widths was wrong while the caller is still on the stack.
const TAG_WIDTH_MISMATCH: &str = "tag_first_constant: the tag width is not the tag field's width";

/// A constant of `st` whose field 0 is `tag` and whose every later field is
/// zero.
///
/// Zeroed rather than undef, and that is a decision the caller cannot make
/// later: two constants of the same selector must be the same value, or
/// comparing two aggregates built at different sites answers on bytes no one
/// wrote. Undef would also make the constant unusable as a global's
/// initialiser, which is half of why it is a constant at all — the other half
/// being that a constant needs no positioned builder, so a caller can produce
/// one before any block exists.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when `st` declares no fields, when field 0 is not an
/// integer, or when `tag`'s width is not field 0's width.
pub fn tag_first_constant<'ctx>(st: StructRepr<'ctx>, tag: Int<'ctx>) -> IrResult<Struct<'ctx>> {
    let tag_field = st.field(0).ok_or_else(|| IrError::shape(NO_TAG_FIELD))?;
    let tag_ty = tag_field
        .as_int()
        .ok_or_else(|| IrError::shape(TAG_NOT_INT))?;
    if tag_ty.bits() != tag.bits() {
        return Err(IrError::shape(TAG_WIDTH_MISMATCH));
    }
    let fields = (0..st.field_count())
        .map(|i| match i {
            0 => Ok(tag.llvm().into()),
            _ => st
                .field(i)
                .map(|t| t.llvm().const_zero())
                .ok_or_else(|| IrError::shape(NO_TAG_FIELD)),
        })
        .collect::<IrResult<Vec<BasicValueEnum<'ctx>>>>()?;
    Ok(Struct::wrap(st.llvm().const_named_struct(&fields)))
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::*;
    use crate::ir::Context;
    use crate::types::{array_type_of, Packing, Repr};
    use crate::widths::SignFill;

    /// The nominal shape: a payload-free `{ i32 }` takes the selector and
    /// nothing else, and comes back a constant.
    #[test]
    fn test_tag_first_constant_tag_only_struct_carries_the_tag() {
        let ctx = Context::new();
        let st = ctx
            .types()
            .struct_of(&[ctx.types().int(IntBits::B32).into()], Packing::Padded);
        let v = tag_first_constant(
            st,
            ctx.types()
                .int(IntBits::B32)
                .const_bits(7, SignFill::Zeroed),
        )
        .expect("a { i32 } struct has an integer field 0 at the tag's width");
        assert!(v.is_const(), "the aggregate must stay a constant");
        assert_eq!(v.repr().field_count(), 1);
    }

    /// A payload-bearing `{ i32, [2 x i64] }` writes the selector and leaves
    /// the union zeroed — the case that distinguishes this from a bare
    /// `const_int`, and the one a nullary variant of a payload-bearing enum
    /// takes.
    #[test]
    fn test_tag_first_constant_payload_fields_are_zeroed() {
        let ctx = Context::new();
        let payload: Repr<'_> = array_type_of(ctx.types().int(IntBits::B64), 2)
            .expect("a two-element array fits LLVM")
            .into();
        let st = ctx.types().struct_of(
            &[ctx.types().int(IntBits::B32).into(), payload],
            Packing::Padded,
        );
        let v = tag_first_constant(
            st,
            ctx.types()
                .int(IntBits::B32)
                .const_bits(3, SignFill::Zeroed),
        )
        .expect("a { i32, [2 x i64] } struct has an integer field 0 at the tag's width");
        assert!(v.is_const());
        assert_eq!(v.repr().field_count(), 2);
    }

    /// The refusal that keeps the width from being assumed: a selector of a
    /// different width than its slot is named here rather than assembled into
    /// a constant LLVM would reject with no call site attached.
    #[test]
    fn test_tag_first_constant_mismatched_tag_width_is_refused() {
        let ctx = Context::new();
        let st = ctx
            .types()
            .struct_of(&[ctx.types().int(IntBits::B32).into()], Packing::Padded);
        let err = tag_first_constant(
            st,
            ctx.types()
                .int(IntBits::B64)
                .const_bits(1, SignFill::Zeroed),
        );
        assert!(
            matches!(err, Err(IrError::Shape { invariant, .. }) if invariant == TAG_WIDTH_MISMATCH),
            "an i64 tag in an i32 tag field must be refused by width",
        );
    }

    /// A struct with no fields has no field 0, so there is nothing to build —
    /// refused rather than answered with an empty aggregate.
    #[test]
    fn test_tag_first_constant_empty_struct_is_refused() {
        let ctx = Context::new();
        let st = ctx.types().struct_of(&[], Packing::Padded);
        let err = tag_first_constant(
            st,
            ctx.types()
                .int(IntBits::B32)
                .const_bits(1, SignFill::Zeroed),
        );
        assert!(
            matches!(err, Err(IrError::Shape { invariant, .. }) if invariant == NO_TAG_FIELD),
            "a fieldless struct has no tag slot and must be refused",
        );
    }

    /// Field 0 holding a pointer means the caller's layout is not the one this
    /// primitive assembles.
    #[test]
    fn test_tag_first_constant_non_integer_tag_field_is_refused() {
        let ctx = Context::new();
        let st = ctx
            .types()
            .struct_of(&[ctx.types().pointer().into()], Packing::Padded);
        let err = tag_first_constant(
            st,
            ctx.types()
                .int(IntBits::B32)
                .const_bits(1, SignFill::Zeroed),
        );
        assert!(
            matches!(err, Err(IrError::Shape { invariant, .. }) if invariant == TAG_NOT_INT),
            "a pointer field 0 is not a tag slot and must be refused",
        );
    }
}
