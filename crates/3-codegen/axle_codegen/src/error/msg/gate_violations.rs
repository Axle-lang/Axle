//! Internal markers for HIR shapes that a sema gate should already have
//! rejected, plus the `super(...)` / `spawn` lowering preconditions.
//!
//! Every constant here surfaces as
//! [`crate::error::CodegenError::Internal`] at its codegen site. They
//! fire only when a sema check was bypassed (a test fixture that builds
//! HIR directly, or a sema regression) — users never see them in a
//! normal compilation, where `checks::unsupported_features` rejects the
//! same shapes with a pointed `E07xx` diagnostic.

// ── "Unlowered HIR variant leaked past sema" markers (E0700-E0705).

pub const LAMBDA_LEAKED_PAST_SEMA: &str =
    "HirExprKind::Lambda reached codegen — sema's `checks::unsupported_features` \
     should have rejected with E0700";
pub const ASYNC_BLOCK_LEAKED_PAST_SEMA: &str =
    "HirExprKind::AsyncBlock reached codegen — sema's `checks::unsupported_features` \
     should have rejected with E0701";
pub const DEFER_LEAKED_PAST_SEMA: &str =
    "HirStmtKind::Defer reached codegen — `hir_passes::drop_insertion` owns the \
     deferred body's schedule and emits it at every exit of its frame";
pub const NESTED_TYPE_LEAKED_PAST_SEMA: &str =
    "HirStmtKind::NestedItem(Type) reached codegen — sema's `checks::unsupported_features` \
     should have rejected with E0705";
pub const TRAIT_DISPATCH_NO_IMPLEMENTORS: &str =
    "HirCallTarget::TraitMethod reached codegen with an empty dispatch table — \
     sema's `trait_dispatch_rows` analysis and the type checker drifted";
pub const TRAIT_DISPATCH_ROW_TOO_SHORT: &str =
    "a class implementing this trait has fewer dispatch rows than the trait has \
     methods — sema's `trait_dispatch_rows` analysis fills one slot per method \
     of the contract, so the analysis and the type checker drifted";
pub const TRAIT_DISPATCH_NO_RECEIVER: &str =
    "trait dispatch call has no receiver argument — sema must prepend the \
     trait-typed receiver as the first HIR argument";
pub const TRAIT_DISPATCH_RECEIVER_NOT_PTR: &str =
    "trait dispatch receiver lowered to a non-pointer value — the trait-typed \
     receiver must be an object pointer; sema and codegen drifted";

// ── `super(...)` lowering — see `hir_codegen::expr::super_call`.

pub const SUPER_TARGET_UNRESOLVED_LEAKED_PAST_SEMA: &str =
    "internal: super(...) reached codegen with no base constructor resolved — \
     sema's `hir_builder::stmt::super_call::super_call` reports every unresolved site \
     (E0001, E0040, E0041), so the node and its `base_ctor` field drifted";

// ── `Shared` transitions — see `hir_codegen::alloc::transitions`.

pub const SHARED_TRANSITION_NON_CLASS_LEAKED_PAST_SEMA: &str =
    "internal: `share` / `unshare` reached codegen with a payload \
     that is not a class — sema's \
     `expr::dispatch::calls::intrinsics::shared_call` refuses it \
     with E0039";

// ── `spawn` lowering — see `hir_codegen::concurrency::spawn` (E0710-E0713).

pub const SPAWN_HANDLE_CLASS_METHOD_LEAKED_PAST_SEMA: &str =
    "internal: spawn on stdlib handle-class method reached codegen — sema E0711 should have rejected it";
pub const SPAWN_TARGET_NOT_DIRECT_LEAKED_PAST_SEMA: &str =
    "internal: spawn on a non-direct call target reached codegen — sema E0713 should have rejected it";
pub const SPAWN_HANDLE_CLASS_CTOR_LEAKED_PAST_SEMA: &str =
    "internal: spawn on stdlib handle-class constructor reached codegen — sema E0712 should have rejected it";
pub const SPAWN_CLASS_NO_CTOR_LEAKED_PAST_SEMA: &str =
    "internal: spawn's constructor lookup found no ctor on the class — sema \
     synthesises one for every class, so the class and ctor tables drifted";
pub const SPAWN_ROOT_LOCAL_UNKNOWN: &str =
    "internal: a spawn's handed root names a local the function's table does not hold — \
     the stamp and the body drifted";
pub const SPAWN_NOT_DIRECT_CALL_LEAKED_PAST_SEMA: &str =
    "internal: spawn on a non-call / non-`new` expression reached codegen — sema E0713 should have rejected it";
pub const SPAWN_NATIVE_FN_LEAKED_PAST_SEMA: &str =
    "internal: spawn on an `extern \"C\"` function reached codegen — sema E0710 should have rejected it";
pub const SPAWN_CTOR_CLASS_LOOKUP_MISS: &str =
    "spawn ctor thunk: class id resolves to no HirTypeDef::Class — codegen \
     cannot stamp the __type_id slot without a class layout";
pub const SPAWN_CTOR_SHARED_BLOCK_RELEASE: &str =
    "internal: a `spawn new` site's unwind edge names the refcounted release — \
     the thunk allocates a plain heap block, so the stamp and the node drifted";
pub const SPAWN_FN_ID_OUT_OF_RANGE: &str =
    "internal: spawn target FunctionId out of range — the function table is \
     frozen by sema before codegen, so a missing entry is an upstream invariant break";
pub const NULLABLE_VALUE_NOT_IN_SLOT_SHAPE: &str =
    "internal: a value reached a `T | null` slot without the `{ present, value }`      pair its type promises — sema lowers every value against the slot it meets";
pub const NULLABLE_PAYLOAD_ALREADY_A_PAIR: &str =
    "internal: a value typed as a non-null payload reached a `T | null` slot      already wrapped — its HIR type and its lowered shape disagree";
