//! Shared runtime-diagnostic primitives for `extern "C"` entry points, where a
//! panicking `eprintln!` on a broken stderr would unwind across the C-ABI
//! boundary (undefined behaviour).
//!
//! It is also the crate's **one** writer to stderr: [`eprint_bytes`] is what
//! `axle_stdlib`'s leveled logger reaches for in place of `std::io::stderr()`,
//! for the reason [`eprint_bytes`] itself gives. One `fwrite` site rather than
//! one per caller, so the stream handle and the flush discipline cannot drift
//! between two of them.
//!
//! **Nothing here allocates**, and that is a link-time property rather than a
//! runtime nicety. A diagnostic path that builds a `String` names the
//! allocator, the allocator's module carries a thread-local whose destructor
//! the linker keeps as a root, and that root reaches `std`'s panic hook, its
//! backtrace printer and the symbol demangler — in *every* binary, because the
//! edge is followed at link time whether or not the diagnostic is ever
//! written. Formatting into [`crate::stackfmt::StackStr`] ends the chain at
//! `core::fmt`.
//!
//! The second reason is the one the module was written for: this is the path an
//! unrecoverable failure takes, and a report that itself needs the heap is a
//! report that may not be deliverable when it is most needed.

use core::fmt;
use core::fmt::Write as _;

use crate::halt;
use crate::printf::axle_libc_stderr;
use crate::stackfmt::StackStr;
#[cfg(windows)]
use crate::win32;

/// How much of one diagnostic line is kept.
///
/// A design bound, not a measurement: it is what one line of an `extern "C"`
/// entry point's failure report may occupy on the stack, and the longest such
/// line the runtime writes — the `--alloc-stats` histogram — is well inside it.
/// Overflow truncates rather than growing, because growing means allocating.
const DIAG_LINE_BYTES: usize = 1024;

/// One diagnostic line, on the stack.
type DiagLine = StackStr<DIAG_LINE_BYTES>;

/// Stamped over the tail of a line that did not fit.
const TRUNCATION_MARKER: &str = " …";

/// What every line the runtime writes on its own account starts with — an
/// abort, a fault, a trap, an uncaught exception, a throw it narrates — so it
/// reads apart from whatever the program printed before it. Prepended by
/// [`abort_with_diag`], [`abort_from_fault`] and [`report`], once: a caller
/// passes the sentence alone, and the prefix cannot drift between two
/// spellings of it.
///
/// [`diag_eprint`] adds nothing: its callers are report lines a harness parses
/// under a prefix of their own.
pub(crate) const RUNTIME_LINE_PREFIX: &str = "axle: ";

/// Format `args` into one bounded line.
///
/// `write_str` is infallible, so the only `Err` a formatter can produce here
/// comes from a `Display` impl the runtime does not use; it is dropped rather
/// than reported, because a diagnostic path has nowhere to report to. The
/// marker is stamped, not appended: a line that overran is full, so an appended
/// marker is the first thing dropped and the clipped line would read as
/// complete.
fn compose(args: fmt::Arguments<'_>) -> DiagLine {
    let mut line = DiagLine::new();
    let _ = line.write_fmt(args);
    line.mark_truncated(TRUNCATION_MARKER);
    line
}

/// The line the runtime writes on its own account for `args`: [`RUNTIME_LINE_PREFIX`],
/// then the caller's sentence.
fn prefixed_line(args: fmt::Arguments<'_>) -> DiagLine {
    compose(format_args!("{RUNTIME_LINE_PREFIX}{args}"))
}

/// Write `line` and its terminator to libc's stderr in one write.
///
/// One write because stderr is unbuffered: two are two syscalls and a point where
/// another thread's line lands between them. The terminator takes the spare last
/// byte of a buffer one byte longer than a line, never a byte of the line, for
/// the reason [`compose`] stamps its marker: it must not be what the overrun
/// eats. Without it the next diagnostic — or the shell prompt — continues this
/// line.
fn eprint_line(line: &DiagLine) {
    let bytes = line.as_bytes();
    let mut out = [0u8; DIAG_LINE_BYTES + 1];
    let kept = bytes.len().min(DIAG_LINE_BYTES);
    if let (Some(dst), Some(src)) = (out.get_mut(..kept), bytes.get(..kept)) {
        dst.copy_from_slice(src);
    }
    if let Some(terminator) = out.get_mut(kept) {
        *terminator = b'\n';
    }
    eprint_bytes(out.get(..=kept).unwrap_or(b"\n"));
}

/// Best-effort stderr write that never panics, unwinds or allocates.
pub(crate) fn diag_eprint(args: fmt::Arguments<'_>) {
    eprint_line(&compose(args));
}

/// [`diag_eprint`] of `args` behind [`RUNTIME_LINE_PREFIX`], without stopping: the
/// line a trap or an uncaught exception writes before its own `exit`, or one a
/// throw path narrates. `args` is the sentence alone, with no prefix.
pub(crate) fn report(args: fmt::Arguments<'_>) {
    eprint_line(&prefixed_line(args));
}

