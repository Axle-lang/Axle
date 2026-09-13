//! An instruction in the IR, as opposed to the value it computes.
//!
//! An attribute or a metadata node does not attach to a value — it attaches to
//! the instruction that produced one. LLVM blurs the two because an
//! instruction *is* a value there, which is how a `!range` ends up asked of a
//! constant no instruction computed, and silently dropped. These two types say
//! which question is being asked.
//!
//! Both come from an emission or from a fallible read
//! ([`Value::instruction`](crate::ir::Value::instruction)), never from an
//! assumption.

use inkwell::values::{AnyValue, CallSiteValue, InstructionValue, ValueKind};

use super::sealed::Wraps;
use super::Value;

/// An instruction that is in the IR.
///
/// The carrier of every stamp: `annotate` takes one of these, so a caller who
/// only has a value has to go and prove an instruction produced it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Instruction<'ctx>(InstructionValue<'ctx>);

/// A call that is in the IR.
///
/// Distinct from [`Instruction`] because a call carries attributes an ordinary
/// instruction cannot — the per-argument ones, and the ones that only mean
/// something at a site.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct CallSite<'ctx>(CallSiteValue<'ctx>);

impl<'ctx> Instruction<'ctx> {
    /// The instruction after this one in its block, or `None` at the end.
    ///
    /// The step of an attribution walk: a lowerer marks the block's last
    /// instruction before it runs, and what it emitted is everything from the
    /// next one onwards.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        self.0.get_next_instruction().map(Self)
    }

    /// The name LLVM gave the value this computes, or `None` when it computes
    /// none — a store, a branch — or was left unnamed.
    #[must_use]
    pub fn value_name(self) -> Option<String> {
        self.0
            .get_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
    }

    /// Require the memory this instruction touches to be `bytes`-aligned.
    ///
    /// Narrowing what LLVM inferred from the *type*, for the one shape where
    /// the type says more than the address does: a lane bundle loaded through
    /// an element-aligned pointer. `false` when `bytes` is not a power of two,
    /// which LLVM refuses and which is a mistake one line up rather than a
    /// state of the module.
    pub fn set_alignment(self, bytes: u32) -> bool {
        self.0.set_alignment(bytes).is_ok()
    }

    /// The block this instruction is in, or `None` once it has been removed
    /// from one.
    #[must_use]
    pub fn block(self) -> Option<crate::ir::Block<'ctx>> {
        self.0.get_parent().map(crate::ir::Block::wrap)
    }

    /// This instruction as LLVM prints it — `%x = ashr i64 %a, %b`.
    ///
    /// The opcode as a *fact a test can assert*, without the crate publishing
    /// LLVM's opcode enum. What distinguishes `ashr` from `lshr` is exactly
    /// what the printed line says, and a comparison against the enum would be
    /// a comparison against the spelling this crate chose rather than the one
    /// the reader of a dump sees.
    #[must_use]
    pub fn text(self) -> String {
        self.0.print_to_string().to_string()
    }

    /// Remove this instruction when nothing reads what it computed; answer
    /// whether it was removed.
    ///
    /// The use check is the whole of the door. A peephole that bypassed an
    /// instruction knows it stopped reading it and not that nobody else did,
    /// and erasing a still-referenced one leaves a dangling use — IR only
    /// `verify()` rejects, one pass later, with nothing naming the site.
    /// Leaving it costs a dead instruction LLVM's own passes drop at `-O1`.
    pub fn erase_if_unused(self) -> bool {
        if self.0.get_first_use().is_some() {
            return false;
        }
        self.0.erase_from_basic_block();
        true
    }

    /// Detach this instruction from its block without destroying it.
    ///
    /// Test-only, for the same reason [`FnBuilder::position_before`] is: it is
    /// how a test *creates* the orphan state
    /// [`FnBuilder::with_position_after`] refuses, and a production site
    /// holding it could leave an instruction alive with no block to be in.
    #[cfg(test)]
    pub(crate) fn detach_from_block(self) {
        self.0.remove_from_basic_block();
    }
}

impl<'ctx> CallSite<'ctx> {
    /// The calling convention this *site* uses. See
    /// [`Function::call_convention`](crate::ir::Function::call_convention) —
    /// the two have to agree, and a mismatch is undefined behaviour rather than
    /// a diagnostic.
    #[must_use]
    pub fn call_convention(self) -> u32 {
        self.0.get_call_convention()
    }

    /// The instruction this call site is.
    ///
    /// One door over LLVM's two answers: a call that names an SSA value is
    /// reached through that value, and a void one is the instruction directly.
    /// A caller stamping metadata or reading a call's placement wants the
    /// instruction either way, and which of the two shapes it got is not a
    /// question about its own code.
    #[must_use]
    pub fn instruction(self) -> Option<Instruction<'ctx>> {
        match self.0.try_as_basic_value() {
            ValueKind::Basic(value) => super::downcast::instruction_of(Value::wrap(value)),
            ValueKind::Instruction(inst) => Some(Instruction::wrap(inst)),
        }
    }

    /// Mark this call as a tail call.
    ///
    /// A hint LLVM may act on: the caller's frame is dead at the call, so the
    /// callee may reuse it. The claim is the emitter's — a call whose
    /// arguments point into the frame being released is undefined behaviour,
    /// and nothing in the IR says they do not.
    pub fn mark_tail_call(self) {
        self.0.set_tail_call(true);
    }
}

impl<'ctx> Wraps<'ctx> for Instruction<'ctx> {
    type Llvm = InstructionValue<'ctx>;

    fn wrap(inst: InstructionValue<'ctx>) -> Self {
        Self(inst)
    }

    fn llvm(self) -> InstructionValue<'ctx> {
        self.0
    }
}

impl<'ctx> Wraps<'ctx> for CallSite<'ctx> {
    type Llvm = CallSiteValue<'ctx>;

    fn wrap(site: CallSiteValue<'ctx>) -> Self {
        Self(site)
    }

    fn llvm(self) -> CallSiteValue<'ctx> {
        self.0
    }
}

/// See [`super::value`]'s test adoption — a test names the instruction LLVM
/// handed it, which is the one adoption that is not an emission.
#[cfg(test)]
mod adopt_for_tests {

    use inkwell::values::{CallSiteValue, InstructionValue};

    use super::{CallSite, Instruction};

    impl<'ctx> From<InstructionValue<'ctx>> for Instruction<'ctx> {
        fn from(inst: InstructionValue<'ctx>) -> Self {
            Self(inst)
        }
    }

    impl<'ctx> From<CallSiteValue<'ctx>> for CallSite<'ctx> {
        fn from(site: CallSiteValue<'ctx>) -> Self {
            Self(site)
        }
    }
}
