//! What is settled about one call site: whether control comes back, whether the
//! call is the tail of its function, whether it may move a buffer its caller
//! holds, and a buffer's constant element count.
//!
//! Each type is total and documents the default an unstamped call reads as.

use std::num::NonZeroU32;

use crate::verdict::HirLenSource;

/// Whether sema proved this call is the syntactic tail of its function.
///
/// Stamped by `axle_sema_passes::hir_analyses::call_effects` from the
/// `tail_call` analysis's site set; codegen reads it to stamp the LLVM
/// `tail` qualifier (a hint, not `musttail`). Default `No` is the
/// conservative value before the analysis runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TailPosition {
    /// Not a recognised tail call — emit an ordinary call.
    #[default]
    No,
    /// `return f(args)` with by-value-scalar args — `tail`-qualifiable.
    Tail,
}

/// Whether a call may move a buffer its caller holds — free it, reallocate
/// it, or store another buffer's address where the caller keeps one.
///
/// Default [`CallerBuffers::MayMove`]: an unstamped call is read as one that
/// can, which costs a reload of each buffer pointer and never reads a stale
/// one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CallerBuffers {
    /// The call may move any buffer whose address reached it.
    #[default]
    MayMove,
    /// The call stores at most scalars into fields and elements, and frees and
    /// reallocates nothing: every buffer its caller holds stays where it was.
    Stay,
}

/// Whether control comes back from a call.
///
/// Stamped when the call is lowered, from the callee's catalogue row
/// (`HirFunction::never_returns`), because the flow facts that read it
/// run while the rest of the body is still being lowered.
///
/// The query layer (`HirStmt::terminates`,
/// `HirExpr::diverges`) reads it so that every consumer of "does this
/// path continue" answers the same way for a call that aborts the process.
///
/// Default [`CallReturn::Returns`] is the conservative value for narrowing and
/// definite assignment: the path is assumed to continue. A callee that is not a
/// catalogued runtime symbol — including a user wrapper around one — is always
/// `Returns`, since its body is not known when the caller is lowered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CallReturn {
    /// Control reaches the statement after the call.
    #[default]
    Returns,
    /// The callee ends the process (`exit`, `panicMsg`, the panic helpers): no
    /// statement after the call on this path runs.
    NeverReturns,
}

/// A buffer's constant element count, held in four bytes.
///
/// A lane access needs only "this many elements" or "unknown". A count of zero,
/// or one that does not fit in 32 bits, reads as unknown: the direction that
/// keeps the flat address and its guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BufferElementCount {
    count: Option<NonZeroU32>,
}

impl BufferElementCount {
    /// The compact form of `source`; anything but a representable constant is
    /// unknown.
    pub fn of(source: HirLenSource) -> Self {
        let count = match source {
            HirLenSource::Const(n) => u32::try_from(n).ok().and_then(NonZeroU32::new),
            HirLenSource::Unknown | HirLenSource::Header => None,
        };
        BufferElementCount { count }
    }

    /// The count as the length source an element access reads.
    pub fn len_source(self) -> HirLenSource {
        match self.count {
            Some(n) => HirLenSource::Const(u64::from(n.get())),
            None => HirLenSource::Unknown,
        }
    }
}
