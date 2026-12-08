//! What the construct around a declaration has already written on its behalf.
//!
//! Entry: built by a lowerer that prints part of a declaration itself (an
//! `extern … from` block). Exit: read by the declaration dispatcher and the
//! function head, which then skip what was already printed.

/// Whether a declaration still writes its own `extern "<abi>"` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkerPolicy {
    /// The declaration spells its marker, as a free `extern "C" fn` does.
    Written,
    /// The enclosing `extern … from` block spelled it for every member.
    Omitted,
}

/// What the construct around a declaration has already written on its behalf.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Enclosure {
    /// How many of the declaration's leading annotations the enclosing construct
    /// printed — an `extern … from` block's members carry the block's
    /// annotations, and repeating them on each member would move them.
    pub annotations_printed: usize,
    /// Whether the declaration still writes its `extern "<abi>"` marker.
    pub marker: MarkerPolicy,
}

impl Enclosure {
    /// A declaration nothing encloses: it writes everything itself.
    pub(crate) const NONE: Enclosure = Enclosure {
        annotations_printed: 0,
        marker: MarkerPolicy::Written,
    };
}
