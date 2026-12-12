//! Leaf-expression lowerings: the cases that read a literal, a binding or a
//! global and have no operand to lower. Kept out of `expr/dispatcher.rs` so
//! that stays a pure router.

pub(crate) mod globals;
pub(crate) mod literals;
pub(crate) mod locals;
pub(crate) mod string_literal;

// The same re-export as `expr/mod.rs`, one level down.
#[allow(unused_imports)]
pub(crate) use super::ProgramCodegen;
