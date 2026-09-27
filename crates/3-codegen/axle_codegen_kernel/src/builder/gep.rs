//! General pointer arithmetic — the guarded `getelementptr` family.
//!
//! The safe field GEP ([`FnBuilder::struct_gep`]) covers an aggregate's
//! declared fields; everything else — an element at a computed index, a
//! header slot behind a user-visible pointer — is *general* pointer
//! arithmetic, which inkwell marks `unsafe` because nothing in the type
//! system keeps the computed address inside the allocation.
//!
//! That obligation belongs to the caller and cannot be discharged here, so
//! these wrappers stay `unsafe fn` and propagate it. What they do own is the
//! *mechanism*: the builder handle, the block-position guard, and the
//! [`IrError`] mapping every other op already goes through. Without them each
//! call site reaches for `builder.build_in_bounds_gep` directly and re-derives
//! that plumbing — the one hole in an otherwise closed surface.
//!
//! This is the sole module allowed `unsafe` in the crate: it exists so the
//! rest of the back-end never writes a raw inkwell GEP again, and so the
//! reasoning lives in one audited place instead of at every site.

// The crate is `deny(unsafe_code)`; this module is the single documented
// exemption. `deny` rather than `forbid` at the crate root exists only to
// make this `allow` expressible — no other module may repeat it.
#![allow(unsafe_code)]

use axle_common::IntBits;

use super::addr::{Addr, ElemGep};
use super::bounds::IndexProof;
use super::sealed::Wraps;
use super::word::WordSpan;
use super::{
    FnBuilder, Global, Int, IrError, IrResult, Pointer, Repr, SignFill, Types, TERMINATED_GEP,
};
use crate::layout::AbiLayout;

/// The in-bounds evidence handed to `element_addr` was minted for a different
/// index. A proof is about one value; carrying one across is how a guard on an
/// unrelated compare would come to justify an `inbounds` nothing established.
const PROOF_NAMES_ANOTHER_INDEX: &str =
    "element_addr: the in-bounds evidence is about a different index";
