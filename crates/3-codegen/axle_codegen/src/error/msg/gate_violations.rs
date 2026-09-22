//! Internal markers for HIR shapes that a sema gate should already have
//! rejected, plus the `super(...)` / `spawn` lowering preconditions.
//!
//! Every constant here surfaces as
//! [`crate::error::CodegenError::Internal`] at its codegen site. They
//! fire only when a sema check was bypassed (a test fixture that builds
//! HIR directly, or a sema regression) — users never see them in a
//! normal compilation, where `checks::unsupported_features` rejects the
//! same shapes with a pointed `E07xx` diagnostic. Split out of
//! `invariants` to keep each message table under the file-length cap.

// ── "Unlowered HIR variant leaked past sema" markers.
//
// Sema's `checks::unsupported_features` rejects each of these with a
// pointed E0700-E0705 diagnostic. The codegen sites below fire
// `internal_err(*)` only in the event the check was bypassed (test
// fixture that builds HIR directly, or a sema regression that forgets
// to run the check) — users never see them in normal compilation.

pub const LAMBDA_LEAKED_PAST_SEMA: &str =
    "HirExprKind::Lambda reached codegen — sema's `checks::unsupported_features` \
     should have rejected with E0700";
pub const ASYNC_BLOCK_LEAKED_PAST_SEMA: &str =
    "HirExprKind::AsyncBlock reached codegen — sema's `checks::unsupported_features` \
     should have rejected with E0701";
pub const TRY_RESOURCES_LEAKED_PAST_SEMA: &str =
    "HirStmtKind::TryResources reached codegen — sema's `checks::unsupported_features` \
     should have rejected with E0703";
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

// ── `super(...)` lowering — see `hir_codegen::super_call`.

pub const SUPER_OUTSIDE_CLASS: &str = "super(...) outside of a class method (no enclosing class)";
pub const SUPER_BASE_MISSING: &str = "super(...) in a class with no base";

// ── `spawn` lowering — see `hir_codegen::concurrency::spawn`.

// The user-facing rejection for these shapes lives in sema
// (`checks::unsupported_features`, codes E0710..E0713). Codegen only
// reaches these constants if a HIR rejected by sema somehow leaks
// past — surfaced as an internal error so the regression is loud.
pub const SPAWN_HANDLE_CLASS_METHOD_LEAKED_PAST_SEMA: &str =
    "internal: spawn on stdlib handle-class method reached codegen — sema E0711 should have rejected it";
pub const SPAWN_TARGET_NOT_DIRECT_LEAKED_PAST_SEMA: &str =
    "internal: spawn on a non-direct call target reached codegen — sema E0713 should have rejected it";
pub const SPAWN_HANDLE_CLASS_CTOR_LEAKED_PAST_SEMA: &str =
    "internal: spawn on stdlib handle-class constructor reached codegen — sema E0712 should have rejected it";
pub const SPAWN_CLASS_NO_CTOR: &str = "spawn on a class with no constructor is not supported — \
     default-init isn't defined for concurrent construction";
pub const SPAWN_NOT_DIRECT_CALL_LEAKED_PAST_SEMA: &str =
    "internal: spawn on a non-call / non-`new` expression reached codegen — sema E0713 should have rejected it";
pub const SPAWN_NATIVE_FN_LEAKED_PAST_SEMA: &str =
    "internal: spawn on an `extern \"C\"` function reached codegen — sema E0710 should have rejected it";
pub const SPAWN_CTOR_CLASS_LOOKUP_MISS: &str =
    "spawn ctor thunk: class id resolves to no HirTypeDef::Class — codegen \
     cannot stamp the __type_id slot without a class layout";
pub const SPAWN_FN_ID_OUT_OF_RANGE: &str =
    "internal: spawn target FunctionId out of range — the function table is \
     frozen by sema before codegen, so a missing entry is an upstream invariant break";
