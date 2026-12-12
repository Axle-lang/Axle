//! [`Addr`] and [`ElemGep`] — what an address computation answers with, and
//! what it is told before it starts.
//!
//! Both exist for the same reason and neither emits anything. An LLVM pointer
//! carries no pointee type, so a computed address and the type it lands on are
//! two facts a caller would otherwise hold apart — and a `store` through a
//! mispaired one is well-formed IR that writes the wrong bytes. Binding them
//! into one value is what lets every access check instead of trust.
//!
//! They are apart from [`super::gep`], which is the arithmetic: these say what
//! the arithmetic is *about*, and a reader looking for either question should
//! not have to read the other's answer to find it.

use inkwell::types::BasicTypeEnum;
use inkwell::values::PointerValue;

use crate::builder::sealed::Wraps;
use crate::builder::{ArrayRepr, Pointer, Repr};

/// How an indexable buffer lays its elements out, and — inseparably — the
/// LLVM type the element GEP addresses through.
///
/// This is the crux the type exists to protect: a two-index `[0, i]` GEP is
/// correct *only* on an array-typed pointee, and a flat `[i]` GEP *only* on
/// an element-typed pointee. Splitting "which GEP shape" (a bool) from
/// "which pointee type" across two call-site computations lets them drift —
/// a `[0, i]` on a scalar pointee, or a `[i]` on an array, silently computes
/// the wrong address. Carrying both in one value makes that mismatch
/// unrepresentable: [`FnBuilder::element_gep`](crate::builder::FnBuilder::element_gep) reads the shape and cannot
/// pair the wrong index count with the wrong pointee.
#[derive(Debug, Clone, Copy)]
pub enum ElemGep<'ctx> {
    /// The element sits inline in a fixed `[N x T]` array (a `T[N]` stored
    /// in its parent object). Addressed with `[0, i]` on the array type:
    /// index 0 steps over the single array, `i` selects the element.
    Inline(ArrayRepr<'ctx>),
    /// The element sits in a flat `T`-typed buffer reached through a
    /// pointer (a heap allocation). Addressed with `[i]` striding by the
    /// element type.
    Flat(Repr<'ctx>),
}

impl<'ctx> ElemGep<'ctx> {
    /// The pointee type the GEP walks through — the array type for
    /// [`Self::Inline`], the element type for [`Self::Flat`]. A caller keys
    /// a GEP CSE cache on this so the two shapes never collide.
    pub fn pointee(self) -> Repr<'ctx> {
        match self {
            ElemGep::Inline(arr) => arr.into(),
            ElemGep::Flat(elem) => elem,
        }
    }

    /// `true` for the inline `[0, i]` shape — for a cache key that must
    /// distinguish it from the flat `[i]` shape addressing the same base.
    pub fn is_inline(self) -> bool {
        matches!(self, ElemGep::Inline(_))
    }

    /// The type the computed address **lands on** — which is not
    /// [`Self::pointee`] for the inline shape: a `[0, i]` walks through the
    /// `[N x T]` and arrives at a `T`.
    ///
    /// The two are asked in different places and confusing them is a
    /// wrong-width access, so each has its own name: `pointee` is what the GEP
    /// walks, this is what the resulting address holds.
    pub fn element_type(self) -> Repr<'ctx> {
        match self {
            ElemGep::Inline(arr) => arr.element(),
            ElemGep::Flat(elem) => elem,
        }
    }
}

/// An address together with the type it holds.
///
/// An LLVM pointer carries no pointee type, so nothing about `store v, ptr`
/// says whether `v` is what that slot holds — storing an `i8` into a slot laid
/// out `{ i1, i8 }` is well-formed IR that writes one byte at the field's base
/// and leaves the rest as it was. Nothing refuses it, nothing faults, and the
/// program answers wrongly: the costliest way to be wrong, because only a test
/// that reads the value back can see it.
///
/// Every address computation in this builder already knows the type it lands
/// on — it needed it to compute the offset. Carrying that answer forward, in
/// the value, is what lets [`FnBuilder::store_at`](crate::builder::FnBuilder::store_at) and [`FnBuilder::load_at`](crate::builder::FnBuilder::load_at)
/// check instead of trust. The caller never restates the type, so the two
/// cannot disagree.
#[derive(Debug, Clone, Copy)]
pub struct Addr<'ctx> {
    ptr: PointerValue<'ctx>,
    holds: BasicTypeEnum<'ctx>,
}

impl<'ctx> Addr<'ctx> {
    /// Assert that `ptr` addresses a `holds` — for a pointer this builder did
    /// not compute: a function parameter, a global, a value returned by a call.
    ///
    /// Named `assume` because that is what it is. Every address this builder
    /// *does* compute comes back as an [`Addr`] already, so reaching for this
    /// is a claim about a pointer whose provenance is elsewhere, and the claim
    /// is the caller's.
    pub fn assume(ptr: Pointer<'ctx>, holds: impl Into<Repr<'ctx>>) -> Self {
        Self {
            ptr: ptr.llvm(),
            holds: holds.into().llvm(),
        }
    }

    /// The raw pointer — for handing to a call, storing as a value, or
    /// comparing. Reading *through* it goes through [`FnBuilder::load_at`](crate::builder::FnBuilder::load_at).
    pub fn ptr(self) -> Pointer<'ctx> {
        Pointer::wrap(self.ptr)
    }

    /// The type this address holds.
    pub fn holds(self) -> Repr<'ctx> {
        Repr::wrap(self.holds)
    }
}
