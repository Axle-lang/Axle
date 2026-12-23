//! One worker thunk per distinct launch shape, however many sites launch it.
//!
//! A thunk is a function of what it enters, what it does with the value, the
//! argument block's layout, and what it does with each argument once the target
//! returns, and of nothing else about the site; two sites agreeing on all four
//! share one body. Sites differing in any one need two: a handed and a lent
//! argument release differently after the call, and a shared body would release
//! the lent value or leak the handed one.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::DiscardedRelease;

use axle_codegen_llvm_kernel::ir::Function;

use super::args_plan::ArgsShape;
use crate::concurrency::frame::coro_create::MachineSite;

/// What a thunk enters.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ThunkTarget<'ctx> {
    /// A direct call of this function — a free function or a method.
    Function(Function<'ctx>),
    /// `new Class(args)` through this constructor.
    Constructor(Function<'ctx>, TypeId),
    /// The coroutine of this machine.
    MachineOnAStack(MachineSite),
}

/// What a thunk does with its target's value — the codegen reading of the
/// node's stamped `SpawnResult`, carrying the one input each fate needs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ResultFate {
    /// Widened into the slot as this type, for the consumer to narrow.
    Handed(HirType),
    /// Released in place, or left alone when there is no release.
    Discarded(Option<OwedRelease>),
}

/// The release a discarded result is owed, with the type that sizes it: a
/// `T[]`'s free reads its element type, and the thunk's key must tell two arrays
/// of different elements apart.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OwedRelease {
    pub(crate) release: DiscardedRelease,
    /// The result's type.
    pub(crate) ty: HirType,
}

/// Everything a thunk body is a function of.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThunkKey<'ctx> {
    pub(crate) target: ThunkTarget<'ctx>,
    pub(crate) result: ResultFate,
    pub(crate) args: ArgsShape<'ctx>,
}
