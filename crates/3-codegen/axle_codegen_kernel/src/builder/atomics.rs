//! How far an operation synchronises, and the two that say so.
//!
//! A narrowing of LLVM's vocabulary to the scopes a back end has a use for. A
//! fence takes no name: it is void-typed, so naming one is invalid IR, and a
//! parameter whose only legal value is `""` is a trap the door removes rather
//! than documents.

use inkwell::values::{InstructionValue, IntValue, PointerValue};
use inkwell::{AtomicOrdering, AtomicRMWBinOp};

use super::{FnBuilder, IrResult};

/// How far a fence synchronises.
///
/// A two-variant type rather than the `bool` LLVM's C API takes, because
/// `false` at a call site says nothing about which of the two it selects — and
/// the two differ by whether other threads observe the ordering at all, which
/// is the whole question a fence is emitted to settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncScope {
    /// Ordered against every thread in the system — what a handoff between
    /// threads needs.
    System,
    /// Ordered only against this thread, which constrains the compiler and
    /// costs no barrier instruction.
    SingleThread,
}

impl SyncScope {
    fn is_single_thread(self) -> bool {
        matches!(self, SyncScope::SingleThread)
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Emit an `atomicrmw <op> ptr, value <ordering>`, returning the value
    /// held at `ptr` **before** the operation (LLVM `atomicrmw` yields the
    /// old value). The kernel-guarded read-modify-write: the caller supplies
    /// the target pointer, the integer operand, and the `AtomicRMWBinOp` +
    /// `AtomicOrdering`. The ordering must match the memory contract the
    /// pointed-to location obeys — the kernel takes it verbatim and does not
    /// decide it (an inlined refcount bump, for one, must reuse the exact
    /// ordering its runtime counterpart uses, or a data race results).
    ///
    /// `ptr` must be aligned to `value`'s width and the width a power-of-two
    /// ≥ 8; both are enforced by inkwell and surface as a
    /// [`BuilderError`](inkwell::builder::BuilderError).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) (an operand width that is not a
    /// power-of-two ≥ 8, or an ordering invalid for a read-modify-write such
    /// as `NotAtomic` / `Unordered`).
    pub fn atomicrmw(
        &self,
        op: AtomicRMWBinOp,
        ptr: PointerValue<'ctx>,
        value: IntValue<'ctx>,
        ordering: AtomicOrdering,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        let old = self.builder.build_atomicrmw(op, ptr, value, ordering)?;
        old.set_name(name);
        Ok(old)
    }

    /// Emit a `fence` with the given ordering and synchronisation scope.
    ///
    /// It takes no name, and that is the point: a fence is void-typed, and
    /// naming a void instruction is invalid IR `module.verify()` rejects. A
    /// parameter whose only legal value is `""` is a trap the door removes
    /// rather than documents.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn fence(
        &self,
        ordering: AtomicOrdering,
        scope: SyncScope,
    ) -> IrResult<InstructionValue<'ctx>> {
        Ok(self
            .builder
            .build_fence(ordering, scope.is_single_thread(), "")?)
    }
}
