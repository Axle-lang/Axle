//! How a caller wants an `arr[i]` addressed, and what the emitted values are
//! called.
//!
//! Split from the computation itself because it is the *caller's* half of the
//! contract: the same dispatcher serves a read, a write and a cache hint, and
//! what separates them is not the access but what the caller intends to do with
//! the address. Keeping that here leaves `gep.rs` to the one question it
//! answers — where the element is.

/// How the receiver of an `arr[i]` is addressed.
///
/// A read may resolve an aggregate receiver by lowering it to a value and
/// spilling that into a temporary: the copy holds the same bytes, so the load
/// answers the same thing. **A write may not.** The store would land on the
/// temporary and be discarded with it — a lost mutation, with no diagnostic and
/// no crash — the shape `self.slots[i] = v` takes on an inline `T[N]` field
/// wherever this distinction is not drawn.
///
/// So the two callers ask different questions of the same dispatcher, and the
/// answer is a property of the caller rather than of the receiver — an enum
/// rather than a bare `bool` (CONV-015).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum Addressing {
    /// The pointer is loaded through. A faithful copy will do.
    Value,
    /// The pointer is stored through, or its address escapes (`&arr[i]`). It
    /// must address the receiver's own storage.
    Place,
    /// The address is *hinted at*, never dereferenced: a prefetch names a line
    /// the program may never touch.
    ///
    /// Two things follow, and both are the reason this is a mode rather than a
    /// flag on the caller. No bounds guard: an out-of-range prefetch is a
    /// hardware no-op, so a trap would turn a wasted hint into a crash. And no
    /// `inbounds`: claiming it would let LLVM assume the index is in range and
    /// fold against that — including deleting the *real* access's bounds check
    /// a few instructions later, which turns a clean trap into a wrong read.
    Hint,
}

/// Everything about the emission that is the *caller's* choice rather than the
/// access's: how the receiver is addressed, and what the two emitted values are
/// called.
///
/// Grouped because they travel together and the two labels are same-typed
/// neighbours whose swap would be silent (CONV-013/014).
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct GepPlan<'a> {
    /// Read-through or written-through — see [`Addressing`].
    pub addressing: Addressing,
    /// Name for the spilled receiver temporary, when one is needed.
    pub tmp_label: &'a str,
    /// Name for the emitted `getelementptr`.
    pub gep_label: &'a str,
}

impl<'a> GepPlan<'a> {
    /// A plan for a read: the receiver may be copied.
    pub fn read(tmp_label: &'a str, gep_label: &'a str) -> Self {
        Self {
            addressing: Addressing::Value,
            tmp_label,
            gep_label,
        }
    }

    /// A plan for a prefetch: the receiver's own storage, addressed without a
    /// guard and without an `inbounds` claim. See [`Addressing::Hint`].
    pub fn hint(tmp_label: &'a str, gep_label: &'a str) -> Self {
        Self {
            addressing: Addressing::Hint,
            tmp_label,
            gep_label,
        }
    }

    /// A plan for a write or an address-of: the receiver's own storage.
    pub fn place(tmp_label: &'a str, gep_label: &'a str) -> Self {
        Self {
            addressing: Addressing::Place,
            tmp_label,
            gep_label,
        }
    }
}
