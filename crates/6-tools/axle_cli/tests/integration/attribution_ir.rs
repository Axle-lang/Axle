//! The lowering attribution observes; it does not change what is emitted.
//!
//! The whole licence for this facility is that turning it on is invisible in
//! the output. Real debug info would answer the same question and would change
//! the IR for every build; this reads the builder's position and writes
//! nothing. That is a property, so it is a test: compile the same sample twice,
//! once with a recorder live, and require the two modules to be equal byte for
//! byte.
//!
//! Byte-identity alone would also hold for a recorder that observed nothing, so
//! the second half requires the log to be non-empty and — the part that matters
//! — requires an SSA name taken out of the emitted text to resolve back to a
//! HIR node. That is the join the whole facility exists to provide.

use axle_codegen::OptLevel;
use axle_codegen_lowering::attribution::{node_for_value, recorder};

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/relational_quotient_covered.axle";

#[test]
fn attribution_observes_without_changing_the_module() {
    let path = workspace_root().join(SAMPLE);
    let plain = emit_ir(&path, OptLevel::O1).expect("O1 emit without a recorder");

    let live = recorder().expect("nothing else is recording on this thread");
    let observed = emit_ir(&path, OptLevel::O1).expect("O1 emit with a recorder");
    let log = live.take();

    assert_eq!(
        plain, observed,
        "a module built while recording must be byte-identical to one built \
         without — the observer emits nothing"
    );

    // Without this, the identity above would hold for an observer that never
    // ran at all.
    assert!(
        !log.is_empty(),
        "the recorder must have attributed something"
    );

    // The join, end to end: a name printed in the IR resolves to the node that
    // produced it. Any named value from a recorded lowering will do — taking it
    // from the log and finding it in the text proves both directions agree.
    let sample_value = log
        .iter()
        .flat_map(|l| l.values.iter())
        .find(|v| plain.contains(&format!("%{v} ")))
        .cloned()
        .expect("at least one attributed value appears in the emitted text");
    assert!(
        node_for_value(&log, &sample_value).is_some(),
        "`%{sample_value}` is in the IR but resolves to no HIR node"
    );
}
