//! IR-text guard: a TBAA struct-path node for a stdlib class is named by the
//! module that **declares** the class, never by the class's bare name.
//!
//! The label is the only identity a type keeps once it leaves the compilation
//! that built it. A `TypeId` does not survive — it is minted in registration
//! order — and neither does a bare name: the stdlib compiles each `.axle`
//! module to its own bitcode blob, the blobs are merged, and LLVM unifies
//! metadata type nodes **by name**. Two modules declaring one class name would
//! hand the merged module a single node asserting that two unrelated layouts
//! are the same type, and every optimisation above `-O1` would believe it.
//!
//! No two stdlib classes share a name today, so nothing would go red on the
//! collision itself — which is why the guard is on the *discriminator*: a node
//! spelled with a stdlib class's bare name is a node that would have collided.
//! Before the module qualification every one of them was spelled that way.
//!
//! A user class needs no qualification and gets none: a user program is a
//! single compilation, where [`TbaaTree::struct_node`] already refuses a second
//! layout under a taken name. Only the merge has no such referee.
//!
//! Read on the **raw** (pre-pipeline) module: a field access that SROA promotes
//! to registers carries no `!tbaa` at all, so an optimised module would let a
//! vacuous pass stand in for a real one. `-O0` keeps the loads in memory.

use std::collections::HashSet;

use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// Crosses the stdlib's per-module merge: `ArrayList` and `StringBuilder` are
/// declared in two separate `.axle` modules, so the nodes this emits are the
/// ones the merge would have collapsed.
const SAMPLE: &str =
    "tests/samples/compile_pass/collections/arraylist_strings_joined_by_builder.axle";

/// The struct-path node labels in `ir`, without the `axle_struct.` prefix —
/// i.e. the identity each node claims.
fn struct_node_names(ir: &str) -> Vec<String> {
    const PREFIX: &str = "!\"axle_struct.";
    let mut out: Vec<String> = ir
        .match_indices(PREFIX)
        .filter_map(|(at, _)| {
            let rest = &ir[at + PREFIX.len()..];
            rest.find('"').map(|end| rest[..end].to_string())
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Every class name the stdlib metadata declares, and the module that declares
/// it — the set whose bare spellings must not reach the module.
fn stdlib_classes() -> HashSet<(String, String)> {
    StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("the embedded stdlib metadata must decode")
        .modules
        .iter()
        .flat_map(|m| {
            let path = m.path.clone();
            m.hir
                .classes
                .iter()
                .map(move |c| (path.clone(), c.name.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn test_stdlib_struct_tbaa_node_is_named_by_its_declaring_module() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("O0 emit of the chunked loopback sample");
    let names = struct_node_names(&ir);
    let declared = stdlib_classes();

    // Non-vacuity, twice over: a sample that emitted no struct-path node, or a
    // metadata blob that named no class, would pass every assertion below
    // without having compared anything.
    assert!(
        !names.is_empty(),
        "no `axle_struct.*` node in the emitted IR — the guard would be vacuous"
    );
    assert!(!declared.is_empty(), "stdlib metadata declares no class");

    // A node spelled with a stdlib class's bare name is one the merge could
    // collapse onto another module's class of that name.
    for name in &names {
        assert!(
            !declared.iter().any(|(_, class)| class == name),
            "`axle_struct.{name}` names a stdlib class with no declaring module"
        );
    }

    // And the qualification is the real one: at least one node must spell a
    // (module, class) pair the metadata actually declares, so a label that
    // merely *contains* a dot cannot satisfy the check above.
    assert!(
        names.iter().any(|name| {
            name.rsplit_once('.')
                .is_some_and(|(module, class)| declared.contains(&(module.into(), class.into())))
        }),
        "no node matched a declared (module, class) pair; found {names:?}"
    );
}
