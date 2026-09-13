//! Function-level and parameter-level LLVM attribute derivers.
//!
//! These modules answer "which `nounwind` / `cold` / `noalias` /
//! `inlinehint` / runtime-helper attribute set does this function /
//! parameter deserve?" — never modify IR control flow.

pub mod call_conv;
pub mod inline_hint;
pub mod param_attrs;
pub mod pointee;
pub mod return_attrs;
pub mod runtime_attrs;

/// The attributes whose condition holds, from a table of
/// `(condition, attribute)` rows.
///
/// A table rather than a chain of `if`s: a condition added to the source is a
/// row added to the table, so the two stay the same length by construction.
pub(in crate::hir_codegen) fn holding<T>(
    rows: impl IntoIterator<Item = (bool, T)>,
) -> impl Iterator<Item = T> {
    rows.into_iter()
        .filter_map(|(holds, attr)| holds.then_some(attr))
}
