//! UTF-8 ↔ UTF-16 for the Windows half of the seam, in fixed buffers: an
//! `OsString` round trip would allocate and would reach `std`'s WTF-8
//! machinery (`.claude/roadmap/perf.md` §6.9).
//!
//! **Both directions refuse what they cannot represent** — non-UTF-8 does not
//! widen, an unpaired surrogate does not narrow — rather than substituting
//! `U+FFFD`, which would turn a reportable failure into an operation that
//! addresses the wrong file.
//!
//! One UTF-8 byte yields at most one UTF-16 unit, so both buffers are sized
//! from the same bound.

use std::char::decode_utf16;

use crate::fs_shims::path::MAX_PATH_BYTES;

/// A NUL-terminated UTF-16 path in a fixed buffer. Lives for one Win32 call:
/// held across the recursive walk it would make the depth bound a stack bound.
pub(super) struct WidePath {
    buf: [u16; MAX_PATH_BYTES + 1],
    len: usize,
}

impl WidePath {
    /// An empty wide path — the buffer the two process-path queries fill.
    pub(super) fn empty() -> WidePath {
        WidePath {
            buf: [0u16; MAX_PATH_BYTES + 1],
            len: 0,
        }
    }

    /// Widen `bytes` (UTF-8, no NUL) plus `suffix` — the walk's search
    /// pattern, already UTF-16 — and NUL-terminate. `None` when `bytes` is not
    /// UTF-8 or the result does not fit.
    pub(super) fn widen(bytes: &[u8], suffix: &[u16]) -> Option<WidePath> {
        let text = core::str::from_utf8(bytes).ok()?;
        let mut wide = WidePath::empty();
        for unit in text.encode_utf16().chain(suffix.iter().copied()) {
            if unit == 0 {
                // An interior NUL would end the path early and address
                // something shorter than what was asked for.
                return None;
            }
            *wide.buf.get_mut(wide.len)? = unit;
            wide.len += 1;
            if wide.len > MAX_PATH_BYTES {
                return None;
            }
        }
        Some(wide)
    }

    /// The NUL-terminated units, as every `…W` entry point takes them.
    pub(super) fn as_ptr(&self) -> *const u16 {
        self.buf.as_ptr()
    }

    /// The buffer a Win32 call fills, and its length in units — the
    /// out-parameter pair `GetCurrentDirectoryW` / `GetModuleFileNameW` take.
    pub(super) fn as_out(&mut self) -> (*mut u16, u32) {
        // Clamped **down**, not up: `cap` is what the call is told it may
        // write. A fallback of `u32::MAX` would license a write past `buf`,
        // turning a bound this buffer cannot express into a stack smash;
        // zero makes the call a sizing query that writes nothing, which
        // `written` already rejects.
        let cap = u32::try_from(self.buf.len()).unwrap_or(0);
        (self.buf.as_mut_ptr(), cap)
    }

    /// The units a Win32 call wrote, given the count it reported. `None` when
    /// the count reaches the buffer — how these calls report "it did not fit",
    /// which is refused rather than cut.
    pub(super) fn written(&self, units: usize) -> Option<&[u16]> {
        if units >= self.buf.len() {
            return None;
        }
        self.buf.get(..units)
    }
}

/// Narrow `units` (no NUL) into `out` as UTF-8, answering the byte length.
/// `None` on an unpaired surrogate or a short buffer.
pub(super) fn narrow(units: &[u16], out: &mut [u8]) -> Option<usize> {
    let mut len = 0usize;
    let mut scratch = [0u8; 4];
    for decoded in decode_utf16(units.iter().copied()) {
        let ch = decoded.ok()?;
        let encoded = ch.encode_utf8(&mut scratch);
        let bytes = encoded.as_bytes();
        out.get_mut(len..len + bytes.len())?.copy_from_slice(bytes);
        len += bytes.len();
    }
    Some(len)
}

/// The units before the first NUL — how a fixed-size Win32 out-array such as
/// `WIN32_FIND_DATAW::cFileName` reports its own length.
pub(super) fn until_nul(buf: &[u16]) -> &[u16] {
    let end = buf.iter().position(|u| *u == 0).unwrap_or(buf.len());
    buf.get(..end).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_widen_then_narrow_roundtrips_non_ascii() {
        let wide = WidePath::widen("C:/dossier/été/fichier.txt".as_bytes(), &[])
            .expect("valid UTF-8 widens");
        let units = wide.written(wide.len).expect("in range");
        let mut out = [0u8; MAX_PATH_BYTES];
        let len = narrow(units, &mut out).expect("valid UTF-16 narrows");
        assert_eq!(&out[..len], "C:/dossier/été/fichier.txt".as_bytes());
    }

    #[test]
    fn test_widen_appends_the_suffix() {
        let wide = WidePath::widen(b"dir", &[b'/' as u16, b'*' as u16]).expect("fits");
        let units = wide.written(wide.len).expect("in range");
        let mut out = [0u8; MAX_PATH_BYTES];
        let len = narrow(units, &mut out).expect("narrows");
        assert_eq!(&out[..len], b"dir/*");
    }

    /// Non-UTF-8 becomes a refusal, not a path with `U+FFFD` in it.
    #[test]
    fn test_widen_of_invalid_utf8_is_refused() {
        assert!(WidePath::widen(&[0x66, 0xFF, 0xFE], &[]).is_none());
        assert!(WidePath::widen(b"has\0nul", &[]).is_none());
    }

    #[test]
    fn test_widen_past_the_bound_is_refused() {
        let long = vec![b'a'; MAX_PATH_BYTES];
        assert!(WidePath::widen(&long, &[]).is_some());
        assert!(WidePath::widen(&long, &[b'*' as u16]).is_none());
    }

    /// An unpaired surrogate is not a character, so the path is not text.
    #[test]
    fn test_narrow_of_an_unpaired_surrogate_is_refused() {
        let mut out = [0u8; 32];
        assert!(narrow(&[0xD800], &mut out).is_none());
        assert!(narrow(&[b'a' as u16, 0xDC00], &mut out).is_none());
    }

    #[test]
    fn test_narrow_into_a_short_buffer_is_refused() {
        let mut out = [0u8; 2];
        assert!(narrow(&[b'a' as u16, b'b' as u16, b'c' as u16], &mut out).is_none());
    }

    #[test]
    fn test_until_nul_stops_at_the_terminator() {
        assert_eq!(until_nul(&[b'a' as u16, 0, b'b' as u16]), &[b'a' as u16]);
        assert_eq!(until_nul(&[b'a' as u16]), &[b'a' as u16]);
        assert!(until_nul(&[0]).is_empty());
    }
}
