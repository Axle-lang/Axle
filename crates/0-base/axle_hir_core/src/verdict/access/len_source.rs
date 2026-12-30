//! Where an indexed receiver's element count comes from.

use crate::ty::ArraySize;

/// Where an indexed receiver's element count comes from.
///
/// Stamped by `bounds::check_index_access` at lowering — the last point the
/// answer is visible. The receiver's type says `Array { Static(n) }` /
/// `Array { Dynamic }` *there*, and afterwards it does not: the same buffer
/// reads as `HeapOwned(I32)`, with no `Array` marker, which is
/// indistinguishable from an owned object. So every later consumer that asked
/// the type was asking something the type had stopped answering — three of them
/// did, and one silently saw almost no array at all.
///
/// Read by codegen (`mem::index::array_len`) to pick the length it compares
/// against and the GEP source type it addresses through, and by the analyses
/// that need to know whether a length is even *readable* at a given program
/// point.
///
/// **Which way [`Unknown`](Self::Unknown) is conservative.** For an *analysis*
/// it is the safe default: a pass that cannot establish where a length lives
/// must not move, hoist or elide the check that reads it, and `Unknown` is what
/// makes it decline. For *codegen's guard* it is the opposite — an `Unknown`
/// access emits **no** bounds trap at all. That is correct only because
/// `Unknown` means precisely "no length exists for this receiver": the
/// receiver is a bare pointer (a scalar `HeapOwned<T>` indexed as a raw
/// pointer, an `unsafe` `getUnchecked`), so there is no header to load and no
/// count to compare against. A guard synthesised there would compare the index
/// against whatever bytes precede the buffer — a worse outcome than no guard.
///
/// The invariant that keeps the two readings compatible: **a receiver that does
/// carry a length never reaches codegen stamped `Unknown`.** A static `T[N]` is
/// [`Const`](Self::Const), a headered `T[]` / `new T[n]` buffer is
/// [`Header`](Self::Header) or [`Const`](Self::Const), and every synthesised
/// access to such a buffer stamps the source it knows. `Unknown` is a statement
/// about the receiver, not an admission of ignorance about it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum HirLenSource {
    /// No length exists for this receiver — a bare pointer with no header and
    /// no count. Codegen emits no guard (there is nothing to compare against)
    /// and addresses it with the flat `T [i]` GEP; an analysis treats it as
    /// "unprovable" and moves nothing.
    #[default]
    Unknown,
    /// A compile-time constant: a static `T[N]`.
    Const(u64),
    /// The `[capacity | length]` header the buffer carries at `ptr - 8`.
    Header,
}

impl HirLenSource {
    /// Where an array of this size keeps its element count.
    pub fn of_array(size: &ArraySize) -> Self {
        match size {
            ArraySize::Static(count) => HirLenSource::Const(*count),
            ArraySize::Dynamic => HirLenSource::Header,
        }
    }

    /// The source once a whole-program element count is learned for the field
    /// the receiver reads: a header read becomes that constant, and every other
    /// source is kept.
    ///
    /// The constant describes the same buffer more precisely than its header,
    /// so it may take the header's place; it never replaces a constant another
    /// proof established, and never gives an `Unknown` receiver a length it
    /// does not have. No access ever loses a length it had.
    #[must_use]
    pub fn with_whole_program_count(self, count: u64) -> Self {
        match self {
            HirLenSource::Header => HirLenSource::Const(count),
            HirLenSource::Unknown | HirLenSource::Const(_) => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reddens when the fold overwrites a constant already proven, or gives a
    /// bare pointer a length: only the header read is replaced.
    #[test]
    fn test_with_whole_program_count_replaces_only_a_header_read() {
        const FOLDED: u64 = 8;
        for (held, expected) in [
            (HirLenSource::Header, HirLenSource::Const(FOLDED)),
            (HirLenSource::Const(4), HirLenSource::Const(4)),
            (HirLenSource::Unknown, HirLenSource::Unknown),
        ] {
            assert_eq!(held.with_whole_program_count(FOLDED), expected);
        }
    }

    // `HirLenSource` defaults to the side conservative for the analyses and
    // *permissive* for codegen's guard: `Unknown` emits no bounds trap. That holds
    // only while `Unknown` means "no length known", so the default stays `Unknown`
    // and must never become `Header`, which loads a header off a bare pointer.
    #[test]
    fn test_len_source_defaults_to_unknown() {
        assert_eq!(HirLenSource::default(), HirLenSource::Unknown);
    }

    #[test]
    fn test_len_source_witnesses_are_distinct() {
        assert_ne!(HirLenSource::Unknown, HirLenSource::Header);
        assert_ne!(HirLenSource::Const(0), HirLenSource::Unknown);
        assert_ne!(HirLenSource::Const(4), HirLenSource::Const(8));
    }

    #[test]
    fn test_of_array_reads_a_constant_or_the_header() {
        const COUNT: u64 = 4;
        assert_eq!(
            HirLenSource::of_array(&ArraySize::Static(COUNT)),
            HirLenSource::Const(COUNT)
        );
        assert_eq!(
            HirLenSource::of_array(&ArraySize::Dynamic),
            HirLenSource::Header
        );
    }
}
