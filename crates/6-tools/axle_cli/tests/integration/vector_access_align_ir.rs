//! IR-text guard for the alignment a `<L x T>` access carries.
//!
//! `f32x8::load(buf, i)` takes a *free element* index, so the address is
//! `base + i·sizeof(elem)` and the alignment it is entitled to is
//! `gcd(align(base), sizeof(elem))` — the element's, since every backing
//! tier aligns the base to at least that. Both neighbouring answers are
//! wrong, and they fail in opposite directions: the vector's own alignment
//! is a claim `f32x8::load(buf, 1)` violates outright, while `1` is merely
//! false — no target can exploit it, and a strict-align one must legalise
//! one `<8 x double>` access into per-byte traffic to honour it.
//!
//! The sample carries both shapes because a single number proves nothing
//! here. The `i8x16` half is the SwissTable control-byte access, which is
//! *correctly* `align 1`; it has to stay that way through the same formula
//! rather than through a carve-out, so a change that hardcodes a number
//! reddens one half or the other whichever way it guesses.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/simd/vector_access_element_aligned.axle";

/// Vector memory ops in the module, as `(lane count, alignment)` pairs.
fn vector_access_aligns(ir: &str) -> Vec<(u32, u32)> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains("<8 x double>") || l.contains("<16 x i8>"))
        .filter(|l| l.starts_with("store ") || l.contains(" = load "))
        .filter_map(|l| {
            let lanes = if l.contains("<8 x double>") { 8 } else { 16 };
            // Metadata (`, !tbaa !N`) may follow the alignment.
            let (_, after) = l.rsplit_once("align ")?;
            let align = after.split(',').next()?.trim().parse().ok()?;
            Some((lanes, align))
        })
        .collect()
}

#[test]
fn vector_access_carries_the_element_alignment_not_one() {
    let ir = emit_ir(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("O1 emit of the vector alignment sample");
    let accesses = vector_access_aligns(&ir);

    let f64x8: Vec<u32> = accesses
        .iter()
        .filter(|(lanes, _)| *lanes == 8)
        .map(|(_, a)| *a)
        .collect();
    assert!(
        !f64x8.is_empty(),
        "the sample must emit `<8 x double>` accesses, or this guards nothing:\n{ir}"
    );
    assert!(
        f64x8.iter().all(|a| *a == 8),
        "an `f64x8` access over an `f64` buffer is 8-aligned for any index — \
         `align 1` there is a false statement a strict-align target pays for; \
         found {f64x8:?}"
    );

    // The discriminating half: the same rule must still answer `1` for a
    // byte-element buffer. A hardcoded alignment passes one of these two
    // assertions and fails the other, whichever constant it picks.
    let i8x16: Vec<u32> = accesses
        .iter()
        .filter(|(lanes, _)| *lanes == 16)
        .map(|(_, a)| *a)
        .collect();
    assert!(
        !i8x16.is_empty(),
        "the sample must emit `<16 x i8>` accesses, or the contrast is missing:\n{ir}"
    );
    assert!(
        i8x16.iter().all(|a| *a == 1),
        "an `i8x16` access over an `i8` buffer is only byte-aligned — claiming \
         more is the unsound direction; found {i8x16:?}"
    );
}
