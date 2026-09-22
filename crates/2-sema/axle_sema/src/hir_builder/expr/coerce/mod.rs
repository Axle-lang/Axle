//! Type-coercion / unary lowerings : `as` casts + `is` type
//! checks (`type_ops`), the string-concat fold for `+` involving
//! a string operand (`string_concat`), unary operators (`unary`),
//! the shape a declared slot asks a value for (`into_slot`), and the
//! slot's type reaching every literal of a constant integer expression
//! (`const_int`).

mod cast_classify;
pub mod const_int;
pub mod fn_ptr_cast;
pub mod into_slot;
pub mod string_concat;
pub mod type_ops;
pub mod unary;