/// Write `bytes` to libc's stderr and flush, without allocating and without a
/// failure path.
///
/// libc's stream rather than `std::io::stderr()`: std's is reached through a
/// thread-local with a destructor, which the linker keeps as a root reaching
/// the panic printer — in every binary. The edge is followed at link time
/// whether or not the write is ever reached at run time, so only not naming
/// the symbol removes it.
///
/// The bytes are written **as given**: no bound, no terminator, no formatting.
/// A caller that wants a line appends its own terminator, and a caller that
/// wants a bounded line composes it in [`crate::stackfmt::StackStr`] first — which is
/// what [`diag_eprint`] does. Nothing here truncates, so a logger handing this
/// a long message loses none of it.
pub fn eprint_bytes(bytes: &[u8]) {
    // A short or refused write is not reported: this is the path a failure
    // already on its way to `abort` takes, and there is nowhere left to report
    // to — losing the message, never blocking or faulting on it.
    // SAFETY: `axle_libc_stderr` answers libc's own `stderr`, which that
    // module's own guard holds to be non-null, and `bytes` is live for the
    // call.
    unsafe {
        let handle = axle_libc_stderr();
        libc::fwrite(bytes.as_ptr().cast(), 1, bytes.len(), handle);
        libc::fflush(handle);
    }
}

/// [`diag_eprint`] of `args` behind [`RUNTIME_LINE_PREFIX`], followed by an
/// unconditional abort — the shape for an unrecoverable runtime failure reached
/// off a C-ABI entry point. `args` is the sentence alone, with no prefix.
pub(crate) fn abort_with_diag(args: fmt::Arguments<'_>) -> ! {
    eprint_line(&prefixed_line(args));
    // Through [`crate::halt`] rather than `libc::abort` directly, so the one
    // place that states why this is not `std::process::abort` stays the one
    // place that has to be right.
    halt::abort()
}

/// [`abort_with_diag`] for a caller inside a fault handler: the line is written
/// with the platform's raw write instead of through libc's stream.
///
/// The stream's lock may be held by the very code the fault interrupted — a
/// `printf` that recursed off the end of a task's stack — so writing through it
/// deadlocks instead of stopping. The raw write takes no lock and is
/// async-signal-safe; the buffered bytes it skips are ones an abort discards.
///
/// The line carries [`RUNTIME_LINE_PREFIX`] like every other abort's; composing it
/// stays on the stack, so the fault path still allocates nothing.
pub(crate) fn abort_from_fault(args: fmt::Arguments<'_>) -> ! {
    let line = prefixed_line(args);
    raw_eprint(line.as_bytes());
    raw_eprint(b"\n");
    halt::abort()
}

/// Write `bytes` to the process's error descriptor with no lock and no buffer.
#[cfg(unix)]
fn raw_eprint(bytes: &[u8]) {
    // SAFETY: `write(2)` on the standard error descriptor with a live buffer of
    // `bytes.len()` bytes; a short or failed write is dropped, for the reason
    // `eprint_bytes` gives.
    unsafe {
        libc::write(libc::STDERR_FILENO, bytes.as_ptr().cast(), bytes.len());
    }
}

/// Write `bytes` to the process's error handle with no lock and no buffer.
#[cfg(windows)]
fn raw_eprint(bytes: &[u8]) {
    win32::write_stderr_unbuffered(bytes);
}

#[cfg(test)]
mod tests {
    use core::str;

    use super::*;

    /// What [`diag_eprint`] hands [`eprint_bytes`], without the stream.
    fn composed(args: fmt::Arguments<'_>) -> Vec<u8> {
        let mut out = compose(args).as_bytes().to_vec();
        out.push(b'\n');
        out
    }

    /// An abort line carries the prefix exactly once, ahead of the caller's
    /// sentence — the caller passes none of its own.
    #[test]
    fn test_prefixed_line_prefixes_the_sentence_once() {
        let line = prefixed_line(format_args!("task {} left its stack", 7));
        assert_eq!(
            line.as_str(),
            format!("{RUNTIME_LINE_PREFIX}task 7 left its stack"),
            "the abort prefix is the runtime's to add, once"
        );
    }

    /// The prefix counts against the bound like the sentence does, so an
    /// over-long abort sentence is still clipped and still marked.
    #[test]
    fn test_prefixed_line_keeps_the_bound_and_the_marker() {
        let long = "x".repeat(DIAG_LINE_BYTES * 2);
        let line = prefixed_line(format_args!("{long}"));
        assert!(line.as_str().starts_with(RUNTIME_LINE_PREFIX));
        assert!(line.as_str().ends_with(TRUNCATION_MARKER));
        assert!(line.as_bytes().len() <= DIAG_LINE_BYTES);
    }

    /// A line that fits is written whole, terminated, with no marker.
    #[test]
    fn test_diag_eprint_writes_a_short_line_whole_and_terminated() {
        let out = composed(format_args!("axle-alloc-stats: allocs={} bytes={}", 7, 42));
        assert_eq!(out, b"axle-alloc-stats: allocs=7 bytes=42\n");
    }

    /// The terminator survives an overrun. It is written to the stream rather
    /// than into the bounded buffer, so a line that filled the buffer cannot
    /// be what eats it — without that, an over-long diagnostic runs into
    /// whatever is printed next and reads as one line.
    #[test]
    fn test_diag_eprint_terminates_a_line_that_overran() {
        let long = "x".repeat(DIAG_LINE_BYTES * 2);
        let out = composed(format_args!("{long}"));
        assert_eq!(out.len(), DIAG_LINE_BYTES + 1, "the bound still holds");
        assert_eq!(
            out.last(),
            Some(&b'\n'),
            "an overrun line lost its terminator"
        );
    }

    /// And it says it was clipped, in the text — a reader of the log has no
    /// other channel.
    #[test]
    fn test_diag_eprint_marks_a_line_that_overran() {
        let long = "x".repeat(DIAG_LINE_BYTES * 2);
        let out = composed(format_args!("{long}"));
        let text = str::from_utf8(&out).expect("the marker keeps it decodable");
        assert!(
            text.ends_with(&format!("{TRUNCATION_MARKER}\n")),
            "a clipped line must read as clipped"
        );
    }
}
