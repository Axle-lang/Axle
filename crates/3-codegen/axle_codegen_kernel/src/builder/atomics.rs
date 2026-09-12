//! How far an operation synchronises, and the two that say so.
//!
//! A narrowing of LLVM's vocabulary to the scopes a back end has a use for. A
//! fence takes no name: it is void-typed, so naming one is invalid IR, and a
//! parameter whose only legal value is `""` is a trap the door removes rather
//! than documents.

use inkwell::{AtomicOrdering, AtomicRMWBinOp};

use super::sealed::Wraps;
use super::{FnBuilder, Instruction, Int, IrResult, Pointer};

/// How strongly an atomic operation orders the memory around it.
///
/// The three this back end emits, out of LLVM's six. The two it omits are the
/// reason the type exists: `Unordered` and `NotAtomic` are what an
/// `atomicrmw` refuses, and naming them would be spelling a call LLVM rejects
/// several frames from the site that wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ordering {
    /// No ordering, only atomicity — a counter whose value nothing else is
    /// published through.
    Relaxed,
    /// Everything written before this is visible to whoever observes it.
    Release,
    /// Everything the matching release wrote is visible after this.
    Acquire,
}

impl Ordering {
    fn llvm(self) -> AtomicOrdering {
        match self {
            Ordering::Relaxed => AtomicOrdering::Monotonic,
            Ordering::Release => AtomicOrdering::Release,
            Ordering::Acquire => AtomicOrdering::Acquire,
        }
    }
}

/// The read-modify-write an `atomicrmw` performs.
///
/// The two a refcount needs. LLVM has a dozen; a back end that emits two has
/// no use for a type that can name ten it never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmwOp {
    /// Add the operand to what is there.
    Add,
    /// Subtract it.
    Sub,
}

impl RmwOp {
    fn llvm(self) -> AtomicRMWBinOp {
        match self {
            RmwOp::Add => AtomicRMWBinOp::Add,
            RmwOp::Sub => AtomicRMWBinOp::Sub,
        }
    }
}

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
    /// the target pointer, the integer operand, the operation and the
    /// ordering. The ordering must match the memory contract the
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
        op: RmwOp,
        ptr: Pointer<'ctx>,
        value: Int<'ctx>,
        ordering: Ordering,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let old =
            self.builder
                .build_atomicrmw(op.llvm(), ptr.llvm(), value.llvm(), ordering.llvm())?;
        old.set_name(name);
        Ok(Int::wrap(old))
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
    pub fn fence(&self, ordering: Ordering, scope: SyncScope) -> IrResult<Instruction<'ctx>> {
        self.emit(|b| b.build_fence(ordering.llvm(), scope.is_single_thread(), ""))
    }
}
