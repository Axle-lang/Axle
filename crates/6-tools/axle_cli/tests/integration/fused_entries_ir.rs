//! Whether the scalar-keyed container was laid out as one array of pairs.
//!
//! `instantiate::fuse_entries` is a layout decision, and a layout decision is
//! invisible in a program's output: the fused and unfused forms compute the same
//! answers and differ only in how many arrays a lookup touches. So the shape is
//! asserted on the emitted HIR — the instance's field list, which says it
//! directly — rather than inferred from a timing.
//!
//! Both directions are pinned, because the decision has to *decline* as well as
//! fire: a `string` key must stay struct-of-arrays, since its array carries a
//! per-element release the fused element does not model, and it is the layout
//! measurement prefers there anyway.

use super::support::{emit_hir, workspace_root};

/// `HashMap<i64, i64>` — both elements scalar, so the pair fuses.
const SCALAR: &str = "tests/samples/compile_pass/collections/hashmap_int_survives_a_rehash.axle";

/// `HashMap<string, i64>` — a pointer key, so the pair must **not** fuse.
const POINTER_KEY: &str = "tests/samples/compile_pass/ownership/hashmap_clones_its_string_key.axle";

/// The instance's field list, as `--emit=hir` prints it.
fn instance_fields(hir: &str, instance: &str) -> String {
    let needle = format!("name: \"{instance}\"");
    hir.lines()
        .find(|l| l.contains(&needle) && l.contains("Class {"))
        .unwrap_or_else(|| panic!("no `{instance}` instance in:\n{hir}"))
        .to_string()
}

/// A scalar pair becomes one `entries` array, and the two parallel arrays are
/// gone — checked by their absence, not only by the new field's presence, because
/// leaving them behind would mean the bodies still had two arrays to address.
#[test]
fn fused_entries_replaces_the_pair_for_a_scalar_key() {
    let hir = emit_hir(&workspace_root().join(SCALAR)).expect("HIR emit for the scalar map");
    let fields = instance_fields(&hir, "HashMap<i64, i64>");
    assert!(
        fields.contains("entries: HashMap<i64, i64>::Entry[]"),
        "a scalar key/value pair must be laid out as one array of entries:\n{fields}"
    );
    assert!(
        !fields.contains("keys:") && !fields.contains("values:"),
        "the two parallel arrays must be gone, not shadowed by the fused one:\n{fields}"
    );
    assert!(
        hir.contains("HashMap<i64, i64>::Entry\", fields: [k: i64, v: i64]"),
        "the entry struct is minted per instantiation, with the concrete element \
         types — that is what makes the array stride the pair's:\n{hir}"
    );
}

/// A pointer key declines: its array carries a per-element release that a fused
/// element would need *per field inside* the element.
#[test]
fn fused_entries_declines_a_pointer_key() {
    let hir = emit_hir(&workspace_root().join(POINTER_KEY)).expect("HIR emit for the string map");
    let fields = instance_fields(&hir, "HashMap<string, i32>");
    assert!(
        fields.contains("keys: string[]") && fields.contains("values: i32[]"),
        "a `string` key must stay struct-of-arrays:\n{fields}"
    );
    assert!(
        !fields.contains("entries:"),
        "nothing may be fused when one element needs a per-element release:\n{fields}"
    );
}