/// See [`FnBuilder::header_slot`].
const HEADER_SLOT_OFFSET: &str = "header_slot: the slot is not inside the declared header";
/// See [`FnBuilder::header_slot`].
const HEADER_SLOT_HOLDS: &str = "header_slot: a header slot holds an integer word";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `getelementptr inbounds` — the address of the `indices`-th element of
    /// a `pointee_ty` array/pointer at `ptr`.
    ///
    /// `inbounds` lets LLVM assume the result stays within the allocation and
    /// fold the arithmetic accordingly; violating that is undefined behaviour,
    /// not a wrong address.
    ///
    /// # Safety
    /// Every index must keep the computed address within the same allocation
    /// as `ptr` (one-past-the-end is allowed, dereferencing it is not). The
    /// caller carries the bounds proof — typically a stamped bounds fact or a
    /// header length read back from the buffer itself.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub(crate) unsafe fn gep_in_bounds(
        &self,
        pointee_ty: impl Into<Repr<'ctx>>,
        ptr: Pointer<'ctx>,
        indices: &[Int<'ctx>],
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        let indices = llvm_indices(indices);
        // SAFETY: the in-bounds obligation is the caller's, propagated by this
        // fn being `unsafe`. Nothing is dereferenced here — a GEP is an address
        // computation, so the emission itself cannot fault.
        self.emit_named(TERMINATED_GEP, |b| unsafe {
            b.build_in_bounds_gep(pointee_ty.into().llvm(), ptr.llvm(), &indices, name)
        })
    }

    /// `getelementptr` **without** `inbounds` — for an address the caller
    /// cannot prove stays inside the allocation, so LLVM must not assume it.
    ///
    /// Prefer [`Self::gep_in_bounds`]: dropping `inbounds` costs the folding
    /// it enables. This exists for the deliberate out-of-object step (walking
    /// to a header that precedes the user pointer is *inside* the allocation
    /// and belongs on the `inbounds` path — use [`Self::byte_gep`]).
    ///
    /// # Safety
    /// The computed address must be one the caller is entitled to form.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub(crate) unsafe fn gep(
        &self,
        pointee_ty: impl Into<Repr<'ctx>>,
        ptr: Pointer<'ctx>,
        indices: &[Int<'ctx>],
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        let indices = llvm_indices(indices);
        // SAFETY: as `gep_in_bounds` — the obligation is the caller's and the
        // emitted instruction only computes an address.
        self.emit_named(TERMINATED_GEP, |b| unsafe {
            b.build_gep(pointee_ty.into().llvm(), ptr.llvm(), &indices, name)
        })
    }

    /// `getelementptr inbounds i8, ptr, offset` — a byte-granular step from
    /// `ptr`, the shape a header slot behind a user-visible pointer needs
    /// (a negative `offset` walks back into the header).
    ///
    /// Spelled `i8` so the offset is a byte count and needs no scaling by a
    /// pointee size the caller would otherwise recompute.
    ///
    /// # Safety
    /// `offset` must land within `ptr`'s allocation. For a header read that
    /// means the buffer genuinely carries the header the offset assumes —
    /// a headerless buffer walked with a header offset reads whatever precedes
    /// the allocation.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub unsafe fn byte_gep(
        &self,
        ptr: Pointer<'ctx>,
        offset: Int<'ctx>,
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        let byte = self.int_type(IntBits::B8);
        // SAFETY: the caller's in-allocation obligation, propagated by this fn
        // being `unsafe`; `gep_in_bounds` performs the position guard.
        unsafe { self.gep_in_bounds(byte, ptr, &[offset], name) }
    }

    /// The address of the word `span` covers in the buffer at `base`: the byte
    /// step to its first byte.
    ///
    /// # Errors
    /// As [`Self::byte_gep`].
    pub fn word_addr(
        &self,
        base: Pointer<'ctx>,
        span: WordSpan<'ctx>,
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        // SAFETY: a `WordSpan` is minted only from a span guard's evidence over
        // this index or from a named proof the caller holds (`WordSpan::assumed`),
        // so the word's first byte — and the rest of it — lies inside the
        // buffer's allocation.
        unsafe { self.byte_gep(base, span.index(), name) }
    }

    /// `getelementptr inbounds` to the `idx`-th element of an indexable
    /// buffer at `ptr`, dispatched on `shape` (see [`ElemGep`]).
    ///
    /// - [`ElemGep::Inline`] emits `[0, idx]` on the array type (`0` is a
    ///   fixed `i32`, matching the C/clang shape for a `T[N]` field).
    /// - [`ElemGep::Flat`] emits `[idx]` on the element type.
    ///
    /// Because `shape` binds the index count to the pointee type, the
    /// wrong-shape/wrong-pointee mismatch — the corruption a hand-paired
    /// `bool` + type invites — cannot be expressed here.
    ///
    /// The answer carries [`ElemGep::element_type`], for the reason
    /// [`Self::struct_gep`] carries a field's: the type was needed to compute
    /// the offset, so restating it at the access is a second derivation with
    /// nothing checking the two agree. The in-bounds obligation is a separate
    /// question and stays with `unsafe`.
    ///
    /// # Safety
    /// `idx` must keep the computed address within `ptr`'s allocation (the
    /// caller carries a bounds proof — a runtime `Checked` trap or a stamped
    /// static bound), exactly as [`Self::gep_in_bounds`] requires.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub(crate) unsafe fn element_gep(
        &self,
        shape: ElemGep<'ctx>,
        ptr: Pointer<'ctx>,
        idx: Int<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        // SAFETY: the caller's in-bounds obligation, propagated by this fn
        // being `unsafe`; `gep_in_bounds` performs the position guard.
        let ptr = match shape {
            ElemGep::Inline(arr) => {
                let zero = self.int_type(IntBits::B32).const_zero();
                unsafe { self.gep_in_bounds(arr, ptr, &[zero, idx], name) }
            }
            ElemGep::Flat(elem) => unsafe { self.gep_in_bounds(elem, ptr, &[idx], name) },
        }?;
        Ok(Addr::assume(ptr, shape.element_type()))
    }

    /// The address of element `idx`, carrying the element type — and taking
    /// the in-bounds evidence rather than propagating an obligation.
    ///
    /// Not `unsafe`, and that is the point. An obligation carried by a
    /// paragraph beside an `unsafe` block has nothing tying it to the guard it
    /// names, so moving the guard leaves the paragraph behind, still
    /// true-looking. [`InBounds`](crate::bounds::InBounds) is that tie, and
    /// `proof` is unused in the body on purpose — its whole job is to have
    /// been produced.
    ///
    /// This is the **only** way to an `inbounds` element address from outside
    /// the crate: [`Self::element_gep`] is crate-private, so there is no
    /// spelling that reaches the keyword without evidence.
    ///
    /// # Errors
    /// Propagates [`Self::element_gep`]'s error.
    pub fn element_addr(
        &self,
        shape: ElemGep<'ctx>,
        ptr: Pointer<'ctx>,
        idx: Int<'ctx>,
        proof: IndexProof<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        let p = match proof {
            IndexProof::Bounded(evidence) => {
                // The evidence has to be about *this* index. A token minted for
                // another one says a guard was emitted somewhere, which is not
                // what `inbounds` means — and `guard_condition` mints one for
                // any condition a caller guarded, so the mismatch is reachable
                // rather than hypothetical.
                if evidence.index() != idx {
                    return Err(IrError::illegal_argument(
                        PROOF_NAMES_ANOTHER_INDEX,
                        evidence.reason().to_string(),
                    ));
                }
                // SAFETY: `evidence` is the in-bounds obligation, discharged by
                // its holder — either a runtime compare whose out-of-range path
                // ends in `unreachable`, or a bound settled before emission and
                // named at the site that claimed it.
                unsafe { self.element_gep(shape, ptr, idx, name)? }
            }
            // No proof, so no promise: the address is formed and the optimiser
            // is told nothing about the range. The variant's `because` is not
            // read here and is not meant to be — it exists so the site has to
            // state why nothing bounds this index, the same way an `.expect`
            // message states the invariant that makes its panic unreachable.
            // The reader it is written for is the one holding the call site.
            IndexProof::Unbounded { .. } => self.element_gep_unchecked(shape, ptr, idx, name)?,
        };
        Ok(p)
    }

    /// A slot inside the header a buffer carries immediately before its
    /// payload pointer.
    ///
    /// `header_bytes` is how wide that header is and `offset` is negative,
    /// measured back from the payload. The pair is **checked**: a slot that is
    /// not inside the declared header is refused, which is what makes this safe
    /// where [`Self::byte_addr`] is not. The obligation stops being a
    /// paragraph — a buffer that carries an `N`-byte header has those `N`
    /// bytes, so a slot within them is inside the allocation by construction,
    /// and the only way to be wrong is to name one outside it. That is a
    /// refusal rather than a read of whatever precedes the buffer.
    ///
    /// **Both ends are checked**, which is what makes the claim total rather
    /// than nearly true: `offset` must start inside the header *and* the
    /// `holds`-wide read must end at or before the payload. A start-only check
    /// admits a slot that begins in the header and runs into the payload —
    /// still inside the allocation, so `inbounds` survives, but no longer the
    /// header field the caller named.
    ///
    /// Ending the check needs the width, and the kernel has no target data to
    /// size an arbitrary type with — so `holds` must be an **integer**, which
    /// is what a header field is: a fixed-layout prefix of machine words. A
    /// wider guarantee over fewer shapes beats a partial one over all of them;
    /// a header that one day holds something else is a deliberate change, and
    /// this refusal is what puts it in front of whoever makes it.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `holds` is not an integer, or when
    /// the slot it names is not wholly inside `[-header_bytes, 0)`; otherwise
    /// propagates the GEP's error.
    pub fn header_slot(
        &self,
        payload: Pointer<'ctx>,
        header_bytes: u64,
        offset: i64,
        holds: Repr<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        let Some(int_ty) = holds.as_int() else {
            return Err(IrError::illegal_argument(
                HEADER_SLOT_HOLDS,
                format!("a header slot cannot hold {}", holds.llvm()),
            ));
        };
        // Round the bit width up to whole bytes: an `i1` occupies a byte, and
        // rounding down would let a sub-byte slot claim to end where it does not.
        let width_bytes = u64::from(int_ty.bits()).div_ceil(8);
        let starts_inside = offset < 0 && offset.unsigned_abs() <= header_bytes;
        let ends_inside = starts_inside && width_bytes <= offset.unsigned_abs();
        if !ends_inside {
            return Err(IrError::illegal_argument(
                HEADER_SLOT_OFFSET,
                format!(
                    "a {width_bytes}-byte slot at offset {offset} is not inside \
                     a {header_bytes}-byte header"
                ),
            ));
        }
        let off = self.const_i64(offset);
        // SAFETY: the offset was just checked to lie inside the header the
        // buffer carries immediately before `payload`, so the computed address
        // is within the same allocation — the `inbounds` obligation `byte_gep`
        // carries. It computes an address and dereferences nothing.
        Ok(unsafe { self.byte_addr(payload, off, holds, name)? })
    }

    /// The payload pointer of a buffer whose allocation begins `header_bytes`
    /// earlier — the forward step [`Self::header_slot`] measures back from.
    ///
    /// # Errors
    /// Propagates the GEP's error.
    pub fn payload_past_header(
        &self,
        base: Pointer<'ctx>,
        header_bytes: u64,
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        let off = self.const_i64(header_bytes as i64);
        // SAFETY: the allocation is `header_bytes + payload` long, so stepping
        // over the header lands on its first payload byte — inside the same
        // allocation, which is `byte_gep`'s obligation.
        Ok(unsafe { self.byte_gep(base, off, name)? })
    }

    /// A byte-granular offset from `base`, landing on a `holds`.
    ///
    /// `holds` is the caller's, because a byte offset is exactly the case
    /// where nothing in the arithmetic says what is there — an object header,
    /// a payload past a prefix. Naming it at the one site that knows is what
    /// lets every read and write through the returned address be checked.
    ///
    /// # Safety
    /// The in-bounds obligation of [`Self::byte_gep`], unchanged.
    ///
    /// # Errors
    /// Propagates [`Self::byte_gep`]'s error.
    pub(crate) unsafe fn byte_addr(
        &self,
        base: Pointer<'ctx>,
        offset: Int<'ctx>,
        holds: Repr<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        // SAFETY: the caller's in-bounds obligation, propagated by this fn
        // being `unsafe`.
        let p = unsafe { self.byte_gep(base, offset, name)? };
        Ok(Addr::assume(p, holds))
    }

    /// [`Self::element_gep`] without the `inbounds` claim — the address of an
    /// element the caller may not dereference.
    ///
    /// Its one use is an address computed to be *hinted at* rather than read:
    /// a prefetch names a line the program may never touch, and an index that
    /// runs past the allocation makes the prefetch a hardware no-op. Claiming
    /// `inbounds` there would let LLVM assume the index is in range and fold
    /// against that assumption — including deleting a bounds check the program
    /// still needs, turning a clean trap into a wrong read.
    ///
    /// Not `unsafe`, and that is the point: with no in-bounds obligation there
    /// is nothing for a caller to get wrong.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the block is already terminated.
    pub fn element_gep_unchecked(
        &self,
        shape: ElemGep<'ctx>,
        ptr: Pointer<'ctx>,
        idx: Int<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        // SAFETY: forming the address is exactly what the caller is entitled
        // to do here. Without `inbounds`, `getelementptr` is defined for any
        // offset — the constraint is on *dereferencing* the result, and the one
        // consumer of this address hands it to a prefetch, which reads nothing.
        let ptr = match shape {
            ElemGep::Inline(arr) => {
                let zero = self.int_type(IntBits::B32).const_zero();
                unsafe { self.gep(arr, ptr, &[zero, idx], name) }
            }
            ElemGep::Flat(elem) => unsafe { self.gep(elem, ptr, &[idx], name) },
        }?;
        // The element type travels even here: what the address holds is a
        // different question from whether it is in bounds, and only the second
        // is unproven.
        Ok(Addr::assume(ptr, shape.element_type()))
    }
}

