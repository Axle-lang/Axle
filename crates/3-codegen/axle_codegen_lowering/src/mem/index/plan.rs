//! How a caller wants an `arr[i]` addressed and what the emitted values are
//! called: the *caller's* half of the contract, kept apart so `gep.rs` answers
//! only where the element is.

/// How the receiver of an `arr[i]` is addressed.
///
/// A read may spill an aggregate receiver into a temporary: the copy holds the
/// same bytes. **A write may not**: the store would land on the temporary and be
/// lost with no diagnostic (as `self.slots[i] = v` would on an inline `T[N]`
/// field). The answer is a property of the caller, not of the receiver.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Addressing {
    /// The pointer is loaded through. A faithful copy will do.
    Value,
    /// The pointer is stored through, or its address escapes (`&arr[i]`). It
    /// must address the receiver's own storage.
    Place,
    /// The address is hinted at, never dereferenced (a prefetch). No bounds
    /// guard, since an out-of-range prefetch is a hardware no-op and a trap would
    /// turn a wasted hint into a crash. No `inbounds`, or LLVM could fold against
    /// the index being in range and delete the *real* access's bounds check.
    Hint,
}

/// The two names a place-addressed receiver emits, which would swap silently as
/// bare `&str`s.
#[derive(Clone, Copy)]
pub(crate) struct GepLabels<'a> {
    /// Name for the spilled receiver temporary, when one is needed.
    pub spill: &'a str,
    /// Name for an indexed receiver's `getelementptr`, so a read routed through
    /// the place path is labelled as a read.
    pub index_gep: &'a str,
}

/// The caller's choices for an emission: how the receiver is addressed and what
/// the two emitted values are called. Grouped because they travel together and
/// the two same-typed labels would swap silently.
#[derive(Clone, Copy)]
pub(crate) struct GepPlan<'a> {
    pub addressing: Addressing,
    /// Name for the spilled receiver temporary, when one is needed.
    pub tmp_label: &'a str,
    /// Name for the emitted `getelementptr`.
    pub gep_label: &'a str,
}

impl<'a> GepPlan<'a> {
    /// A load plan: a spilled copy of the receiver will do.
    pub fn read(tmp_label: &'a str, gep_label: &'a str) -> Self {
        Self {
            addressing: Addressing::Value,
            tmp_label,
            gep_label,
        }
    }

    /// A prefetch plan, see [`Addressing::Hint`].
    pub fn hint(tmp_label: &'a str, gep_label: &'a str) -> Self {
        Self {
            addressing: Addressing::Hint,
            tmp_label,
            gep_label,
        }
    }

    /// A write or address-of plan: the receiver's own storage.
    pub fn place(tmp_label: &'a str, gep_label: &'a str) -> Self {
        Self {
            addressing: Addressing::Place,
            tmp_label,
            gep_label,
        }
    }
}
