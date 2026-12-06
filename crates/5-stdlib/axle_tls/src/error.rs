//! Per-thread last-error message.
//!
//! A fixed byte array, not a `String`, and that is not a micro-optimisation:
//! a thread-local whose value has a destructor makes the compiler emit a TLS
//! teardown callback, the PE's TLS directory references it, and the linker
//! keeps it — along with everything it reaches, which is std's panic printer.
//! An array of `u8` has no destructor, so the slot costs nothing.

use std::cell::UnsafeCell;

/// Longer messages are truncated. A TLS failure names a host and a reason;
/// anything past this is a certificate chain nobody reads at a call site.
const ERROR_MAX: usize = 256;

struct LastError {
    bytes: [u8; ERROR_MAX],
    len: usize,
}

thread_local! {
    static LAST_ERROR: UnsafeCell<LastError> = const {
        UnsafeCell::new(LastError {
            bytes: [0; ERROR_MAX],
            len: 0,
        })
    };
}

/// Park `msg` as this thread's last error, truncated on a UTF-8 boundary
/// so the Axle side never decodes a split code point.
pub(crate) fn set_error(msg: &str) {
    let mut end = msg.len().min(ERROR_MAX);
    while end > 0 && !msg.is_char_boundary(end) {
        end -= 1;
    }
    let src = &msg.as_bytes()[..end];
    // `try_with`: a call made while the thread's slots are being torn down
    // records nothing instead of panicking across the `extern "C"` boundary.
    let _ = LAST_ERROR.try_with(|cell| {
        // SAFETY: the cell is thread-local and no reference to it escapes
        // this closure, so this is the only live borrow.
        let slot = unsafe { &mut *cell.get() };
        slot.bytes[..end].copy_from_slice(src);
        slot.len = end;
    });
}

/// Forget the previous error. Called on entry to every fallible shim so a
/// stale message can never be read as this call's reason.
pub(crate) fn clear_error() {
    let _ = LAST_ERROR.try_with(|cell| {
        // SAFETY: as in `set_error`.
        let slot = unsafe { &mut *cell.get() };
        slot.len = 0;
    });
}

/// Copy the parked message into `out`, answering how many bytes were
/// written.
pub fn last_error_into(out: &mut [u8]) -> usize {
    LAST_ERROR
        .try_with(|cell| {
            // SAFETY: as in `set_error`.
            let slot = unsafe { &*cell.get() };
            let n = slot.len.min(out.len());
            out[..n].copy_from_slice(&slot.bytes[..n]);
            n
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::str;

    use super::*;

    #[test]
    fn test_set_error_round_trips_through_the_reader() {
        set_error("tls connect: handshake refused");
        let mut buf = [0u8; 64];
        let n = last_error_into(&mut buf);
        assert_eq!(&buf[..n], b"tls connect: handshake refused");
    }

    #[test]
    fn test_clear_error_leaves_nothing_to_read() {
        set_error("stale");
        clear_error();
        let mut buf = [0u8; 8];
        assert_eq!(last_error_into(&mut buf), 0);
    }

    #[test]
    fn test_a_message_longer_than_the_slot_is_truncated() {
        let long = "x".repeat(ERROR_MAX * 2);
        set_error(&long);
        let mut buf = [0u8; ERROR_MAX * 2];
        assert_eq!(last_error_into(&mut buf), ERROR_MAX);
    }

    #[test]
    fn test_truncation_lands_on_a_char_boundary() {
        // Each `é` is two bytes, so a cut at ERROR_MAX would split the
        // last one if the boundary were not walked back.
        let long = "é".repeat(ERROR_MAX);
        set_error(&long);
        let mut buf = [0u8; ERROR_MAX];
        let n = last_error_into(&mut buf);
        assert!(str::from_utf8(&buf[..n]).is_ok());
    }

    #[test]
    fn test_a_reader_smaller_than_the_message_takes_what_fits() {
        set_error("abcdef");
        let mut buf = [0u8; 3];
        assert_eq!(last_error_into(&mut buf), 3);
        assert_eq!(&buf, b"abc");
    }
}
