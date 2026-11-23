//! How a type is laid out and what an access may claim about the bytes it
//! touches — field order, the RTTI header, the alias tag and alignment an
//! addressing chain can state.
//!
//! The facts here are read by codegen's GEP, its vtable and its alias
//! metadata; a wrong one is a silent layout or alias miscompile rather than a
//! missing optimisation.

mod access_align;
pub(crate) mod access_bytes;
pub(crate) mod field_inline;
pub(crate) mod field_layout;
pub(crate) mod field_receiver;
pub(crate) mod rtti_layout;
