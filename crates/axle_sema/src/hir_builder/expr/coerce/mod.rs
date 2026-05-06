//! Type-coercion / unary lowerings : `as` casts + `is` type
//! checks (`type_ops`), the string-concat fold for `+` involving
//! a string operand (`string_concat`), and unary operators
//! (`unary`). Grouped under `coerce/` per the S-05 audit.

pub mod string_concat;
pub mod type_ops;
pub mod unary;
