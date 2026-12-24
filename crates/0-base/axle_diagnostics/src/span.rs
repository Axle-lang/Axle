//! Span hierarchy. The single source of truth for "where did this
//! HIR node come from".
//!
//! ★ KEY INVARIANT: Every span ultimately points to a real source
//!   location, either directly (`Source`), inherited from a parent
//!   (`Inherited`), or rooted at a function (`RuntimeSynth`).
//!   `Span::dummy()` survives only as a deprecated shim that yields an
//!   anonymous `Source` variant; `axle_internal_lint`'s `no-dummy-span`
//!   rule blocks any new production use of it.
//!
//! ★ KEY INVARIANT: Existing call sites that rely on field access
//!   (`span.start`, `span.end`, `span.source`) keep working: the
//!   accessors `start()`, `end()`, `source()` are method-shaped but
//!   spelled the same.

use std::fmt;

use crate::source::SourceId;

/// Sentinel offset [`Span::is_synthetic`] recognises as "no source". New
/// code should not produce it: the variant model below says why a node has
/// no source, which the sentinel cannot.
const SYNTHETIC: u32 = u32::MAX;

/// A real byte range inside a source file. Constructed by the
/// lexer; never synthesised by lowering.
///
/// ★ KEY INVARIANT: A `SourceSpan` always points to bytes that
///   exist in the matching source file. The constructors only
///   accept `(source, start, end)` triples that the lexer
///   actually produced (or the legacy `ANONYMOUS` placeholder for
///   call sites that predate the `SourceMap` integration).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct SourceSpan {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
}

impl SourceSpan {
    pub const fn new(source: SourceId, start: u32, end: u32) -> Self {
        debug_assert!(start <= end, "SourceSpan: start > end");
        Self { source, start, end }
    }

    /// Combine two spans into one covering both. A span over a different
    /// source file cannot be merged into a range, so `self` is kept;
    /// `ANONYMOUS` on either side is permissive and keeps the other side's
    /// source.
    pub fn merge(self, other: SourceSpan) -> SourceSpan {
        let compatible = self.source == other.source
            || self.source.is_anonymous()
            || other.source.is_anonymous();
        if !compatible {
            return self;
        }
        let source = if self.source.is_anonymous() {
            other.source
        } else {
            self.source
        };
        SourceSpan {
            source,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    /// Byte length of the span; zero when the fields were built inverted.
    pub fn len(self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    /// Whether the span covers no byte.
    pub fn is_empty(self) -> bool {
        self.start >= self.end
    }
}

/// Why a HIR node carries an `Inherited` span instead of a
/// `Source` span. Each variant maps to a specific lowering pattern;
/// adding a new variant here forces the relevant lowering site
/// to be revisited.
///
/// `Ord` is derived so a `Span` can be given a total order for a **tie-break**
/// — two spans over the same bytes have to compare somehow, or a fold over
/// them is not commutative. The order between two reasons carries no meaning
/// of its own; nothing should read `a < b` as a statement about them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum SyntheticReason {
    /// Wrapper that has no surface form but holds a child span
    /// (`HeapAlloc { ty, args }` wraps a `User(t)`).
    Wrap,
    /// Lowering `f"hello ${name}"` into a `StringConcat` of parts.
    Interpolation,
    /// `self` parameter injected into a method/ctor/dtor.
    SelfInjection,
    /// Default `return` emitted at the end of a Unit body.
    DefaultReturn,
    /// Implicit init / cond / update injected into a `for` loop
    /// that omitted them.
    LoopInit,
    /// Synthetic block emitted around a lowered match arm.
    MatchArmBody,
    /// Literal synthesised by an HIR strength-reduction rewrite
    /// (e.g. the shift-amount `n` in `Mul(x, 2^n)` → `Shl(x, n)`).
    StrengthReduce,
    /// Node synthesised by the machine-lowering transform (coroutine
    /// frame access, state stores, suspension returns).
    MachineLowering,
    /// Node synthesised by the machine clone: the `await` a waiting call
    /// becomes inside the clone of a plain function.
    MachineClone,
    /// Node synthesised by the tail-call-elimination rewrite (the shadow
    /// parameter seeds, the `while(true)` condition, the `continue`, and
    /// the shadow commits of a self-recursive tail call turned into a loop).
    TailCallElim,
    /// Node synthesised by the monotonic-break rewrite (the `if (flag)
    /// break` guard injected for a once-set monotonic loop flag).
    MonotonicBreak,
    /// Declaration brought in from the compiled stdlib, which carries no
    /// source position: it sits at the `use` or the call that reached it.
    StdlibImport,
}

/// Span of a HIR (or AST) node. Three variants only.
///
/// Constructors (`Span::new(start, end)`, `Span::with_source(...)`,
/// `Span::dummy()`, tests only) cover the common cases; the variant structure
/// only manifests when consumers pattern-match or call the
/// `synthetic_reason()` accessor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Span {
    /// Direct from source — the dominant case.
    Source(SourceSpan),

    /// Synthesised by the lowerer; carries the parent source span
    /// plus the *reason* the synthesis happened. Diagnostics can
    /// add a "(synthesized for $reason)" note.
    Inherited {
        from: SourceSpan,
        reason: SyntheticReason,
    },

    /// Emitted by codegen for runtime thunks etc. Always rooted
    /// at the surrounding function's source span — never floating.
    RuntimeSynth { function: SourceSpan },
}

impl Span {
    // ── Constructors ──────────────

