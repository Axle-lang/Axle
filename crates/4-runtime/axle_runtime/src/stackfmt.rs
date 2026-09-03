//! Formatting into a fixed stack buffer — the crate's one alternative to
//! `format!`.
//!
//! `format!` reaches `alloc::fmt::format::format_inner`, an **undefined symbol
//! in the object that holds this crate's `extern "C"` entry points**, so the
//! linker follows it into `alloc` and `std` in every program — including one
//! whose `main` is `return 0`. The edge is followed at link time whether or not
//! the call is ever reached at run time, so a `#[cold]` wrapper or a runtime
//! guard buys nothing; only not naming the symbol does. The whole edge list is
//! `.claude/roadmap/perf.md` §6.9.
//!
//! Entry: any `core::fmt` argument list, through `write!`. Exit: a `&str` of at
//! most `N` bytes, cut on a character boundary, plus whether the cut happened.
//! Never fails and never allocates — a caller reaching for this is on a
//! diagnostic, a throw or a thread-naming path, none of which has anywhere to
//! report a formatting failure to.
//!
//! The bound is the caller's decision and belongs in a named constant beside
//! the call, because it is what that caller is willing to put on the stack.

use core::fmt;

/// A `core::fmt::Write` sink over a fixed `N`-byte stack buffer.
///
/// Truncates on overflow and says so through [`Self::truncated`]. `write_str`
/// never returns `Err`: a fallible sink would make the `write!` at the call
/// site fallible for a reason the caller cannot act on.
pub(crate) struct StackStr<const N: usize> {
    buf: [u8; N],
    used: usize,
    truncated: bool,
}

impl<const N: usize> StackStr<N> {
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0; N],
            used: 0,
            truncated: false,
        }
    }

    /// The bytes written so far.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.used]
    }

    /// The bytes written so far, as text.
    ///
    /// Always the whole of them: only complete characters are appended, so the
    /// decode cannot fail. `""` on the impossible branch rather than a panic
    /// (CONV-021/023) — a caller on the throw path has no channel for one.
    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    /// Overwrite the tail with `marker` when anything was dropped, so the loss
    /// reads in the text and not only in [`Self::truncated`].
    ///
    /// Overwriting rather than appending, because a sink that dropped bytes is
    /// by definition full: a marker written *after* the cut would itself be
    /// dropped, and the clipped text would read as complete. A no-op when
    /// nothing was dropped, or when `marker` is empty or cannot fit at all.
    pub(crate) fn mark_truncated(&mut self, marker: &str) {
        // An empty marker has nothing to stamp, and its zero length would put
        // the boundary walk below at `buf[used]` — one past the end on a full
        // buffer.
        if !self.truncated || marker.is_empty() || marker.len() > N {
            return;
        }
        // Back up to a character boundary at or before the marker's start, so
        // the kept prefix stays decodable.
        let mut cut = self.used.saturating_sub(marker.len());
        while cut > 0 && (self.buf[cut] & 0xC0) == 0x80 {
            cut -= 1;
        }
        self.buf[cut..cut + marker.len()].copy_from_slice(marker.as_bytes());
        self.used = cut + marker.len();
    }
}

impl<const N: usize> fmt::Write for StackStr<N> {
    /// Append `s`, or as much of it as fits.
    ///
    /// Once anything has been dropped the buffer accepts nothing further, even
    /// though the boundary backup usually leaves a byte or two free. Writing
    /// into that gap would put the head of a *later* string immediately after
    /// the tail of a clipped one, with nothing in the text saying bytes went
    /// missing between them — a line that reads as well-formed and says
    /// something that was never written. A suffix on a clipped buffer is
    /// [`StackStr::mark_truncated`]'s job, which stamps rather than appends.
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.truncated {
            return Ok(());
        }
        let room = N - self.used;
        let bytes = s.as_bytes();
        if bytes.len() > room {
            // Cut on a character boundary: the buffer is read back as text and
            // handed to `fwrite` as bytes, and a cut mid-sequence decodes as a
            // corrupted line rather than a short one.
            let mut cut = room;
            while cut > 0 && (bytes[cut] & 0xC0) == 0x80 {
                cut -= 1;
            }
            self.buf[self.used..self.used + cut].copy_from_slice(&bytes[..cut]);
            self.used += cut;
            self.truncated = true;
            return Ok(());
        }
        self.buf[self.used..self.used + bytes.len()].copy_from_slice(bytes);
        self.used += bytes.len();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write as _;

