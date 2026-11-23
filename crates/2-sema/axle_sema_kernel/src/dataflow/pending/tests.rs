//! The pending-obligations engine over small hand-built graphs: each test is
//! one shape a launch-then-join body takes.

use super::*;
use crate::graph::build::{ExitRecording, Frontier, Jump, LoopPlan, Shape, StructuredBuilder};

const TASK: ObligationId = ObligationId(0);
const OTHER_TASK: ObligationId = ObligationId(1);

/// One node of a toy graph.
struct Toy {
    opened: Vec<ObligationId>,
    settled: Vec<ObligationId>,
    exit: ExitKind,
}

impl ObligationEffect for Toy {
    fn opened(&self) -> &[ObligationId] {
        &self.opened
    }

    fn settled(&self) -> &[ObligationId] {
        &self.settled
    }

    fn exit_kind(&self) -> ExitKind {
        self.exit
    }
}

fn nothing() -> Toy {
    Toy {
        opened: Vec::new(),
        settled: Vec::new(),
        exit: ExitKind::Normal,
    }
}

fn launch(task: ObligationId) -> Toy {
    Toy {
        opened: vec![task],
        ..nothing()
    }
}

fn join(task: ObligationId) -> Toy {
    Toy {
        settled: vec![task],
        ..nothing()
    }
}

fn throw() -> Toy {
    nothing()
}

type Builder = StructuredBuilder<Toy>;

fn leaf(builder: &mut Builder, from: &Frontier, payload: Toy) -> Frontier {
    builder
        .step(from, Shape::Leaf { payload })
        .expect("a leaf from a live frontier wires no caller-supplied id")
        .frontier()
}

fn terminate(builder: &mut Builder, from: &Frontier, payload: Toy) {
    builder
        .step(from, Shape::Terminator { payload })
        .expect("a terminator from a live frontier wires no caller-supplied id");
}

fn while_plan() -> LoopPlan<Toy> {
    LoopPlan {
        header: nothing(),
        guard_true: nothing(),
        guard_false: nothing(),
        exit_join: nothing(),
    }
}

fn verdict_of(cfg: &BuiltCfg<Toy>, tasks: &[ObligationId]) -> PendingVerdict {
    let flow = solve_pending(cfg).expect("a small graph converges");
    let owed = OpenObligations::of(tasks).expect("the ids fit the mask");
    flow.verdict(&owed)
}

/// `launch; if (c) { join } else { join }; return` — the join sits on both arms.
#[test]
fn test_solve_pending_a_join_on_every_branch_settles_at_the_exit() {
    let mut b = Builder::new();
    let start = leaf(&mut b, &Frontier::entry(), launch(TASK));
    let arms = b.open_branch(&start, nothing()).expect("live");
    let then_tail = leaf(&mut b, &arms.then_arm, join(TASK));
    let else_tail = leaf(&mut b, &arms.else_arm, join(TASK));
    let after = b
        .close_branch(&[then_tail, else_tail], nothing())
        .expect("both arms fall through");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let cfg = b.finish();
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::SettledAtEveryExit
    );
}

/// `launch; if (c) { join }; return` — one path reaches the exit still owing.
#[test]
fn test_solve_pending_a_join_missing_on_one_branch_is_pending_at_the_exit() {
    let mut b = Builder::new();
    let start = leaf(&mut b, &Frontier::entry(), launch(TASK));
    let arms = b.open_branch(&start, nothing()).expect("live");
    let then_tail = leaf(&mut b, &arms.then_arm, join(TASK));
    let after = b
        .close_branch(&[then_tail, arms.else_arm], nothing())
        .expect("both arms fall through");
    assert_eq!(b.record_exits(&after), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::StillPendingAt { .. }
    ));
}

/// `while (c) { launch }; join` — the second iteration launches over a task
/// nobody joined, and one join after the loop cannot account for both.
#[test]
fn test_solve_pending_a_launch_repeated_before_the_join_is_pending() {
    let mut b = Builder::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let body_tail = leaf(&mut b, &opening.body, launch(TASK));
    let after_loop = b
        .close_loop_with(opening.handle, &body_tail)
        .expect("the depth is unchanged");
    let tail = leaf(&mut b, &after_loop, join(TASK));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::StillPendingAt { .. }
    ));
}

/// `while (c) { launch; join }` — each iteration settles its own launch.
#[test]
fn test_solve_pending_a_launch_joined_inside_its_loop_body_settles() {
    let mut b = Builder::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let launched = leaf(&mut b, &opening.body, launch(TASK));
    let body_tail = leaf(&mut b, &launched, join(TASK));
    let after_loop = b
        .close_loop_with(opening.handle, &body_tail)
        .expect("the depth is unchanged");
    assert_eq!(b.record_exits(&after_loop), ExitRecording::Recorded);
    let cfg = b.finish();
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::SettledAtEveryExit
    );
}

