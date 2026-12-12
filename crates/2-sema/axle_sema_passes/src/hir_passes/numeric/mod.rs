//! Transforms that rewrite an arithmetic or comparison shape into an
//! equivalent one — the constant folds, the peephole, the algebraic
//! simplifications, and the two that widen a value back to a width the rest
//! of the pass table expects.

pub mod abs_idiom;
pub mod const_fold;
pub mod mersenne_modulo;
pub mod peephole;
pub mod return_widening;
pub mod strength_reduce;