    /// A line that fits is written whole, with no truncation marker.
    #[test]
    fn test_stack_str_keeps_a_line_that_fits() {
        let mut line = StackStr::<64>::new();
        write!(line, "axle-alloc-stats: allocs={} bytes={}", 7, 42).expect("infallible");
        assert_eq!(line.as_str(), "axle-alloc-stats: allocs=7 bytes=42");
        line.mark_truncated("!");
        assert_eq!(
            line.as_str(),
            "axle-alloc-stats: allocs=7 bytes=42",
            "a line that fit must not be marked"
        );
    }

    /// Past the bound it truncates and says so, rather than growing — growing
    /// is allocating, which is the whole thing this buffer exists to avoid.
    #[test]
    fn test_stack_str_truncates_past_the_bound_and_reports_it() {
        let mut line = StackStr::<16>::new();
        for _ in 0..16 {
            write!(line, "ab").expect("infallible");
        }
        assert_eq!(line.as_bytes().len(), 16);
        line.mark_truncated("!");
        assert!(
            line.as_str().ends_with('!'),
            "an overrun must be reported in the text"
        );
    }

    /// The cut lands on a character boundary, so the kept prefix is still text.
    #[test]
    fn test_stack_str_truncates_on_a_character_boundary() {
        let mut line = StackStr::<8>::new();
        write!(line, "{}", "a".repeat(6)).expect("infallible");
        write!(line, "€").expect("infallible");
        assert_eq!(
            line.as_str(),
            "aaaaaa",
            "a split sequence must be dropped whole"
        );
    }

    /// The marker replaces the tail of a clipped line, so the text says it was
    /// clipped. Appending would be dropped — the sink is full, which is why it
    /// clipped.
    #[test]
    fn test_stack_str_mark_truncated_overwrites_the_tail_of_a_clipped_line() {
        let mut line = StackStr::<8>::new();
        write!(line, "abcdefghij").expect("infallible");
        line.mark_truncated("…");
        assert_eq!(line.as_str(), "abcde…");
        assert_eq!(
            line.as_bytes().len(),
            8,
            "the marker must fit inside the bound"
        );
    }

    /// Nothing was dropped, so nothing is marked.
    #[test]
    fn test_stack_str_mark_truncated_leaves_a_complete_line_alone() {
        let mut line = StackStr::<16>::new();
        write!(line, "short").expect("infallible");
        line.mark_truncated("…");
        assert_eq!(line.as_str(), "short");
    }

    /// The overwrite lands on a character boundary too, so a marker stamped
    /// over the tail cannot split the character before it.
    #[test]
    fn test_stack_str_mark_truncated_does_not_split_the_character_it_lands_on() {
        let mut line = StackStr::<8>::new();
        write!(line, "a€€xyz").expect("infallible");
        line.mark_truncated("…");
        assert!(
            core::str::from_utf8(line.as_bytes()).is_ok(),
            "the marked line must still be valid UTF-8"
        );
        assert!(line.as_str().ends_with('…'));
    }

    /// Once anything is dropped the buffer takes nothing more. Without that,
    /// the head of a later string lands immediately after the tail of a
    /// clipped one and the result reads as a well-formed line nobody wrote.
    #[test]
    fn test_stack_str_accepts_nothing_after_a_clip() {
        let mut line = StackStr::<8>::new();
        // A three-byte character at the boundary leaves two bytes free.
        write!(line, "aaaaaa€").expect("infallible");
        assert_eq!(line.as_str(), "aaaaaa");
        write!(line, "XY").expect("infallible");
        assert_eq!(
            line.as_str(),
            "aaaaaa",
            "a clipped buffer spliced a later write into the gap"
        );
    }

    /// An empty marker has nothing to stamp. It must also not walk off the
    /// end looking for a character boundary at `used`, which on a full buffer
    /// is one past the last byte.
    #[test]
    fn test_stack_str_mark_truncated_with_an_empty_marker_is_a_no_op() {
        let mut line = StackStr::<4>::new();
        write!(line, "abcdef").expect("infallible");
        line.mark_truncated("");
        assert_eq!(line.as_str(), "abcd");
    }

    /// A sink with no room at all still answers, and answers empty.
    #[test]
    fn test_stack_str_with_no_room_keeps_nothing() {
        let mut line = StackStr::<0>::new();
        write!(line, "anything").expect("infallible");
        assert_eq!(line.as_str(), "");
        // Nothing fits, so not even the marker does.
        line.mark_truncated("!");
        assert_eq!(line.as_str(), "");
    }
}
