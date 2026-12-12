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

use inkwell::values::{
    AnyValue, AnyValueEnum, CallSiteValue, InstructionOpcode, InstructionValue, ValueKind,
};

use super::downcast::operand_value;
use crate::annotate::attributes::ProvenAlignment;
use crate::builder::sealed::Wraps;
use crate::builder::Value;

/// An instruction that is in the IR.
///
/// The carrier of every stamp: `annotate` takes one of these, so a caller who
/// only has a value has to go and prove an instruction produced it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Instruction<'ctx> {
    llvm: InstructionValue<'ctx>,
}

/// A call that is in the IR.
///
/// Distinct from [`Instruction`] because a call carries attributes an ordinary
/// instruction cannot — the per-argument ones, and the ones that only mean
/// something at a site.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct CallSite<'ctx> {
    llvm: CallSiteValue<'ctx>,
}

impl<'ctx> Instruction<'ctx> {
    /// The instruction after this one in its block, or `None` at the end.
    ///
    /// The step of an attribution walk: a lowerer marks the block's last
    /// instruction before it runs, and what it emitted is everything from the
    /// next one onwards.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        self.llvm.get_next_instruction().map(|llvm| Self { llvm })
    }

    /// The name LLVM gave the value this computes, or `None` when it computes
    /// none — a store, a branch — or was left unnamed.
    #[must_use]
    pub fn value_name(self) -> Option<String> {
        self.llvm
            .get_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
    }

    /// Require the memory this instruction touches to be `proven`-aligned.
    ///
    /// Narrowing what LLVM inferred from the *type*, for the one shape where
    /// the type says more than the address does: a lane bundle loaded through
    /// an element-aligned pointer. The [`ProvenAlignment`] carries the operand's
    /// domain — a non-zero power of two LLVM can encode — so an `align 0` or
    /// `align 3` cannot reach LLVM. `false` means the instruction is not an
    /// alloca, load or store, which LLVM has no memory operand to align.
    pub fn set_alignment(self, proven: ProvenAlignment) -> bool {
        self.llvm.set_alignment(proven.bytes()).is_ok()
    }

    /// Does this instruction move bytes it promises nothing about?
    ///
    /// The mark is the instruction's own: a load or a store that moves a
    /// scalar wider than a byte while stating `align 1`. Every door that
    /// knows what the address holds lets LLVM take the type's own alignment,
    /// so only [`FnBuilder::load_unaligned`](crate::builder::FnBuilder::load_unaligned)
    /// and [`FnBuilder::store_unaligned`](crate::builder::FnBuilder::store_unaligned)
    /// produce that shape, and they produce it for one reason: the address is
    /// a byte offset the program computed, through a raw pointer.
    ///
    /// Read by the metadata door, which refuses to let such an access carry a
    /// claim about the type of its bytes. The two promises are one verdict —
    /// an alignment nothing bounds and an alias class nothing bounds — so a
    /// caller that drops one and states the other has contradicted itself, and
    /// the contradiction is a store the optimiser is licensed to delete.
    ///
    /// Asked of scalars alone: an aggregate move is `align 1` whenever its
    /// widest member is, which is a layout and not a de-alignment. No
    /// aggregate carries an alias tag either, so the exclusion costs nothing.
    #[must_use]
    pub fn reinterprets_bytes(self) -> bool {
        if self.llvm.get_alignment() != Ok(1) {
            return false;
        }
        let moved = match self.llvm.get_opcode() {
            InstructionOpcode::Load => Some(self.llvm.as_any_value_enum()),
            // A store computes nothing; what it moves is its first operand.
            InstructionOpcode::Store => self
                .llvm
                .get_operand(0)
                .and_then(operand_value)
                .map(|v| v.as_any_value_enum()),
            _ => None,
        };
        moved.is_some_and(wider_than_a_byte)
    }

    /// The block this instruction is in, or `None` once it has been removed
    /// from one.
    #[must_use]
    pub fn block(self) -> Option<crate::ir::Block<'ctx>> {
        self.llvm.get_parent().map(crate::ir::Block::wrap)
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
        self.llvm.print_to_string().to_string()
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
        if self.llvm.get_first_use().is_some() {
            return false;
        }
        self.llvm.erase_from_basic_block();
        true
    }

    /// `true` when this instruction is or consumes an exception-handling pad.
    ///
    /// The set that makes a personality function meaningful: a landing pad
    /// and its `invoke`, the `catchswitch` / `catchpad` / `cleanuppad` funclet
    /// forms and the `catchret` / `cleanupret` / `resume` that leave one. A
    /// body with none of these has no EH edge, so it needs no personality —
    /// Axle's polling exception model emits exactly none.
    #[must_use]
    pub fn is_eh_pad(self) -> bool {
        matches!(
            self.llvm.get_opcode(),
            InstructionOpcode::Invoke
                | InstructionOpcode::LandingPad
                | InstructionOpcode::CatchSwitch
                | InstructionOpcode::CatchPad
                | InstructionOpcode::CleanupPad
                | InstructionOpcode::CatchRet
                | InstructionOpcode::CleanupRet
                | InstructionOpcode::Resume
        )
    }

    /// Detach this instruction from its block without destroying it.
    ///
    /// Test-only, for the same reason [`FnBuilder::position_before`] is: it is
    /// how a test *creates* the orphan state
    /// [`FnBuilder::with_position_after`] refuses, and a production site
    /// holding it could leave an instruction alive with no block to be in.
    #[cfg(test)]
    pub(crate) fn detach_from_block(self) {
        self.llvm.remove_from_basic_block();
    }
}

