//! The two ways a compiled program stops early, spelled so that neither one
//! links Rust's panic printer.
//!
//! # Pipeline role
//!
//! [`abort`] is the stop for an invariant a correct program cannot violate — a
//! reference count that wrapped, a weak count released twice. [`exit`] is the
//! deliberate departure, the one `__axle_exit` hands to every compiled `main`.
//! Both are reached from `extern "C"` entry points and from the memory
//! runtime; neither is ever reached from a Rust `main`, because a program the
//! compiler produces does not have one.
//!
//! # Why not `std::process`
//!
//! `std::process::abort` and `std::process::exit` are defined in `std`'s own
//! codegen unit, and a staticlib fuses its units into a single object. Naming
//! either therefore makes the linker keep that whole unit in **every** program
//! the compiler produces, and from it the panic hook, the DWARF backtrace
//! printer and the symbol demangler. A shipped binary carries no debug
//! information for that printer to read, so the weight buys nothing at all.
//! libc's `abort` and `exit` have the same observable behaviour and no such
//! edge, which is why this module exists rather than the two calls being
//! written where they are needed.
//!
//! This is one edge among the several `std` still reaches through, so removing
//! it moves no byte on its own; it removes the one that a reader would
//! otherwise reintroduce, since the shape looks harmless at the call site.
//! [`crate::diag`] states the same reasoning for the allocation-free
//! diagnostic path, and [`crate::lazy_slot`] for the per-thread caches.
//!
//! # Entry / exit invariants
//!
//! Entry: the caller has already flushed whatever it needed to. Neither call
//! flushes an Axle stream, and [`abort`] flushes nothing whatever. Exit:
//! neither function returns.

/// Terminate immediately, with no diagnostic and no unwinding.
///
/// [`crate::diag::abort_with_diag`] is this same stop with one line of
/// explanation written first; use it wherever a reader would otherwise have no
/// way to tell which invariant failed.
pub(crate) fn abort() -> ! {
    // SAFETY: libc's `abort`, which does not return.
    unsafe { libc::abort() }
}

/// Leave with `code`: the C runtime's exit handlers run and C stdio is flushed,
/// but no Axle destructor does and nothing unwinds.
pub(crate) fn exit(code: i32) -> ! {
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(code) }
}
