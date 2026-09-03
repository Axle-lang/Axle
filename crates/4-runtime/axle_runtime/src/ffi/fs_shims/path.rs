//! The C-ABI path buffer every entry point converts into on the way in.
//!
//! Entry: a NUL-terminated `i8*` of UTF-8 bytes. Exit: a [`CPath`] — fixed,
//! NUL-terminated, extended and cut back in place, so the recursive remove
//! walks a tree with one buffer instead of one per level.
//!
//! **Anything past [`MAX_PATH_BYTES`] is refused, never truncated**: a cut
//! path names a different file, and the operations here include removal.

use std::os::raw::c_char;

use super::sys::{is_separator, SEPARATOR};

/// Longest path this module hands to the platform, NUL excluded. Matches the
/// out-buffer the Axle side's `Path` passes, so a path this module can
/// express is one that side can receive.
pub(super) const MAX_PATH_BYTES: usize = 4096;

/// A NUL-terminated path in a fixed buffer.
///
/// Invariant: `len <= MAX_PATH_BYTES`, `buf[len] == 0`, no interior NUL.
pub(super) struct CPath {
    buf: [u8; MAX_PATH_BYTES + 1],
    len: usize,
}

impl CPath {
    /// An empty path — what the platform-filled queries start from.
    pub(super) fn empty() -> Self {
        Self {
            buf: [0u8; MAX_PATH_BYTES + 1],
            len: 0,
        }
    }

    /// Read the NUL-terminated path at `ptr`. `None` for null, and for a
    /// path past the bound.
    ///
    /// # Safety
    ///
    /// `ptr` is null or points at a NUL-terminated byte string live for the
    /// call — what the Axle side's `string` marshalling guarantees here.
    pub(super) unsafe fn from_c(ptr: *const c_char) -> Option<Self> {
        if ptr.is_null() {
            return None;
        }
        let mut path = Self::empty();
        loop {
            if path.len > MAX_PATH_BYTES {
                return None;
            }
            // SAFETY: `ptr` is NUL-terminated per the caller, and the loop
            // stops at the terminator or at the bound above.
            let byte = unsafe { *ptr.add(path.len) } as u8;
            if byte == 0 {
                return Some(path);
            }
            *path.buf.get_mut(path.len)? = byte;
            path.len += 1;
        }
    }

    /// The path's bytes, terminator excluded.
    pub(super) fn as_bytes(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }

    /// The path's bytes with the NUL, as the byte-oriented calls take it.
    #[cfg(unix)]
    pub(super) fn as_c_bytes(&self) -> &[u8] {
        self.buf.get(..=self.len).unwrap_or(&[0])
    }

    /// The path's byte length — the mark a walk restores with
    /// [`CPath::truncate`] after descending.
    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// The first `prefix` bytes as their own path, or `None` past the end.
    /// The ancestor walk hands each one to the platform; this path is
    /// untouched.
    pub(super) fn prefix(&self, prefix: usize) -> Option<CPath> {
        if prefix > self.len {
            return None;
        }
        let mut out = Self::empty();
        out.buf
            .get_mut(..prefix)?
            .copy_from_slice(self.buf.get(..prefix)?);
        out.len = prefix;
        Some(out)
    }

