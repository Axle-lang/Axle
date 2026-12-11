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
//!
//! One reading is not a slot: [`dynamic_array_alloc_base`] wants the capacity
//! field's *address*, the byte `free` and `realloc` take, and asking for it as
//! a slot would hand a deallocator a width it has no use for.

use axle_common::limits::{
    ARRAY_CAP_OFFSET, ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET, SHARED_COUNT_KIND,
    SHARED_HEADER_SIZE, SHARED_STRONG_OFFSET, STRING_HEADER_SIZE, STRING_LEN_KIND,
    STRING_LEN_OFFSET,
};
use axle_common::IntKind;

use axle_codegen_llvm_kernel::ir::{Addr, FnBuilder, IrResult, Pointer};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The header fields of the three Axle object shapes that carry one.
///
/// An extension trait rather than free functions so a site reads
/// `cg.ir().array_len_field(p, label)` — the same shape as every other address
/// the builder hands back.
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
    fn shared_strong_field(&self, user_ptr: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;

    /// The **length** slot of the dynamic array whose payload is `payload` —
    /// the count of live elements.
    ///
    /// # Errors
    /// See [`Self::shared_strong_field`].
    fn array_len_field(&self, payload: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;

    /// The **capacity** slot of that array — the allocated element count, and
    /// the byte the libc allocation starts at.
    ///
    /// # Errors
    /// See [`Self::shared_strong_field`].
    fn array_cap_field(&self, payload: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;

    /// The tagged length slot of the `string` whose payload is `payload`.
    ///
    /// The value read carries [`STRING_STATIC_LEN_TAG`](axle_common::limits::STRING_STATIC_LEN_TAG)
    /// in its high bit for a literal, so a caller wanting a count masks it off.
    /// That is the caller's, not this door's: the slot holds what it holds, and
    /// one of the two readers wants the tag.
    ///
    /// # Errors
    /// See [`Self::shared_strong_field`].
    fn string_len_field(&self, payload: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>>;
}

impl<'ctx> ObjectHeaders<'ctx> for FnBuilder<'ctx, '_> {
    fn shared_strong_field(&self, user_ptr: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        shared_header_field(
            self,
            user_ptr,
            SHARED_STRONG_OFFSET,
            SHARED_COUNT_KIND,
            name,
        )
    }

    fn array_len_field(&self, payload: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        array_header_field(self, payload, ARRAY_LEN_OFFSET, name)
    }

    fn array_cap_field(&self, payload: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
        array_header_field(self, payload, ARRAY_CAP_OFFSET, name)
    }

    fn string_len_field(&self, payload: Pointer<'ctx>, name: &str) -> IrResult<Addr<'ctx>> {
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

/// The libc allocation base of a dynamic-array buffer, from its user-visible
/// pointer — the byte `free` and `realloc` take.
///
/// The capacity slot's address *is* that base: the two coincide in the
/// arithmetic and not in what they are for, which is why the [`Addr`]'s width
/// is dropped here rather than carried into a deallocator's argument.
///
/// # Errors
/// Propagates the kernel door's, which the layout constants make unreachable.
pub(in crate::hir_codegen) fn dynamic_array_alloc_base<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    user_ptr: Pointer<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let base = cg
        .ir()
        .array_cap_field(user_ptr, labels::LL_ARR_HDR_BASE_GEP)?;
    Ok(base.ptr())
}

/// The one place a `Shared<T>` refcount-header offset becomes an address.
///
/// `user_ptr` always carries a `SHARED_HEADER_SIZE`-byte header before it, so
/// an offset within it stays inside the allocation. Naming the three here is
/// what keeps a lowering from writing `-16` / `-12` / `-8` by hand.
fn shared_header_field<'ctx>(
    ir: &FnBuilder<'ctx, '_>,
    user_ptr: Pointer<'ctx>,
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
    payload: Pointer<'ctx>,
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
    payload: Pointer<'ctx>,
    header_bytes: u64,
    offset: i64,
    holds: IntKind,
    name: &str,
) -> IrResult<Addr<'ctx>> {
    ir.header_slot(
        payload,
        header_bytes,
        offset,
        ir.int_type_of(holds).into(),
        name,
    )
}

#[cfg(test)]
mod tests {
    use axle_common::limits::{
        ARRAY_CAP_OFFSET, ARRAY_HEADER_KIND, ARRAY_LEN_OFFSET, SHARED_SIZE_KIND,
        SHARED_SIZE_OFFSET, SHARED_WEAK_OFFSET, STRING_HEADER_SIZE, STRING_LEN_KIND,
        STRING_LEN_OFFSET,
    };

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::{Context, Pointer, Value};

    use super::*;

    /// A `void(ptr)` definition positioned at its entry block, with the
    /// incoming pointer as the base address — everything an address test needs.
    macro_rules! with_base {
        ($ctx:ident, $module:ident, $builder:ident, $fb:ident, $base:ident, $body:block) => {{
            let $ctx = Context::new();
            let $module = $ctx.open_module("t");
            let $builder = $ctx.open_builder();
            let ptr = $ctx.types().pointer();
            let signature = FnParams::new().and(ptr).fn_type_void($ctx.types());
            let f = $module.declare_function("f", signature, None);
            let $fb = $builder.ir();
            $fb.position($fb.append_in(f, "entry"));
            let $base: Pointer<'_> = f
                .param(0)
                .and_then(Value::as_pointer)
                .expect("f has one pointer param");
            $body
        }};
    }

    /// The signed byte offset of the `getelementptr` feeding the value named
    /// `name` — what the accessor actually emitted, read back out of the IR
    /// rather than compared against the constant it was built from.
    fn header_offset_in_ir(ir: &str, name: &str) -> Option<i64> {
        ir.lines()
            .find(|l| l.contains(name) && l.contains("getelementptr"))
            .and_then(|l| l.rsplit("i64 ").next())
            .and_then(|tail| tail.split(|c: char| !c.is_ascii_digit() && c != '-').next())
            .and_then(|n| n.parse::<i64>().ok())
    }

    /// Each of the three `Shared<T>` accessors GEPs at the offset `limits`
    /// names for it. The table and the accessor are the two halves the runtime
    /// `offset_of!` asserts tie together on its side; this is the codegen half.
    #[test]
    fn test_shared_accessors_gep_at_the_offsets_limits_names() {
        with_base!(ctx, module, builder, fb, base, {
            fb.shared_strong_field(base, "strong").expect("emits");
            let ir = module.ir_text();
            assert_eq!(
                header_offset_in_ir(&ir, "strong"),
                Some(SHARED_STRONG_OFFSET),
                "the strong accessor must GEP at SHARED_STRONG_OFFSET"
            );
        });
        for (offset, kind, name) in [
            (SHARED_WEAK_OFFSET, SHARED_COUNT_KIND, "weak"),
            (SHARED_SIZE_OFFSET, SHARED_SIZE_KIND, "size"),
        ] {
            with_base!(ctx, module, builder, fb, base, {
                shared_header_field(&fb, base, offset, kind, name).expect("emits");
                let ir = module.ir_text();
                assert_eq!(
                    header_offset_in_ir(&ir, name),
                    Some(offset),
                    "the {name} field must GEP at the offset limits names"
                );
            });
        }
    }

    /// The three address distinct, adjacent words. Aliasing two would put a
    /// refcount write across the strong count and the weak one, and nothing
    /// faults.
    #[test]
    fn test_the_shared_header_fields_tile_the_header() {
        with_base!(ctx, module, builder, fb, base, {
            let width = |a: Addr<'_>| -> i64 {
                a.holds()
                    .as_int()
                    .expect("an integer type")
                    .bits()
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
        });
    }

    /// The array length slot is reached at the offset *and* the width `limits`
    /// states together. Right offset at the wrong width takes half a length and
    /// the bytes beside it, which opaque pointers make invisible to LLVM.
    #[test]
    fn test_array_len_field_uses_the_common_offset_and_kind() {
        with_base!(ctx, module, builder, fb, base, {
            let addr = fb.array_len_field(base, "len").expect("emits");
            assert_eq!(
                u64::from(addr.holds().as_int().expect("an integer type").bits()),
                u64::from(ARRAY_HEADER_KIND.bits()),
                "the slot holds what ARRAY_HEADER_KIND declares"
            );
            let ir = module.ir_text();
            assert_eq!(
                header_offset_in_ir(&ir, "len"),
                Some(ARRAY_LEN_OFFSET),
                "the length accessor must GEP at ARRAY_LEN_OFFSET"
            );
        });
    }

    #[test]
    fn test_array_cap_field_uses_the_common_offset() {
        with_base!(ctx, module, builder, fb, base, {
            fb.array_cap_field(base, "cap").expect("emits");
            let ir = module.ir_text();
            assert_eq!(
                header_offset_in_ir(&ir, "cap"),
                Some(ARRAY_CAP_OFFSET),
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
        assert!(ARRAY_CAP_OFFSET + ARRAY_HEADER_KIND.width().bytes() <= ARRAY_LEN_OFFSET);
    }

    #[test]
    fn test_string_len_field_uses_the_common_offset_and_kind() {
        with_base!(ctx, module, builder, fb, base, {
            let addr = fb.string_len_field(base, "slen").expect("emits");
            assert_eq!(
                u64::from(addr.holds().as_int().expect("an integer type").bits()),
                u64::from(STRING_LEN_KIND.bits()),
                "the slot holds what STRING_LEN_KIND declares"
            );
            let ir = module.ir_text();
            assert_eq!(
                header_offset_in_ir(&ir, "slen"),
                Some(STRING_LEN_OFFSET),
                "the string accessor must GEP at STRING_LEN_OFFSET"
            );
        });
    }

    /// A string's header is narrower than an array's, and the doors must not be
    /// interchangeable: reaching an array offset on a string payload reads the
    /// bytes *before* its allocation. The kernel's slot check is what refuses
    /// it, and this is the assertion that the two declare different headers
    /// rather than sharing one by accident.
    #[test]
    fn test_a_string_header_does_not_hold_an_array_offset() {
        with_base!(ctx, module, builder, fb, base, {
            let _ = &module;
            assert!(
                fb.header_slot(
                    base,
                    STRING_HEADER_SIZE,
                    ARRAY_CAP_OFFSET,
                    fb.int_type_of(STRING_LEN_KIND).into(),
                    "bad",
                )
                .is_err(),
                "an array's capacity offset is outside a string's header"
            );
        });
    }

    /// A slot whose width runs past the payload boundary is refused by the same
    /// door, so a header field can only be reached at a width the header holds.
    #[test]
    fn test_a_slot_wider_than_its_header_is_refused() {
        with_base!(ctx, module, builder, fb, base, {
            let _ = &module;
            assert!(
                header_field(&fb, base, 4, -4, IntKind::I64, "too.wide").is_err(),
                "an 8-byte slot at -4 of a 4-byte header runs past the payload"
            );
            assert!(
                header_field(&fb, base, 8, -8, IntKind::I64, "exact").is_ok(),
                "and the slot that exactly fills the header is accepted"
            );
        });
    }
}
