//! What a function's declaration may claim about the pointer it returns.
//!
//! Carried by [`crate::HirFunction`]; written by `hir_analyses::return_pointer_claim`
//! from the frame's nullness proof and the function's exception set, read by
//! codegen's return-attribute plan.

/// Whether the declaration may state `nonnull` and `noundef` on the returned
/// value.
///
/// Both are claims about the value a `ret` hands back. A pointer type is
/// non-null by construction except a `Shared<T>`, which a zeroed slot hands out
/// as null, so that type needs the frame's proof
/// ([`crate::PointerNullability::admits_nonnull_attr`]); and a function whose
/// body can raise has an unwind edge that returns `undef`, so it claims nothing
/// about the value at all.
///
/// The default is [`ReturnPointerClaim::Unclaimed`]: a wrong claim lets LLVM
/// fold the null guards the value's own operations keep, which is a fault at
/// the first null, while a withheld one costs the optimisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReturnPointerClaim {
    /// The declaration states neither attribute. The default.
    #[default]
    Unclaimed,
    /// The returned value is a non-null, defined pointer: `nonnull` and
    /// `noundef` hold, and the pointee's size may be stated with them.
    NonNull,
}
