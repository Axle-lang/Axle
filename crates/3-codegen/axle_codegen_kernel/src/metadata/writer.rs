//! [`MdBuilder`] — the context, as the thing that builds and stamps metadata.
//!
//! The primitives beside this one each take a `&Context`, so a back end that
//! stamps metadata threads one through every function that does. That is how
//! `inkwell::context::Context` reaches a lowering module whose whole subject is
//! `!range` or `!align`, and the parameter never varies: there is one context
//! and it outlives the module. Carried as the receiver instead, it stops being
//! an argument at all, and the import that named it goes with it.
//!
//! The second thing it removes is the order every stamp repeats — build the
//! operands, build the node, resolve the kind, attach — in which the kind and
//! the node are chosen apart and paired only at the end. [`MdBuilder::stamp`]
//! takes both together, so a node cannot reach the wrong kind.
//!
//! Mechanism only, like the rest of the module: *which* metadata is stamped and
//! why it is sound stays the back end's (R-09).

use std::num::NonZeroU32;

use inkwell::context::Context as LlvmContext;
use inkwell::values::BasicMetadataValueEnum;

use axle_common::IntKind;

use crate::builder::int_type_of;
use crate::builder::sealed::Wraps;
use crate::context::Context;
use crate::ir::{Instruction, IrError, IrResult};
use crate::metadata::{branch_weights_node, kind_id, md_node, md_string, set_metadata, MdNode};

/// The refusal a contradicting stamp earns. Named against the *access*: the
/// node is well-formed and the instruction is the thing that cannot carry it,
/// so the fix is at the site that decided the access promises nothing.
const A_TYPE_CLAIM_ON_A_REINTERPRETING_ACCESS: &str =
    "stamp_bytes_type: an access stating byte alignment may not also state what type its bytes hold";

/// The byte-buffer door was handed a claim about elements wider than a byte:
/// that is the word type claimed of bytes, the reinterpretation
/// [`MetadataWriter::stamp_bytes_type`] refuses.
const A_WIDE_ELEMENT_CLAIM_ON_A_WORD: &str =
    "stamp_byte_type_on_word: the claim must name a one-byte element type";

/// One operand of a metadata node.
///
/// A newtype over inkwell's argument-position enum, which is also what a *call*
/// argument is: the two are unrelated in meaning and identical in spelling, so
/// nothing but a distinct type stops a node's operand list from being handed to
/// a call. Opaque on purpose — a back end builds these with [`MdBuilder`] and
/// never takes one apart.
#[derive(Debug, Clone, Copy)]
pub struct MdOperand<'ctx>(BasicMetadataValueEnum<'ctx>);

impl<'ctx> MdOperand<'ctx> {
    /// A node nested inside another node's operand list — how a TBAA tag names
    /// the type node it is contained in.
    pub(crate) fn of_node(node: inkwell::values::MetadataValue<'ctx>) -> Self {
        MdOperand(node.into())
    }

    /// The operand as inkwell spells it, for the two builders in this module
    /// family that hand a list to LLVM.
    pub(crate) fn llvm(&self) -> BasicMetadataValueEnum<'ctx> {
        self.0
    }
}

/// The LLVM context, as the receiver of the metadata operations.
///
/// `Copy` because it is one shared reference: a caller holds it beside the
/// value it is annotating and hands it down without ceremony.
#[derive(Debug, Clone, Copy)]
pub struct MdBuilder<'ctx> {
    ctx: &'ctx LlvmContext,
}

impl<'ctx> MdBuilder<'ctx> {
    /// Metadata built in `ctx`.
    pub fn new(ctx: &'ctx Context) -> Self {
        Self { ctx: ctx.llvm() }
    }

    /// A uniqued node `!{ operands… }`. An empty slice is the presence
    /// marker `!{}` that `!nonnull` / `!noundef` / `!invariant.load` attach as.
    pub fn node(self, operands: &[MdOperand<'ctx>]) -> MdNode<'ctx> {
        let raw: Vec<BasicMetadataValueEnum<'ctx>> = operands.iter().map(|o| o.0).collect();
        md_node(self.ctx, &raw)
    }

    /// An interned `!"text"` operand, for the nodes LLVM keys by name (a TBAA
    /// type descriptor, a loop hint).
    pub fn string(self, text: &str) -> MdOperand<'ctx> {
        MdOperand(md_string(self.ctx, text).into())
    }

    /// An integer operand of `kind`.
    ///
    /// The width belongs to the metadata's own shape rather than to the
    /// annotated value: LLVM reads `!align`'s alignment, `!dereferenceable`'s
    /// size and a TBAA tag's offset as `i64`, and a loop hint's count as `i32`,
    /// whatever the instruction underneath holds. Naming the kind at the site
    /// is the caller saying which of those it is writing.
    pub fn int_operand(self, kind: IntKind, value: u64) -> MdOperand<'ctx> {
        MdOperand(
            int_type_of(self.ctx, kind)
                .llvm()
                .const_int(value, false)
                .into(),
        )
    }

