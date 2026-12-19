//! Whether the fill of a `T[N](v)` is written into the buffer or dropped.

use serde::{Deserialize, Serialize};

/// Whether the fill value of a `T[N](v)` is written into the fresh buffer, or
/// elided because the program overwrites every slot before reading any.
///
/// Distinct from `DataInit`, which says what the *allocator* hands back: a
/// non-zero fill is written over an unzeroed block, so its `DataInit` is
/// `Unzeroed` while its fill is still [`FillElision::Written`].
///
/// Proven by the `unzeroed_alloc` transform and the calloc elision of
/// `array_idioms`, through the one door `HirStmt::set_declared_array_unwritten`.
/// Read by `alloc_routing`, the release plan, the range tables and codegen,
/// which transcribes it.
///
/// # Which way "conservative" runs
///
/// [`FillElision::Written`] is the default. It protects against exposing
/// uninitialised memory to a program that reads a slot nobody wrote, and costs
/// only the zero-fill the transform could have dropped. The stamp survives
/// serialisation: a generic body in the stdlib metadata keeps the verdict the
/// proof reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FillElision {
    /// The fill is written: the buffer's slots hold the value on return.
    #[default]
    Written,
    /// The program writes every slot before any read: no fill is emitted and the
    /// fill `value` is never lowered. Concluded only for a side-effect-free
    /// zero-byte literal, which is what makes dropping its evaluation safe.
    Elided,
}

impl FillElision {
    /// `true` when no fill is written into the buffer.
    pub fn is_elided(self) -> bool {
        matches!(self, FillElision::Elided)
    }
}
