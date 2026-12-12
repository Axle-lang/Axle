#![deny(unsafe_code)]
#![deny(unreachable_pub)]
//! Layer: L3 — Infrastructure — language-agnostic back-end mechanism, below the lowering that drives it.
//! Depends on: nothing in-workspace.
//!
//! The back end's neutral core: the mechanisms a code generator needs that
//! name neither the language being compiled nor the library that emits the
//! code. A back end wires them; the LLVM plumbing is `axle_codegen_llvm_kernel`'s.
//!
//! The crate has no dependency, and that is its boundary: a mechanism that
//! needs an LLVM value, a HIR node or an ABI constant does not compile here.
//!
//! # The surface
//!
//! The root publishes namespaces, not names. The implementation modules are
//! private, so a namespace is the only way in, and `deny(unreachable_pub)`
//! makes an item no namespace publishes a compile error.

mod builtins;
mod dense_map;
mod scoped_cache;
mod unwind;

#[cfg(test)]
mod tests;

/// Remembering a value under the scope it is valid for.
///
/// The scope is a property of the cache, not of a `clear()` somebody remembers
/// to call: a group invalidates by the scope each of its members declares.
pub mod caches {
    pub use crate::dense_map::DenseMap;
    pub use crate::scoped_cache::{
        BlockScoped, CacheScope, Clearable, FnScoped, ScopedCache, ScopedCacheSet,
    };
}

/// Releasing what an abrupt exit owes, down to a floor.
///
/// A [`Floor`](unwinding::Floor) is a depth snapshot of a LIFO stack;
/// [`Pending`](unwinding::Pending) lifts the entries above it off the stack and
/// releases them newest first, either as copies or detached so an exit emitted
/// from inside one sees only what lies below. [`Termination`](unwinding::Termination)
/// says whether the walk ends once the block does.
pub mod unwinding {
    pub use crate::unwind::{Floor, Pending, Termination};
}

/// Routing a builtin id to the lowering registered for it.
///
/// Generic over carrier, argument, value and error: a back end registers each
/// builtin with an arity contract and dispatches, and the dispatcher validates
/// the count and routes or hands back a shaped error.
pub mod dispatch {
    pub use crate::builtins::{Arity, BuiltinDispatcher, LowerFn};
}
