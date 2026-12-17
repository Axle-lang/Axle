//! Vector builtins that build, pick apart or rearrange lanes without doing
//! arithmetic on them: `splat` and the literal construct, `extract` and
//! `insert`, `select`, `shuffle` and `permute`, and the lane-type conversions.
//!
//! Entry: the call's shape and its already-lowered operands. Exit: one vector
//! (or scalar lane) value built from `shufflevector`, `insertelement`,
//! `extractelement`, `select` or a cast.

pub(in crate::vector_builtins) mod blend;
pub(in crate::vector_builtins) mod convert;
pub(in crate::vector_builtins) mod extract;
pub(in crate::vector_builtins) mod insert;
pub(in crate::vector_builtins) mod splat;
