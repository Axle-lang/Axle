//! Word accesses into a byte buffer — the guard, the address, the unaligned
//! load or store, and the byte swap an order other than the target's needs.
//!
//! # Why a door
//!
//! A multi-byte read out of a `u8[]` is four decisions that each have one
//! right answer and several plausible wrong ones:
//!
//! - **The guard is a span, not an index.** `index + bytes <= len` computed as
//!   a sum wraps for an index near the top of its width and passes; the
//!   subtraction `len - index` cannot, once `index < len` is known. So the
//!   guard is `index u>= len || len - index u< bytes`, and the evidence it
//!   produces is about the whole span.
//! - **The address is a byte offset**, so the access is unaligned: the word's
//!   natural alignment is a promise about the address the buffer does not
//!   make.
//! - **The alias tag is the bytes', not the word's.** The bytes were written
//!   as `u8` and are read as a wider integer; a tag naming the wide type tells
//!   the optimiser the byte accesses cannot see it, and a store forwarded or
//!   dropped on that claim is the miscompile a flat tag tree invites. The tag
//!   the buffer's own element accesses carry is the honest one — every access
//!   to those bytes carries it — and it still tells the optimiser a word store
//!   cannot reach an `i32` or `i64` field. The door emits no metadata; it hands
//!   back the access instruction, and the caller tags it.
//! - **The byte order is the access's, not the target's.** A big-endian read
//!   on a little-endian target is the native load followed by `llvm.bswap`,
//!   which the target folds into `movbe` / `rev` where it has one.
//!
//! The address itself is formed in `gep`, the crate's audited `unsafe`
//! module, from a [`WordSpan`] — the evidence that discharges the byte GEP's
//! in-allocation obligation.
//!
//! The declaration of `llvm.bswap.iN` is module state and stays with the
//! caller, as every intrinsic's does: [`FnBuilder::byte_swap_type`] is the
//! signature to declare it at, and the declared function is handed back in.

use axle_common::word_access::{ByteOrder, WordWidth};

use super::{
    call_site_basic, expect_int, CallArgs, Cond, FnBuilder, FnParams, FnRepr, Function, InBounds,
    Instruction, Int, IntCmp, IrError, IrResult, OrderRel, Pointer,
};

/// A word read: the value, in the access's byte order, and the load that read
/// it — the instruction the caller tags, which is not the value once a swap
/// follows it.
#[derive(Debug, Clone, Copy)]
pub struct WordLoad<'ctx> {
    /// The word, in the order the access names.
    pub value: Int<'ctx>,
    /// The unaligned load of the word's bytes.
    pub access: Instruction<'ctx>,
}

/// A word load that folded to a constant — impossible for a load through a
/// runtime address, and the tag would have nothing to land on.
const WORD_LOAD_NOT_AN_INSTRUCTION: &str = "word access: the load answered no instruction";

/// A swap call answered no value — a declaration built with the wrong
/// signature, which the declaration door refuses before this point.
const SWAP_NO_VALUE: &str = "word access: the byte-swap call answered no value";

/// One word access: its width and the byte order it reads or writes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WordShape {
    /// How many bytes the word spans.
    pub width: WordWidth,
    /// The order those bytes hold the word in.
    pub order: ByteOrder,
}

impl WordShape {
    /// Whether the access must swap its bytes on a target laying integers out
    /// in `native` order.
    pub fn swaps_on(self, native: ByteOrder) -> bool {
        self.order != native
    }
}

/// Evidence that the bytes of one word access lie inside its buffer.
///
/// The address of a word is a byte offset, so the `getelementptr inbounds`
/// that forms it is a claim about `bytes` bytes, not one: an element index's
/// [`InBounds`](super::InBounds) says nothing about the three bytes after it.
/// A span is minted by [`WordSpan::guarded`] from the evidence a
/// [`FnBuilder::word_out_of_range`] guard produced, or by
/// [`WordSpan::assumed`], which names the proof the caller holds instead — so
/// every unguarded word access is one grep and carries its reason.
#[derive(Debug, Clone, Copy)]
pub struct WordSpan<'ctx> {
    pub(super) index: Int<'ctx>,
    /// Why the span is in range, for the reader who finds the access.
    reason: &'static str,
}

