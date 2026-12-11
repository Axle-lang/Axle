//! [`Pending`] coverage — which entries lie above a floor, the order they are
//! released in, the termination policy, and the re-entrancy a detached set
//! gives.

use crate::unwinding::{Floor, Pending, Termination};

/// A stand-in for the caller's whole context: the stack it owns, the order the
/// entries were released in, and whether the "block" has ended.
#[derive(Default)]
struct Context {
    stack: Vec<u32>,
    released: Vec<u32>,
    ended: bool,
}

const BOTTOM_TO_TOP: [u32; 4] = [10, 20, 30, 40];

fn floor(depth: usize) -> Floor {
    Floor { depth }
}

fn release_all(context: &mut Context, entry: &u32) -> Result<(), String> {
    context.released.push(*entry);
    Ok(())
}

fn block_has_ended(context: &Context) -> bool {
    context.ended
}

#[test]
fn test_pending_above_an_empty_stack_is_empty() {
    let pending = Pending::above(Vec::<u32>::new(), Floor::BOTTOM);

    assert!(pending.is_empty());
    assert_eq!(pending.len(), 0);
}

#[test]
fn test_pending_above_a_floor_past_the_length_is_empty() {
    let pending = Pending::above(BOTTOM_TO_TOP, floor(BOTTOM_TO_TOP.len() + 5));

    assert!(
        pending.is_empty(),
        "nothing is above a floor above everything"
    );
}

#[test]
fn test_pending_above_a_floor_equal_to_the_length_is_empty() {
    let pending = Pending::above(BOTTOM_TO_TOP, floor(BOTTOM_TO_TOP.len()));

    assert!(pending.is_empty());
}

#[test]
fn test_pending_above_the_bottom_releases_every_entry_newest_first() {
    let pending = Pending::above(BOTTOM_TO_TOP, Floor::BOTTOM);
    let mut context = Context::default();

    pending
        .run_top_down(&mut context, Termination::Ignore, release_all)
        .expect("release_all never fails");

    assert_eq!(context.released, vec![40, 30, 20, 10]);
}

#[test]
fn test_pending_above_a_middle_floor_spares_the_entries_below() {
    let pending = Pending::above(BOTTOM_TO_TOP, floor(2));
    let mut context = Context::default();

    pending
        .run_top_down(&mut context, Termination::Ignore, release_all)
        .expect("release_all never fails");

    assert_eq!(context.released, vec![40, 30]);
}

/// A stack of frames reads as one stack once flattened, and the floor counts
/// entries: a floor inside a frame spares that frame's lower entries and
/// releases its upper ones.
#[test]
fn test_pending_above_flattened_frames_counts_entries_not_frames() {
    let frames: Vec<Vec<u32>> = vec![vec![1, 2], vec![3], vec![4, 5]];

    let pending = Pending::above(frames.iter().flatten().copied(), floor(1));
    let mut context = Context::default();
    pending
        .run_top_down(&mut context, Termination::Ignore, release_all)
        .expect("release_all never fails");

    assert_eq!(context.released, vec![5, 4, 3, 2]);
}

#[test]
fn test_pending_above_leaves_the_source_stack_alone() {
    let stack = BOTTOM_TO_TOP.to_vec();

    let pending = Pending::above(stack.iter().copied(), floor(1));

    assert_eq!(pending.len(), 3);
    assert_eq!(stack, BOTTOM_TO_TOP);
}

#[test]
fn test_pending_run_stops_at_the_first_error_and_returns_it() {
    let pending = Pending::above(BOTTOM_TO_TOP, Floor::BOTTOM);
    let mut context = Context::default();

    let outcome = pending.run_top_down(&mut context, Termination::Ignore, |context, entry| {
        context.released.push(*entry);
        if *entry == 30 {
            return Err(format!("refused {entry}"));
        }
        Ok(())
    });

    assert_eq!(outcome, Err("refused 30".to_string()));
    assert_eq!(
        context.released,
        vec![40, 30],
        "the entries below the failing one are not released"
    );
}

#[test]
fn test_termination_ignore_releases_every_entry_even_once_the_block_ended() {
    let pending = Pending::above(BOTTOM_TO_TOP, Floor::BOTTOM);
    let mut context = Context {
        ended: true,
        ..Context::default()
    };

    pending
        .run_top_down(&mut context, Termination::Ignore, release_all)
        .expect("release_all never fails");

    assert_eq!(context.released, vec![40, 30, 20, 10]);
}

