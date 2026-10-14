//! How far an operation synchronises, and the two that say so.
//!
//! A narrowing of LLVM's vocabulary to the scopes a back end has a use for. A
//! fence takes no name: it is void-typed, so naming one is invalid IR, and a
//! parameter whose only legal value is `""` is a trap the door removes rather
//! than documents.

use inkwell::{AtomicOrdering, AtomicRMWBinOp};

use super::sealed::Wraps;
use super::typed;
use super::{
    Cond, FnBuilder, Instruction, Int, IntRepr, IrError, IrResult, Pointer, Repr, Struct, Value,
};

/// `set_atomic_ordering` refused the ordering for the kind of access: a release
/// or acquire-release load, or an acquire or acquire-release store.
const ORDERING_REFUSED_FOR_ACCESS: &str =
    "an atomic load cannot release and an atomic store cannot acquire";
/// A fence was asked to order nothing.
const FENCE_ORDERING_REFUSED: &str =
    "a fence must acquire, release, acquire-release or be sequentially consistent";
/// The value a load door just emitted is not an instruction the ordering can be
/// set on.
const ACCESS_NOT_AN_INSTRUCTION: &str = "an atomic access is emitted as an instruction";

/// How strongly an atomic operation orders the memory around it.
///
/// The five this back end emits, out of LLVM's seven. The two it omits are the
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
    /// Both of the two above: a read-modify-write that publishes and observes.
    AcquireRelease,
    /// Both, and a single total order every thread agrees on across all such
    /// operations: the strongest, and the one a program that states no
    /// ordering of its own is owed.
    SequentiallyConsistent,
}

impl Ordering {
    fn llvm(self) -> AtomicOrdering {
        match self {
            Ordering::Relaxed => AtomicOrdering::Monotonic,
            Ordering::Release => AtomicOrdering::Release,
            Ordering::Acquire => AtomicOrdering::Acquire,
            Ordering::AcquireRelease => AtomicOrdering::AcquireRelease,
            Ordering::SequentiallyConsistent => AtomicOrdering::SequentiallyConsistent,
        }
    }

    /// The ordering a failed compare-exchange may carry: LLVM refuses a failure
    /// that releases, since a failed exchange writes nothing to publish.
    fn on_failure(self) -> Self {
        match self {
            Ordering::Release => Ordering::Relaxed,
            Ordering::AcquireRelease => Ordering::Acquire,
            Ordering::Relaxed | Ordering::Acquire | Ordering::SequentiallyConsistent => self,
        }
    }
}

/// The read-modify-write an `atomicrmw` performs.
///
/// The two a refcount needs and the exchange an atomic cell's `swap` is. LLVM
/// has a dozen; a back end that emits three has no use for a type that can name
/// nine it never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmwOp {
    /// Add the operand to what is there.
    Add,
    /// Subtract it.
    Sub,
    /// Replace what is there with the operand.
    Xchg,
}

/// What a compare-exchange answers: the value that was there, and whether it
/// was the expected one and so was replaced.
///
/// A named pair rather than a tuple: the two halves have different kinds and a
/// caller reading `.0` / `.1` would be guessing which.
#[derive(Debug, Clone, Copy)]
pub struct CmpxchgOutcome<'ctx> {
    /// The value held at the address before the operation.
    pub previous: Int<'ctx>,
    /// True when `previous` equalled the expected value and the replacement
    /// was stored.
    pub swapped: Cond<'ctx>,
}

