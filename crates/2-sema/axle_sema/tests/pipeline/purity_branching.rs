//! `purity` classifying a body with branches and early returns, end to end
//! through the real front end. The unit tests of the classifier build the HIR by
//! hand; this one reads the summary off a lowered program, where `if` chains,
//! early `return`s and call composition arrive in the shapes sema produces.
//!
//! Each refusal is a twin of an accepted body: the same shape with one path that
//! writes, loops, recurses or calls something unsummarised. `InlineTrivial` is
//! off so each function keeps the body the fixture wrote.

use axle_hir::program::HirProgram;
use axle_hir_core::verdict::{MemoryEffect, PurityInfo};

use axle_sema::Transform;

use super::analyze_code_without_transforms;

const SOURCE: &str = r#"
@inline(never)
fn tap(buf : f32[], i : i32) : f32 {
    if (i < 0) { return buf[0]; }
    return buf[i] * 0.5 + buf[i + 1] * 0.5;
}

@inline(never)
fn sign(x : i32) : i32 {
    if (x < 0) { return -1; } else if (x > 0) { return 1; }
    return 0;
}

@inline(never)
fn poke(mut buf : f32[], i : i32) : f32 {
    if (i < 0) { buf[0] = 1.0; return 0.0; }
    return buf[i];
}

@inline(never)
fn spin(buf : f32[], n : i32) : f32 {
    var k : i32 = 0;
    while (k < n) { k = k + 1; }
    if (n < 0) { return buf[0]; }
    return buf[k];
}

@inline(never)
fn depth(buf : f32[], n : i32) : f32 {
    if (n <= 0) { return buf[0]; }
    return depth(buf, n - 1);
}

@inline(never)
fn viaPoke(mut buf : f32[], i : i32) : f32 {
    if (i < 0) { return 0.0; }
    return poke(mut buf, i);
}

@inline(never)
fn viaTap(buf : f32[], i : i32) : f32 {
    if (i < 0) { return 0.0; }
    return tap(buf, i);
}

fn main() : i32 {
    var buf : f32[] = new f32[4];
    let a : f32 = tap(buf, 0) + poke(mut buf, 1) + spin(buf, 2) + depth(buf, 1);
    let b : f32 = viaPoke(mut buf, 1) + viaTap(buf, 1);
    if (a + b < 0.0) {
        return 1;
    }
    return sign(2);
}
"#;

fn program() -> HirProgram {
    analyze_code_without_transforms(SOURCE, &[Transform::InlineTrivial])
        .expect("the fixture compiles")
}

fn summary_of(program: &HirProgram, name: &str) -> PurityInfo {
    let function = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no function named {name}"));
    program
        .purity
        .get(&function.id)
        .copied()
        .unwrap_or_default()
}

/// An early `return` around reads through a parameter is `argmem: read`, and
/// frees and synchronises nothing: the `if` around the read does not taint the body.
#[test]
fn test_purity_early_return_over_parameter_reads_is_arg_mem_read() {
    let tap = summary_of(&program(), "tap");
    assert_eq!(tap.memory_effect, MemoryEffect::ArgMemRead);
    assert!(tap.no_free && tap.no_sync);
}

/// An `else if` chain that only returns literals touches no memory.
#[test]
fn test_purity_else_if_chain_of_literals_is_memory_none() {
    assert_eq!(
        summary_of(&program(), "sign").memory_effect,
        MemoryEffect::None
    );
}

/// A path that stores an element taints the function, though the other path
/// only reads.
#[test]
fn test_purity_branch_that_stores_an_element_stays_unknown() {
    assert_eq!(
        summary_of(&program(), "poke").memory_effect,
        MemoryEffect::Unknown
    );
}

/// A loop keeps the function `Unknown`: it may never end.
#[test]
fn test_purity_body_with_a_loop_stays_unknown() {
    assert_eq!(
        summary_of(&program(), "spin").memory_effect,
        MemoryEffect::Unknown
    );
}

/// A recursive body has no summary of its own to compose, so it is never
/// classified.
#[test]
fn test_purity_recursive_body_stays_unknown() {
    assert_eq!(
        summary_of(&program(), "depth").memory_effect,
        MemoryEffect::Unknown
    );
}

/// A call to a function that writes taints its caller on every path that
/// reaches it; a call to one that only reads composes as a read outside the
/// caller's own parameters.
#[test]
fn test_purity_call_in_a_branch_composes_the_callee_effect() {
    let program = program();
    assert_eq!(
        summary_of(&program, "viaPoke").memory_effect,
        MemoryEffect::Unknown
    );
    assert_eq!(
        summary_of(&program, "viaTap").memory_effect,
        MemoryEffect::ReadOnly
    );
}

