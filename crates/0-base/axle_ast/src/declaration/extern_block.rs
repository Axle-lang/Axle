//! An `extern "<abi>" from "<lib>" { }` block that wrote no member.
//!
//! A block with members is desugared into one import per member, each carrying
//! an [`ExternBlockOrigin`](super::ExternBlockOrigin), so the block survives in
//! the declarations that came out of it. A block with none produces no
//! declaration to carry that origin, and without a record of its own it would
//! vanish from the tree — and from any consumer that prints the tree back.

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::extern_abi::ExternAbi;

/// A block that expanded to no declaration.
///
/// Sema ignores it: an empty block declares nothing and names no symbol to
/// link, so the program means the same with or without it.
#[derive(Debug, Clone)]
pub struct EmptyExternBlock {
    /// The ABI the block was written with.
    pub abi: ExternAbi,
    /// The library the block names.
    pub lib: String,
    /// The block's own annotations, in source order.
    pub annotations: Vec<Annotation>,
    /// From the first annotation, or the `extern` keyword when there is none,
    /// through the closing `}`.
    pub span: Span,
}