impl<'ctx> WordSpan<'ctx> {
    /// The span a [`FnBuilder::word_out_of_range`] guard just made
    /// unreachable out of range — `proof` is that guard's evidence, about the
    /// same `index`.
    pub fn guarded(proof: &InBounds<'ctx>) -> Self {
        Self {
            index: proof.index(),
            reason: "a span guard made the out-of-range path unreachable",
        }
    }

    /// A span a bound established before emission covers: a precheck hoisted
    /// out of the loop, or a caller's `unsafe` assertion.
    pub fn assumed(index: Int<'ctx>, reason: &'static str) -> Self {
        Self { index, reason }
    }

    /// Why the span is in range.
    pub fn reason(self) -> &'static str {
        self.reason
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// The signature `llvm.bswap.iN` is declared with: `iN(iN)`.
    pub fn byte_swap_type(&self, width: WordWidth) -> FnRepr<'ctx> {
        let int_ty = self.int_type(width.int_bits());
        FnParams::new().and(int_ty).fn_type(int_ty)
    }

    /// `index u>= len || len − index u< bytes` — true when the `bytes` starting
    /// at `index` do not all lie in `[0, len)`. `index` and `len` are the same
    /// width; a negative index read unsigned is past every length.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn word_out_of_range(
        &self,
        index: Int<'ctx>,
        len: Int<'ctx>,
        width: WordWidth,
        name: &str,
    ) -> IrResult<Cond<'ctx>> {
        let past = self.int_compare(IntCmp::unsigned(OrderRel::Ge), index, len, name)?;
        let room = self.int_sub(len, index, name)?;
        let bytes = self.const_like(len, i128::from(width.bytes()))?;
        let short = self.int_compare(IntCmp::unsigned(OrderRel::Lt), room, bytes, name)?;
        self.cond_or(past, short, name)
    }

    /// Load the word `span` covers in the buffer at `base`, in `shape`'s
    /// order. `swap` is the declared `llvm.bswap` of the width, present exactly
    /// when [`WordShape::swaps_on`] the target's order.
    ///
    /// # Errors
    /// Propagates the address's, the load's and the swap call's.
    pub fn load_word(
        &self,
        base: Pointer<'ctx>,
        span: WordSpan<'ctx>,
        shape: WordShape,
        swap: Option<Function<'ctx>>,
        name: &str,
    ) -> IrResult<WordLoad<'ctx>> {
        let addr = self.word_addr(base, span, name)?;
        let raw = self.load_unaligned(self.int_type(shape.width.int_bits()), addr, name)?;
        let access = raw
            .instruction()
            .ok_or_else(|| IrError::shape(WORD_LOAD_NOT_AN_INSTRUCTION))?;
        let value = match swap {
            Some(bswap) => self.swapped(bswap, raw, name)?,
            None => raw,
        };
        Ok(WordLoad { value, access })
    }

    /// Store `value` — already the word's width — as the word `span` covers in
    /// the buffer at `base`, swapping it first when `swap` is present.
    ///
    /// # Errors
    /// Propagates the swap call's, the address's and the store's.
    pub fn store_word(
        &self,
        base: Pointer<'ctx>,
        span: WordSpan<'ctx>,
        value: Int<'ctx>,
        swap: Option<Function<'ctx>>,
        name: &str,
    ) -> IrResult<Instruction<'ctx>> {
        let bytes = match swap {
            Some(bswap) => self.swapped(bswap, value, name)?,
            None => value,
        };
        let addr = self.word_addr(base, span, name)?;
        self.store_unaligned(addr, bytes)
    }

    fn swapped(&self, bswap: Function<'ctx>, value: Int<'ctx>, name: &str) -> IrResult<Int<'ctx>> {
        let site = self.call(bswap, &CallArgs::new().and(value), name)?;
        let swapped = call_site_basic(site).ok_or_else(|| IrError::shape(SWAP_NO_VALUE))?;
        expect_int(swapped, SWAP_NO_VALUE)
    }
}
