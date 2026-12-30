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
//! It also decides nothing. Codegen may not derive a fact from HIR shape, but
//! reading `expr.id` to file a record is not deriving one, because
//! no emitted instruction depends on it. Turning the recorder on and off cannot
//! change the program — which is the same statement as the byte-identity test.
//!
//! # Nesting
//!
//! A lowerer runs its children before itself, so a child's record is filed
//! first and a parent's range contains its children's. A value therefore
//! belongs to the **first** record that claims it: the innermost node that
//! produced it. Consumers read the log in order and keep the first match.

use std::cell::RefCell;

use axle_common::journal::{Guard, Journal, JournalSlot};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::{Block, Instruction};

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
pub(crate) struct Mark<'ctx> {
    block: Option<Block<'ctx>>,
    last: Option<Instruction<'ctx>>,
}

/// Note where the builder is, before a lowerer runs.
pub(crate) fn mark<'ctx>(block: Option<Block<'ctx>>) -> Mark<'ctx> {
    Mark {
        block,
        last: block.and_then(|b| b.last_instruction()),
    }
}

/// File what `expr` emitted, given where the builder was before it ran.
///
/// Only the block the lowerer *ended* in is scanned. A lowerer that opened new
/// blocks (a branch, a loop) leaves earlier ones unattributed here — its
/// children claimed those, and a parent range that swept them up would file the
/// same value twice under two nodes.
pub(crate) fn note(expr: &HirExpr, before: Mark<'_>, after: Option<Block<'_>>) {
    if !recording() {
        return;
    }
    let Some(block) = after else {
        return;
    };
    // Same block: everything after the mark. A different block: everything in
    // it, since the lowerer opened it.
    let same = before.block == Some(block);
    let first = match (same, before.last) {
        (true, Some(i)) => i.next(),
        _ => block.first_instruction(),
    };
    let mut values = Vec::new();
    let mut cur = first;
    while let Some(inst) = cur {
        values.extend(inst.value_name());
        cur = inst.next();
    }
    if values.is_empty() {
        return;
    }
    LOG.push(Lowering {
        node: u32::from(expr.id),
        span_start: expr.span.start(),
        block: block.name(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn lowering(node: u32, values: &[&str]) -> Lowering {
        Lowering {
            node,
            span_start: 0,
            block: "entry".to_string(),
            values: values.iter().map(|v| (*v).to_string()).collect(),
        }
    }

    /// The innermost node is filed first, so when two records claim the same
    /// SSA name the earlier record is the answer. A reversed search would name
    /// the enclosing expression instead of the node that emitted the value.
    #[test]
    fn test_node_for_value_first_claiming_record_wins() {
        let log = [lowering(5, &["a", "b"]), lowering(9, &["b"])];
        assert_eq!(node_for_value(&log, "b"), Some(5));
        assert_eq!(node_for_value(&log, "a"), Some(5));
    }

    /// A name no record emitted answers `None`, never the node of a neighbour.
    #[test]
    fn test_node_for_value_unclaimed_name_is_none() {
        let log = [lowering(5, &["a"])];
        assert_eq!(node_for_value(&log, "missing"), None);
        assert_eq!(node_for_value(&[], "a"), None);
    }

    /// The join is on the whole SSA name. `idx.bounds.cmp` is a label prefix the
    /// printer extends with a counter, so a prefix match would attribute every
    /// bounds check in a function to one node.
    #[test]
    fn test_node_for_value_matches_the_whole_name_not_a_prefix() {
        let log = [lowering(7, &["idx.bounds.cmp3"])];
        assert_eq!(node_for_value(&log, "idx.bounds.cmp3"), Some(7));
        assert_eq!(node_for_value(&log, "idx.bounds.cmp"), None);
    }

    /// Observation is off outside a recorder, and the guard turns it on for
    /// exactly its own lifetime. A recorder that outlived its guard would leak
    /// records into the next compilation on the thread.
    #[test]
    fn test_recording_is_on_only_while_a_recorder_is_live() {
        assert!(!recording());
        let live = recorder().expect("a fresh thread is not recording");
        assert!(recording());
        drop(live);
        assert!(!recording());
    }

    /// A second recorder on one thread is refused, so an inner caller cannot
    /// take records from an outer compilation it never started.
    #[test]
    fn test_recorder_refuses_a_nested_recorder() {
        let outer = recorder().expect("first recorder starts");
        assert!(recorder().is_none(), "a nested recorder must be refused");
        assert!(outer.take().is_empty());
    }
}
