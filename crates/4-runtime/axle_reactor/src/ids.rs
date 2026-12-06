//! The two identities the reactor keeps apart: the key of a pending operation
//! and the OS handle it waits on.
//!
//! Both cross the C boundary as an `i64` (`axle_reactor_*` stays C-shaped) and
//! are wrapped on entry, so inside the crate a key can never be passed where a
//! handle is expected — the swap the bare integers allowed, with the same width
//! on both sides and nothing to notice it.

/// The tag a pending IO future is armed under, handed back by a wait when its
/// descriptor is ready. Chosen by the caller; the reactor only compares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub(crate) struct ReadyKey(pub(crate) i64);

/// An OS handle as the C boundary spells it: `i64`, wide enough for a Unix
/// `RawFd` (sign-extended, so the invalid one is negative) and for a Windows
/// `RawSocket`. [`crate::RawSocket`] is that spelling at the boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub(crate) struct SocketHandle(pub(crate) i64);

impl ReadyKey {
    /// The caller's output buffer reinterpreted as keys, for a wait that fills
    /// it in place.
    ///
    /// A slice never spans more than `isize::MAX` bytes, so an absurd length
    /// from the caller is cut to the most keys a slice can name; the batch is
    /// "at most `cap`" either way.
    pub(crate) const MAX_BATCH: usize = isize::MAX as usize / core::mem::size_of::<i64>();

    /// # Safety
    /// `out` is non-null, aligned, and valid for `len` writes for the borrow.
    pub(crate) unsafe fn slice_from_c<'a>(out: *mut i64, len: usize) -> &'a mut [ReadyKey] {
        // SAFETY: `ReadyKey` is `repr(transparent)` over `i64`, so the layouts
        // agree; the length is within what a slice may span, and the rest is
        // the caller's contract.
        unsafe { core::slice::from_raw_parts_mut(out.cast::<ReadyKey>(), len.min(Self::MAX_BATCH)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slice_from_c_length_is_cut_to_what_a_slice_may_span() {
        assert!(ReadyKey::MAX_BATCH * core::mem::size_of::<i64>() <= isize::MAX as usize);
        let mut keys = [0i64; 2];
        // SAFETY: `keys` is aligned and valid for the two writes the length asks.
        let batch = unsafe { ReadyKey::slice_from_c(keys.as_mut_ptr(), 2) };
        assert_eq!(batch.len(), 2);
    }
}