    /// Append `name` as a child component, separated by [`SEPARATOR`].
    ///
    /// `false`, path unchanged, when the result would pass
    /// [`MAX_PATH_BYTES`], or when `name` is empty or carries a NUL or a
    /// separator — a listed entry naming a separator addresses outside the
    /// directory that listed it, so it is neither descended into nor removed.
    pub(super) fn push(&mut self, name: &[u8]) -> bool {
        if name.is_empty() || name.iter().any(|b| *b == 0 || is_separator(*b)) {
            return false;
        }
        // Whatever the seam *reads* as a separator, not only the one it
        // writes: a path already ending in one must not get a second. The two
        // predicates disagreeing is how `dir\` + `child` becomes `dir\/child`
        // — harmless where the platform normalises, and not everywhere it
        // does.
        let needs_separator = self
            .as_bytes()
            .last()
            .is_none_or(|last| !is_separator(*last))
            && self.len != 0;
        let extra = name.len() + usize::from(needs_separator);
        if self.len + extra > MAX_PATH_BYTES {
            return false;
        }
        // Both writes are secured before either lands. A refusal taken between
        // them would leave `len` bumped past a byte that was never written and
        // past the terminator that was never re-placed — and `as_c_bytes`
        // hands that buffer straight to a syscall.
        let Some(room) = self.buf.get_mut(self.len..self.len + extra) else {
            return false;
        };
        let (separator, tail) = room.split_at_mut(usize::from(needs_separator));
        if let Some(slot) = separator.first_mut() {
            *slot = SEPARATOR;
        }
        tail.copy_from_slice(name);
        self.len += extra;
        // One byte longer than the bound, so the terminator always fits.
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = 0;
        }
        true
    }

    /// Cut back to `len` bytes and re-terminate — the pop pairing with
    /// [`CPath::push`]. A `len` at or past the end is ignored; the bytes
    /// beyond are not part of any path.
    pub(super) fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        self.len = len;
        if let Some(slot) = self.buf.get_mut(len) {
            *slot = 0;
        }
    }

    /// Fill this path from `bytes`, replacing what it held. `false`, path
    /// emptied, when `bytes` does not fit or carries a NUL — the platform is
    /// the source here, so an embedded NUL means the answer was not a path.
    pub(super) fn set(&mut self, bytes: &[u8]) -> bool {
        self.len = 0;
        self.buf = [0u8; MAX_PATH_BYTES + 1];
        if bytes.len() > MAX_PATH_BYTES || bytes.contains(&0) {
            return false;
        }
        let Some(room) = self.buf.get_mut(..bytes.len()) else {
            return false;
        };
        room.copy_from_slice(bytes);
        self.len = bytes.len();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Vec<c_char> {
        s.bytes().map(|b| b as c_char).chain([0]).collect()
    }

    #[test]
    fn test_from_c_of_an_ordinary_path_roundtrips() {
        let raw = c("some/dir/file.txt");
        // SAFETY: `raw` is a live NUL-terminated buffer for the call.
        let path = unsafe { CPath::from_c(raw.as_ptr()) }.expect("an ordinary path fits");
        assert_eq!(path.as_bytes(), b"some/dir/file.txt");
        assert_eq!(path.len(), 17);
    }

    #[test]
    fn test_from_c_of_null_reports_absent() {
        // SAFETY: a null pointer is the documented input for this branch.
        assert!(unsafe { CPath::from_c(std::ptr::null()) }.is_none());
    }

    /// Refused, never cut: a truncated path names a different file.
    #[test]
    fn test_from_c_of_an_overlong_path_refuses_rather_than_truncates() {
        let raw = c(&"a".repeat(MAX_PATH_BYTES + 1));
        // SAFETY: `raw` is a live NUL-terminated buffer for the call.
        assert!(unsafe { CPath::from_c(raw.as_ptr()) }.is_none());
        let at_bound = c(&"a".repeat(MAX_PATH_BYTES));
        // SAFETY: as above.
        assert!(unsafe { CPath::from_c(at_bound.as_ptr()) }.is_some());
    }

    #[test]
    fn test_push_then_truncate_restores_the_parent() {
        let raw = c("root");
        // SAFETY: `raw` is a live NUL-terminated buffer for the call.
        let mut path = unsafe { CPath::from_c(raw.as_ptr()) }.expect("fits");
        let mark = path.len();
        assert!(path.push(b"child"));
        assert_eq!(path.as_bytes(), b"root/child");
        path.truncate(mark);
        assert_eq!(path.as_bytes(), b"root");
    }

    /// An entry carrying a separator addresses outside the directory that
    /// listed it, so it is not a child.
    #[test]
    fn test_push_of_a_name_carrying_a_separator_is_refused() {
        let mut path = CPath::empty();
        assert!(path.set(b"root"));
        assert!(!path.push(b"../escape"));
        assert!(!path.push(b"a/b"));
        assert!(!path.push(b""));
        assert_eq!(path.as_bytes(), b"root");
    }

    #[test]
    fn test_push_past_the_bound_is_refused() {
        let mut path = CPath::empty();
        assert!(path.set(&vec![b'a'; MAX_PATH_BYTES - 2]));
        assert!(!path.push(b"bb"), "one for the separator, two for the name");
        assert!(path.push(b"b"));
    }

    #[test]
    fn test_set_of_bytes_no_path_could_hold_is_refused() {
        let mut path = CPath::empty();
        assert!(!path.set(b"with\0nul"));
        assert_eq!(path.as_bytes(), b"", "a refused fill leaves nothing behind");
        assert!(!path.set(&vec![b'a'; MAX_PATH_BYTES + 1]));
    }

    #[test]
    fn test_prefix_takes_an_ancestor_and_leaves_the_path_intact() {
        let mut path = CPath::empty();
        assert!(path.set(b"a/b/c"));
        let ancestor = path.prefix(3).expect("in range");
        assert_eq!(ancestor.as_bytes(), b"a/b");
        assert_eq!(path.as_bytes(), b"a/b/c");
        assert!(path.prefix(99).is_none());
    }

    /// Whatever the seam writes as a separator it must also read back as
    /// one. `push` decides whether a path already ends in a separator with
    /// the reading predicate and writes with the constant; a seam where the
    /// two disagreed would double every separator it appended.
    #[test]
    fn test_the_written_separator_reads_back_as_one() {
        assert!(is_separator(SEPARATOR));
        assert!(!is_separator(b'x'));
    }

    /// A path already ending in a separator gets no second one — for **every**
    /// byte this seam reads as a separator, not only the one it writes.
    ///
    /// Over the whole byte range rather than a literal, because the spelling
    /// that breaks is per-platform: deciding with `== SEPARATOR` where the
    /// rest of the module asks `is_separator` turns `dir\` + `child` into
    /// `dir\/child`, which the ordinary Win32 namespace collapses and the
    /// verbatim one does not.
    #[test]
    fn test_push_onto_a_separated_path_adds_no_second_separator() {
        let mut path = CPath::empty();
        assert!(path.set(b"dir"));
        assert!(path.push(b"child"));
        assert_eq!(path.as_bytes(), b"dir/child");

        for byte in 0..=u8::MAX {
            if !is_separator(byte) {
                continue;
            }
            let mut trailing = CPath::empty();
            assert!(trailing.set(&[b'd', b'i', b'r', byte]));
            assert!(trailing.push(b"child"));
            assert_eq!(
                trailing.as_bytes().len(),
                b"dir".len() + 1 + b"child".len(),
                "pushing onto a path ending in {byte:#04x} doubled the separator"
            );
        }
    }
}