/// `while (c) { launch; break }; join` — the `break` carries the open task to
/// the join after the loop.
#[test]
fn test_solve_pending_a_break_after_the_launch_still_reaches_the_join() {
    let mut b = Builder::new();
    let opening = b
        .open_loop(&Frontier::entry(), while_plan())
        .expect("the entry frontier is live");
    let launched = leaf(&mut b, &opening.body, launch(TASK));
    let broken = b
        .step(&launched, Shape::Jump(Jump::Break))
        .expect("inside a loop")
        .frontier();
    let after_loop = b
        .close_loop_with(opening.handle, &broken)
        .expect("the depth is unchanged");
    let tail = leaf(&mut b, &after_loop, join(TASK));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::SettledAtEveryExit
    );
}

/// `launch; launch; join` of one obligation — two instances, one settling.
#[test]
fn test_solve_pending_a_second_launch_before_the_join_is_pending() {
    let mut b = Builder::new();
    let first = leaf(&mut b, &Frontier::entry(), launch(TASK));
    let second = leaf(&mut b, &first, launch(TASK));
    let tail = leaf(&mut b, &second, join(TASK));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::StillPendingAt { .. }
    ));
}

/// `launch a; launch b; join a; join b` — two obligations are independent
/// bits, and a verdict reads only the ones it is asked about.
#[test]
fn test_solve_pending_two_obligations_are_judged_apart() {
    let mut b = Builder::new();
    let first = leaf(&mut b, &Frontier::entry(), launch(TASK));
    let second = leaf(&mut b, &first, launch(OTHER_TASK));
    let tail = leaf(&mut b, &second, join(TASK));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::SettledAtEveryExit
    );
    assert!(matches!(
        verdict_of(&cfg, &[OTHER_TASK]),
        PendingVerdict::StillPendingAt { .. }
    ));
}

/// A body that ends right after a launch owes the join at its own exit.
#[test]
fn test_solve_pending_a_launch_in_the_exit_node_is_pending_there() {
    let mut b = Builder::new();
    let tail = leaf(&mut b, &Frontier::entry(), launch(TASK));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::StillPendingAt { node: 0 }
    );
}

/// `launch; throw` — an unwinding exit is not the engine's to judge.
#[test]
fn test_solve_pending_an_unwinding_exit_owes_nothing() {
    let mut b = Builder::new();
    let start = leaf(&mut b, &Frontier::entry(), launch(TASK));
    terminate(
        &mut b,
        &start,
        Toy {
            exit: ExitKind::Unwinding,
            ..throw()
        },
    );
    let cfg = b.finish();
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::SettledAtEveryExit
    );
}

/// An obligation the mask cannot hold is a refusal, not a truncated answer.
#[test]
fn test_solve_pending_more_obligations_than_the_mask_holds_is_refused() {
    let too_wide = ObligationId(MAX_OBLIGATIONS as u32);
    let mut b = Builder::new();
    let tail = leaf(&mut b, &Frontier::entry(), launch(too_wide));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        solve_pending(&cfg),
        Err(PendingRefusal::TooManyObligations { obligation }) if obligation == too_wide
    ));
}

/// A descending transfer is its own refusal. Reddens if it is folded into
/// `NotConverged` (the old behaviour), which names a budget for a broken invariant.
#[test]
fn test_pending_a_descending_solve_is_refused_as_non_monotone_not_as_a_budget() {
    let descended = Solved::<Vec<Pending>>::NonMonotone { node: 3, round: 7 };
    assert_eq!(
        Pending::converged(descended),
        Err(PendingRefusal::NonMonotone { node: 3 })
    );
    let capped = Solved::<Vec<Pending>>::Capped {
        state: Vec::new(),
        rounds: 2,
        budget: 2,
    };
    assert_eq!(
        Pending::converged(capped),
        Err(PendingRefusal::NotConverged)
    );
}

/// A checked exit with no solved state is refused. Reddens if it is dropped
/// from the answer (the old `filter_map`), which would read the exit as settled.
#[test]
fn test_pending_an_exit_with_no_solved_state_is_refused_not_read_as_settled() {
    let mut b = Builder::new();
    let tail = leaf(&mut b, &Frontier::entry(), launch(TASK));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        PendingFlow::read(&cfg, &[]),
        Err(PendingRefusal::MissingExitState { node: 0 })
    ));
}

/// The widest id that fits is accepted: the cap is the mask's width, no less.
#[test]
fn test_solve_pending_the_last_obligation_the_mask_holds_is_accepted() {
    let widest = ObligationId(MAX_OBLIGATIONS as u32 - 1);
    let mut b = Builder::new();
    let tail = leaf(&mut b, &Frontier::entry(), launch(widest));
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(solve_pending(&cfg).is_ok());
}
