//! A raw-pointer index claims no bound it cannot back.
//!
//! `getelementptr inbounds` is a promise to LLVM, not a description of what was
//! emitted: on an index that can leave the allocation the optimiser may fold
//! against it, including deleting a bounds check a few instructions later — a
//! clean trap becomes a wrong read.
//!
//! A `ptr<T>` parameter addressed as a buffer has no length anywhere in the
//! program, so no guard is emitted for it. The promise used to be made anyway,
//! from a string the call site wrote. It is now withheld: the kernel takes an
//! `IndexProof`, and `Unbounded` routes to the GEP that claims nothing.
//!
//! Read as `LlvmRaw` at `-O0`, the module before the pass pipeline, so what is
//! asserted is sema and codegen's decision rather than the optimiser's.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/unsafe/ptr_index_claims_no_bound.axle";

/// `readByte`'s element GEP carries no `inbounds`, while the array-header GEPs
/// elsewhere in the module keep theirs — the kernel checks those at both ends,
/// so they are backed and this one is not.
#[test]
fn test_ptr_parameter_index_emits_a_gep_without_the_inbounds_promise() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("raw IR of the sample");
    let body = function_body(&ir, "readByte");
    assert!(
        body.contains("getelementptr"),
        "the address is still formed — only the promise is withheld:\n{body}"
    );
    assert!(
        !body.contains("inbounds"),
        "nothing bounds this index, so no `inbounds` may be claimed for it:\n{body}"
    );
}
