//! Allocation primitives: each entry reserves storage (stack, heap, arena,
//! shared), releases it, or adjusts the refcount of a `shared<T>` value. The
//! submodule names drop the `alloc` prefix the path already conveys.

pub(crate) mod abandoned;
pub(crate) mod arena_alloc;
pub(crate) mod arena_finalizer;
pub(crate) mod arena_inline;
pub(crate) mod arena_ops;
pub(crate) mod array_free;
pub(crate) mod dtor;
pub(crate) mod free;
pub(crate) mod heap;
mod malloc;
pub(crate) mod refcount;
pub(crate) mod site;
pub(crate) mod stack;
pub(crate) mod tier_resolver;
pub(crate) mod trait_drop;
pub(crate) mod transitions;

#[cfg(test)]
mod shape_tests;
#[cfg(test)]
mod tests;
