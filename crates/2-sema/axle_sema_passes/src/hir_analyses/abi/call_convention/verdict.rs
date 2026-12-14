//! What the convention analysis concludes about one function.
//!
//! Entry: a function and whether its address is taken. Exit: a
//! [`ConventionVerdict`] that names the edge keeping a function on the C
//! convention. The stamp ([`ConventionVerdict::convention`]) and the journal
//! line are read from the same value, so the two cannot disagree. When several
//! edges apply the first of the order below is the one named: the address, then a
//! foreign caller, then the function's kind.

use axle_hir_core::verdict::{CallConvention, FunctionAddress, HirFunctionKind};

use axle_hir::program::HirFunction;

/// The edge that keeps a function on the C convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keeper {
    /// Something holds the function's address: a dispatch row, a spawn target, a
    /// first-class value.
    AddressTaken,
    /// A native symbol the linker resolves, an `extern "C"` export, or the entry
    /// point the C runtime calls.
    ForeignCaller,
    /// A constructor, destructor or method, which `new`, `super(…)`, a
    /// scope-exit destructor and the dispatch switch call outside the call
    /// lowerer.
    NotAFreeFunction,
}

/// The convention a function may take, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConventionVerdict {
    /// Every caller is a direct call this program emits.
    Fast,
    /// An edge outside the direct calls keeps the C convention.
    KeepsC(Keeper),
}

impl ConventionVerdict {
    /// The verdict for `function`, whose address is `address`.
    pub(super) fn of(function: &HirFunction, address: FunctionAddress) -> Self {
        match address {
            FunctionAddress::Taken => ConventionVerdict::KeepsC(Keeper::AddressTaken),
            FunctionAddress::NotTaken => Self::of_untaken(function),
        }
    }

    fn of_untaken(function: &HirFunction) -> Self {
        let reachable_only_by_direct_calls =
            function.reachable_only_by_direct_calls(FunctionAddress::NotTaken);
        let called_only_through_the_call_lowerer = match function.kind {
            HirFunctionKind::Free => true,
            HirFunctionKind::Constructor { .. }
            | HirFunctionKind::Destructor { .. }
            | HirFunctionKind::Method { .. }
            | HirFunctionKind::StaticMethod { .. } => false,
        };
        match (
            reachable_only_by_direct_calls,
            called_only_through_the_call_lowerer,
        ) {
            (false, _) => ConventionVerdict::KeepsC(Keeper::ForeignCaller),
            (true, false) => ConventionVerdict::KeepsC(Keeper::NotAFreeFunction),
            (true, true) => ConventionVerdict::Fast,
        }
    }

    /// The convention this verdict stamps.
    pub(super) fn convention(self) -> CallConvention {
        match self {
            ConventionVerdict::Fast => CallConvention::Fast,
            ConventionVerdict::KeepsC(_) => CallConvention::C,
        }
    }
}
