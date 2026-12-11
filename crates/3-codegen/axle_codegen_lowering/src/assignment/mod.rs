//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Every `HirLValue` variant produces an LLVM pointer. `Field` emits a
//! struct-GEP against the user-type layout; `Index` emits an array-or-pointer
//! GEP matching the rvalue path in `mem::index`.
//!
//! One question per sub-module:
//!
//! | Module | Answers |
//! |---|---|
//! | `lvalue.rs` | *where* — the `HirLValue` → typed `Addr` resolver |
//! | `store_shape.rs` | *what it must become* to occupy that slot |
//! | `assign.rs` | `=` and compound assignment, plus the arith dispatch |
//! | `inc_dec.rs` | the increment / decrement single-step special case |
//! | `after_store.rs` | what the write then owes the caches and the metadata |
//! | `addr_of.rs` | `&operand`: the address of an operand's storage |
//! | `deref.rs` | `*operand` as an rvalue |
//! | `inlined_field.rs` | a write to a field whose child is folded into its parent |

mod addr_of;
mod after_store;
mod assign;
mod deref;
mod inc_dec;
mod inlined_field;
mod lvalue;
mod store_shape;

pub(crate) use addr_of::addr_of;
pub(super) use assign::{assign, compound};
pub(crate) use deref::deref;
pub(super) use inc_dec::inc_dec;
pub(super) use lvalue::FieldRef;

#[cfg(test)]
mod tests;
