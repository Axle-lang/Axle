//! Allocation primitives: each entry reserves storage (stack, heap, arena,
//! shared), releases it, or adjusts the refcount of a `shared<T>` value. The
//! submodule names drop the `alloc` prefix the path already conveys.

pub mod abandoned;
pub mod arena_alloc;
pub mod arena_finalizer;
pub mod arena_inline;
pub mod arena_ops;
pub mod array_free;
pub mod dtor;
pub mod free;
pub mod heap;
pub mod refcount;
pub mod site;
pub mod stack;
pub mod tier_resolver;
pub mod trait_drop;
pub mod transitions;

#[cfg(test)]
mod shape_tests;
#[cfg(test)]
mod tests;
