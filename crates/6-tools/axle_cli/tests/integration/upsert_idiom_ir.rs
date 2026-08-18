//! The fused lookup-then-update, counted on the emitted HIR.
//!
//! `tests/samples/compile_pass/collections/upsert_fusion_answers_the_same.axle`
//! checks that the fusion is *invisible* — every count it produces is asserted.
//! That is the correctness half, and it is the half that would still pass if the
//! fusion never happened: the program computes the same numbers either way.
//!
//! So the effect is asserted here, where it is visible. Counting is the point.
//! "A probe exists somewhere" passes on a build that fused nothing and on one
//! that fused a shape it should have refused; the sample is written so the
//! expected count is exact — three pairs may fuse, seven may not.

use super::support::{emit_hir, workspace_root};

/// The corpus sample this counts. Its three fusable pairs and its seven refusals
/// are the same file, so the assertions below are a difference rather than a
/// claim.
const SAMPLE: &str = "tests/samples/compile_pass/collections/upsert_fusion_answers_the_same.axle";

/// The companion sample: containers that declare every role and cannot be
/// called the way the rewrite calls them.
const SHAPES: &str = "tests/samples/compile_pass/collections/upsert_shape_refusals.axle";

/// The lowered HIR of `main` — the only function the samples' pairs live in.
fn main_hir() -> String {
    main_hir_of(SAMPLE)
}

fn main_hir_of(sample: &str) -> String {
    let hir = emit_hir(&workspace_root().join(sample)).expect("emit hir");
    let start = hir
        .find(": main {")
        .unwrap_or_else(|| panic!("no `main` in the emitted HIR:\n{hir}"));
    let rest = &hir[start..];
    let end = rest.find("\n    },").unwrap_or(rest.len());
    rest[..end].to_string()
}

/// Three pairs fuse, and only three. A fourth would mean a gate stopped
/// refusing — which the sample's own return codes would not catch, because a
/// wrongly-fused refusal case computes the same answer right up until the shape
/// it protects against actually occurs.
///
/// One of the three straddles an inert `if`, so the count also stands against
/// the opposite failure: a pass that only paired adjacent statements would find
/// two and miss the shape it was written for.
#[test]
fn test_upsert_fuses_exactly_the_eligible_pairs() {
    let hir = main_hir();
    let probes = hir.matches("let __slot").count();
    assert_eq!(
        probes, 3,
        "expected one probe per eligible pair and none for the five refused shapes — got {probes} in:\n{hir}"
    );
}

/// The user-declared container fuses too. This is the whole mechanism: `Tally`
/// spells none of its methods the way the stdlib does, and the compiler reads
/// only the `@upsert` roles it declared. An implementation that recognised the
/// pair by name would leave this one alone and still pass the test above.
#[test]
fn test_upsert_fuses_a_container_declared_in_user_code() {
    let hir = main_hir();
    assert!(
        hir.lines()
            .any(|l| l.contains("let __slot") && l.contains("Tally::")),
        "the probe of the user-declared container must be emitted — got:\n{hir}"
    );
}

/// The key copy lands on the insert path only.
///
/// It is `container_acquire` that inserts it, not this pass — but only because
/// this pass runs first and hands it a `put` already sitting inside the miss
/// arm. Asserted here because that ordering is the reason the fusion is worth
/// anything on a `HashMap<string, V>`: a copy per iteration would cost more than
/// the probe it saves.
#[test]
fn test_upsert_leaves_the_key_copy_on_the_miss_path() {
    let hir = main_hir();
    let indent = |l: &str| l.len() - l.trim_start().len();
    let lines: Vec<&str> = hir.lines().collect();

    // The fused counting loop, found by the probe binding this pass mints. Only
    // its clones are the claim: the sample's six refused pairs keep their own
    // unconditional copies, correctly, and counting those would fail whatever
    // the fusion did.
    let probe = lines
        .iter()
        .position(|l| l.contains("let __slot") && l.contains("HashMap"))
        .unwrap_or_else(|| panic!("no fused stdlib pair in:\n{hir}"));
    let body_indent = indent(lines[probe]);
    let end = lines[probe..]
        .iter()
        .position(|l| !l.trim().is_empty() && indent(l) < body_indent)
        .map_or(lines.len(), |off| probe + off);

    let clones: Vec<&&str> = lines[probe..end]
        .iter()
        .filter(|l| l.contains("__strtmp"))
        .collect();
    assert!(
        !clones.is_empty(),
        "the `string` key must still be copied when it is inserted — got:\n{hir}"
    );
    assert!(
        clones.iter().all(|l| indent(l) > body_indent),
        "the key copy must sit inside the miss arm, not on the path every iteration takes — got:\n{hir}"
    );
}

/// And a container whose declared `slot_write` is **not proven** slot-preserving
/// is refused — by name, so the exact count above cannot pass by refusing some
/// other shape instead.
///
/// `Audited` declares the same five roles as `Tally` and differs in one
/// statement: its `store` writes a whole field. That single difference is what
/// [`slot_preserving`](axle_sema) reads, and it is the only thing standing
/// between a declaration and a write through a stale index — the annotation
/// asserts nothing the compiler checks otherwise.
#[test]
fn test_upsert_refuses_a_container_whose_slot_write_is_unproven() {
    let hir = main_hir();
    assert!(
        !hir.lines()
            .any(|l| l.contains("let __slot") && l.contains("Audited::")),
        "`Audited::store` writes a whole field, so its container must not fuse — got:
{hir}"
    );
    assert!(
        hir.contains("Audited::"),
        "the sample must still drive the container, or the refusal above is vacuous — got:
{hir}"
    );
}

/// A container the rewrite cannot *call* is refused, whichever way the mismatch
/// runs.
///
/// `@upsert` names a role, not a signature, and the three addressed calls are
/// synthesised — nothing type-checks them before codegen does. `Swapped` takes
/// its slot second, which with `V = i64` no type distinguishes: fusing it writes
/// the two arguments the wrong way round and the sample answers 1. `Narrow`
/// takes one argument fewer, and fusing it ends the build in LLVM verification
/// with no span. Both must be left alone.
#[test]
fn test_upsert_refuses_a_container_it_cannot_call() {
    let hir = main_hir_of(SHAPES);
    for container in ["Swapped::", "Narrow::"] {
        assert!(
            !hir.lines()
                .any(|l| l.contains("let __slot") && l.contains(container)),
            "`{container}` cannot be called the way the rewrite emits, so it must not fuse — got:
{hir}"
        );
        assert!(
            hir.contains(container),
            "the sample must still drive `{container}`, or the refusal above is vacuous — got:
{hir}"
        );
    }
}
