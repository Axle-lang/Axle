//! The header slots an Axle runtime object carries *behind* its user-visible
//! pointer: a `Shared<T>`'s refcount header, a dynamic array's
//! `[ capacity | length ]` pair, and a string's tagged length. Each states its
//! layout in `axle_common::limits`, and these accessors are the only place
//! those offsets become an address.
//!
//! On this side of the kernel because every offset names a field of an *Axle*
//! object, which another language's back end has none of (R-09). The kernel
//! keeps the half that survives the translation:
//! [`FnBuilder::header_slot`] refuses a slot not wholly inside the header the
//! caller declares.
//!
//! Each accessor is **safe** for that reason, and takes its width from the
//! same `limits` block the offset came from, so the two cannot be stated
//! apart.

use inkwell::types::BasicType;
use inkwell::values::PointerValue;

use axle_codegen_kernel::ir::{Addr, FnBuilder, IrResult};
use axle_common::limits::{
    ARRAY_CAP_OFFSET, ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET, SHARED_COUNT_KIND,
    SHARED_HEADER_SIZE, SHARED_STRONG_OFFSET, STRING_HEADER_SIZE, STRING_LEN_KIND,
    STRING_LEN_OFFSET,
};
use axle_common::IntKind;

/// The header fields of the three Axle object shapes that carry one.
///
/// An extension trait rather than free functions so a site reads
/// `cg.ir().array_len_field(p, label)` — the same shape as every other address
/// the builder hands back, and the same shape these had while they lived in the
/// kernel.
pub(in crate::hir_codegen) trait ObjectHeaders<'ctx> {
    /// The **strong** count of the `Shared<T>` object whose payload is
    /// `user_ptr` (refcount-header offset 0).
    ///
    /// The only one of the three refcount-header fields with a door: the weak
    /// count and the payload size are the runtime's, and the tiling test below
    /// holds them to the layout without one.
    ///
    /// # Errors
    /// Propagates the kernel door's, which the layout constants make
    /// unreachable: `limits` checks them against each other.
    fn shared_strong_field(&self, user_ptr: PointerValue<'ctx>, name: &str)
        -> IrResult<Addr<'ctx>>;

    /// The **length** slot of the dynamic array whose payload is `payload` —
    /// the count of live elements.
    ///
    /// # Errors
    /// See [`Self::shared_strong_field`].
    fn array_len_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;

    /// The **capacity** slot of that array — the allocated element count, and
    /// the byte the libc allocation starts at.
    ///
    /// # Errors
    /// See [`Self::shared_strong_field`].
    fn array_cap_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;

    /// The tagged length slot of the `string` whose payload is `payload`.
    ///
    /// The value read carries [`STRING_STATIC_LEN_TAG`](axle_common::limits::STRING_STATIC_LEN_TAG)
    /// in its high bit for a literal, so a caller wanting a count masks it off.
    /// That is the caller's, not this door's: the slot holds what it holds, and
    /// one of the two readers wants the tag.
    ///
    /// # Errors
    /// See [`Self::shared_strong_field`].
    fn string_len_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;
}

impl<'ctx> ObjectHeaders<'ctx> for FnBuilder<'ctx, '_> {
    fn shared_strong_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        shared_header_field(
            self,
            user_ptr,
            SHARED_STRONG_OFFSET,
            SHARED_COUNT_KIND,
            name,
        )
    }

    fn array_len_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        array_header_field(self, payload, ARRAY_LEN_OFFSET, name)
    }

    fn array_cap_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        array_header_field(self, payload, ARRAY_CAP_OFFSET, name)
    }

    fn string_len_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        header_field(
            self,
            payload,
            STRING_HEADER_SIZE,
            STRING_LEN_OFFSET,
            STRING_LEN_KIND,
            name,
        )
    }
}

/// The one place a `Shared<T>` refcount-header offset becomes an address.
///
/// `user_ptr` always carries a `SHARED_HEADER_SIZE`-byte header before it, so
/// an offset within it stays inside the allocation. Naming the three here is
/// what keeps a lowering from writing `-16` / `-12` / `-8` by hand.
fn shared_header_field<'ctx>(
    ir: &FnBuilder<'ctx, '_>,
    user_ptr: PointerValue<'ctx>,
    offset: i64,
    holds: IntKind,
    name: &str,
) -> IrResult<Addr<'ctx>> {
    header_field(ir, user_ptr, SHARED_HEADER_SIZE as u64, offset, holds, name)
}

