//! Layout helpers shared by every lowerer: column alignment, braces, punctuation lists,
//! comment-aware sequences and verbatim spans.

mod align;
pub(super) mod braces;
mod punct;
mod sequence;
pub(super) mod verbatim;

pub(crate) use align::run_column;
pub use punct::{authored_layout, Layout};
pub(crate) use sequence::{lower_seq, lower_seq_spaced, Separation};
