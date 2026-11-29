//! Late-pass read-only checkers — they walk the lowered HIR and emit
//! diagnostics without mutating the program shape.
//!
//! One submodule per diagnostic family, grouped by what the check is *about*:
//! `concurrency/` (the async-fn gates, closure capture, double-await),
//! `ctor_field_init/` (**E0740** — a constructor that may complete with a
//! non-nullable heap field unassigned), `exceptions/` (throw coverage,
//! circuit separation), `ffi/` (what may cross the C ABI), `flow/`
//! (control-flow validity and reachability), `ownership/` (a value escaped,
//! moved or closed through the wrong door), `traits/` (conformance and
//! dispatch) and `types/` (a value whose lowering the type model cannot
//! carry).
//!
//! A check with no sibling family — [`allocation_count`], [`main_present`],
//! [`unsupported_features`] — sits at this root, as do the shared mechanisms
//! [`harness`] (the per-function driver) and [`zero_init_owner`] (the
//! zero-init-owner predicate): mechanisms, not checks.
//!
//! The `pub use` re-exports below keep every `hir_checks::<name>` path
//! resolving: `hir_builder::pipeline` names each check through this module, and
//! the folder a check lives in is not its caller's concern.

pub mod concurrency;
pub mod ctor_field_init;
pub mod exceptions;
pub mod ffi;
pub mod flow;
pub mod ownership;
pub mod traits;
pub mod types;

pub mod allocation_count;
mod harness;
pub mod impl_target_shape;
pub mod impl_unsupported_call;
pub mod main_present;
pub mod unsupported_features;
mod zero_init_owner;

pub use concurrency::{async_check, closure_capture, double_await};
pub use exceptions::{exception_check, type_circuit};
pub use ffi::{bounded_foreign, catalogued_import, extern_layout};
pub use ownership::closeable_check;
pub(crate) use traits::trait_qualified_members;
pub(crate) use traits::trait_redeclared_methods;
pub use traits::{trait_conformance, trait_field_gate, value_trait_use};
pub use types::{
    aggregate_equality, carried_element_ops, enum_payload, nullable_repr, print_args, range_check,
    return_type, shared_value_type, window_contract,
};

pub(crate) use traits::{edge_arity, trait_handle_dispatch};

/// Shared fixtures for the `hir_checks` unit-test modules. Hosting the
/// one `(stmts, locals) -> HirFunction` builder here keeps the flow
/// and double-await test modules from each re-rolling their own copy.
#[cfg(test)]
pub(crate) mod test_support {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirLocal, HirStmt};

    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    /// Free `HirFunction` named `f` whose body is `stmts` and whose
    /// `locals` table is `locals` — the shape the flow / double-await
    /// checks need (a function carrying declared locals).
    pub(crate) fn fn_with_locals(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirFunction {
        let sp = Span::new(0, 1);
        HirFunction {
            name: "f".into(),
            body: HirBlock::new(stmts, sp),
            locals,
            span: sp,
            ..Default::default()
        }
    }

    /// The codes the front end refuses `source` with, one per diagnostic, in the
    /// order the pipeline reports them. Empty for an accepted source and for one
    /// that does not lex or parse, so an assertion of an exact refusal fails on a
    /// fixture that never reached the checks.
    pub(crate) fn refusals(source: &str) -> Vec<ErrorCode> {
        match analyze_code(source) {
            Ok(_) => Vec::new(),
            Err(errors) => errors.iter().map(|error| error.code).collect(),
        }
    }

    /// Whether the front end accepts `source`. A source that does not parse is
    /// not accepted, so an acceptance twin cannot pass on a fixture that never
    /// reached the checks.
    pub(crate) fn accepts(source: &str) -> bool {
        analyze_code(source).is_ok()
    }
}
