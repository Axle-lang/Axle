//! Type-coercion / unary lowerings : `as` casts + `is` type
//! checks (`type_ops`), the string-concat fold for `+` involving
//! a string operand (`string_concat`), and unary operators
//! (`unary`).

mod cast_classify;
pub mod fn_ptr_cast;
pub mod into_slot;
pub mod string_concat;
pub mod type_ops;
pub mod unary;
