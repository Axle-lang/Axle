//! Which place an expression names: the peel through transparent wrappers, the
//! object a chain of field reads goes through, the field slots a body stores
//! into, and the user type an expression names.

pub mod field_chain;
pub mod field_slot_writes;
pub mod named_type;
pub mod place_peel;
