//! Whether the copy a `realloc` replaces was proven inside both buffers, or
//! guarded.

/// Whether the copy a `realloc` replaces was proven inside both buffers, or
/// guarded.
///
/// A guarded copy aborts at the first index past either buffer; `realloc`
/// aborts on nothing. So a `Checked` copy keeps its guard: before the
/// `realloc`, a count past either length aborts exactly where the loop would
/// have, and a count within both copies exactly what the loop copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyBounds {
    /// Every access was proven in bounds (or waived by its author).
    Proven,
    /// An access carried a guard, which the `realloc` carries in its stead.
    Checked,
}
