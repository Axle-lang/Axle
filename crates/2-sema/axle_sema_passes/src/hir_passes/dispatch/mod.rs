//! Which body a call reaches — the constructor, the factory or the trivial
//! helper inlined at its site, and a bound method's dispatch settled.

pub mod bound_dispatch;
pub mod ctor_inline;
pub mod factory_inline;
mod float_mode;
pub mod inline_trivial;
pub mod param_passing;
pub mod shared_trait_call;
pub mod shared_trait_destroy;
mod sole_class_bodies;
mod trait_slot;
mod value_type_bodies;
