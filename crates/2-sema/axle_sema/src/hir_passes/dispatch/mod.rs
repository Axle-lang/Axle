//! Which body a call reaches — the constructor, the factory or the trivial
//! helper inlined at its site, and the primitive bound method's dispatch settled.

pub mod ctor_inline;
pub mod factory_inline;
pub mod inline_trivial;
pub mod prim_bound_dispatch;
pub mod shared_trait_call;
pub mod shared_trait_destroy;