/// The address `bytes` into `global`'s storage, as a constant expression.
///
/// A constant rather than an emitted `getelementptr`, because the value is a
/// module-level one: a string literal's payload pointer sits past its length
/// header and every use of it is a constant too, so an emitted address would
/// put an instruction in whichever function happened to mention the literal
/// first.
///
/// `None` when the offset is not inside the storage `layout` measures for this
/// global — the whole of the in-bounds obligation, discharged here rather than
/// carried to the site as a paragraph, which is why this is not an `unsafe fn`
/// like the rest of the module.
#[must_use]
pub fn global_byte_offset<'ctx>(
    global: Global<'ctx>,
    bytes: u64,
    types: Types<'ctx>,
    layout: &AbiLayout,
) -> Option<Pointer<'ctx>> {
    let holds = global.value_type()?;
    if bytes >= layout.abi_size(holds) {
        return None;
    }
    let byte = types.int(IntBits::B8);
    let offset = byte.const_bits(bytes, SignFill::Zeroed);
    // SAFETY: the offset was just checked against the size of the storage this
    // global declares, so the computed address is inside its allocation — the
    // one precondition `getelementptr inbounds` has. Striding `i8` makes the
    // index a byte count, needing no scaling the caller could get wrong.
    let address = unsafe {
        global
            .llvm()
            .as_pointer_value()
            .const_in_bounds_gep(byte.llvm(), &[offset.llvm()])
    };
    Some(Pointer::wrap(address))
}

