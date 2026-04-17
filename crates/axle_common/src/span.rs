use crate::source::SourceId;
use std::fmt;

/// Sentinel value marking synthetic/generated AST nodes (no source location).
/// Cannot collide with real source positions.
const SYNTHETIC: u32 = u32::MAX;

/// Byte range within a source file.
///
/// Every Span carries a [`SourceId`] identifying which file it belongs
/// to — callers can look up line/column via [`crate::SourceMap`]. A
/// span with `start == SYNTHETIC` is a synthetic node (generated
/// during compilation, not present in any source file).
///
/// NOTE: `Hash/Eq` are preserved for backward compatibility with
/// existing `HashMap<Span, T>` usages; new code should key on
/// `NodeId` instead (audit §S3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    /// Source file this span belongs to. Defaults to
    /// [`SourceId::ANONYMOUS`] for spans constructed before the
    /// SourceMap migration (see audit §4).
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_synthetic() {
            write!(f, "<synthetic>")
        } else {
            write!(f, "{}..{}", self.start, self.end)
        }
    }
}

impl Span {
    /// Construct a span without an explicit source id.
    ///
    /// The source defaults to [`SourceId::ANONYMOUS`]; use
    /// [`Span::with_source`] when the caller has a real `SourceId` in
    /// hand. Retained with this signature so existing call sites
    /// continue to work while the SourceMap migration lands.
    pub fn new(start: u32, end: u32) -> Self {
        debug_assert!(start <= end, "Span::new: start ({start}) > end ({end})");
        Self {
            source: SourceId::ANONYMOUS,
            start,
            end,
        }
    }

    /// Construct a span with an explicit source id.
    pub fn with_source(source: SourceId, start: u32, end: u32) -> Self {
        debug_assert!(
            start <= end,
            "Span::with_source: start ({start}) > end ({end})"
        );
        Self {
            source,
            start,
            end,
        }
    }

    /// Merge two spans into one covering both ranges.
    ///
    /// Preserves the source id of `self` (the spans should belong to
    /// the same file — a debug assertion guards that in non-anonymous
    /// cases).
    pub fn merge(self, other: Span) -> Span {
        debug_assert!(
            self.source == other.source
                || self.source.is_anonymous()
                || other.source.is_anonymous(),
            "Span::merge across different source files: {:?} vs {:?}",
            self.source,
            other.source
        );
        let source = if self.source.is_anonymous() {
            other.source
        } else {
            self.source
        };
        Span {
            source,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    pub fn dummy() -> Span {
        Span {
            source: SourceId::ANONYMOUS,
            start: SYNTHETIC,
            end: SYNTHETIC,
        }
    }

    pub fn is_synthetic(&self) -> bool {
        self.start == SYNTHETIC
    }

    pub fn len(&self) -> u32 {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_span_creation() {
        let span = Span::new(0, 10);
        assert_eq!(span.start, 0);
        assert_eq!(span.end, 10);
        assert!(span.source.is_anonymous());
    }

    #[test]
    fn test_span_with_source() {
        let id = SourceId::new(3);
        let span = Span::with_source(id, 0, 10);
        assert_eq!(span.source, id);
    }

    #[test]
    fn test_span_merge() {
        let span1 = Span::new(0, 5);
        let span2 = Span::new(3, 10);
        let merged = span1.merge(span2);
        assert_eq!(merged.start, 0);
        assert_eq!(merged.end, 10);
    }

    #[test]
    fn test_span_len() {
        let span = Span::new(5, 15);
        assert_eq!(span.len(), 10);
    }

    #[test]
    fn test_span_dummy() {
        let dummy = Span::dummy();
        assert!(dummy.is_synthetic());
        assert!(dummy.is_empty());
    }
}