/// What a reader reads, and the memory it may claim: LLVM's argument memory ends where a
/// pointer loaded from it begins.
#[test]
fn test_purity_claims_argument_memory_only_up_to_the_first_pointer() {
    const TYPES: &str = "class Leaf { pub v : i32; pub s : string; Leaf(v : i32, s : string) { self.v = v; self.s = s; } }
class Mid {
    pub leaf : Leaf; pub t : (i32, i32); pub g : i32[2]; pub xs : i32[];
    Mid(own leaf : Leaf) { self.leaf = leaf; self.t = (1, 2); self.g = [1, 2]; self.xs = new i32[2]; }
}
";
    let readers = [
        (
            "fn f(m : Leaf) : i32 { return m.v; }",
            MemoryEffect::ArgMemRead,
        ),
        (
            "fn f(m : Mid) : i32 { return m.t.0; }",
            MemoryEffect::ArgMemRead,
        ),
        (
            "fn f(m : Mid, i : i32) : i32 { return m.g[i]; }",
            MemoryEffect::ArgMemRead,
        ),
        (
            "fn f(xs : i32[2]) : i32 { return xs[0]; }",
            MemoryEffect::ArgMemRead,
        ),
        (
            "fn f(xs : i32[2]) : i32[2] { return xs; }",
            MemoryEffect::ArgMemRead,
        ),
        (
            "fn f(a : string, b : string) : bool { return a == b; }",
            MemoryEffect::ArgMemRead,
        ),
        (
            "fn f(a : i32, b : i32) : bool { return a == b; }",
            MemoryEffect::None,
        ),
        (
            "fn f(m : Mid) : i32 { return m.leaf.v; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(m : Mid) : i32 { return m.xs[0]; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(m : Shared<Mid>) : i32 { return m.leaf.v; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(xs : Leaf[2]) : i32 { return xs[0].v; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(xs : Leaf[]) : i32 { return xs[0].v; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(xs : i32[][]) : i32 { return xs[0][1]; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(m : Mid, k : i32) : i32 { return k == 0 ? m.leaf.v : 3; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(a : Leaf, b : Leaf) : bool { return a.s == b.s; }",
            MemoryEffect::ReadOnly,
        ),
        (
            "fn f(a : Leaf, b : string) : bool { return a.s == b; }",
            MemoryEffect::ReadOnly,
        ),
    ];
    for (reader, claimed) in readers {
        let source = format!("{TYPES}@inline(never)\n{reader}\nfn main() : i32 {{ return 0; }}");
        let program = analyze_code_without_transforms(&source, &[Transform::InlineTrivial])
            .expect("the fixture compiles");
        assert_eq!(summary_of(&program, "f").memory_effect, claimed, "{reader}");
    }
}

const ARGUMENT_TYPES: &str = "class Leaf { pub v : i32; pub s : string; Leaf(v : i32, s : string) { self.v = v; self.s = s; } }
class Mid {
    pub leaf : Leaf; pub t : (i32, i32); pub g : i32[2]; pub xs : i32[];
    Mid(own leaf : Leaf) { self.leaf = leaf; self.t = (1, 2); self.g = [1, 2]; self.xs = new i32[2]; }
}
";

/// The memory effect `f` claims, for `reader` as its body over the fixture classes.
fn claimed_effect_of(reader: &str) -> MemoryEffect {
    let source =
        format!("{ARGUMENT_TYPES}@inline(never)\n{reader}\nfn main() : i32 {{ return 0; }}");
    let program = analyze_code_without_transforms(&source, &[Transform::InlineTrivial])
        .expect("the fixture compiles");
    summary_of(&program, "f").memory_effect
}

/// Reads through an index or a fixed field stay in the storage the argument holds.
#[test]
fn test_purity_index_and_fixed_field_reads_claim_argument_memory() {
    let readers = [
        "fn f(xs : i32[2], i : i32) : i32 { return xs[i] + xs[0]; }",
        "fn f(m : Mid) : i32 { return m.t.1 + m.t.0; }",
        "fn f(a : Leaf, b : Leaf) : i32 { return a.v + b.v; }",
        "fn f(m : Leaf, k : i32) : i32 { if (k == 0) { return m.v; } return 3; }",
    ];
    for reader in readers {
        assert_eq!(
            claimed_effect_of(reader),
            MemoryEffect::ArgMemRead,
            "{reader}"
        );
    }
}

/// One read that crosses a pointer loaded from an argument makes the whole body a plain read.
#[test]
fn test_purity_one_pointer_hop_beside_argument_reads_claims_plain_read() {
    let readers = [
        "fn f(m : Mid) : i32 { return m.xs[0] + m.leaf.v; }",
        "fn f(m : Mid, i : i32) : i32 { return m.xs[i] + m.g[i]; }",
        "fn f(a : string, b : Leaf) : bool { return a == b.s; }",
        "fn f(m : Mid, k : i32) : i32 { return k == 0 ? m.leaf.v : m.t.0; }",
    ];
    for reader in readers {
        assert_eq!(
            claimed_effect_of(reader),
            MemoryEffect::ReadOnly,
            "{reader}"
        );
    }
}

/// A body that touches no pointer parameter claims no memory at all.
#[test]
fn test_purity_scalar_only_bodies_claim_no_memory() {
    let readers = [
        "fn f(a : i32, b : i32, c : i32) : i32 { return a * b - c; }",
        "fn f(flag : bool, k : i32) : i32 { return flag ? k : 0; }",
    ];
    for reader in readers {
        assert_eq!(claimed_effect_of(reader), MemoryEffect::None, "{reader}");
    }
}
