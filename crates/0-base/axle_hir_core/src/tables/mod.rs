//! Static lookup tables over HIR domains — the `BuiltinId` → name table,
//! the primitive-type method table, the integer intent-method table (what an
//! overflow means), the libm-symbol → `@llvm` intrinsic
//! table, the libm-symbol → vector-kernel table, and the atomic-cell method →
//! hardware atomic table.
//!
//! Pure data, read across the sema/codegen boundary; kept apart from the HIR
//! model and its walks.

pub mod atomics;
pub mod builtin_properties;
pub mod builtins;
pub mod integer_intents;
pub mod intrinsics;
pub mod primitive_methods;
pub mod vector_math;
