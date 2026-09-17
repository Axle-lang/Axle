//! [`IrError`] — how an IR-assembly step refuses, and the wording it refuses
//! with.
//!
//! Two kinds of failure reach a caller. inkwell reports its own
//! (`BuilderError`: bad positioning, a malformed instruction), and the kernel
//! refuses shapes inkwell would happily build and only `module.verify()` would
//! catch later — an empty φ, a second terminator, a header slot outside its
//! header. Both arrive as one type so a back end maps them once.
//!
//! The refusal strings live here beside it rather than at each op. A `Shape`
//! carries a `&'static str`, so the op cannot compose its message at the site;
//! writing them in one place is what keeps the family's wording identical
//! instead of drifting one literal at a time, and what lets a back-end
//! diagnostic be phrased against a stable sentence.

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

/// A function declared with no body has no entry block to anchor an
/// allocation or a hoisted call at.
pub(crate) const NO_ENTRY_BLOCK: &str = "the function has no entry block";

/// The refusal each terminator-emitting op returns when the current block
/// already has a terminator. One `&'static str` per op — [`IrError::Shape`](crate::ir::IrError::Shape)
/// carries a static message, so the op name cannot be composed at the site;
/// spelling them here keeps the wording identical across the family instead
/// of drifting one literal at a time.
pub(crate) const TERMINATED_BR: &str = "br on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_COND_BR: &str = "cond_br on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_UNREACHABLE: &str = "unreachable on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_RET: &str = "ret on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_SWITCH: &str = "switch on an already-terminated block";
/// See [`TERMINATED_BR`]. Shared by the whole `getelementptr` family, whose
/// members are one op to a reader of the refusal.
pub(crate) const TERMINATED_GEP: &str = "gep on an already-terminated block";
/// See [`TERMINATED_BR`]. The catch-all the two emission doors return for every
/// op that does not name itself above — a store, a load, a call. Not a second
/// terminator, but an instruction inkwell appends *after* one, which is equally
/// invalid and equally invisible until `verify()`.
pub(crate) const TERMINATED_INSTRUCTION: &str = "instruction on an already-terminated block";

/// The three ways a φ-node is malformed, worded once for both φ builders:
/// the one-shot [`FnBuilder::phi`] and the two-phase
/// [`PhiSeal`](phi_seal::PhiSeal). Each is invalid IR that still links, so
/// each is a returned error in every build profile — and each is the *same*
/// violation whichever builder hit it, so it reads the same in a diagnostic.
pub(crate) const PHI_EMPTY: &str =
    "phi: a φ-node needs at least one incoming edge (an empty φ is invalid IR)";
/// See [`PHI_EMPTY`].
pub(crate) const PHI_TYPE_MISMATCH: &str = "phi: an incoming value's type differs from the φ type";
/// See [`PHI_EMPTY`]. LLVM rejects a φ that names one predecessor twice with
/// two different values (the edge would have no defined value), so the pair
/// is refused here rather than at a downstream `verify()`.
pub(crate) const PHI_DUPLICATE_PRED: &str =
    "phi: two incoming edges from the same predecessor block carry different values";
