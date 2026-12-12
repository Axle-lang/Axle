//! [`ParamPassing`]: how an argument crosses the call boundary into a parameter.

/// How an argument crosses the call boundary into a parameter.
///
/// A fact of the **signature alone** (the parameter's type, its `mut` / `own`
/// prefix and what kind of function declares it), so a direct call, a trait
/// call and the body that binds the parameter all read the same answer.
/// Stamped by `hir_passes::param_passing`, the pass that also hands each call
/// the address its argument names.
///
/// The default is [`ByValue`](ParamPassing::ByValue): a HIR built without the
/// pass keeps the aggregate-by-value convention, which is correct for every
/// call it also builds.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ParamPassing {
    /// The value itself is passed, so the callee works on its own copy.
    #[default]
    ByValue,
    /// A pointer to the caller's storage is passed and the callee reads and
    /// writes through it: a `mut` parameter of a struct type, whose writes —
    /// whole-value assignment included — must reach the caller.
    ByAddress,
}