impl RmwOp {
    fn llvm(self) -> AtomicRMWBinOp {
        match self {
            RmwOp::Add => AtomicRMWBinOp::Add,
            RmwOp::Sub => AtomicRMWBinOp::Sub,
            RmwOp::Xchg => AtomicRMWBinOp::Xchg,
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
    pub fn atomicrmw(
        &self,
        op: RmwOp,
        ptr: Pointer<'ctx>,
        value: Int<'ctx>,
        ordering: Ordering,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let old: Int<'ctx> =
            self.emit(|b| b.build_atomicrmw(op.llvm(), ptr.llvm(), value.llvm(), ordering.llvm()))?;
        old.llvm().set_name(name);
        Ok(old)
    }

    /// Emit an atomic `load` of `ty` from `ptr`, ordered by `ordering`.
    ///
    /// The load keeps the natural alignment of its type and is never narrowed
    /// to what allocated storage guarantees: an atomic access to an address
    /// less aligned than its width is not atomic, so the claim is the contract
    /// and `ptr` must honour it.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `ordering` releases, which a load cannot do.
    pub fn atomic_load(
        &self,
        ty: IntRepr<'ctx>,
        ptr: Pointer<'ctx>,
        ordering: Ordering,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let loaded: Value<'ctx> =
            self.emit(|b| b.build_load(Repr::from(ty).llvm(), ptr.llvm(), name))?;
        let inst = loaded
            .instruction()
            .ok_or_else(|| IrError::shape(ACCESS_NOT_AN_INSTRUCTION))?;
        inst.llvm()
            .set_atomic_ordering(ordering.llvm())
            .map_err(|_| IrError::shape(ORDERING_REFUSED_FOR_ACCESS))?;
        typed::same::<Int<'ctx>>(loaded)
    }

    /// Emit an atomic `store` of `value` at `ptr`, ordered by `ordering`.
    ///
    /// Alignment is the value type's own, as in [`Self::atomic_load`].
    ///
    /// # Errors
    /// [`IrError::Shape`] when `ordering` acquires, which a store cannot do.
    pub fn atomic_store(
        &self,
        ptr: Pointer<'ctx>,
        value: Int<'ctx>,
        ordering: Ordering,
    ) -> IrResult<Instruction<'ctx>> {
        let inst: Instruction<'ctx> = self.emit(|b| b.build_store(ptr.llvm(), value.llvm()))?;
        inst.llvm()
            .set_atomic_ordering(ordering.llvm())
            .map_err(|_| IrError::shape(ORDERING_REFUSED_FOR_ACCESS))?;
        Ok(inst)
    }

    /// Emit a `cmpxchg ptr, expected, replacement` and unpack its `{T, i1}`.
    ///
    /// One ordering names both halves: the failure ordering is derived from it
    /// ([`Ordering::on_failure`]), since LLVM refuses a failure that releases
    /// and no caller has a use for stating the weaker half apart.
    ///
    /// # Errors
    /// [`IrError::Builder`] when `expected` and `replacement` differ in width;
    /// [`IrError::Shape`] when LLVM's answer is not the `{T, i1}` pair.
    pub fn cmpxchg(
        &self,
        ptr: Pointer<'ctx>,
        expected: Int<'ctx>,
        replacement: Int<'ctx>,
        ordering: Ordering,
        name: &str,
    ) -> IrResult<CmpxchgOutcome<'ctx>> {
        let pair: Struct<'ctx> = self.emit(|b| {
            b.build_cmpxchg(
                ptr.llvm(),
                expected.llvm(),
                replacement.llvm(),
                ordering.llvm(),
                ordering.on_failure().llvm(),
            )
        })?;
        let previous = typed::same::<Int<'ctx>>(self.extract_field(pair, 0, name)?)?;
        let swapped = typed::same::<Int<'ctx>>(self.extract_field(pair, 1, name)?)?;
        Ok(CmpxchgOutcome {
            previous,
            swapped: Cond::assume(swapped),
        })
    }

    /// Emit a `fence` with the given ordering and synchronisation scope.
    ///
    /// It takes no name, and that is the point: a fence is void-typed, and
    /// naming a void instruction is invalid IR `module.verify()` rejects. A
    /// parameter whose only legal value is `""` is a trap the door removes
    /// rather than documents.
    ///
    /// # Errors
    /// [`IrError::Shape`] for [`Ordering::Relaxed`]: a fence orders other
    /// accesses, so one that orders nothing is invalid IR the verifier rejects
    /// far from this site.
    pub fn fence(&self, ordering: Ordering, scope: SyncScope) -> IrResult<Instruction<'ctx>> {
        if ordering == Ordering::Relaxed {
            return Err(IrError::shape(FENCE_ORDERING_REFUSED));
        }
        self.emit(|b| b.build_fence(ordering.llvm(), scope.is_single_thread(), ""))
    }
}