/// The one place a dynamic-array header offset becomes an address.
///
/// The offset and the width come from the same `limits` block — the capacity
/// slot's width *is* the distance to the length one. Reaching the right offset
/// at another width takes half a field and the bytes beside it, with nothing
/// to say so.
fn array_header_field<'ctx>(
    ir: &FnBuilder<'ctx, '_>,
    payload: PointerValue<'ctx>,
    offset: i64,
    name: &str,
) -> IrResult<Addr<'ctx>> {
    header_field(
        ir,
        payload,
        ARRAY_HEADER_SIZE,
        offset,
        ARRAY_HEADER_KIND,
        name,
    )
}

/// Widen the `limits` pair into what the kernel door takes, and hand it over.
fn header_field<'ctx>(
    ir: &FnBuilder<'ctx, '_>,
    payload: PointerValue<'ctx>,
    header_bytes: u64,
    offset: i64,
    holds: IntKind,
    name: &str,
) -> IrResult<Addr<'ctx>> {
    ir.header_slot(
        payload,
        header_bytes,
        offset,
        ir.int_type_of(holds).as_basic_type_enum(),
        name,
    )
}

#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    use axle_common::limits::{SHARED_SIZE_KIND, SHARED_SIZE_OFFSET, SHARED_WEAK_OFFSET};

    use super::*;

    /// The three `Shared<T>` header fields tile the header, at the widths the
    /// addresses report.
    ///
    /// Read off the `Addr`s rather than compared to the constants they were
    /// built from, which would only assert the table against itself. What this
    /// catches is a field reached at a width that leaves a gap or laps the next
    /// field — the shape where a refcount write lands across the strong count
    /// and the weak one, and nothing faults.
    #[test]
    fn test_the_shared_header_fields_tile_the_header() {
        let ctx = Context::create();
        let module = ctx.create_module("hdr");
        let b = ctx.create_builder();
        let f = module.add_function("f", ctx.void_type().fn_type(&[], false), None);
        b.position_at_end(ctx.append_basic_block(f, "entry"));
        let fb = FnBuilder::new(&ctx, &b);
        let base = fb
            .alloca_in_entry(ctx.i8_type(), "block")
            .expect("the entry block is open");

        let width = |a: Addr<'_>| -> i64 {
            a.holds()
                .into_int_type()
                .get_bit_width()
                .checked_div(8)
                .expect("a byte width")
                .into()
        };
        let slot = |offset, kind| {
            width(shared_header_field(&fb, base, offset, kind, "f").expect("a header slot"))
        };
        let strong = slot(SHARED_STRONG_OFFSET, SHARED_COUNT_KIND);
        let weak = slot(SHARED_WEAK_OFFSET, SHARED_COUNT_KIND);
        let size = slot(SHARED_SIZE_OFFSET, SHARED_SIZE_KIND);

        assert_eq!(
            SHARED_WEAK_OFFSET - SHARED_STRONG_OFFSET,
            strong,
            "the weak count sits exactly one strong count past the strong one"
        );
        assert_eq!(
            SHARED_SIZE_OFFSET - SHARED_WEAK_OFFSET,
            weak,
            "the size field sits exactly one weak count past the weak one"
        );
        assert_eq!(
            strong + weak + size,
            SHARED_HEADER_SIZE as i64,
            "the three fields fill the header with no gap and no overlap"
        );
    }

    /// A slot whose width runs past the payload boundary is refused by the
    /// kernel door these accessors ride, so a header field can only ever be
    /// reached at a width the header actually holds.
    #[test]
    fn test_a_slot_wider_than_its_header_is_refused() {
        let ctx = Context::create();
        let module = ctx.create_module("hdr");
        let b = ctx.create_builder();
        let f = module.add_function("f", ctx.void_type().fn_type(&[], false), None);
        b.position_at_end(ctx.append_basic_block(f, "entry"));
        let fb = FnBuilder::new(&ctx, &b);
        let base = fb
            .alloca_in_entry(ctx.i8_type(), "block")
            .expect("the entry block is open");

        assert!(
            header_field(&fb, base, 4, -4, IntKind::I64, "too.wide").is_err(),
            "an 8-byte slot at -4 of a 4-byte header runs past the payload"
        );
        assert!(
            header_field(&fb, base, 8, -8, IntKind::I64, "exact").is_ok(),
            "and the slot that exactly fills the header is accepted"
        );
    }
}
