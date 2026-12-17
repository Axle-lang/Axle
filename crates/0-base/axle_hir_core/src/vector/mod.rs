//! The vector vocabulary: the lane kinds and shapes a `Vec<elem, lanes>` takes,
//! and the builtin operations defined over them.
//!
//! Entry: a `HirType` and a builtin name. Exit: a shape or an operation, or
//! `None` for a type that is no vector and a name that is no vector builtin.

mod op;
mod result;
mod shape;
mod spelling;

pub use op::{VectorOp, BUFFER_ARGUMENT};
pub use shape::{VectorElem, VectorShape};
