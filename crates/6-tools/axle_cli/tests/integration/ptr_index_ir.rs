//! Indexing a `ptr<T>` reaches emission as a `getelementptr`.
//!
//! `buf[k]` on a typed raw pointer is the deref `*(buf + k)` at a
//! stride. The language could only spell it as an offset round trip
//! before — `(addr + k) as ptr<i8>`, i.e. `ptrtoint` / `add` /
//! `inttoptr` — which costs three instructions where one suffices and,
//! worse, destroys pointer provenance: an `inttoptr` result is opaque
//! to alias analysis, so every access through it blocks the
//! disambiguation the rest of the module relies on.
//!
//! Two failures hide behind a program that merely runs. A `ptr<T>`
//! binding keeps the buffer address in its own stack slot, so the
//! access must load that slot before it GEPs; an access that GEPs the
//! slot writes *and reads* the same wrong place and still agrees with
//! itself. The run-corpus samples cross access paths to make that
//! observable; this guard pins the other half — the instruction
//! actually emitted — because a correct exit code says nothing about
//! whether the provenance-destroying round trip came back.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const PARAM: &str = "tests/samples/compile_pass/unsafe/ptr_index_write_through_param.axle";

/// Every `ptr<i8>` index addresses the allocation directly, with no
/// integer round trip and no surviving stack slot.
///
/// The GEP carries no `inbounds`: a raw pointer parameter has no length,
/// so nothing bounds the index and the keyword would be a promise with
/// no proof behind it. The address is formed; the guarantee is not made.
#[test]
fn ptr_index_lowers_to_a_gep_and_not_an_integer_round_trip() {
    let ir = emit_ir(&workspace_root().join(PARAM), OptLevel::O1).expect("O1 emit ptr index");

    assert!(
        ir.contains("getelementptr i8, ptr %call"),
        "a `ptr<i8>` index must reach emission as an element GEP based on \
         the allocation itself, and without the `inbounds` no length \
         backs:\n{ir}"
    );
    assert_eq!(
        ir.matches("inttoptr").count(),
        0,
        "the index path must not reconstruct the address through an \
         integer — `inttoptr` is the provenance loss this form exists to \
         remove:\n{ir}"
    );
    // The discriminating half. An access that GEPs the *binding's slot*
    // instead of the pointer loaded out of it takes that alloca's
    // address, which blocks `mem2reg` from promoting it — so the slot
    // survives the O1 pipeline. No `alloca` anywhere is the observable
    // form of "the GEP base is the buffer".
    assert_eq!(
        ir.matches("alloca").count(),
        0,
        "no binding slot may survive: an `alloca` here means an index \
         GEP'd the slot holding the buffer address rather than the \
         buffer, which reads and writes the wrong memory:\n{ir}"
    );
}
