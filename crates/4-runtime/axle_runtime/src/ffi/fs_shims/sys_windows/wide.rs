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
//!
//! # Why a path leaves here in the verbatim form
//!
//! The `…W` entry points read a path two ways. In their ordinary form they
//! parse it — `/` becomes `\`, `.` and `..` collapse, a relative path is
//! resolved — and refuse anything past [`LEGACY_PATH_UNITS`]. Prefixed with
//! `\\?\` they parse nothing and the bound is the filesystem's, which is what
//! lets a path deeper than `MAX_PATH` be addressed at all.
//!
//! The two are not interchangeable: because the verbatim form parses nothing,
//! it is only correct on a path that is already absolute and already spelled
//! with `\`. So the conversion is `GetFullPathNameW` — which is what performs
//! that parsing — followed by the prefix, and it happens on the way out of
//! this module rather than at a call site, which is why [`WidePath::widen`] is
//! private: reaching the ordinary form from `super` is how the bound would
//! come back.
//!
//! A path short enough for the ordinary form is left alone. Not for speed: the
//! conversion resolves against the *process* working directory, and leaving
//! the common path untouched keeps that resolution where the OS already
//! performs it.

use core::str;
use std::char::decode_utf16;
use std::ptr;

use super::ffi::{self, LEGACY_DIR_UNITS};
use crate::fs_shims::path::MAX_PATH_BYTES;
use crate::fs_shims::PathRefusal;

/// Units this module may add to a path of [`MAX_PATH_BYTES`]: the eight of
/// `\\?\UNC\`, the longest prefix the verbatim form prepends, and the two of
/// the walk's `\*` pattern. A path's own bound is unchanged — this is
/// headroom for what the module writes around it.
const HEADROOM_UNITS: usize = 8 + 2;

/// `\\?\`, which turns off path parsing for a drive path.
const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
/// `\\?\UNC\`, the same for a path whose authority is a server and a share:
/// the leading `\\` of `\\server\share` is what the `UNC\` stands in for.
const VERBATIM_UNC: [u16; 8] = [
    b'\\' as u16,
    b'\\' as u16,
    b'?' as u16,
    b'\\' as u16,
    b'U' as u16,
    b'N' as u16,
    b'C' as u16,
    b'\\' as u16,
];

/// A NUL-terminated UTF-16 path in a fixed buffer. Lives for one Win32 call:
/// held across the recursive walk it would make the depth bound a stack bound.
pub(super) struct WidePath {
    buf: [u16; MAX_PATH_BYTES + HEADROOM_UNITS + 1],
    len: usize,
}

impl WidePath {
    /// An empty wide path — the buffer the two process-path queries fill.
    pub(super) fn empty() -> WidePath {
        WidePath {
            buf: [0u16; MAX_PATH_BYTES + HEADROOM_UNITS + 1],
            len: 0,
        }
    }

    /// The form every `…W` call in this module is handed: `bytes` widened,
    /// turned verbatim when it is too long for the ordinary form, and
    /// `suffix` — already UTF-16 — appended after that conversion.
    ///
    /// The suffix goes on last because it is not part of the path being
    /// resolved: `\*` is a pattern `FindFirstFileW` reads, and handing it to
    /// `GetFullPathNameW` would ask that call to resolve a name no directory
    /// has.
    ///
    /// `None` when `bytes` is not UTF-8, carries a NUL, does not fit, or when
    /// the conversion the OS performs does not fit — refused rather than cut,
    /// since a cut path addresses a different file.
    pub(super) fn for_win32(bytes: &[u8], suffix: &[u16]) -> Option<WidePath> {
        let plain = WidePath::widen(bytes)?;
        // The threshold is a directory's, which is the strictest of the verbs
        // reached from here; see `ffi::LEGACY_DIR_UNITS`.
        let mut out = if plain.len < LEGACY_DIR_UNITS {
            plain
        } else {
            plain.verbatim()?
        };
        out.push(suffix)?;
        Some(out)
    }

    /// Widen `bytes` (UTF-8, no NUL) into the ordinary form, bounded by
    /// [`MAX_PATH_BYTES`] — the path's own bound, before any prefix.
    ///
    /// Private on purpose: the ordinary form is the one that caps a path at
    /// [`LEGACY_PATH_UNITS`], so [`Self::for_win32`] is the only way out of
    /// this module.
    ///
    /// [`LEGACY_PATH_UNITS`]: super::ffi::LEGACY_PATH_UNITS
    fn widen(bytes: &[u8]) -> Option<WidePath> {
        let text = str::from_utf8(bytes).ok()?;
        let mut wide = WidePath::empty();
        for unit in text.encode_utf16() {
            if wide.len >= MAX_PATH_BYTES {
                return None;
            }
            wide.write(unit)?;
        }
        Some(wide)
    }

