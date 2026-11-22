//! The caller-side verdict an `own` array parameter's teardown waits on.
//!
//! Entry: the program-wide call graph, solved once by drop insertion's prelude.
//! Exit: one [`CallerElements`] per function, read by its teardown and by
//! nothing that writes it; an unsolved function stays `Unproven`.

/// Whether every caller hands an `own` array parameter a buffer whose element
/// objects nothing else reaches — the evidence the callee's teardown needs
/// before it walks the slots and releases them.
///
/// The body cannot answer it: a caller may still hold a second name for an
/// object in a slot. The verdict is solved over every call site
/// (`axle_sema_kernel::ownership::handover`) by drop insertion's program
/// prelude, which is its one writer.
///
/// The default is [`Unproven`](CallerElements::Unproven): the slots are freed
/// with the buffer left unwalked, a leak and never a second release.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CallerElements {
    /// Some caller, or a site this program cannot see, is not proven.
    #[default]
    Unproven,
    /// Every caller gives up a buffer whose element objects it alone held.
    SolelyOwned,
}
