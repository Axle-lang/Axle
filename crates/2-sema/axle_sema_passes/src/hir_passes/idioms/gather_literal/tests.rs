//! The rewrite over the real front end: a list of sixteen reads of one local
//! table becomes a gather, and a list with one lane that is not such a read
//! stays the insert chain it was.

use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorOp;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::tests::analyze_code;

/// The lanes of the `u32x16` lists below.
const LANES: usize = 16;

/// The operations of every vector builtin called in `function` after the full
/// front end.
fn vector_ops_in(src: &str, function: &str) -> Vec<VectorOp> {
    struct Ops(Vec<VectorOp>);
    impl HirVisit for Ops {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                if let HirCallTarget::VectorBuiltin { op, .. } = &call.target {
                    self.0.push(*op);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let program = analyze_code(src).expect("the fixture compiles");
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture defines the function");
    let mut ops = Ops(Vec::new());
    ops.visit_block(&f.body);
    ops.0
}

/// A function building a `u32x16` from `lanes`, one source expression each,
/// over a local table of 64 words.
fn program_with_lanes(lanes: &[String]) -> String {
    format!(
        "fn pick(a : i32) : u32x16 {{
    let t : u32[64] = u32[64];
    return u32x16({});
}}
fn main() : i32 {{
    let v : u32x16 = pick(3);
    return 0;
}}
",
        lanes.join(", ")
    )
}

fn reads_at_offsets() -> Vec<String> {
    (0..LANES).map(|k| format!("t[a + {k}]")).collect()
}

#[test]
fn test_gather_literal_sixteen_reads_of_one_table_become_a_gather() {
    let ops = vector_ops_in(&program_with_lanes(&reads_at_offsets()), "pick");
    assert!(
        ops.contains(&VectorOp::Gather),
        "the list of reads must become a gather: {ops:?}"
    );
    assert!(
        !ops.contains(&VectorOp::LiteralConstruct),
        "the insert chain must be gone: {ops:?}"
    );
}

#[test]
fn test_gather_literal_fifteen_reads_and_a_constant_stay_a_literal_list() {
    let mut lanes = reads_at_offsets();
    lanes[LANES - 1] = "7".to_string();
    let ops = vector_ops_in(&program_with_lanes(&lanes), "pick");
    assert!(
        ops.contains(&VectorOp::LiteralConstruct),
        "a lane that reads nothing keeps the list as written: {ops:?}"
    );
    assert!(
        !ops.contains(&VectorOp::Gather),
        "no gather over a mixed list: {ops:?}"
    );
}

#[test]
fn test_gather_literal_reads_of_two_tables_stay_a_literal_list() {
    let src = "fn pick(a : i32) : u32x4 {
    let t : u32[64] = u32[64];
    let u : u32[64] = u32[64];
    return u32x4(t[a], t[a + 1], u[a + 2], t[a + 3]);
}
fn main() : i32 {
    let v : u32x4 = pick(3);
    return 0;
}
";
    let ops = vector_ops_in(src, "pick");
    assert!(
        !ops.contains(&VectorOp::Gather),
        "two buffers are not one gather: {ops:?}"
    );
}

/// The gather carries `[buffer, i0, …, i{L-1}]`, which is the shape codegen
/// reads: a rewrite that swapped a slot would read a lane index as the buffer
/// address. The op-presence tests above cannot see that.
#[test]
fn test_gather_literal_builds_the_call_buffer_first_and_one_index_per_lane() {
    struct GatherArguments {
        args: Option<Vec<HirExpr>>,
    }
    impl HirVisit for GatherArguments {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                if matches!(
                    &call.target,
                    HirCallTarget::VectorBuiltin {
                        op: VectorOp::Gather,
                        ..
                    }
                ) {
                    self.args = Some(call.args.clone());
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let program =
        analyze_code(&program_with_lanes(&reads_at_offsets())).expect("the fixture compiles");
    let pick = program
        .functions
        .iter()
        .find(|f| f.name == "pick")
        .expect("the fixture defines the function");
    let mut gather = GatherArguments { args: None };
    gather.visit_block(&pick.body);
    let args = gather.args.expect("the list became a gather");
    assert_eq!(args.len(), LANES + 1, "the buffer and one index per lane");
    assert!(
        matches!(&args[0].kind, HirExprKind::Local(_)),
        "the buffer is the first operand: {:?}",
        args[0].kind
    );
    assert!(
        args[1..].iter().all(|idx| idx.ty == HirType::I32),
        "every lane slot holds the index the source wrote: {:?}",
        args[1..].iter().map(|e| &e.ty).collect::<Vec<_>>()
    );
}

/// The rewrite runs before `len_source`: a dynamic buffer's count still lives
/// in its header, not as the constant a gather carries, so the list stays as
/// written rather than freeze a count a later re-binding could invalidate.
#[test]
fn test_gather_literal_dynamic_buffer_with_a_declared_count_stays_a_literal_list() {
    let lanes: Vec<String> = (0..LANES).map(|k| format!("t[{k}]")).collect();
    let src = format!(
        "fn pick() : u32x16 {{
    var t : u32[] = new u32[64];
    return u32x16({});
}}
fn main() : i32 {{
    let v : u32x16 = pick();
    return 0;
}}
",
        lanes.join(", ")
    );
    let ops = vector_ops_in(&src, "pick");
    assert!(
        !ops.contains(&VectorOp::Gather),
        "a header-counted buffer is not a gather: {ops:?}"
    );
}
