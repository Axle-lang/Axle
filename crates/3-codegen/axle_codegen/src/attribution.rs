//! Which HIR node produced which emitted values.
//!
//! # Pipeline role
//!
//! "Why does this instruction exist" had no answer. The compiler emits no debug
//! info, and the label convention (`idx.bounds.cmp`) names a *kind* of lowering,
//! not a node — two bounds checks in one function are indistinguishable by
//! label. The decision journal says why a verdict was reached; nothing tied a
//! verdict to the instructions it produced.
//!
//! This records, per lowered node, the SSA names the lowerer emitted. The join
//! back from IR text is the name itself, which is already printed there:
//! `%idx.bounds.cmp3` in a dump leads to the node, the node leads to its span
//! and its decisions.
//!
//! # What it deliberately does not do
//!
//! It emits nothing. No metadata, no `!dbg`, no extra instruction, no changed
//! name — real debug info would answer the same question and would change the
//! IR for every build, which is the one thing this must not do. The observer
//! only reads what the builder already produced, and a compilation with the
//! recorder live must yield a byte-identical module. That property is a test,
//! not a claim.
//!
//! It also decides nothing. Codegen may not derive a fact from HIR shape
//! (CONV-001); reading `expr.id` to file a record is not deriving one, because
//! no emitted instruction depends on it. Turning the recorder on and off cannot
//! change the program — which is the same statement as the byte-identity test.
//!
//! # Nesting
//!
//! A lowerer runs its children before itself, so a child's record is filed
//! first and a parent's range contains its children's. A value therefore
//! belongs to the **first** record that claims it: the innermost node that
//! produced it. Consumers read the log in order and keep the first match.

use axle_common::journal::{Guard, Journal, JournalSlot};
use axle_hir::HirExpr;
use inkwell::values::InstructionValue;
use std::cell::RefCell;

/// One lowered node, and what it put in the module.
#[derive(Debug, Clone)]
pub struct Lowering {
    /// The `HirNodeId` that was lowered.
    pub node: u32,
    /// Byte offset of the node's source span, for a source-line answer.
    pub span_start: u32,
    /// The basic block the lowerer left the builder in.
    pub block: String,
    /// The SSA names emitted, in order. Value-less instructions (`store`,
    /// `br`) carry no name and are not listed — they are not what a reader
    /// points at when they ask about an IR line.
    pub values: Vec<String>,
}

thread_local! {
    /// `Some` while a [`Recorder`] is live on this thread.
    static SLOT: RefCell<Option<Vec<Lowering>>> = const { RefCell::new(None) };
}

/// The log itself. The borrow discipline and the destructor are
/// [`axle_common::journal`]'s; what belongs here is what a lowering *is*.
static LOG: Journal<Lowering> = Journal::new(&SLOT as &JournalSlot<Lowering>);

/// Whether this thread is recording. The dispatcher checks this before doing
/// any observation work at all.
pub fn recording() -> bool {
    LOG.recording()
}

/// A position in the module: the block the builder is in, and the last
/// instruction already there.
///
/// `None` outside a function body (a constant fold at module scope), which is
/// also the shape that makes the observation a no-op there.
pub struct Mark<'ctx> {
    block: Option<inkwell::basic_block::BasicBlock<'ctx>>,
    last: Option<InstructionValue<'ctx>>,
}

/// Note where the builder is, before a lowerer runs.
pub fn mark<'ctx>(block: Option<inkwell::basic_block::BasicBlock<'ctx>>) -> Mark<'ctx> {
    Mark {
        block,
        last: block.and_then(|b| b.get_last_instruction()),
    }
}

/// File what `expr` emitted, given where the builder was before it ran.
///
/// Only the block the lowerer *ended* in is scanned. A lowerer that opened new
/// blocks (a branch, a loop) leaves earlier ones unattributed here — its
/// children claimed those, and a parent range that swept them up would file the
/// same value twice under two nodes.
pub fn note(expr: &HirExpr, before: Mark<'_>, after: Option<inkwell::basic_block::BasicBlock<'_>>) {
    if !recording() {
        return;
    }
    let Some(block) = after else {
        return;
    };
    // Same block: everything after the mark. A different block: everything in
    // it, since the lowerer opened it.
    let same = before.block == Some(block);
    let first = if same {
        match before.last {
            Some(i) => i.get_next_instruction(),
            None => block.get_first_instruction(),
        }
    } else {
        block.get_first_instruction()
    };
    let mut values = Vec::new();
    let mut cur = first;
    while let Some(inst) = cur {
        if let Some(name) = inst.get_name().map(|n| n.to_string_lossy().into_owned()) {
            if !name.is_empty() {
                values.push(name);
            }
        }
        cur = inst.get_next_instruction();
    }
    if values.is_empty() {
        return;
    }
    LOG.push(Lowering {
        node: expr.id.0,
        span_start: expr.span.start(),
        block: block.get_name().to_string_lossy().into_owned(),
        values,
    });
}

/// Recording lowering attribution is live for as long as this is.
///
/// Nested recorders are refused rather than silently sharing a log, for the
/// same reason the decision journal refuses them.
pub type Recorder = Guard<Lowering>;

/// Begin recording, or `None` if this thread is already recording.
pub fn recorder() -> Option<Recorder> {
    LOG.begin()
}

/// The node that produced the SSA value named `value`, if any.
///
/// The **first** record claiming it wins — that is the innermost node, since a
/// lowerer files its children before itself.
pub fn node_for_value(log: &[Lowering], value: &str) -> Option<u32> {
    log.iter()
        .find(|l| l.values.iter().any(|v| v == value))
        .map(|l| l.node)
}
