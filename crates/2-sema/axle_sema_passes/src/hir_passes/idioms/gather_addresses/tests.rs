//! The rewrite over the real front end: a list of four raw reads becomes a
//! gather over their addresses, and a list with a lane that does more than read,
//! or whose address another lane produces, stays the insert chain it was.

use axle_hir_core::vector::VectorOp;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::tests::analyze_code;

/// The reader every fixture shares: the whole body is one read of a word at the
/// address.
const READ_WORD: &str = "fn readWord(addr : i64) : u32 {
    unsafe {
        var word : ptr<u32> = addr as ptr<u32>;
        return *word;
    }
}
";

/// The operations of every vector builtin called in `function` after the full
/// front end, with the arguments of each.
fn vector_calls_in(src: &str, function: &str) -> Vec<(VectorOp, usize)> {
    struct Calls(Vec<(VectorOp, usize)>);
    impl HirVisit for Calls {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                if let HirCallTarget::VectorBuiltin { op, .. } = &call.target {
                    self.0.push((*op, call.args.len()));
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
    let mut calls = Calls(Vec::new());
    calls.visit_block(&f.body);
    calls.0
}

/// A function building a `u32x4` from `lanes`, one source expression each, with
/// the shared reader and a second callee that reads twice.
fn program_with_lanes(lanes: &[&str]) -> String {
    format!(
        "{READ_WORD}
fn readTwice(addr : i64) : u32 {{
    unsafe {{
        var word : ptr<u32> = addr as ptr<u32>;
        let first : u32 = *word;
        return first + *word;
    }}
}}
fn pick(a : i64) : u32x4 {{
    return u32x4({});
}}
fn main() : i32 {{
    let v : u32x4 = pick(0);
    return 0;
}}
",
        lanes.join(", ")
    )
}

const FOUR_READS: [&str; 4] = [
    "readWord(a)",
    "readWord(a + 4)",
    "readWord(a + 8)",
    "readWord(a + 12)",
];

#[test]
fn test_gather_addresses_four_raw_reads_become_a_gather_over_their_addresses() {
    let calls = vector_calls_in(&program_with_lanes(&FOUR_READS), "pick");
    assert!(
        calls.contains(&(VectorOp::GatherAddresses, FOUR_READS.len())),
        "the list of reads must become a gather over four addresses: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(op, _)| *op == VectorOp::LiteralConstruct),
        "the insert chain must be gone: {calls:?}"
    );
}

#[test]
fn test_gather_addresses_a_lane_calling_a_non_reader_stays_a_literal_list() {
    let mut lanes = FOUR_READS;
    lanes[2] = "readTwice(a + 8)";
    let calls = vector_calls_in(&program_with_lanes(&lanes), "pick");
    assert!(
        calls
            .iter()
            .any(|(op, _)| *op == VectorOp::LiteralConstruct),
        "a callee that does more than read keeps the list as written: {calls:?}"
    );
    assert!(
        !calls.iter().any(|(op, _)| *op == VectorOp::GatherAddresses),
        "no gather over a lane that is not a raw read: {calls:?}"
    );
}

#[test]
fn test_gather_addresses_an_address_read_from_an_earlier_lane_stays_a_literal_list() {
    let mut lanes = FOUR_READS;
    lanes[1] = "readWord(readWord(a) as i64)";
    let calls = vector_calls_in(&program_with_lanes(&lanes), "pick");
    assert!(
        !calls.iter().any(|(op, _)| *op == VectorOp::GatherAddresses),
        "an address that is itself a read is not independent of the lanes: {calls:?}"
    );
}

#[test]
fn test_gather_addresses_a_lane_that_reads_nothing_stays_a_literal_list() {
    let mut lanes = FOUR_READS;
    lanes[3] = "7";
    let calls = vector_calls_in(&program_with_lanes(&lanes), "pick");
    assert!(
        !calls.iter().any(|(op, _)| *op == VectorOp::GatherAddresses),
        "a mixed list is not a gather: {calls:?}"
    );
}