    /// This path resolved and prefixed, so no `…W` call parses it.
    ///
    /// `GetFullPathNameW` does the parsing the prefix then turns off: it makes
    /// the path absolute and rewrites `/` as `\`. Doing only one of the two
    /// would address the wrong file — a verbatim path with a `/` in it names a
    /// component whose name contains a slash, which no filesystem has.
    ///
    /// A path already in a `\\?\` or `\\.\` form is handed back as it stands:
    /// the first is already verbatim, and the second names a device rather
    /// than a file, which no prefix applies to.
    fn verbatim(&self) -> Option<WidePath> {
        let mut full = WidePath::empty();
        let (buf, cap) = full.as_out();
        // SAFETY: `self` is NUL-terminated; `buf` is a live array of `cap`
        // units, which is what the call is told it may write, and the two
        // buffers do not overlap. A null `file_part` is the documented way to
        // say the component offset is not wanted.
        let units =
            unsafe { ffi::GetFullPathNameW(self.as_ptr(), cap, buf, ptr::null_mut()) } as usize;
        // Zero is the failure report; a count at or past the buffer is the
        // "it did not fit" report, which this returns as the required size.
        full.len = full.written(units)?.len();
        let sep = VERBATIM[0];
        let head = full.leading();
        // `\\?\…` and `\\.\…` are already in a form that is not parsed, so
        // they are handed back as they stand rather than prefixed twice.
        if head[0] == sep && head[1] == sep && head[3] == sep {
            let marker = head[2];
            if marker == VERBATIM[2] || marker == b'.' as u16 {
                return Some(full);
            }
        }
        // A server-and-share authority takes `UNC\`, which stands in for the
        // leading `\\` — so those two units are dropped rather than kept.
        let is_unc = head[0] == sep && head[1] == sep;
        let prefix: &[u16] = if is_unc {
            VERBATIM_UNC.as_slice()
        } else {
            VERBATIM.as_slice()
        };
        let skip = usize::from(is_unc) * 2;
        let mut out = WidePath::empty();
        out.push(prefix)?;
        out.push(full.written(full.len)?.get(skip..)?)?;
        Some(out)
    }

    /// Append `units`, refusing an interior NUL and an overflow of the buffer
    /// — which is a path plus [`HEADROOM_UNITS`], not a path.
    fn push(&mut self, units: &[u16]) -> Option<()> {
        for unit in units {
            self.write(*unit)?;
        }
        Some(())
    }

    /// One unit, with the two refusals every write shares.
    fn write(&mut self, unit: u16) -> Option<()> {
        if unit == 0 {
            // An interior NUL would end the path early and address
            // something shorter than what was asked for.
            return None;
        }
        if self.len >= MAX_PATH_BYTES + HEADROOM_UNITS {
            return None;
        }
        *self.buf.get_mut(self.len)? = unit;
        self.len += 1;
        Some(())
    }

