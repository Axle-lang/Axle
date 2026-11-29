//! Type-coercion / unary lowerings : `as` casts + `is` type
//! checks (`type_ops`), the string-concat fold for `+` involving
//! a string operand (`string_concat`), unary operators (`unary`),
//! the shape a declared slot asks a value for (`into_slot`), the box or thin
//! function shape it coerces a value into (`slot_fit`), a struct read
//! through the address that names it (`struct_value`), and the
//! slot's type reaching every literal of a constant integer expression
//! (`const_int`), and the check a bounded integer slot keeps on every store
//! (`window_store`).

mod cast_classify;
pub mod const_int;
pub mod fn_ptr_cast;
pub mod into_slot;
pub mod slot_fit;
pub mod string_concat;
pub mod struct_value;
pub mod type_ops;
pub mod unary;
pub mod window_store;

// The `(source, target) → CastKind` question, re-exported from its classifier
// so a lowering outside this folder asks it rather than keeping a second table:
// `cast_classify`'s whole point is that asking it twice gives the same answer.
pub(crate) use cast_classify::classify_cast;
