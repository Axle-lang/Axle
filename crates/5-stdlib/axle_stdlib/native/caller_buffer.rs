//! The caller's buffer, held by a wait that fills it.
//!
//! A worker never writes in it: the buffer belongs to the calling thread, and
//! what a worker read is copied in where the wait ends.

use core::slice;

/// The caller's buffer a read fills.
pub(crate) struct Destination {
    at: *mut u8,
    len: usize,
}

// SAFETY: a wait is filed in the table of the thread that began it, and only
// that thread attempts it or ends it. The bound is the table's, not a move.
unsafe impl Send for Destination {}

impl Destination {
    /// The `len` bytes at `at`.
    ///
    /// # Safety
    ///
    /// They stay writable, and nobody else reads or writes them, until the wait
    /// this destination is given to is over.
    pub(crate) unsafe fn new(at: *mut u8, len: usize) -> Self {
        Self { at, len }
    }

    /// How many bytes it has room for.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// The room itself. An empty array has no block, so its address may be null,
    /// which no slice may start at.
    pub(crate) fn bytes(&mut self) -> &mut [u8] {
        match self.at.is_null() || self.len == 0 {
            true => &mut [],
            // SAFETY: the contract of `new`, over an address that is not null.
            false => unsafe { slice::from_raw_parts_mut(self.at, self.len) },
        }
    }

    /// Copy in what a worker read into a buffer of its own. Bytes past the room
    /// are dropped; a worker is asked for no more than the room.
    pub(crate) fn receive(&mut self, arrived: &[u8]) {
        for (room, byte) in self.bytes().iter_mut().zip(arrived) {
            *room = *byte;
        }
    }
}

#[cfg(test)]
mod tests {
    use core::ptr;

    use super::*;

    #[test]
    fn test_receive_into_an_empty_array_drops_what_arrived() {
        // SAFETY: no byte is ever reached through a room of none.
        let mut into = unsafe { Destination::new(ptr::null_mut(), 0) };
        into.receive(&[1, 2]);
        assert!(into.bytes().is_empty());
    }

    #[test]
    fn test_receive_leaves_the_bytes_past_what_arrived() {
        let mut room = [9u8; 4];
        // SAFETY: `room` outlives the destination.
        let mut into = unsafe { Destination::new(room.as_mut_ptr(), room.len()) };
        into.receive(&[1, 2]);
        assert_eq!(room, [1, 2, 9, 9]);
    }

    #[test]
    fn test_receive_never_writes_past_the_room() {
        let mut block = [9u8; 4];
        // SAFETY: the first two bytes of `block`, which outlives the destination.
        let mut into = unsafe { Destination::new(block.as_mut_ptr(), 2) };
        into.receive(&[1, 2, 3, 4]);
        assert_eq!(block, [1, 2, 9, 9]);
    }
}
