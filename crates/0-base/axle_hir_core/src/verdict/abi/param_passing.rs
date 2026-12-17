//! [`ParamPassing`]: how an argument crosses the call boundary into a parameter.

/// How an argument crosses the call boundary into a parameter.
///
/// [`ByAddress`](ParamPassing::ByAddress) is a fact of the **signature alone**
/// (the parameter's type, its `mut` / `own` prefix and what kind of function
/// declares it), so a direct call, a trait call and the body that binds the
/// parameter all read the same answer. [`ByReadOnlyAddress`] is a fact of the
/// **body**: the callee's reads are all it does with the parameter, so only a
/// call that names the callee directly may hand it over this way. Both are
/// stamped by `hir_passes::param_passing`, the pass that also lends each call
/// the address its argument names; `hir_analyses::read_only_forwarding` then
/// says, per call, whether a read-only argument is a copy made for the call or
/// the caller's own incoming storage (`ReadOnlyArgSource`).
///
/// The default is [`ByValue`](ParamPassing::ByValue): a HIR built without the
/// pass keeps the aggregate-by-value convention, which is correct for every
/// call it also builds.
///
/// [`ByReadOnlyAddress`]: ParamPassing::ByReadOnlyAddress
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ParamPassing {
    /// The value itself is passed, so the callee works on its own copy.
    #[default]
    ByValue,
    /// A pointer to the caller's storage is passed and the callee reads and
    /// writes through it: a `mut` parameter of a struct type, whose writes —
    /// whole-value assignment included — must reach the caller.
    ByAddress,
    /// A pointer to storage nothing can write for the length of the call: the
    /// callee only reads the struct, so it sees the value the argument had at the
    /// call. The storage is a copy the caller makes for the call, or, when the
    /// argument is the caller's own read-only parameter read whole, the storage
    /// the caller itself was handed.
    ByReadOnlyAddress,
}

impl ParamPassing {
    /// Whether the parameter's LLVM slot holds a pointer to the struct rather
    /// than the struct itself.
    pub fn is_through_pointer(self) -> bool {
        match self {
            ParamPassing::ByValue => false,
            ParamPassing::ByAddress | ParamPassing::ByReadOnlyAddress => true,
        }
    }
}
