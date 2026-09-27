//! Late-pass read-only checkers — they walk the lowered HIR and
//! emit diagnostics without mutating the program shape.
//!
//! Each submodule owns one diagnostic family:
//!
//! - [`aggregate_equality`] — `E0761` `==` on a value no comparison
//!   lowering can consume (a `struct`, a tuple, a `T[N]`, a vector).
//! - [`allocation_count`] — `E0762` for an allocation whose constant
//!   element count is negative or sizes a buffer past `u64`.
//! - [`closeable_check`] — `E0511` resource leak (a `Closeable`
//!   local that never observed a `close()` call).
//! - [`exception_check`] — `E0005` uncaught throw / catch type
//!   coverage.
//! - [`flow`] — `E0001` missing-return, `E0008/E0013`
//!   break/continue-outside-loop, `E0009` bare-return-from-non-void,
//!   bool-condition arity.
//! - [`ownership`] — `E0281` mut-never-mutated, the unconditional
//!   flow-sensitive `E0501..E0508` family (use-after-consume /
//!   -borrow / -free, conditional consume, refcount imbalance), and
//!   `E0513` borrow-escape (a `borrowed`/`mut` reference that outlives
//!   the owner that lent it). The counter-based `E0280` is retired in
//!   favour of the branch-aware E0501.
//! - [`range_check`] — `E0517` for-of/for-in over a non-Range
//!   iterable, and `E0518` for a `Range<T>` whose element `T` is not
//!   an integer (a floating-point range has no integer-stepped
//!   induction).
//! - [`return_type`] — return-type assignability against the
//!   function's declared return.
//! - [`trait_handle_dispatch`] — `E0610` for a trait some call dispatches
//!   through whose implementor is a stdlib handle class (an `i64` registry
//!   index, with no header for the dispatch switch to read).
//! - [`type_circuit`] — `E0001` for a `base` edge that crosses between
//!   the class and exception circuits, in either direction.

pub mod aggregate_equality;
pub mod allocation_count;
pub mod async_check;
pub mod catalogued_import;
pub mod closeable_check;
pub mod closure_capture;
pub mod ctor_field_init;
pub mod double_await;
pub mod enum_payload;
pub mod exception_check;
mod exception_taxonomy;
pub mod extern_layout;
pub mod flow;
mod harness;
pub mod main_present;
pub mod nullable_repr;
pub mod ownership;
pub mod range_check;
pub mod return_type;
pub mod trait_conformance;
pub mod trait_field_gate;
pub(crate) mod trait_handle_dispatch;
pub mod type_circuit;
pub mod unsupported_features;
pub mod value_trait_use;
mod zero_init_owner;

/// Shared fixtures for the `hir_checks` unit-test modules. Hosting the
/// one `(stmts, locals) -> HirFunction` builder here keeps the flow
/// and double-await test modules from each re-rolling their own copy.
#[cfg(test)]
pub(crate) mod test_support {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirLocal, HirStmt};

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
}