    /// Construct a `Source` span without an explicit source id.
    /// The source defaults to [`SourceId::ANONYMOUS`] for call sites
    /// that do not thread an explicit [`SourceId`].
    pub fn new(start: u32, end: u32) -> Self {
        Span::Source(SourceSpan::new(SourceId::ANONYMOUS, start, end))
    }

    /// Construct a `Source` span with an explicit source id.
    pub fn with_source(source: SourceId, start: u32, end: u32) -> Self {
        Span::Source(SourceSpan::new(source, start, end))
    }

    /// The span of a node a rewrite synthesises from the node at `origin`:
    /// it points where `origin` points, and records the rewrite as the reason.
    pub fn inherited_from(origin: Span, reason: SyntheticReason) -> Self {
        Span::Inherited {
            from: origin.primary(),
            reason,
        }
    }

    /// Legacy "dummy" span — kept as a deprecated shim. Production
    /// codegen / sema must not introduce new uses; the grep CI gate
    /// `axle_internal_lint`'s `no-dummy-span` enforces it.
    #[doc(hidden)]
    pub fn dummy() -> Self {
        Span::Source(SourceSpan::new(SourceId::ANONYMOUS, SYNTHETIC, SYNTHETIC))
    }

    // ── Accessors ─────────────────────────────────────────────────────

    /// The "primary" source span for diagnostics: always returns
    /// something useful. Inherited and RuntimeSynth both expose
    /// their backing source span.
    pub fn primary(self) -> SourceSpan {
        match self {
            Span::Source(s) => s,
            Span::Inherited { from, .. } => from,
            Span::RuntimeSynth { function } => function,
        }
    }

    /// `Some(reason)` if the node is synthesised by the lowerer,
    /// `None` if it's directly from source or runtime-synthesised.
    pub fn synthetic_reason(self) -> Option<SyntheticReason> {
        match self {
            Span::Inherited { reason, .. } => Some(reason),
            Span::Source(_) | Span::RuntimeSynth { .. } => None,
        }
    }

    /// True iff this span is directly from source.
    pub fn is_source(self) -> bool {
        matches!(self, Span::Source(_))
    }

    /// Whether `source` holds the text this span covers, as its author wrote
    /// it. A synthesised node *points* into a source without being written
    /// there, so a question about what a file declares asks this and not
    /// [`Self::source`].
    pub fn is_written_in(self, source: SourceId) -> bool {
        match self {
            Span::Source(s) => s.source == source,
            Span::Inherited { .. } | Span::RuntimeSynth { .. } => false,
        }
    }

    /// Compatibility accessor: byte offset of the start of the
    /// underlying source span. Existing call sites that did
    /// `span.start` (field access) migrate to `span.start()`.
    pub fn start(self) -> u32 {
        self.primary().start
    }

    /// Compatibility accessor: byte offset one past the end of the
    /// underlying source span.
    pub fn end(self) -> u32 {
        self.primary().end
    }

    /// Compatibility accessor: source-file id of the underlying span.
    pub fn source(self) -> SourceId {
        self.primary().source
    }

    /// Whether the byte at `offset` of `source` lies inside this span: the same
    /// file and `start <= offset < end`. The end is exclusive, so an empty span
    /// contains nothing and a cursor sitting right after a node is outside it.
    pub fn contains(self, source: SourceId, offset: u32) -> bool {
        let primary = self.primary();
        primary.source == source && primary.start <= offset && offset < primary.end
    }

    /// Length of the underlying source span in bytes.
    pub fn len(self) -> u32 {
        let s = self.primary();
        s.end - s.start
    }

    pub fn is_empty(self) -> bool {
        let s = self.primary();
        s.start >= s.end
    }

    /// Back-compat for code that still asks "is this a synthetic
    /// dummy span?". Returns `true` for the legacy `Span::dummy()`
    /// sentinel (start == u32::MAX) **and** for any non-`Source`
    /// variant. New code should pattern-match on the variant.
    pub fn is_synthetic(self) -> bool {
        match self {
            Span::Source(s) => s.start == SYNTHETIC,
            Span::Inherited { .. } | Span::RuntimeSynth { .. } => true,
        }
    }

    // ── Combinators ───────────────────────────────────────────────────

