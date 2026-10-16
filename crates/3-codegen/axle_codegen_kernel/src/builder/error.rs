//! [`IrError`] — how an IR-assembly step refuses.
//!
//! Two kinds of failure reach a caller. inkwell reports its own
//! (`BuilderError`: bad positioning, a malformed instruction), and the kernel
//! refuses shapes inkwell would happily build and only `module.verify()` would
//! catch later — an empty φ, a second terminator, a header slot outside its
//! header. Both arrive as one type so a back end maps them once.
//!
//! The refusal strings these doors raise live in [`super::refusal`], so the
//! wording a door raises and the wording a test matches against stay one
//! string. A `Shape` carries a `&'static str`, so the op cannot compose its
//! message at the site.

use inkwell::builder::BuilderError;

/// An IR-assembly failure. Either LLVM's own refusal (bad positioning, a
/// malformed instruction) or a structural violation the caller must surface (a
/// diamond branch that yielded a value with no live exit block). Mapped back to
/// `CodegenError` by one `From` on the codegen side.
#[derive(Debug)]
pub enum IrError {
    /// LLVM refused to build the instruction, in its own words.
    ///
    /// The message rather than LLVM's error type: a back end renders this into
    /// a diagnostic and does nothing else with it, and carrying the type would
    /// put the dependency this crate exists to hold back into every caller's
    /// signature.
    Builder(String),
    /// A structural invariant the assembly relies on was violated.
    Shape {
        /// The invariant, worded once as a `&'static str` so a matcher can
        /// compare against the same constant the refusal was built from and
        /// the wording stays a single source (CONV-008).
        invariant: &'static str,
        /// The datum only the kernel held at the refusal — *which* symbol
        /// drifted, *which* slot exceeded the arity, *which* predecessor
        /// carried the conflicting φ value. `None` when the invariant is the
        /// whole story. The back-end owns how (and whether) this is rendered;
        /// the kernel only refuses to throw it away.
        detail: Option<String>,
    },
    /// The **caller** handed an argument the operation is not defined on.
    ///
    /// Distinct from [`Self::Shape`], and the distinction is the point: a
    /// `Shape` says the assembled IR came out other than expected — something
    /// about LLVM, or about a value that travelled from elsewhere. This says the
    /// call itself was wrong before any IR existed, so the fix is at the call
    /// site and nowhere else. Collapsing the two sends a reader looking at the
    /// emitted module for a mistake that is in the line above it.
    IllegalArgument {
        /// The operation and the parameter it refused, worded once as a
        /// `&'static str` so a matcher compares against the same constant.
        what: &'static str,
        /// What the caller actually passed — the value that makes the refusal
        /// actionable rather than a category.
        got: String,
    },
}

impl IrError {
    /// An argument the operation is not defined on. `got` is rendered by the
    /// caller because only it knows how to name the value it passed.
    pub fn illegal_argument(what: &'static str, got: impl Into<String>) -> Self {
        IrError::IllegalArgument {
            what,
            got: got.into(),
        }
    }

    /// A structural refusal whose invariant is the whole story.
    pub fn shape(invariant: &'static str) -> Self {
        IrError::Shape {
            invariant,
            detail: None,
        }
    }

    /// A structural refusal carrying the dynamic datum the kernel held at
    /// the refusal site — the one place it is still known.
    ///
    /// These are the failures that happen while the *compiler* is being
    /// developed, where "a signature drifted somewhere" costs a bisect and
    /// "`llvm.assume` was declared `void(i1)` and requested `void(i32)`"
    /// costs nothing.
    pub fn shape_detail(invariant: &'static str, detail: impl Into<String>) -> Self {
        IrError::Shape {
            invariant,
            detail: Some(detail.into()),
        }
    }
}

impl From<BuilderError> for IrError {
    fn from(e: BuilderError) -> Self {
        IrError::Builder(e.to_string())
    }
}

/// Result of an IR-assembly operation.
pub type IrResult<T> = Result<T, IrError>;
