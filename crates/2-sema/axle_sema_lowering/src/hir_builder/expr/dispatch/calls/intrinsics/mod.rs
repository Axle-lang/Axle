//! A written callee the compiler interprets rather than resolves.
//!
//! These names look like calls and are not: each mints a stamped HIR node or
//! reaches an FFI symbol directly, without a declaration to resolve against.
//! They file together because that is what they have in common — a name whose
//! meaning lives in this compiler, not in a class or a function table.
//!
//! [`primitives`] is the widest of them (a member name on a primitive type),
//! [`word_access`] the byte-order integer accesses, [`unchecked_index`] and
//! [`checked_narrow`] the two trusted narrowings, [`shared_call`] and
//! [`weak_call`] the `Shared` / `Weak` transitions, and [`async_call`] /
//! [`task_methods`] the two concurrency handle surfaces. [`vector_builtins`]
//! is the SIMD method and literal-list surface.

pub(crate) mod async_call;
pub(crate) mod checked_narrow;
pub(crate) mod integer_intents;
pub(crate) mod primitives;
pub(crate) mod shared_call;
pub(crate) mod task_methods;
pub(crate) mod unchecked_index;
pub(crate) mod vector_builtins;
pub(crate) mod weak_call;
pub(crate) mod word_access;

pub(crate) use primitives::lower_property_call;