    /// The `i1` operand a loop hint's boolean property carries.
    ///
    /// Apart from [`Self::int_operand`] because an [`IntKind`] is a machine
    /// integer and `i1` is not one. Widening it to `i8` is not a near miss:
    /// LLVM's hint reader wants the bit and skips a property it cannot read.
    pub fn flag(self, value: bool) -> MdOperand<'ctx> {
        MdOperand(
            self.ctx
                .bool_type()
                .const_int(u64::from(value), false)
                .into(),
        )
    }

    /// An integer operand at an explicit bit width.
    ///
    /// Here the width *is* the annotated value's: `!range`'s endpoints are read
    /// at the loaded type's width, and an endpoint minted one width off states
    /// a different interval nothing downstream can tell from the intended one.
    /// `None` when LLVM holds no integer type that wide.
    pub fn int_operand_of_width(self, bits: NonZeroU32, value: u64) -> Option<MdOperand<'ctx>> {
        let ty = self.ctx.custom_width_int_type(bits).ok()?;
        Some(MdOperand(ty.const_int(value, false).into()))
    }

    /// The `!prof` branch-weight node; `taken` weights the true edge.
    pub fn branch_weights(self, taken: u32, not_taken: u32) -> MdNode<'ctx> {
        branch_weights_node(self.ctx, taken, not_taken)
    }

    /// Build `!{ operands… }` and attach it to `inst` under `kind`.
    ///
    /// The one door for a stamp whose node is built for this instruction and
    /// used nowhere else, which is every stamp but a TBAA tag's.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when LLVM refuses the attachment for
    /// this instruction and kind.
    pub fn stamp(
        self,
        inst: Instruction<'ctx>,
        kind: &str,
        operands: &[MdOperand<'ctx>],
    ) -> IrResult<()> {
        self.stamp_node(inst, kind, self.node(operands))
    }

    /// Attach an already-built `node` to `inst` under `kind` — the door for a
    /// node that is memoised and shared, where rebuilding it would lose the
    /// identity a consumer keys on (a TBAA tag, a loop hint).
    ///
    /// A node stating what type the annotated access's bytes hold goes through
    /// [`Self::stamp_bytes_type`] instead, which refuses the one access that
    /// may not carry it.
    ///
    /// # Errors
    /// As [`Self::stamp`].
    pub fn stamp_node(
        self,
        inst: Instruction<'ctx>,
        kind: &str,
        node: MdNode<'ctx>,
    ) -> IrResult<()> {
        set_metadata(inst.llvm(), kind_id(self.ctx, kind), node)
    }

    /// [`Self::stamp_node`] for a node that states **what type the annotated
    /// access's bytes hold** — that they are written and read at this type and
    /// at no other.
    ///
    /// Its own door because that claim is the one the assembled IR cannot hold
    /// beside the opposite: an access emitted through
    /// [`FnBuilder::store_unaligned`](crate::ir::FnBuilder::store_unaligned)
    /// or its load half has already stated that nothing bounds its address,
    /// and a caller that then states what the bytes hold has contradicted
    /// itself. LLVM believes both, and the contradiction resolves as a store
    /// the optimiser may delete — no diagnostic, and only under an optimiser
    /// that exploits it. Refused here rather than asked of each call site,
    /// because the sites are many and the rule is one
    /// ([`Instruction::reinterprets_bytes`]).
    ///
    /// Which LLVM kind carries the claim is the back end's to name; what the
    /// claim *is* is what this door knows (R-09).
    ///
    /// # Errors
    /// As [`Self::stamp`], plus [`IrError::Shape`](crate::ir::IrError::Shape)
    /// on an access that states byte alignment.
    pub fn stamp_bytes_type(
        self,
        inst: Instruction<'ctx>,
        kind: &str,
        node: MdNode<'ctx>,
    ) -> IrResult<()> {
        if inst.reinterprets_bytes() {
            return Err(IrError::shape_detail(
                A_TYPE_CLAIM_ON_A_REINTERPRETING_ACCESS,
                inst.text(),
            ));
        }
        self.stamp_node(inst, kind, node)
    }

    /// [`Self::stamp_bytes_type`] for a word access into a byte buffer, where
    /// the claim names the **byte** type — the type each of the bytes the word
    /// spans holds, and the one every other access to them states.
    ///
    /// What [`Self::stamp_bytes_type`] refuses on an unaligned access is the
    /// claim that its bytes hold the *access's own* type: a word type claimed
    /// of bytes tells the optimiser the byte accesses cannot see the word. The
    /// byte's own type is not reinterpreted by reading several bytes at once,
    /// and claiming it keeps the one thing the tag is for — a word store cannot
    /// reach a field of another type. `element_bytes` is the element size the
    /// caller vouches the node names; anything but one byte is the refused
    /// claim, and is refused here too.
    ///
    /// # Errors
    /// As [`Self::stamp`], plus [`IrError::Shape`](crate::ir::IrError::Shape)
    /// on an element wider than a byte.
    pub fn stamp_byte_type_on_word(
        self,
        inst: Instruction<'ctx>,
        kind: &str,
        node: MdNode<'ctx>,
        element_bytes: u32,
    ) -> IrResult<()> {
        if element_bytes != 1 {
            return Err(IrError::shape_detail(
                A_WIDE_ELEMENT_CLAIM_ON_A_WORD,
                inst.text(),
            ));
        }
        self.stamp_node(inst, kind, node)
    }
}
