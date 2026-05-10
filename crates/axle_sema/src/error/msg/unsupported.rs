//! Diagnostics for HIR shapes that codegen doesn't yet lower.
//!
//! Sema's `checks::unsupported_features` walker fires these so the
//! user sees a span-pointed error at the source location, instead of
//! a blank `CodegenError::Unsupported` at link time. Codes E0700-
//! E0706 are reserved for "feature parsed + sema-typed but no LLVM
//! lowering yet"; codegen sites that previously emitted
//! `Err(unsupported(...))` for these variants now emit
//! `internal_err(*_LEAKED_PAST_SEMA)` so a sema-clean compilation
//! never reaches them. Audit `AXLE_HIR_AUDIT_REPORT.md` §4.6 / §6.1.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        lambda_not_implemented() = E0700,
        "lambdas / closures are not yet implemented",
        hint = "Use a top-level `fn` and pass it by name. \
                Lambda lowering (capture analysis + closure conversion) \
                is queued."
    );

    def_error!(
        async_block_not_implemented() = E0701,
        "`async {{ ... }}` blocks are not yet implemented at expression position",
        hint = "Use `spawn fn(args)` to schedule work on a worker thread \
                and `future.await()` to retrieve the result. \
                Inline `async` blocks require coroutine state-machine \
                lowering, which is queued."
    );

    def_error!(
        try_resources_not_implemented() = E0703,
        "`try (resource) {{ ... }}` (try-with-resources) is not yet implemented",
        hint = "Manage the resource manually — acquire before the try, \
                release in a `defer` or in a `catch (E e)` arm. RAII-style \
                resource cleanup is queued."
    );

    def_error!(
        unset_not_implemented() = E0704,
        "`unset(x)` is not yet implemented",
        hint = "Let the binding go out of scope at the end of its block; \
                explicit eager-unset semantics are pinned but not yet \
                lowered."
    );

    def_error!(
        nested_type_not_implemented(kind: &str) = E0705,
        "nested {kind} declaration inside a function body is not yet implemented",
        hint = "Move the type to module scope. Only nested `fn` is \
                lifted to a top-level item today; nested `class` / \
                `struct` / `interface` / `enum` are queued."
    );
}