    /// The first four units, zero-padded — the window every prefix test reads.
    fn leading(&self) -> [u16; 4] {
        let mut head = [0u16; 4];
        for (slot, unit) in head.iter_mut().zip(self.buf.iter()) {
            *slot = *unit;
        }
        head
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
///
/// The two failures are told apart, because they are not the same problem and
/// a caller reporting them as one would name the wrong cause: an unpaired
/// surrogate is content NTFS permits and no larger buffer fixes, while a short
/// `out` is a bound — and UTF-8 can be longer than the UTF-16 it came from, so
/// a path that fitted as units need not fit as bytes.
pub(super) fn narrow(units: &[u16], out: &mut [u8]) -> Result<usize, PathRefusal> {
    let mut len = 0usize;
    let mut scratch = [0u8; 4];
    for decoded in decode_utf16(units.iter().copied()) {
        let ch = decoded.map_err(|_| PathRefusal::NotUtf8)?;
        let encoded = ch.encode_utf8(&mut scratch);
        let bytes = encoded.as_bytes();
        out.get_mut(len..len + bytes.len())
            .ok_or(PathRefusal::TooLong)?
            .copy_from_slice(bytes);
        len += bytes.len();
    }
    Ok(len)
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

    /// The UTF-8 a wide path renders back to — every assertion below reads the
    /// path the way a Win32 call would, through its own NUL terminator.
    fn text(wide: &WidePath) -> String {
        let units = until_nul(&wide.buf);
        let mut out = [0u8; MAX_PATH_BYTES + HEADROOM_UNITS];
        let len = narrow(units, &mut out).expect("valid UTF-16 narrows");
        String::from_utf8(out[..len].to_vec()).expect("narrowing answers UTF-8")
    }

    #[test]
    fn test_for_win32_roundtrips_non_ascii() {
        let wide = WidePath::for_win32("C:/dossier/été/fichier.txt".as_bytes(), &[])
            .expect("valid UTF-8 widens");
        assert_eq!(text(&wide), "C:/dossier/été/fichier.txt");
    }

    #[test]
    fn test_for_win32_appends_the_suffix() {
        let wide = WidePath::for_win32(b"dir", &[b'\\' as u16, b'*' as u16]).expect("fits");
        assert_eq!(text(&wide), "dir\\*");
    }

    /// Non-UTF-8 becomes a refusal, not a path with `U+FFFD` in it.
    #[test]
    fn test_for_win32_of_invalid_utf8_is_refused() {
        assert!(WidePath::for_win32(&[0x66, 0xFF, 0xFE], &[]).is_none());
        assert!(WidePath::for_win32(b"has\0nul", &[]).is_none());
    }

    /// A path's own bound is unchanged by the headroom the prefix uses.
    #[test]
    fn test_for_win32_past_the_path_bound_is_refused() {
        let over = vec![b'a'; MAX_PATH_BYTES + 1];
        assert!(WidePath::for_win32(&over, &[]).is_none());
    }

    /// A path short enough for the ordinary form is handed over untouched —
    /// still relative, still spelled with the separator the caller wrote.
    #[test]
    fn test_for_win32_leaves_a_short_path_unresolved() {
        let wide = WidePath::for_win32(b"a/b", &[]).expect("fits");
        assert_eq!(text(&wide), "a/b");
    }

    /// Past the threshold the path comes back absolute, backslashed and
    /// prefixed — the three properties together, since a verbatim path
    /// carrying a `/` names a component no filesystem has.
    #[test]
    fn test_for_win32_past_the_threshold_is_verbatim_and_backslashed() {
        let deep = format!("C:/{}", vec!["dossier"; 40].join("/"));
        assert!(deep.len() >= LEGACY_DIR_UNITS, "the case needs a long path");
        let wide = WidePath::for_win32(deep.as_bytes(), &[]).expect("a long path still widens");
        let rendered = text(&wide);
        assert!(
            rendered.starts_with("\\\\?\\C:\\"),
            "a long path is handed over verbatim: {rendered}"
        );
        assert!(
            !rendered.contains('/'),
            "a verbatim path is spelled with backslashes: {rendered}"
        );
    }

    /// The prefix is not applied twice, and the suffix still lands after it.
    #[test]
    fn test_for_win32_of_an_already_verbatim_path_keeps_one_prefix() {
        let deep = format!("\\\\?\\C:\\{}", vec!["dossier"; 40].join("\\"));
        let wide = WidePath::for_win32(deep.as_bytes(), &[b'\\' as u16, b'*' as u16])
            .expect("a verbatim path widens");
        let rendered = text(&wide);
        assert!(rendered.starts_with("\\\\?\\C:\\"), "{rendered}");
        assert!(!rendered.contains("\\\\?\\\\\\?\\"), "{rendered}");
        assert!(rendered.ends_with("\\*"), "{rendered}");
    }

    /// A server-and-share authority takes the `UNC\` form: the leading `\\`
    /// is what the prefix stands in for, so it is not kept as well.
    #[test]
    fn test_for_win32_of_a_unc_path_takes_the_unc_prefix() {
        let deep = format!("\\\\server\\share\\{}", vec!["dossier"; 40].join("\\"));
        let wide = WidePath::for_win32(deep.as_bytes(), &[]).expect("a UNC path widens");
        let rendered = text(&wide);
        assert!(
            rendered.starts_with("\\\\?\\UNC\\server\\share\\"),
            "{rendered}"
        );
    }

    /// An unpaired surrogate is not a character, so the path is not text.
    ///
    /// The refusal is named, not merely observed: [`narrow`] separates the two
    /// failures precisely because no larger buffer fixes this one, and a test
    /// that accepted any `Err` would keep passing if the two were merged.
    #[test]
    fn test_narrow_of_an_unpaired_surrogate_is_refused_as_not_utf8() {
        let mut out = [0u8; 32];
        assert_eq!(narrow(&[0xD800], &mut out), Err(PathRefusal::NotUtf8));
        assert_eq!(
            narrow(&[b'a' as u16, 0xDC00], &mut out),
            Err(PathRefusal::NotUtf8)
        );
    }

    /// A buffer the caller sized too small is the other failure — a bound, and
    /// the caller's to fix.
    #[test]
    fn test_narrow_into_a_short_buffer_is_refused_as_too_long() {
        let mut out = [0u8; 2];
        assert_eq!(
            narrow(&[b'a' as u16, b'b' as u16, b'c' as u16], &mut out),
            Err(PathRefusal::TooLong)
        );
    }

    #[test]
    fn test_until_nul_stops_at_the_terminator() {
        assert_eq!(until_nul(&[b'a' as u16, 0, b'b' as u16]), &[b'a' as u16]);
        assert_eq!(until_nul(&[b'a' as u16]), &[b'a' as u16]);
        assert!(until_nul(&[0]).is_empty());
    }
}
