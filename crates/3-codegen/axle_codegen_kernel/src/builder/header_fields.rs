//! The header slots a runtime object carries *behind* its user-visible pointer.
//!
//! Three object shapes have one, and each states its layout in
//! `axle_common::limits`: a `Shared<T>`'s refcount header, a dynamic array's
//! `[ capacity | length ]` pair, and a string's tagged length. The accessors
//! here are the only place those offsets become an address.
//!
//! Every one of them is **safe**, which is why they are not in
//! [`super::gep`] with the pointer arithmetic they are built on. The offset is
//! a compile-time constant from `limits` and the walk goes through
//! [`FnBuilder::header_slot`](super::FnBuilder::header_slot), which refuses a
//! slot that is not wholly inside the header the caller declares. What is left
//! for a caller to get wrong — reaching the right slot at the wrong width — is
//! removed by taking the width from the same `limits` block the offset came
//! from, so the two cannot be stated apart.

use inkwell::types::BasicType;
use inkwell::values::PointerValue;

use axle_common::limits::{
    ARRAY_CAP_OFFSET, ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET, SHARED_COUNT_KIND,
    SHARED_HEADER_SIZE, SHARED_SIZE_KIND, SHARED_SIZE_OFFSET, SHARED_STRONG_OFFSET,
    SHARED_WEAK_OFFSET, STRING_HEADER_SIZE, STRING_LEN_KIND, STRING_LEN_OFFSET,
};
use axle_common::IntKind;

