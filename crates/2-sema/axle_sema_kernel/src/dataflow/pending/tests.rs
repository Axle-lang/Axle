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
    raise: RaiseMoment,
    left_by_a_raise: Vec<ObligationId>,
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

    fn raise_moment(&self) -> RaiseMoment {
        self.raise
    }

    fn opened_by_a_raise(&self) -> &[ObligationId] {
        &self.left_by_a_raise
    }
}

fn nothing() -> Toy {
    Toy {
        opened: Vec::new(),
        settled: Vec::new(),
        exit: ExitKind::Normal,
        raise: RaiseMoment::Never,
        left_by_a_raise: Vec::new(),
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
    let owed = OpenObligations::of(tasks);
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

/// How many obligations a body opens says nothing about whether it settles them.
#[test]
fn test_solve_pending_many_obligations_each_settled_in_turn_is_settled() {
    const LAUNCHES: u32 = 1000;
    let mut b = Builder::new();
    let mut tail = Frontier::entry();
    for task in (0..LAUNCHES).map(ObligationId) {
        tail = leaf(&mut b, &tail, launch(task));
        tail = leaf(&mut b, &tail, join(task));
    }
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    let every: Vec<ObligationId> = (0..LAUNCHES).map(ObligationId).collect();
    assert_eq!(verdict_of(&cfg, &every), PendingVerdict::SettledAtEveryExit);
}

/// The last of many is still followed: one left open is found.
#[test]
fn test_solve_pending_one_open_among_many_is_still_pending() {
    const LAUNCHES: u32 = 1000;
    let last = ObligationId(LAUNCHES - 1);
    let mut b = Builder::new();
    let mut tail = Frontier::entry();
    for task in (0..LAUNCHES).map(ObligationId) {
        tail = leaf(&mut b, &tail, launch(task));
    }
    for task in (0..LAUNCHES - 1).map(ObligationId) {
        tail = leaf(&mut b, &tail, join(task));
    }
    assert_eq!(b.record_exits(&tail), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        verdict_of(&cfg, &[last]),
        PendingVerdict::StillPendingAt { .. }
    ));
}

/// A point nothing is known about owes everything, settled or not.
#[test]
fn test_open_obligations_any_absorbs_every_set() {
    let any = OpenObligations::Any;
    let named = OpenObligations::of(&[TASK]);
    let nothing = OpenObligations::bottom();
    assert_eq!(any.union(&named), any);
    assert_eq!(any.without(&named), any);
    assert_eq!(named.common_with(&any), named);
    assert!(any.intersects(&named));
    assert!(!any.intersects(&nothing));
    assert!(named.le(&any) && !any.le(&named));
}

/// A descending transfer is its own refusal. Reddens if it is folded into
/// `NotConverged`, which names a budget for a broken invariant.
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
/// from the answer, which would read the exit as settled.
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

/// `launch; <raising>; join; <raising>`: what each raise finds, by its moment.
fn raises_around_a_join(ahead_of_the_join: RaiseMoment, of_the_join: RaiseMoment) -> BuiltCfg<Toy> {
    let mut b = Builder::new();
    let launched = leaf(&mut b, &Frontier::entry(), launch(TASK));
    let acting = Toy {
        raise: ahead_of_the_join,
        ..nothing()
    };
    let acted = leaf(&mut b, &launched, acting);
    let waiting = Toy {
        raise: of_the_join,
        ..join(TASK)
    };
    let joined = leaf(&mut b, &acted, waiting);
    let last = Toy {
        raise: RaiseMoment::BeforeItsEffect,
        ..nothing()
    };
    let end = leaf(&mut b, &joined, last);
    assert_eq!(b.record_exits(&end), ExitRecording::Recorded);
    b.finish()
}

fn raises_of(cfg: &BuiltCfg<Toy>, tasks: &[ObligationId]) -> RaiseVerdict {
    let flow = solve_pending(cfg).expect("a small graph converges");
    flow.at_raises(&OpenObligations::of(tasks))
}

/// A raise between the launch and the join finds the task, on whichever side of its own
/// node it leaves. The exits are settled all the same: the two questions are apart.
#[test]
fn test_solve_pending_a_raise_ahead_of_the_join_finds_the_task() {
    for moment in [RaiseMoment::BeforeItsEffect, RaiseMoment::AfterItsEffect] {
        let cfg = raises_around_a_join(moment, RaiseMoment::Never);
        let expected = RaiseVerdict::OpenAtTheRaiseOf { node: 1 };
        assert_eq!(raises_of(&cfg, &[TASK]), expected, "{moment:?}");
        assert_eq!(
            verdict_of(&cfg, &[TASK]),
            PendingVerdict::SettledAtEveryExit
        );
    }
}

/// The join itself: a raise ahead of it leaves the task running, one behind it does not,
/// and neither does any later raise.
#[test]
fn test_solve_pending_the_raise_of_a_join_is_judged_by_its_moment() {
    let cases = [
        (RaiseMoment::Never, RaiseVerdict::SettledAtEveryRaise),
        (
            RaiseMoment::BeforeItsEffect,
            RaiseVerdict::OpenAtTheRaiseOf { node: 2 },
        ),
        (
            RaiseMoment::AfterItsEffect,
            RaiseVerdict::SettledAtEveryRaise,
        ),
    ];
    for (moment, expected) in cases {
        let cfg = raises_around_a_join(RaiseMoment::Never, moment);
        assert_eq!(raises_of(&cfg, &[TASK]), expected, "{moment:?}");
        assert_eq!(
            raises_of(&cfg, &[OTHER_TASK]),
            RaiseVerdict::SettledAtEveryRaise
        );
        assert_eq!(raises_of(&cfg, &[]), RaiseVerdict::SettledAtEveryRaise);
    }
}

/// A launch and its wait in one node that may expire: nothing is open around it, and only
/// its raise leaves the task.
#[test]
fn test_solve_pending_a_node_leaves_open_what_only_its_raise_opens() {
    let mut b = Builder::new();
    let timed_wait = Toy {
        raise: RaiseMoment::BeforeItsEffect,
        left_by_a_raise: vec![TASK],
        ..nothing()
    };
    let end = leaf(&mut b, &Frontier::entry(), timed_wait);
    assert_eq!(b.record_exits(&end), ExitRecording::Recorded);
    let cfg = b.finish();
    assert_eq!(
        raises_of(&cfg, &[TASK]),
        RaiseVerdict::OpenAtTheRaiseOf { node: 0 }
    );
    assert_eq!(
        verdict_of(&cfg, &[TASK]),
        PendingVerdict::SettledAtEveryExit
    );
}

/// A join on one branch only leaves the task open at the raise behind the two.
#[test]
fn test_solve_pending_a_raise_behind_a_half_joined_branch_finds_the_task() {
    let mut b = Builder::new();
    let start = leaf(&mut b, &Frontier::entry(), launch(TASK));
    let arms = b.open_branch(&start, nothing()).expect("live");
    let joined = leaf(&mut b, &arms.then_arm, join(TASK));
    let skipped = leaf(&mut b, &arms.else_arm, nothing());
    let after = b
        .close_branch(&[joined, skipped], nothing())
        .expect("both arms fall through");
    let raising = Toy {
        raise: RaiseMoment::BeforeItsEffect,
        ..nothing()
    };
    let end = leaf(&mut b, &after, raising);
    assert_eq!(b.record_exits(&end), ExitRecording::Recorded);
    let cfg = b.finish();
    assert!(matches!(
        raises_of(&cfg, &[TASK]),
        RaiseVerdict::OpenAtTheRaiseOf { .. }
    ));
}
