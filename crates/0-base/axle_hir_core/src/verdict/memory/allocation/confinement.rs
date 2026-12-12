//! Whether a `new T[k]` buffer is reachable only from the frame that made it.

use serde::{Deserialize, Serialize};

/// Whether the buffer a `new T[k]` site allocates is reachable only through
/// the local that holds it, in the frame that allocated it.
///
/// Distinct from [`crate::verdict::memory::AllocEscape`]: that verdict is about an object whose
/// release is owed, this one about a buffer that may be placed **in the frame**.
/// It is a stamp of its own because the allocation tier (`alloc_routing`) and the
/// scope-exit release (`drop_insertion`) must answer from one fact — a buffer
/// the tier put in the frame and a release that frees it, or the reverse, is a
/// wild `free` on a stack address or a leak.
///
/// Written by `axle_sema_passes::hir_passes::escape` alone. Read by sema only —
/// `hir_analyses::alloc_routing` and `drop_insertion` through the one classifier
/// they share, and `len_source` for the lengths of a frame buffer — never by
/// codegen, which reads the tier `alloc_routing` derived from it.
///
/// # Which way "conservative" runs
///
/// [`FrameConfinement::Escapes`] is the default. It protects against placing in
/// the frame a buffer that outlives it (a dangling pointer) and opens nothing but
/// the cost of the heap round trip. The stamp therefore also survives
/// serialisation: a generic body carried in the stdlib metadata keeps the
/// scope-exit release decided against the verdict, and a decoded default would
/// re-route it to the heap while that release was never filed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrameConfinement {
    /// The buffer, or a pointer into it, may outlive the frame — or nothing
    /// proved otherwise.
    #[default]
    Escapes,
    /// The buffer is bound to one local that is never re-bound, and that local is
    /// only ever indexed or measured: nothing outside the frame can reach it.
    Confined,
}

impl FrameConfinement {
    /// `true` when the buffer is proven to die with its frame.
    pub fn is_confined(self) -> bool {
        matches!(self, FrameConfinement::Confined)
    }
}
