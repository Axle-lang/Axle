//! Closure environment layout — the shape of the heap-allocated
//! environment a function value carries alongside its code pointer.
//!
//! Every Axle function value lowers to a uniform fat pointer
//! `{ ptr code, ptr env }`. `env` is null for a bare function or a
//! non-capturing lambda; a capturing closure (a later stage) points it
//! at a heap struct whose fields are the captured bindings. This type
//! describes that struct's field types so codegen can size and lay it
//! out. A [`HirFunction`](crate::HirFunction) whose `closure_env` is
//! `Some(_)` takes the env-leading calling convention: LLVM parameter 0
//! is the opaque `ptr env` (ignored when the function captures nothing),
//! and the real user parameters follow shifted by one.
//!
//! Stage 0 only ever stores [`ClosureEnvLayout::default`] (an empty
//! field list) — hoisted non-capturing lambdas carry the env-leading
//! ABI but read nothing from the environment.

use crate::ty::HirType;

/// The field types of a closure's captured environment, in capture
/// order. Empty for a non-capturing function value (the env pointer is
/// null and never dereferenced).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ClosureEnvLayout {
    /// LLVM-lowerable types of the captured bindings, in the order they
    /// are stored into the environment struct.
    pub field_tys: Vec<HirType>,
}
