//! What the decision journal says about where an array allocation landed, and
//! why it did not land somewhere cheaper.
//!
//! Every `new T[n]` and `T[N](v)` of a function files one tier line from the
//! router, and a buffer the frame could not hold files a second line naming the
//! premise it lacked. Read through the real front end: the allocation nodes are
//! found in the analysed program, then the journal is asked about those nodes
//! only, so a stdlib allocation never answers for a fixture.

use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_hir_core::stamp::Reason;
use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::{analyze_code, user_fn};

/// Where a decision about a `new T[n]` is anchored: the count expression.
/// A `T[N](v)` is anchored on the repeat expression itself.
struct AllocationNodes {
    found: Vec<HirNodeId>,
}

impl HirVisit for AllocationNodes {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::NewArray(array) => self.found.push(array.count.id),
            HirExprKind::ArrayRepeat { .. } => self.found.push(expr.id),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The tier lines the journal holds for the allocations of function `f` in
/// `source`, in the order they were filed. The fixture must allocate.
fn tier_lines(source: &str) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    let program = analyze_code(source).expect("the fixture compiles");
    let journal = recording.take();
    let mut nodes = AllocationNodes { found: Vec::new() };
    walk_hir_block(&mut nodes, &user_fn(&program, "f").body);
    assert!(!nodes.found.is_empty(), "the fixture allocates nothing");
    journal
        .into_iter()
        .filter(|decision| decision.subject == Subject::AllocationTier)
        .filter(|decision| {
            decision
                .node
                .is_some_and(|node| nodes.found.contains(&node))
        })
        .collect()
}

/// The refusals among `lines`, by blocker.
fn blockers(lines: &[Decision]) -> Vec<Blocker> {
    lines
        .iter()
        .filter_map(|line| match line.outcome {
            Outcome::Declined(blocker) => Some(blocker),
            Outcome::Applied(_) | Outcome::PassChangedProgram => None,
        })
        .collect()
}

const CONFINED_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = n;
    return b[0];
}
";

const RETURNED_BUFFER: &str = "fn f(n : i64) : i64[] {
    var b : i64[] = new i64[n];
    b[0] = n;
    return b;
}
";

const OWNING_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : string[] = new string[n];
    return b.length;
}
";

/// A fixed-size repeat of `value` over `COUNT` elements, indexed once and never
/// returned.
const REPEAT_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[COUNT] = i64[COUNT](VALUE);
    b[0] = n;
    return b[0];
}
";

fn repeat_of(count: u64, value: &str) -> String {
    REPEAT_BUFFER
        .replace("COUNT", &count.to_string())
        .replace("VALUE", value)
}

#[test]
fn test_tier_journal_a_confined_buffer_files_one_applied_line() {
    let lines = tier_lines(CONFINED_BUFFER);
    let [only] = lines.as_slice() else {
        panic!("one line per allocation expected: {lines:?}");
    };
    assert_eq!(only.outcome, Outcome::Applied(Reason::FrameConfinedBuffer));
    assert!(only.detail.contains("ArenaBump"), "{}", only.detail);
}

#[test]
fn test_tier_journal_an_escaping_buffer_names_the_frame_it_outlives() {
    let lines = tier_lines(RETURNED_BUFFER);
    assert_eq!(lines.len(), 2, "the tier and the frame verdict: {lines:?}");
    assert_eq!(
        blockers(&lines),
        [Blocker::SizeNotStatic, Blocker::EscapesFrame]
    );
}

#[test]
fn test_tier_journal_an_owning_element_names_what_it_owns() {
    let lines = tier_lines(OWNING_BUFFER);
    assert!(
        blockers(&lines).contains(&Blocker::ElementsOwnResources),
        "{lines:?}"
    );
}

#[test]
fn test_tier_journal_a_repeat_files_the_tier_its_size_routes_to() {
    let cases = [
        (512, "0", "StackAlloca"),
        (100_000, "0", "LibcZeroed"),
        (300_000, "0", "HugeZeroed"),
        (300_000, "5", "HugeUnzeroed"),
    ];
    for (count, value, tier) in cases {
        let lines = tier_lines(&repeat_of(count, value));
        let [only] = lines.as_slice() else {
            panic!("{tier}: one line per allocation expected: {lines:?}");
        };
        assert!(
            matches!(only.outcome, Outcome::Applied(_)),
            "{tier}: {only:?}"
        );
        assert!(only.detail.contains(tier), "{tier}: {}", only.detail);
    }
}
