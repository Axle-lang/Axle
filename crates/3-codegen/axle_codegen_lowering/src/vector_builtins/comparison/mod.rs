//! Vector builtins that relate lanes: the comparison that yields an integer
//! mask, and the mask readers `movemask` and `eqMovemask` that pack it.
//!
//! Entry: two vectors of one shape. Exit: the integer mask vector (`-1` where
//! the relation holds, `0` elsewhere) or the packed bit word.

pub(in crate::vector_builtins) mod cmp;
pub(in crate::vector_builtins) mod mask;