    /// Merge two spans into a `Source` span if both have a
    /// compatible source file; otherwise keep `self`.
    pub fn merge(self, other: Span) -> Span {
        let l = self.primary();
        let r = other.primary();
        let same_or_anon =
            l.source == r.source || l.source.is_anonymous() || r.source.is_anonymous();
        if same_or_anon {
            Span::Source(l.merge(r))
        } else {
            self
        }
    }
}

impl Default for Span {
    fn default() -> Self {
        Span::dummy()
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.primary();
        if s.start == SYNTHETIC {
            return write!(f, "<synthetic>");
        }
        match self {
            Span::Source(_) => write!(f, "{}..{}", s.start, s.end),
            Span::Inherited { reason, .. } => {
                write!(f, "{}..{} (synthesised: {:?})", s.start, s.end, reason)
            }
            Span::RuntimeSynth { .. } => {
                write!(f, "{}..{} (runtime synth)", s.start, s.end)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_source_span_merge_across_files_keeps_self() {
        let left = SourceSpan::new(SourceId::new(0), 2, 5);
        let right = SourceSpan::new(SourceId::new(1), 0, 40);
        assert_eq!(left.merge(right), left);
    }

    #[test]
    fn test_is_written_in_accepts_only_the_text_of_that_file() {
        let here = SourceId::new(1);
        let written = Span::with_source(here, 4, 9);
        assert!(written.is_written_in(here));
        assert!(!written.is_written_in(SourceId::new(2)));

        let imported = Span::inherited_from(written, SyntheticReason::StdlibImport);
        assert_eq!(imported.source(), here, "it still points at the import");
        assert!(!imported.is_written_in(here));

        let thunk = Span::RuntimeSynth {
            function: written.primary(),
        };
        assert!(!thunk.is_written_in(here));
    }

    #[test]
    fn test_source_span_merge_same_file_covers_both() {
        let left = SourceSpan::new(SourceId::new(0), 2, 5);
        let right = SourceSpan::new(SourceId::new(0), 4, 9);
        assert_eq!(left.merge(right), SourceSpan::new(SourceId::new(0), 2, 9));
    }

    #[test]
    fn span_new_creates_source_variant() {
        let s = Span::new(0, 10);
        assert!(matches!(s, Span::Source(_)));
        assert_eq!(s.start(), 0);
        assert_eq!(s.end(), 10);
        assert!(s.source().is_anonymous());
    }

    #[test]
    fn span_with_source_threads_id() {
        let id = SourceId::new(3);
        let s = Span::with_source(id, 1, 5);
        assert_eq!(s.source(), id);
    }

    #[test]
    fn test_span_contains_offset_inside_is_true() {
        let source = SourceId::new(2);
        let span = Span::with_source(source, 4, 9);
        assert!(span.contains(source, 4));
        assert!(span.contains(source, 8));
    }

    #[test]
    fn test_span_contains_end_other_source_and_empty_are_false() {
        let source = SourceId::new(2);
        let span = Span::with_source(source, 4, 9);
        assert!(!span.contains(source, 3));
        assert!(!span.contains(source, 9));
        assert!(!span.contains(SourceId::new(3), 5));
        assert!(!Span::with_source(source, 5, 5).contains(source, 5));
    }

    #[test]
    fn test_span_contains_reads_the_primary_of_a_synthesised_span() {
        let source = SourceId::new(2);
        let origin = Span::with_source(source, 4, 9);
        let synthesised = Span::inherited_from(origin, SyntheticReason::Wrap);
        assert!(synthesised.contains(source, 6));
    }

    #[test]
    fn span_merge_extends_range() {
        let a = Span::new(0, 5);
        let b = Span::new(3, 10);
        let m = a.merge(b);
        assert_eq!(m.start(), 0);
        assert_eq!(m.end(), 10);
    }

    #[test]
    fn span_dummy_is_back_compat_synthetic() {
        let d = Span::dummy();
        assert!(d.is_synthetic());
        assert!(d.is_empty());
    }

    #[test]
    fn span_inherited_carries_reason() {
        let from = SourceSpan::new(SourceId::new(1), 0, 5);
        let s = Span::Inherited {
            from,
            reason: SyntheticReason::Wrap,
        };
        assert_eq!(s.synthetic_reason(), Some(SyntheticReason::Wrap));
        assert!(!s.is_source());
        assert_eq!(s.primary(), from);
    }

    #[test]
    fn span_inherited_from_points_at_the_origin_and_records_the_reason() {
        let origin = Span::Source(SourceSpan::new(SourceId::new(1), 3, 9));
        let synthesised = Span::inherited_from(origin, SyntheticReason::StrengthReduce);
        assert_eq!(
            synthesised,
            Span::Inherited {
                from: origin.primary(),
                reason: SyntheticReason::StrengthReduce,
            }
        );
        assert_eq!(synthesised.primary(), origin.primary());
    }

    #[test]
    fn span_runtime_synth_keeps_function_span() {
        let func = SourceSpan::new(SourceId::new(2), 100, 200);
        let s = Span::RuntimeSynth { function: func };
        assert_eq!(s.primary(), func);
        assert_eq!(s.synthetic_reason(), None);
        assert!(s.is_synthetic());
    }
}
