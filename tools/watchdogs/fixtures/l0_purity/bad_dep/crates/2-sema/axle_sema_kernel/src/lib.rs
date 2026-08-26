//! Pure mechanism in its sources — and a manifest that says otherwise.

/// Widen an opaque node id's bound.
pub fn widen(node: u32) -> u32 {
    node + 1
}