impl<'ctx> CallSite<'ctx> {
    /// The calling convention this *site* uses. See
    /// [`Function::call_convention`](crate::ir::Function::call_convention) —
    /// the two have to agree, and a mismatch is undefined behaviour rather than
    /// a diagnostic.
    #[must_use]
    pub fn call_convention(self) -> u32 {
        self.llvm.get_call_convention()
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
        match self.llvm.try_as_basic_value() {
            ValueKind::Basic(value) => super::downcast::instruction_of(Value::wrap(value)),
            ValueKind::Instruction(inst) => Some(Instruction::wrap(inst)),
        }
    }

    /// A hint LLVM may act on: the caller's frame is dead at the call, so the
    /// callee may reuse it. The claim is the emitter's — a call whose
    /// arguments point into the frame being released is undefined behaviour,
    /// and nothing in the IR says they do not.
    pub fn mark_tail_call(self) {
        self.llvm.set_tail_call(true);
    }
}

impl<'ctx> Wraps<'ctx> for Instruction<'ctx> {
    type Llvm = InstructionValue<'ctx>;

    fn wrap(inst: InstructionValue<'ctx>) -> Self {
        Self { llvm: inst }
    }

    fn llvm(self) -> InstructionValue<'ctx> {
        self.llvm
    }
}

impl<'ctx> Wraps<'ctx> for CallSite<'ctx> {
    type Llvm = CallSiteValue<'ctx>;

    fn wrap(site: CallSiteValue<'ctx>) -> Self {
        Self { llvm: site }
    }

    fn llvm(self) -> CallSiteValue<'ctx> {
        self.llvm
    }
}

/// Is this a scalar value of more than eight bits?
///
/// The shapes an alias tag is ever attached to, minus the byte-wide ones whose
/// natural alignment already *is* one. An aggregate answers `false`: its
/// alignment is its layout's, not a claim anyone narrowed.
fn wider_than_a_byte(value: AnyValueEnum<'_>) -> bool {
    match value {
        AnyValueEnum::IntValue(v) => v.get_type().get_bit_width() > 8,
        AnyValueEnum::FloatValue(_) | AnyValueEnum::PointerValue(_) => true,
        AnyValueEnum::VectorValue(_) | AnyValueEnum::ScalableVectorValue(_) => true,
        AnyValueEnum::ArrayValue(_)
        | AnyValueEnum::StructValue(_)
        | AnyValueEnum::PhiValue(_)
        | AnyValueEnum::FunctionValue(_)
        | AnyValueEnum::InstructionValue(_)
        | AnyValueEnum::MetadataValue(_) => false,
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
            Self { llvm: inst }
        }
    }

    impl<'ctx> From<CallSiteValue<'ctx>> for CallSite<'ctx> {
        fn from(site: CallSiteValue<'ctx>) -> Self {
            Self { llvm: site }
        }
    }
}