#[test]
fn test_termination_stop_when_checks_before_the_first_entry() {
    let pending = Pending::above(BOTTOM_TO_TOP, Floor::BOTTOM);
    let mut context = Context {
        ended: true,
        ..Context::default()
    };

    pending
        .run_top_down(
            &mut context,
            Termination::StopWhen(block_has_ended),
            release_all,
        )
        .expect("release_all never fails");

    assert!(context.released.is_empty());
}

#[test]
fn test_termination_stop_when_skips_the_entries_after_the_one_that_ended_the_block() {
    let pending = Pending::above(BOTTOM_TO_TOP, Floor::BOTTOM);
    let mut context = Context::default();

    pending
        .run_top_down(
            &mut context,
            Termination::StopWhen(block_has_ended),
            |context, entry| {
                context.released.push(*entry);
                context.ended = *entry == 30;
                Ok::<(), String>(())
            },
        )
        .expect("the release never fails");

    assert_eq!(context.released, vec![40, 30]);
}

#[test]
fn test_pending_detach_above_removes_the_entries_and_reattach_restores_them() {
    let mut stack = BOTTOM_TO_TOP.to_vec();

    let detached = Pending::detach_above(&mut stack, floor(1));

    assert_eq!(stack, vec![10], "only the entries below the floor stay");
    assert_eq!(detached.len(), 3);

    detached.reattach(&mut stack);
    assert_eq!(stack, BOTTOM_TO_TOP);
}

#[test]
fn test_pending_detach_above_a_floor_past_the_length_detaches_nothing() {
    let mut stack = BOTTOM_TO_TOP.to_vec();

    let detached = Pending::detach_above(&mut stack, floor(BOTTOM_TO_TOP.len() + 3));

    assert!(detached.is_empty());
    assert_eq!(stack, BOTTOM_TO_TOP);
}

#[test]
fn test_pending_detach_above_the_length_exactly_detaches_nothing() {
    let mut stack = BOTTOM_TO_TOP.to_vec();

    let detached = Pending::detach_above(&mut stack, floor(BOTTOM_TO_TOP.len()));

    assert!(detached.is_empty());
    assert_eq!(stack, BOTTOM_TO_TOP);
}

/// The reason to detach: an unwind started from inside a released entry (a
/// `finally` that itself returns) finds only what lies below the floor, so it
/// neither re-releases the entry it runs in nor the ones waiting above.
#[test]
fn test_detached_entries_are_invisible_to_an_unwind_started_from_inside_one() {
    let mut context = Context {
        stack: BOTTOM_TO_TOP.to_vec(),
        ..Context::default()
    };

    let outer = Pending::detach_above(&mut context.stack, floor(1));
    let outcome = outer.run_top_down(&mut context, Termination::Ignore, |context, entry| {
        context.released.push(*entry);
        if *entry == 30 {
            let inner = Pending::detach_above(&mut context.stack, Floor::BOTTOM);
            inner.run_top_down(context, Termination::Ignore, |context, nested| {
                context.released.push(*nested * 100);
                Ok::<(), String>(())
            })?;
            inner.reattach(&mut context.stack);
        }
        Ok::<(), String>(())
    });
    outer.reattach(&mut context.stack);

    assert_eq!(outcome, Ok(()));
    assert_eq!(
        context.released,
        vec![40, 30, 1000, 20],
        "the nested unwind reached only the entry below the floor, which the outer one spares"
    );
    assert_eq!(context.stack, BOTTOM_TO_TOP, "the stack is whole again");
}

/// The stack is restored whether the walk succeeded or not: the caller
/// reattaches after `run_top_down` returns, on either arm.
#[test]
fn test_reattach_after_a_failed_run_restores_the_whole_stack() {
    let mut context = Context {
        stack: BOTTOM_TO_TOP.to_vec(),
        ..Context::default()
    };

    let detached = Pending::detach_above(&mut context.stack, floor(1));
    let outcome = detached.run_top_down(&mut context, Termination::Ignore, |_, _| {
        Err::<(), &str>("refused")
    });
    detached.reattach(&mut context.stack);

    assert_eq!(outcome, Err("refused"));
    assert_eq!(context.stack, BOTTOM_TO_TOP);
}
