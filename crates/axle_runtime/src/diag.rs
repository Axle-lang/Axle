//! Shared runtime-diagnostic primitives for `extern "C"` entry points, where a
//! panicking `eprintln!` on a broken stderr would unwind across the C-ABI
//! boundary (UB, CONV-023).
use std::fmt;
use std::io::Write;

/// Best-effort stderr write that never panics/unwinds.
pub(crate) fn diag_eprint(args: fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{}", args);
}

/// [`diag_eprint`] followed by an unconditional abort — the shape for an
/// unrecoverable runtime failure reached off a C-ABI entry point.
pub(crate) fn abort_with_diag(args: fmt::Arguments<'_>) -> ! {
    diag_eprint(args);
    std::process::abort();
}