use super::addr::Addr;
use super::{FnBuilder, IrResult};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// The **strong** count of the `Shared<T>` object whose payload is
    /// `user_ptr` (refcount-header offset 0). See
    /// [`Self::shared_header_field`] for why these are safe.
    pub fn shared_strong_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        self.shared_header_field(user_ptr, SHARED_STRONG_OFFSET, SHARED_COUNT_KIND, name)
    }

    /// The `u32` **weak** count of the `Shared<T>` object whose payload is
    /// `user_ptr` (refcount-header offset 4).
    ///
    /// No emitter reads it — the weak count is the runtime's, which computes the
    /// offset itself. Exported all the same, for
    /// [`expect_ptr_type`](super::expect_ptr_type)'s reason: `shared_header_field`
    /// is private, so these three *are* the door, and a hole in it is filled by
    /// hand-writing the offset at a lowering site.
    pub fn shared_weak_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        self.shared_header_field(user_ptr, SHARED_WEAK_OFFSET, SHARED_COUNT_KIND, name)
    }

    /// The payload-**size** field of the `Shared<T>` object whose payload is
    /// `user_ptr` (refcount-header offset 8), read on dealloc.
    ///
    /// Unread, and exported, for [`Self::shared_weak_field`]'s reasons.
    pub fn shared_size_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        self.shared_header_field(user_ptr, SHARED_SIZE_OFFSET, SHARED_SIZE_KIND, name)
    }

    /// The one place a `Shared<T>` refcount-header offset is materialised into
    /// a GEP. Unlike the general `unsafe` GEP family, these accessors are
    /// **safe**: the offset is a compile-time constant from
    /// [`axle_common::limits`] and the in-allocation obligation is discharged
    /// by the shared-alloc invariant — `user_ptr` always carries a
    /// `SHARED_HEADER_SIZE`-byte header before it, so offsets 0/4/8 within that
    /// header stay inside the allocation. Centralising the three field offsets
    /// here keeps codegen from hand-writing `-16` / `-12` / `-8` and from
    /// drifting off the runtime that allocates and frees the block.
    fn shared_header_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        offset: i64,
        holds: IntKind,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        self.header_slot(
            user_ptr,
            SHARED_HEADER_SIZE as u64,
            offset,
            self.int_type_of(holds).as_basic_type_enum(),
            name,
        )
    }

    /// The **length** slot of the dynamic array whose payload is `payload` —
    /// the count of live elements.
    ///
    /// # Errors
    /// Propagates [`Self::header_slot`]'s, which the layout constants make
    /// unreachable: they are checked against each other in `limits`.
    pub fn array_len_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        self.array_header_field(payload, ARRAY_LEN_OFFSET, name)
    }

    /// The **capacity** slot of that array — the allocated element count, and
    /// the byte the libc allocation starts at.
    ///
    /// # Errors
    /// See [`Self::array_len_field`].
    pub fn array_cap_field(&self, payload: PointerValue<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        self.array_header_field(payload, ARRAY_CAP_OFFSET, name)
    }

    /// The tagged length slot of the `string` whose payload is `payload`.
    ///
    /// The value read carries [`STRING_STATIC_LEN_TAG`](axle_common::limits::STRING_STATIC_LEN_TAG)
    /// in its high bit for a literal, so a caller wanting a count masks it off.
    /// That is the caller's, not this door's: the slot holds what it holds, and
    /// one of the two readers wants the tag.
    ///
    /// # Errors
    /// See [`Self::array_len_field`].
    pub fn string_len_field(
        &self,
        payload: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        self.header_slot(
            payload,
            STRING_HEADER_SIZE,
            STRING_LEN_OFFSET,
            self.int_type_of(STRING_LEN_KIND).as_basic_type_enum(),
            name,
        )
    }

    /// The one place a dynamic-array header offset becomes an address.
    ///
    /// The offset and the width come from the same `limits` block, which states
    /// them as one fact — the capacity slot's width *is* the distance to the
    /// length one. A site that named the offset itself would be free to reach it
    /// at another width, and an `i32` read at `-8` takes half a length and the
    /// four bytes beside it with nothing to say so.
    fn array_header_field(
        &self,
        payload: PointerValue<'ctx>,
        offset: i64,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        self.header_slot(
            payload,
            ARRAY_HEADER_SIZE,
            offset,
            self.int_type_of(ARRAY_HEADER_KIND).as_basic_type_enum(),
            name,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use inkwell::types::BasicType;

    use axle_common::limits;

    use crate::builder::with_fn_builder;
    fn header_offset_in_ir(ir: &str, name: &str) -> Option<i64> {
        // Match `getelementptr inbounds i8, ptr %x, i64 <off>` feeding a value
        // named `<name>`, extracting the signed byte offset.
        ir.lines()
            .find(|l| l.contains(name) && l.contains("getelementptr"))
            .and_then(|l| l.rsplit("i64 ").next())
            .and_then(|tail| tail.split(|c: char| !c.is_ascii_digit() && c != '-').next())
            .and_then(|n| n.parse::<i64>().ok())
    }
    #[test]
    fn test_shared_strong_field_uses_common_strong_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.shared_strong_field(base, "strong").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "strong"),
                Some(limits::SHARED_STRONG_OFFSET),
                "strong accessor must GEP at SHARED_STRONG_OFFSET (-16)"
            );
        });
    }
    #[test]
    fn test_shared_weak_field_uses_common_weak_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.shared_weak_field(base, "weak").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "weak"),
                Some(limits::SHARED_WEAK_OFFSET),
                "weak accessor must GEP at SHARED_WEAK_OFFSET (-12)"
            );
        });
    }
    #[test]
    fn test_shared_size_field_uses_common_size_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.shared_size_field(base, "size").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "size"),
                Some(limits::SHARED_SIZE_OFFSET),
                "size accessor must GEP at SHARED_SIZE_OFFSET (-8)"
            );
        });
    }
    #[test]
    fn test_array_len_field_uses_the_common_offset_and_kind() {
        use axle_common::limits::{ARRAY_HEADER_KIND, ARRAY_LEN_OFFSET};

        with_fn_builder!(ctx, module, builder, fb, base, {
            let addr = fb.array_len_field(base, "len").expect("emits");
            assert_eq!(
                addr.holds(),
                ctx.custom_width_int_type(
                    NonZeroU32::new(ARRAY_HEADER_KIND.bits()).expect("a width")
                )
                .expect("LLVM holds the array header's width")
                .as_basic_type_enum(),
                "the slot holds what ARRAY_HEADER_KIND declares"
            );
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "len"),
                Some(ARRAY_LEN_OFFSET),
                "the length accessor must GEP at ARRAY_LEN_OFFSET"
            );
        });
    }
    #[test]
    fn test_array_cap_field_uses_the_common_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.array_cap_field(base, "cap").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "cap"),
                Some(limits::ARRAY_CAP_OFFSET),
                "the capacity accessor must GEP at ARRAY_CAP_OFFSET"
            );
        });
    }
    /// The two array slots are distinct words. Aliasing them would make a
    /// capacity write land on the length, and the bounds guard would then read
    /// the allocated count rather than the live one — an in-allocation read
    /// past the last element, which no guard reports.
    #[test]
    fn test_the_two_array_slots_do_not_alias() {
        use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_KIND, ARRAY_LEN_OFFSET};

        assert!(ARRAY_CAP_OFFSET + ARRAY_HEADER_KIND.width().bytes() <= ARRAY_LEN_OFFSET);
    }
    #[test]
    fn test_string_len_field_uses_the_common_offset_and_kind() {
        use axle_common::limits::{STRING_LEN_KIND, STRING_LEN_OFFSET};

        with_fn_builder!(ctx, module, builder, fb, base, {
            let addr = fb.string_len_field(base, "slen").expect("emits");
            assert_eq!(
                u64::from(addr.holds().into_int_type().get_bit_width()),
                u64::from(STRING_LEN_KIND.bits()),
                "the slot holds what STRING_LEN_KIND declares"
            );
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "slen"),
                Some(STRING_LEN_OFFSET),
                "the string accessor must GEP at STRING_LEN_OFFSET"
            );
        });
    }
    /// A string's header is narrower than an array's, and the doors must not
    /// be interchangeable: reaching an array offset on a string payload reads
    /// the eight bytes *before* its allocation. `header_slot`'s check is what
    /// refuses it, and this is the assertion that the two doors declare
    /// different headers rather than sharing one by accident.
    #[test]
    fn test_a_string_header_does_not_hold_an_array_offset() {
        use axle_common::limits::{ARRAY_CAP_OFFSET, STRING_HEADER_SIZE, STRING_LEN_KIND};

        with_fn_builder!(ctx, module, builder, fb, base, {
            assert!(
                fb.header_slot(
                    base,
                    STRING_HEADER_SIZE,
                    ARRAY_CAP_OFFSET,
                    fb.int_type_of(STRING_LEN_KIND).as_basic_type_enum(),
                    "bad",
                )
                .is_err(),
                "an array's capacity offset is outside a string's header"
            );
        });
    }
    #[test]
    fn test_shared_header_accessors_address_distinct_offsets() {
        use axle_common::limits::{SHARED_SIZE_OFFSET, SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET};

        let offs = [SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET, SHARED_SIZE_OFFSET];
        for i in 0..offs.len() {
            for j in (i + 1)..offs.len() {
                assert_ne!(offs[i], offs[j], "header field offsets must be distinct");
            }
        }
        // strong before weak before size, 4 bytes apart then 4 more.
        assert_eq!(SHARED_WEAK_OFFSET - SHARED_STRONG_OFFSET, 4);
        assert_eq!(SHARED_SIZE_OFFSET - SHARED_WEAK_OFFSET, 4);
    }
}