/// The indices as LLVM takes them.
///
/// A GEP is the one emission whose operands arrive as a slice, so the crossing
/// cannot be the single `llvm()` every other door writes inline.
fn llvm_indices<'ctx>(indices: &[Int<'ctx>]) -> Vec<inkwell::values::IntValue<'ctx>> {
    indices.iter().map(|i| i.llvm()).collect()
}

#[cfg(test)]
mod tests {

    use super::ElemGep;
    use crate::builder::{with_fn_builder, IrError};

    /// A byte GEP strides `i8` and carries the exact offset it was handed,
    /// negative ones included.
    ///
    /// The negative side is what a header walk rests on: a caller reaching a
    /// slot behind a payload pointer passes `-n`, and an offset silently
    /// widened or re-signed would address a different word with nothing to
    /// fault. Which offsets an Axle object's header holds is not asked here —
    /// that contract is the back end's, and `mem::object_header` holds it.
    #[test]
    fn test_byte_gep_strides_i8_at_the_exact_offset_given() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            for off in [-16, -12, -8] {
                let o = fb.const_i64(off);
                // SAFETY: test-only; `base` is a live entry-block param, the
                // offset is a byte-granular address computation, nothing is
                // dereferenced.
                unsafe { fb.byte_gep(base, o, "hdr").expect("byte_gep emits") };
            }
            let ir = module.ir_text();
            assert!(
                ir.contains("getelementptr inbounds i8"),
                "byte GEP strides i8; got:\n{ir}"
            );
            for needle in ["i64 -16", "i64 -12", "i64 -8"] {
                assert!(ir.contains(needle), "missing offset {needle}; got:\n{ir}");
            }
        });
    }

    use axle_common::IntBits;

    use crate::ir::Context;
    use crate::types::{array_type_of, Packing};

    /// The header check covers **both** ends. A slot that starts inside the
    /// header but whose width runs past the payload boundary is refused: it
    /// stays inside the allocation, so `inbounds` would survive and nothing
    /// would fault, but it is no longer the header field the caller named.
    #[test]
    fn test_header_slot_slot_running_past_the_header_is_refused() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let r = fb.header_slot(base, 8, -4, ctx.types().int(IntBits::B64).into(), "wide");
            assert!(
                matches!(r, Err(IrError::IllegalArgument { .. })),
                "an 8-byte slot at -4 of an 8-byte header must be refused, got {r:?}"
            );
        });
    }

    /// The same slot that exactly fills the header is accepted — the half that
    /// keeps the check from being a refusal that always fires.
    #[test]
    fn test_header_slot_slot_filling_the_header_is_accepted() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let a = fb
                .header_slot(base, 8, -8, ctx.types().int(IntBits::B64).into(), "len")
                .expect("an 8-byte slot at -8 of an 8-byte header fits");
            assert_eq!(a.holds(), ctx.types().int(IntBits::B64).into());
        });
    }

    /// An offset outside the header entirely is refused on the start check,
    /// which is what keeps a header read off whatever precedes the buffer.
    #[test]
    fn test_header_slot_offset_outside_the_header_is_refused() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            for (header, offset) in [(8u64, -16i64), (8, 0), (8, 4)] {
                let r = fb.header_slot(
                    base,
                    header,
                    offset,
                    ctx.types().int(IntBits::B64).into(),
                    "out",
                );
                assert!(
                    matches!(r, Err(IrError::IllegalArgument { .. })),
                    "offset {offset} outside a {header}-byte header must be refused, got {r:?}"
                );
            }
        });
    }

    /// Ending the check needs a width, and the kernel has no target data to
    /// size an arbitrary type with — so a non-integer `holds` is refused rather
    /// than waved through with the start-only check the rest of the family
    /// would then silently fall back to.
    #[test]
    fn test_header_slot_non_integer_holds_is_refused() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let ptr_ty = ctx.types().pointer();
            let r = fb.header_slot(base, 16, -8, ptr_ty.into(), "ptr");
            assert!(
                matches!(r, Err(IrError::IllegalArgument { .. })),
                "a header slot holding a pointer must be refused, got {r:?}"
            );
        });
    }

    /// A zero byte offset is the identity step and prints `i64 0` — the
    /// boundary case (a header field at offset 0, i.e. the user pointer
    /// itself).
    #[test]
    fn test_byte_gep_zero_offset_prints_i64_zero() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let o = fb.const_i64(0);
            // SAFETY: test-only address computation, nothing dereferenced.
            unsafe { fb.byte_gep(base, o, "z").expect("byte_gep emits") };
            let ir = module.ir_text();
            assert!(ir.contains("i64 0"), "zero offset prints i64 0; got:\n{ir}");
        });
    }

    /// The inline `[N x T]` shape emits the C/clang `[0, i]` two-index GEP on
    /// the array type — index 0 steps over the array, `i` selects the element.
    #[test]
    fn test_element_gep_inline_emits_two_index_array_gep() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let arr = array_type_of(ctx.types().int(IntBits::B32), 4).expect("the count fits LLVM");
            let idx = fb.const_i64(2);
            // SAFETY: test-only; the caller-bounds obligation is vacuous on a
            // constant in-range index, nothing is dereferenced.
            unsafe {
                fb.element_gep(ElemGep::Inline(arr), base, idx, "el")
                    .expect("emits")
            };
            let ir = module.ir_text();
            assert!(
                ir.contains("[4 x i32]"),
                "inline GEP walks the array type; got:\n{ir}"
            );
            assert!(
                ir.contains("i32 0, i64 2"),
                "two indices [0, 2]; got:\n{ir}"
            );
        });
    }

    /// The flat `T` shape emits the single-index `[i]` GEP striding by the
    /// element type — the heap-buffer addressing form.
    #[test]
    fn test_element_gep_flat_emits_single_index_element_gep() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let idx = fb.const_i64(3);
            // SAFETY: test-only in-range constant index, nothing dereferenced.
            unsafe {
                fb.element_gep(
                    ElemGep::Flat(ctx.types().int(IntBits::B32).into()),
                    base,
                    idx,
                    "el",
                )
                .expect("emits")
            };
            let ir = module.ir_text();
            assert!(
                ir.contains("getelementptr inbounds i32"),
                "flat GEP strides i32; got:\n{ir}"
            );
            assert!(ir.contains("i64 3"), "single index 3; got:\n{ir}");
            assert!(
                !ir.contains("[4 x i32]"),
                "flat shape is not an array GEP; got:\n{ir}"
            );
        });
    }

    /// A valid field index emits the safe `[0, index]` struct GEP.
    #[test]
    fn test_struct_gep_valid_index_emits_field_gep() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let ptr = ctx.types().pointer();
            let i32_ty = ctx.types().int(IntBits::B32);
            let s = ctx
                .types()
                .struct_of(&[i32_ty.into(), i32_ty.into(), ptr.into()], Packing::Padded);
            fb.struct_gep(s, base, 1, "fld").expect("valid field index");
            let ir = module.ir_text();
            assert!(
                ir.contains("i32 0, i32 1"),
                "field GEP is [0, 1]; got:\n{ir}"
            );
        });
    }

    /// A field index past the struct's field count names no field, so there is
    /// no type to carry and nothing is emitted: an `IllegalArgument`, which
    /// sends a reader to the caller rather than to the module. Not a panic,
    /// and not silently-wrong IR.
    #[test]
    fn test_struct_gep_out_of_range_index_is_refused() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let i32_ty = ctx.types().int(IntBits::B32);
            let s = ctx
                .types()
                .struct_of(&[i32_ty.into(), i32_ty.into()], Packing::Padded);
            let r = fb.struct_gep(s, base, 9, "oob");
            assert!(
                matches!(r, Err(IrError::IllegalArgument { what: m, .. })
                    if m.contains("no field at that index")),
                "out-of-range struct index must be refused as an illegal argument, got {r:?}"
            );
        });
    }

    /// `struct_gep` on a non-struct pointee reaches no field either, and is
    /// refused the same way — naming the pointee rather than the index, so the
    /// two misuses are told apart.
    #[test]
    fn test_struct_gep_non_struct_pointee_is_refused() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let r = fb.struct_gep(ctx.types().int(IntBits::B32), base, 0, "bad");
            assert!(
                matches!(r, Err(IrError::IllegalArgument { what: m, .. })
                    if m.contains("pointee is not a struct")),
                "non-struct pointee must be refused as an illegal argument, got {r:?}"
            );
        });
    }

    /// A GEP on an already-terminated block is refused with `IrError::Shape`
    /// in every build profile — a second address computation after the
    /// terminator would produce IR only `verify()` catches downstream.
    #[test]
    fn test_byte_gep_on_terminated_block_is_shape_error() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            builder.ir().ret(None).expect("terminate the entry block");
            let o = fb.const_i64(-16);
            // SAFETY: test-only; the call is expected to fail the position
            // guard before emitting anything.
            let r = unsafe { fb.byte_gep(base, o, "x") };
            assert!(
                matches!(r, Err(IrError::Shape { .. })),
                "a GEP on a terminated block must be a Shape error, got {r:?}"
            );
        });
    }

    /// `gep` (no `inbounds`) emits a plain `getelementptr` for an address the
    /// caller cannot prove stays in the allocation — the deliberate contrast
    /// to `gep_in_bounds`.
    #[test]
    fn test_gep_without_inbounds_omits_the_inbounds_keyword() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let idx = fb.const_i64(1);
            // SAFETY: test-only address computation, nothing dereferenced.
            unsafe {
                fb.gep(ctx.types().int(IntBits::B32), base, &[idx], "g")
                    .expect("emits")
            };
            let ir = module.ir_text();
            assert!(ir.contains("getelementptr"), "a GEP is emitted; got:\n{ir}");
            assert!(
                !ir.contains("inbounds"),
                "the non-inbounds form omits inbounds; got:\n{ir}"
            );
        });
    }

    /// `ElemGep::pointee` returns the array type for the inline shape and the
    /// element type for the flat shape; `is_inline` distinguishes them for a
    /// GEP CSE cache key.
    #[test]
    fn test_elem_gep_pointee_and_is_inline_report_the_shape() {
        let ctx = Context::new();
        let arr = array_type_of(ctx.types().int(IntBits::B32), 4).expect("the count fits LLVM");
        let inline = ElemGep::Inline(arr);
        assert!(inline.is_inline(), "inline shape reports is_inline");
        assert_eq!(
            inline.pointee(),
            arr.into(),
            "inline pointee is the array type"
        );
        let flat = ElemGep::Flat(ctx.types().int(IntBits::B32).into());
        assert!(!flat.is_inline(), "flat shape is not inline");
        assert_eq!(
            flat.pointee(),
            ctx.types().int(IntBits::B32).into(),
            "flat pointee is the element type"
        );
    }
}
