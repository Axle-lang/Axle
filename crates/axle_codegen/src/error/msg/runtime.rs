//! Runtime / ABI resolver / `super` / `this` diagnostics — codegen
//! invariants that involve the runtime or the implicit-receiver
//! plumbing.

/// `no binding for {role} …` — `AbiResolver::resolve_internal`
/// asked for a role the stdlib metadata doesn't carry.
pub fn no_abi_binding(role: impl std::fmt::Debug) -> String {
    format!(
        "no binding for {:?} in StdlibMetadata::internal_functions \
         — initialise ProgramCodegen with StdlibMetadata::with_defaults()",
        role
    )
}

/// `AbiResolver::resolve_runtime` was called with a key the resolver
/// doesn't know — typically a typo in `axle_common::abi::fn_name::*`.
/// Audit AUDIT_MAINTENANCE_AXLE_v2 § 13.2.11 — the previous
/// passthrough produced an unresolved LLVM symbol at link time
/// instead of a clean compile error.
pub fn unknown_runtime_key(key: &str) -> String {
    format!(
        "unknown runtime key `{}` — every key must be registered in \
         AbiResolver::resolve_runtime; check axle_common::abi::fn_name",
        key
    )
}

/// `spawn` argument's runtime size couldn't be statically
/// determined for the heap-alloc thunk path.
pub fn runtime_alloc_size_unknown(ty: impl std::fmt::Debug) -> String {
    format!("cannot compute sizeof({:?}) for runtime alloc", ty)
}

/// Runtime allocator (`__axle_alloc`, `__axle_arena_alloc`, …)
/// returned `void` instead of a pointer.
pub fn runtime_alloc_void(symbol: impl std::fmt::Display) -> String {
    format!("runtime allocator `{}` returned void", symbol)
}

/// `this` `ParamId` resolved at sema time but the codegen's
/// per-function `params` map doesn't carry it. Indicates the
/// HIR / codegen `current_this` invariants are out of sync.
pub fn this_param_not_in_map(param_id: impl std::fmt::Display) -> String {
    format!("`this` param id {} not found in params map", param_id)
}

/// `super(...)`'s synthesised `self` ParamId missing from
/// `cg.state.params`.
pub fn super_self_not_bound(id: impl std::fmt::Display) -> String {
    format!("super(...): self ParamId({}) not bound", id)
}

/// `super(...)` invoked in a class whose base class has no
/// constructor.
pub fn super_base_no_ctor(base_type_id: impl std::fmt::Display) -> String {
    format!(
        "super(...): base class TypeId({}) has no constructor",
        base_type_id
    )
}

/// LLVM target init failure during codegen bootstrap (rare —
/// usually means the host LLVM build is broken).
pub fn llvm_native_target_init(err: impl std::fmt::Display) -> String {
    format!("LLVM native target init failed: {}", err)
}
