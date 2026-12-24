//! Which string buffers a counting shim handed out, and at what size.
//!
//! Entry: a buffer the pool shim allocated, or one the recycler is taking back.
//! Exit: each allocation is answered once, so its release is counted once and a
//! buffer the runtime built itself is never counted at either end.
//!
//! Apart from the address tracker on purpose: the recycler hands the same address
//! out again, and a tombstone kept for it would read the next legitimate release
//! as a double one.

use std::collections::HashMap;

use crate::hash::FxBuildHasher;
use crate::sync::Mutex;

use super::shim_guard::{outside_shim, outside_shim_value};

/// Base address of each counted buffer still out, with the total it asked for.
///
/// An entry leaves only through [`take_counted_string`], which the recycler's
/// release door reaches on every string release, whichever runtime path made it.
static COUNTED_STRINGS: Mutex<HashMap<usize, usize, FxBuildHasher>> =
    Mutex::new(HashMap::with_hasher(FxBuildHasher::new()));

/// Record that the string buffer at `base`, `total` bytes long, was allocated
/// through a counting shim. A null `base` (the allocation failed) is not
/// recorded.
///
/// Under the shim guard: the map allocates when it grows.
pub(crate) fn note_counted_string(base: *mut u8, total: usize) {
    if base.is_null() {
        return;
    }
    outside_shim(|| {
        COUNTED_STRINGS.lock().insert(base as usize, total);
    });
}

/// The total of the string buffer at `base` when a counting shim allocated it,
/// consuming the record: the answer comes once per allocation.
///
/// A re-entrant call answers `None` and leaves the record in place.
pub(crate) fn take_counted_string(base: *mut u8) -> Option<usize> {
    outside_shim_value(|| COUNTED_STRINGS.lock().remove(&(base as usize)))
}

/// Show `visit` the total of every counted buffer still out.
pub(crate) fn for_each_counted_string(mut visit: impl FnMut(u64)) {
    outside_shim(|| {
        for total in COUNTED_STRINGS.lock().values() {
            visit(*total as u64);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{note_counted_string, take_counted_string};
    use crate::alloc_track::shim_guard::outside_shim;

    /// The record honours the shim guard: a re-entrant take answers `None` and
    /// leaves the record, and a re-entrant note records nothing.
    #[test]
    fn test_counted_string_set_drops_re_entrant_calls() {
        const FAKE_BASE: usize = 0xA11C_0103_0000;
        const FAKE_REENTRANT_BASE: usize = 0xA11C_0104_0000;
        const TOTAL: usize = 12;
        let base = FAKE_BASE as *mut u8;
        let reentrant = FAKE_REENTRANT_BASE as *mut u8;

        note_counted_string(base, TOTAL);
        outside_shim(|| {
            assert_eq!(take_counted_string(base), None);
            note_counted_string(reentrant, TOTAL);
        });
        assert_eq!(
            take_counted_string(base),
            Some(TOTAL),
            "the record survived"
        );
        assert_eq!(take_counted_string(base), None, "taken once");
        assert_eq!(take_counted_string(reentrant), None, "never recorded");
        assert_eq!(take_counted_string(core::ptr::null_mut()), None);
    }
}
