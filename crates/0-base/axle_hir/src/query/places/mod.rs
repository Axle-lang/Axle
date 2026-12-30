//! Which place an expression names: the peel through transparent wrappers, the
//! object a chain of field reads goes through, the field slots a body stores
//! into, the user type an expression names, and the name of a place.

pub mod field_chain;
pub mod field_slot_writes;
pub mod named_type;
pub mod place;
pub mod place_peel;
