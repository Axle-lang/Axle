//! The one crossing between LLVM's vocabulary and this one.
//!
//! Everything here is out of reach of a back end, and has to be: an `llvm` a
//! call site could reach would hand back exactly the value the vocabulary
//! exists to keep out of it. The module is private and no `pub use` names it.
//!
//! [`Wraps`] is the crossing itself, under the two verbs used everywhere:
//! `wrap` in, `llvm` out. Every type of the vocabulary implements it, which is
//! what lets [`FnBuilder::emit`](super::FnBuilder::emit) exist — one place
//! where an LLVM answer becomes a kernel value, instead of the same
//! `Ok(X::wrap(…?))` written at each door.
//!
//! [`Sealed`] closes the kind traits: the kinds LLVM has are a fact about
//! LLVM, and a crate that could add one would be claiming a kind the emitter
//! cannot produce.

/// A kernel type and the LLVM one it stands for.
///
/// `wrap` always takes what LLVM answered, whatever the kernel type claims on
/// top of it. A type that claims more than the kind — [`Cond`](super::Cond),
/// [`Addr`](super::Addr) — carries a public `assume` beside it, which asks a
/// different question and says so.
pub trait Wraps<'ctx>: Copy {
    /// What LLVM hands back for this.
    type Llvm;

    /// Adopt what LLVM just answered.
    fn wrap(value: Self::Llvm) -> Self;

    /// This as LLVM holds it.
    fn llvm(self) -> Self::Llvm;
}

/// Closes a kind trait to the vocabulary's own types.
pub trait Sealed {}
