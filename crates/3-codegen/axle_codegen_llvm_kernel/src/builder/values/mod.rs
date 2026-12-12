//! What a program computes: the value kinds, the instruction behind one, the
//! symbols a module defines, and the constants a lowering mints.

pub(crate) mod consts;
pub(super) mod downcast;
pub(super) mod instruction;
pub(super) mod symbol;
pub(super) mod value;
