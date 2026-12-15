//! [`ReadOnlyArgSource`]: where the pointer a read-only parameter receives points.

use crate::ids::ParamId;

/// Where the pointer handed to a [`ParamPassing::ByReadOnlyAddress`] parameter
/// points, stamped on the call by `hir_analyses::read_only_forwarding`.
///
/// The callee reads through the pointer and nothing can write to what it
/// addresses for the length of the call; the two sources differ only in who
/// made that storage.
///
/// [`ParamPassing::ByReadOnlyAddress`]: super::ParamPassing::ByReadOnlyAddress
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyArgSource {
    /// A copy of the argument made for this call alone: the answer of a call
    /// nothing was stamped on.
    #[default]
    FreshCopy,
    /// The storage the enclosing function's own read-only parameter was handed.
    ///
    /// The argument is that parameter read whole: its storage is a copy the
    /// function's caller made for the function's call, the body never writes it,
    /// and the callee only reads, so a second copy would store the same bytes
    /// again.
    CallersIncomingCopy(ParamId),
}
