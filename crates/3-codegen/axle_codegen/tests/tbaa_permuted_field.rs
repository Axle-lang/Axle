//! A struct's `!tbaa` descriptor must describe the struct it is attached to:
//! the leaf at each slot has to be the type that actually lives there.
//!
//! The layout permutes fields (sema's `field_layout` ranks by alignment), so
//! the declaration order and the emitted order are two different lists the
//! moment a field is moved. A descriptor built by indexing the *declaration*
//! list with a *physical* slot pairs one field's offset with another field's
//! type — and then every access tag under that node asserts disjointness
//! against a type that was never there, which is the one thing TBAA must never
//! be wrong about. `Mixed` is the smallest shape that is not its own
//! permutation: an `i8`, then an `i64`, then an `i8` — declared `i8, i64, i8`,
//! emitted `i64, i8, i8`.
//!
//! The scanner reads the real front end's module (`common::raw_ir_of`), so it
//! asserts agreement with sema rather than with a hand-built `HirProgram`.

mod common;

use std::cell::Cell;

use common::{merged_stdlib_metadata, raw_ir_of};

/// A struct whose alignment-ranked layout is not its declaration order, and a
/// body that writes and reads every field so the descriptor is not dead
/// metadata.
const MIXED: &str = r#"
struct Mixed {
    a : i8,
    w : i64,
    b : i8,
}

fn main() : i32 {
    let mut m = Mixed { a: 1, w: 2, b: 3 };
    m.a = 4;
    m.w = 5;
    m.b = 6;
    return (m.a as i32) + (m.w as i32) + (m.b as i32);
}
"#;

/// The alias class name each LLVM scalar element must be described by.
///
/// `i1` is a `bool` (an `i8` element is an `i8` field, and an array of bools
/// widens to `i8` — neither is a struct field here), and a pointer element is
/// any managed handle.
fn allowed_leaves(element: &str) -> Option<&'static [&'static str]> {
    Some(match element {
        "i1" => &["axle_bool"],
        "i8" => &["axle_i8", "axle_bool"],
        "i16" => &["axle_i16"],
        // A `char` is an `i32` in the body under its own alias class.
        "i32" => &["axle_i32", "axle_char"],
        "i64" => &["axle_i64"],
        "float" => &["axle_f32"],
        "double" => &["axle_f64"],
        "ptr" => &["axle_ptr"],
        _ => return None,
    })
}

/// The element type list of the emitted struct body for `name`, or `None` when
/// the body holds an inline aggregate — such a struct is not a flat list, so
/// there is no descriptor to agree with.
fn body_elements(ir: &str, name: &str) -> Option<Vec<String>> {
    let marker = format!("%T.{name} = type {{ ");
    let start = ir.find(&marker)? + marker.len();
    let end = ir[start..].find(" }")? + start;
    let body = &ir[start..end];
    let elements: Vec<String> = body.split(',').map(|e| e.trim().to_string()).collect();
    // Only a flat list of scalars has a descriptor to agree with: an inline
    // aggregate, or a named nested struct, is skipped rather than guessed at.
    if elements.iter().any(|e| allowed_leaves(e).is_none()) {
        return None;
    }
    Some(elements)
}

/// The `(leaf label, offset)` pairs of `!{!"axle_struct.<name>", …}`, in the
/// order the node lists them — which is physical slot order.
fn descriptor_pairs(ir: &str, name: &str) -> Option<Vec<(String, u64)>> {
    let marker = format!("!{{!\"axle_struct.{name}\",");
    let start = ir.find(&marker)? + marker.len();
    let end = ir[start..].find('}')? + start;
    let mut out = Vec::new();
    let mut it = ir[start..end].split(',');
    while let (Some(leaf), Some(offset)) = (it.next(), it.next()) {
        let leaf = leaf.trim();
        let offset = offset.trim();
        let label = match leaf.strip_prefix('!') {
            Some(id) => leaf_label(ir, id)?,
            // The inline `null` leaf (a `!{}`-shaped "any" entry) is not a
            // single-slot field; nothing to compare, so the test bails.
            None => return None,
        };
        out.push((label, offset.strip_prefix("i64 ")?.parse().ok()?));
    }
    Some(out)
}

/// The name a metadata id stands for, when it is a leaf the alias partition
/// knows (`axle_i32`, `axle_ptr`, …). A struct-typed leaf answers `None`.
fn leaf_label(ir: &str, id: &str) -> Option<String> {
    let marker = format!("!{id} = ");
    let start = ir.find(&marker)? + marker.len();
    let rest = &ir[start..];
    let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
    // A leaf prints as `!{!"axle_i64", !parent}` — the first quoted string.
    let open = line.find('"')? + 1;
    let close = line[open..].find('"')? + open;
    let name = &line[open..close];
    name.starts_with("axle_").then(|| name.to_string())
}

/// The descriptor describes the body, slot for slot.
fn assert_descriptor_agrees(ir: &str, name: &str) {
    let body = body_elements(ir, name).unwrap_or_else(|| panic!("no `%T.{name}` body emitted"));
    let descs = descriptor_pairs(ir, name)
        .unwrap_or_else(|| panic!("no `axle_struct.{name}` node emitted"));
    assert_eq!(
        body.len(),
        descs.len(),
        "{name}: the descriptor lists {} slots, the body has {}",
        descs.len(),
        body.len()
    );
    // Offsets must ascend: the descriptor is built in physical slot order, and
    // a descent would mean two entries are swapped.
    let offsets: Vec<u64> = descs.iter().map(|(_, o)| *o).collect();
    let mut sorted = offsets.clone();
    sorted.sort_unstable();
    assert_eq!(
        offsets, sorted,
        "{name}: descriptor offsets are not in physical order"
    );
    for (i, (element, (leaf, offset))) in body.iter().zip(&descs).enumerate() {
        let allowed = allowed_leaves(element)
            .unwrap_or_else(|| panic!("{name}: slot {i} has an unclassified type `{element}`"));
        assert!(
            allowed.contains(&leaf.as_str()),
            "{name}: slot {i} at offset {offset} is `{element}` in the emitted body, but \
             its TBAA leaf says `{leaf}`"
        );
    }
}

#[test]
fn test_tbaa_descriptor_describes_a_permuted_struct() {
    let ir = raw_ir_of(MIXED, &merged_stdlib_metadata()).expect("the sample must compile");
    assert_descriptor_agrees(&ir, "Mixed");
}

/// The same reading over every `compile_pass` sample: a descriptor that lies
/// about a slot is a miscompile waiting for an aliasing pass, and the corpus
/// is where the shapes nobody thought to write by hand show up.
#[test]
fn test_corpus_tbaa_descriptors_describe_their_structs() {
    let checked = Cell::new(0usize);
    common::sweep_corpus(|_name, ir| {
        // Every `!{!"axle_struct.X", …}` node in this module.
        let mut rest = ir;
        while let Some(at) = rest.find("!{!\"axle_struct.") {
            let after = &rest[at + "!{!\"axle_struct.".len()..];
            let Some(quote) = after.find('"') else { break };
            let struct_name = &after[..quote];
            if body_elements(ir, struct_name).is_some() {
                assert_descriptor_agrees(ir, struct_name);
                checked.set(checked.get() + 1);
            }
            rest = &after[quote..];
        }
    });
    assert!(
        checked.get() > 0,
        "no struct descriptor was examined — the gate would pass vacuously"
    );
}
