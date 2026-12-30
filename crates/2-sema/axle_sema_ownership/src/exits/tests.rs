//! What each way out of a body runs, and what the stack refuses.

use super::{ExitFault, ExitFrames, FrameSerial, Raise, Region, Step};

/// Entries are named by the block and position that registered them.
type Frames = ExitFrames<&'static str, u8>;

/// The class a test handler receives.
const CAUGHT: u8 = 7;
/// A class no test handler receives.
const UNCAUGHT: u8 = 9;

fn open(frames: &mut Frames) -> FrameSerial {
    frames.open().expect("a serial is available")
}

fn register(frames: &mut Frames, entry: &'static str) {
    frames.register(entry).expect("a frame is open");
}

/// The steps of a way out that leaves no handler.
fn runs(entries: &[&'static str]) -> Vec<Step<&'static str, u8>> {
    entries.iter().copied().map(Step::Run).collect()
}

/// The entries of a way out, whichever handlers it leaves.
fn entries_of(way_out: Vec<Step<&'static str, u8>>) -> Vec<&'static str> {
    way_out
        .into_iter()
        .filter_map(|step| match step {
            Step::Run(entry) => Some(entry),
            Step::LeaveHandler(_) => None,
        })
        .collect()
}

/// `outer { a, b; inner { c } }`, with the walk inside `inner`.
fn two_nested_blocks() -> Frames {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "a");
    register(&mut frames, "b");
    open(&mut frames);
    register(&mut frames, "c");
    frames
}

/// `{ before; try { outer_body; try { inner_body; <site> } } }`, the outer
/// handler receiving [`CAUGHT`] and the inner one `inner_receives`.
fn two_nested_handlers(inner_receives: u8) -> Frames {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "before");
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    register(&mut frames, "outer_body");
    frames.enter_handler(inner_receives);
    open(&mut frames);
    register(&mut frames, "inner_body");
    frames
}

// ── frames ────────────────────────────────────────────────────────────────

#[test]
fn test_open_mints_a_serial_no_other_frame_holds() {
    let mut frames = Frames::new();
    let first = open(&mut frames);
    frames.close().expect("the frame closes");
    let sibling = open(&mut frames);
    assert_ne!(first, sibling, "a sibling reopens at the same depth");
    assert!(!frames.is_open(first));
    assert!(frames.is_open(sibling));
    assert_ne!(sibling, FrameSerial::NONE_OPEN);
}

#[test]
fn test_close_hands_back_the_frame_in_registration_order() {
    let mut frames = two_nested_blocks();
    assert_eq!(frames.close(), Ok(vec!["c"]));
    assert_eq!(frames.close(), Ok(vec!["a", "b"]));
    assert_eq!(frames.depth(), 0);
}

#[test]
fn test_close_with_no_frame_open_is_refused() {
    let mut frames = Frames::new();
    assert_eq!(frames.close(), Err(ExitFault::NoOpenFrame));
}

#[test]
fn test_register_with_no_frame_open_is_refused() {
    let mut frames = Frames::new();
    assert_eq!(frames.register("a"), Err(ExitFault::NoOpenFrame));
    assert!(frames.is_empty());
}

#[test]
fn test_register_in_files_against_the_named_block_not_the_innermost() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    open(&mut frames);
    frames
        .register_in(outer, "handed_over")
        .expect("the outer block is open");
    assert_eq!(frames.close(), Ok(Vec::new()));
    assert_eq!(frames.close(), Ok(vec!["handed_over"]));
}

/// `outer { a, reader, b, reader; inner { reader } }`, then `late` filed behind the
/// readers of `outer` from inside `inner`.
#[test]
fn test_register_in_behind_runs_after_every_reader_of_the_named_block() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    for entry in ["a", "reader", "b", "reader"] {
        register(&mut frames, entry);
    }
    open(&mut frames);
    register(&mut frames, "reader");
    frames
        .register_in_behind(outer, "late", |entry| *entry == "reader")
        .expect("the outer block is open");
    assert_eq!(frames.close(), Ok(vec!["reader"]));
    assert_eq!(
        frames.close(),
        Ok(vec!["a", "late", "reader", "b", "reader"])
    );
}

#[test]
fn test_register_in_behind_without_a_reader_runs_first() {
    let mut frames = two_nested_blocks();
    let inner = frames.innermost().expect("a frame is open");
    frames
        .register_in_behind(inner, "late", |entry| *entry == "reader")
        .expect("the inner block is open");
    assert_eq!(frames.close(), Ok(vec!["c", "late"]));
}

#[test]
fn test_register_in_behind_in_a_closed_block_is_refused() {
    let mut frames = Frames::new();
    let closed = open(&mut frames);
    frames.close().expect("the frame closes");
    assert_eq!(
        frames.register_in_behind(closed, "late", |_| true),
        Err(ExitFault::FrameNotOpen { frame: closed })
    );
    assert!(frames.is_empty(), "a refused registration files nothing");
}

#[test]
fn test_register_in_a_closed_block_is_refused() {
    let mut frames = Frames::new();
    open(&mut frames);
    let closed = open(&mut frames);
    frames.close().expect("the frame closes");
    assert_eq!(
        frames.register_in(closed, "late"),
        Err(ExitFault::FrameNotOpen { frame: closed })
    );
    assert!(frames.is_empty(), "a refused registration files nothing");
}

#[test]
fn test_register_in_the_serial_never_minted_is_refused() {
    let mut frames = Frames::new();
    open(&mut frames);
    assert_eq!(
        frames.register_in(FrameSerial::NONE_OPEN, "nowhere"),
        Err(ExitFault::FrameNotOpen {
            frame: FrameSerial::NONE_OPEN
        })
    );
}

#[test]
fn test_retract_reaches_every_open_frame_and_counts() {
    let mut frames = two_nested_blocks();
    register(&mut frames, "a");
    assert_eq!(frames.retract(|entry| *entry == "a"), 2);
    assert_eq!(frames.leaving_body(), runs(&["c", "b"]));
    assert_eq!(frames.retract(|entry| *entry == "absent"), 0);
}

#[test]
fn test_entries_reads_outermost_first_in_registration_order() {
    let frames = two_nested_blocks();
    let all: Vec<_> = frames.entries().copied().collect();
    assert_eq!(all, vec!["a", "b", "c"]);
    assert_eq!(frames.innermost_entries(), Some(&["c"][..]));
    assert_eq!(frames.len(), 3);
}

// ── the ways out ──────────────────────────────────────────────────────────

#[test]
fn test_leaving_body_runs_every_frame_innermost_and_last_first() {
    let frames = two_nested_blocks();
    assert_eq!(frames.leaving_body(), runs(&["c", "b", "a"]));
}

#[test]
fn test_leaving_body_with_nothing_open_runs_nothing() {
    assert_eq!(Frames::new().leaving_body(), runs(&[]));
}

/// Each handler cuts the way out where its protected body starts: what is
/// registered inside runs before the exit is out of it, the rest after.
#[test]
fn test_leaving_body_is_cut_at_each_handler_innermost_first() {
    let frames = two_nested_handlers(UNCAUGHT);
    assert_eq!(
        frames.leaving_body(),
        vec![
            Step::Run("inner_body"),
            Step::LeaveHandler(UNCAUGHT),
            Step::Run("outer_body"),
            Step::LeaveHandler(CAUGHT),
            Step::Run("before"),
        ]
    );
}

/// A handler whose body owes nothing is still left: its own cleanup runs there.
#[test]
fn test_leaving_body_names_a_handler_whose_body_owes_nothing() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "before");
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    assert_eq!(
        frames.leaving_body(),
        vec![Step::LeaveHandler(CAUGHT), Step::Run("before")]
    );
}

/// `try { loop { try { <jump> } } }`: the jump is out of the handler entered
/// inside the loop, never of the one around it.
#[test]
fn test_leaving_loop_leaves_only_the_handlers_entered_inside_it() {
    let mut frames = Frames::new();
    open(&mut frames);
    frames.enter_handler(UNCAUGHT);
    open(&mut frames);
    register(&mut frames, "around_the_loop");
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "in_the_turn");
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    register(&mut frames, "in_the_try");
    assert_eq!(
        frames.leaving_loop(),
        Ok(vec![
            Step::Run("in_the_try"),
            Step::LeaveHandler(CAUGHT),
            Step::Run("in_the_turn"),
        ])
    );
}

/// `loop { try { loop { <jump> } } }`: the inner loop's jump leaves no handler.
#[test]
fn test_leaving_loop_inside_a_handler_leaves_no_handler() {
    let mut frames = Frames::new();
    frames.enter_loop();
    open(&mut frames);
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    register(&mut frames, "in_the_try");
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "in_the_turn");
    assert_eq!(frames.leaving_loop(), Ok(runs(&["in_the_turn"])));
}

/// A way out names every open entry once, whatever cuts it.
#[test]
fn test_leaving_body_names_every_entry_once() {
    let frames = two_nested_handlers(CAUGHT);
    let mut expected: Vec<&str> = frames.entries().copied().collect();
    expected.reverse();
    assert_eq!(entries_of(frames.leaving_body()), expected);
}

/// Falling out of a block runs that block's entries, whatever is around it.
#[test]
fn test_leaving_block_runs_the_innermost_frame_only() {
    let mut frames = two_nested_blocks();
    register(&mut frames, "d");
    assert_eq!(frames.leaving_block(), runs(&["d", "c"]));
    assert!(Frames::new().leaving_block().is_empty());
}

/// A block that owes nothing does not hand over what the block around it owes.
#[test]
fn test_leaving_block_that_owes_nothing_runs_nothing() {
    let mut frames = two_nested_blocks();
    open(&mut frames);
    assert!(frames.leaving_block().is_empty());
}

/// Asking for a way out changes nothing: the walk goes on inside the block.
#[test]
fn test_a_way_out_leaves_the_stack_as_it_was() {
    let mut frames = two_nested_handlers(UNCAUGHT);
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "in_the_turn");
    let before = frames.leaving_body();
    let _ = frames.leaving_loop().expect("a loop is entered");
    let _ = frames.leaving_block();
    assert_eq!(frames.leaving_body(), before);
}

/// After each step, the stack holds what an exit taken from there still runs:
/// the property a cleanup that itself leaves the body relies on.
#[test]
fn test_step_out_leaves_the_rest_of_the_way_out() {
    let mut frames = two_nested_handlers(UNCAUGHT);
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "in_the_turn");
    let mut expected = frames.leaving_body();
    while let Some(step) = frames.step_out() {
        assert_eq!(step, expected.remove(0));
        assert_eq!(frames.leaving_body(), expected);
    }
    assert!(expected.is_empty());
    assert!(frames.is_settled(), "every loop and handler was left too");
}

/// A block opened half way out closes like any other, and the way out goes on.
#[test]
fn test_step_out_lets_a_cleanup_open_its_own_block() {
    let mut frames = two_nested_handlers(UNCAUGHT);
    let _ = frames.step_out_to(|step| *step == Step::LeaveHandler(UNCAUGHT));
    open(&mut frames);
    register(&mut frames, "of_the_cleanup");
    assert_eq!(frames.leaving_block(), runs(&["of_the_cleanup"]));
    assert_eq!(frames.close(), Ok(vec!["of_the_cleanup"]));
    assert_eq!(
        entries_of(frames.leaving_body()),
        vec!["outer_body", "before"]
    );
}

/// The steps passed over are handed back, the one asked for last.
#[test]
fn test_step_out_to_hands_back_what_it_passed() {
    let mut frames = two_nested_handlers(UNCAUGHT);
    assert_eq!(
        frames.step_out_to(|step| *step == Step::Run("outer_body")),
        vec![
            Step::Run("inner_body"),
            Step::LeaveHandler(UNCAUGHT),
            Step::Run("outer_body"),
        ]
    );
    assert_eq!(
        frames.leaving_body(),
        vec![Step::LeaveHandler(CAUGHT), Step::Run("before")]
    );
}

#[test]
fn test_step_out_to_a_step_nothing_holds_leaves_everything() {
    let mut frames = two_nested_blocks();
    let passed = frames.step_out_to(|step| *step == Step::Run("absent"));
    assert_eq!(passed, runs(&["c", "b", "a"]));
    assert!(frames.is_settled());
}

#[test]
fn test_leaving_loop_runs_only_what_the_body_opened() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "before_loop");
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "in_body");
    open(&mut frames);
    register(&mut frames, "in_branch");
    assert_eq!(frames.leaving_loop(), Ok(runs(&["in_branch", "in_body"])));
}

#[test]
fn test_leaving_loop_reads_the_innermost_loop() {
    let mut frames = Frames::new();
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "outer_body");
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "inner_body");
    assert_eq!(frames.leaving_loop(), Ok(runs(&["inner_body"])));
    frames.close().expect("the inner body closes");
    frames.leave_loop().expect("the inner loop is left");
    assert_eq!(frames.leaving_loop(), Ok(runs(&["outer_body"])));
}

#[test]
fn test_leaving_loop_outside_any_loop_is_refused() {
    let frames = two_nested_blocks();
    assert_eq!(
        frames.leaving_loop(),
        Err(ExitFault::RegionNotEntered {
            region: Region::Loop
        })
    );
}

// ── raising ───────────────────────────────────────────────────────────────

#[test]
fn test_raising_with_no_handler_releases_every_frame_and_withholds_nothing() {
    let frames = two_nested_blocks();
    assert_eq!(
        frames.raising(|_| true),
        Raise {
            released: vec!["c", "b", "a"],
            withheld: Vec::new(),
        }
    );
}

#[test]
fn test_raising_into_the_innermost_handler_stops_at_its_floor() {
    let frames = two_nested_handlers(CAUGHT);
    assert_eq!(
        frames.raising(|receives| *receives == CAUGHT),
        Raise {
            released: vec!["inner_body"],
            withheld: vec![vec!["outer_body"], vec!["before"]],
        }
    );
}

#[test]
fn test_raising_past_the_innermost_handler_stops_at_the_one_that_receives() {
    let frames = two_nested_handlers(UNCAUGHT);
    assert_eq!(
        frames.raising(|receives| *receives == CAUGHT),
        Raise {
            released: vec!["inner_body", "outer_body"],
            withheld: vec![Vec::new(), vec!["before"]],
        }
    );
}

/// The shape that double-freed: a site no handler receives releases every
/// frame on its own edge, so nothing may be left for the rethrow tail.
#[test]
fn test_raising_what_no_handler_receives_withholds_nothing() {
    let frames = two_nested_handlers(CAUGHT);
    assert_eq!(
        frames.raising(|_| false),
        Raise {
            released: vec!["inner_body", "outer_body", "before"],
            withheld: Vec::new(),
        }
    );
}

/// Over every nesting of handlers and every choice of which ones receive: no
/// entry is named twice, and once a handler receives the exception the lists
/// together name every frame — nothing is left for no exit to release.
#[test]
fn prop_a_raise_names_every_frame_once_when_a_handler_receives() {
    const DEPTH: usize = 5;
    const NAMES: [&str; DEPTH] = ["f0", "f1", "f2", "f3", "f4"];
    let mut received = 0;
    let mut withheld_something = 0;
    for handler_mask in 0u32..(1 << DEPTH) {
        for receiving_mask in 0u32..(1 << DEPTH) {
            let mut frames: ExitFrames<&str, bool> = ExitFrames::new();
            for (level, name) in NAMES.iter().enumerate() {
                if handler_mask & (1 << level) != 0 {
                    frames.enter_handler(receiving_mask & (1 << level) != 0);
                }
                frames.open().expect("a serial is available");
                frames.register(name).expect("a frame is open");
            }
            let raise = frames.raising(|receives| *receives);
            let mut named: Vec<&str> = raise.released.clone();
            named.extend(raise.withheld.iter().flatten());
            let mut once = named.clone();
            once.sort_unstable();
            once.dedup();
            assert_eq!(
                once.len(),
                named.len(),
                "an entry is named twice (handlers {handler_mask:b}, receiving {receiving_mask:b})"
            );
            assert_eq!(named.len(), DEPTH, "a frame is in no list");
            if raise.withheld.is_empty() {
                assert_eq!(raise.released.len(), DEPTH);
                continue;
            }
            received += 1;
            assert_eq!(
                raise.withheld.len(),
                handler_mask.count_ones() as usize,
                "one level per enclosing handler"
            );
            if raise.withheld.iter().any(|level| !level.is_empty()) {
                withheld_something += 1;
            }
        }
    }
    assert!(received > 0, "no nesting had a receiving handler");
    assert!(
        withheld_something > 0,
        "no nesting withheld anything: the property checked nothing"
    );
}

/// The frames between two handlers are owed when the exception leaves the
/// inner one: the outer handler's clauses were declared outside them.
#[test]
fn test_raising_withholds_the_frames_between_two_handlers_for_the_inner_one() {
    let frames = two_nested_handlers(CAUGHT);
    let raise = frames.raising(|_| true);
    let leaving_the_inner_handler = raise.withheld.first();
    assert_eq!(leaving_the_inner_handler, Some(&vec!["outer_body"]));
    let leaving_the_body = raise.withheld.last();
    assert_eq!(leaving_the_body, Some(&vec!["before"]));
}

// ── regions ───────────────────────────────────────────────────────────────

#[test]
fn test_leave_handler_hands_back_what_it_received() {
    let mut frames = Frames::new();
    frames.enter_handler(CAUGHT);
    assert!(frames.is_under_handler());
    assert_eq!(frames.leave_handler(), Ok(CAUGHT));
    assert!(!frames.is_under_handler());
}

#[test]
fn test_is_settled_only_once_every_frame_and_region_is_left() {
    let mut frames = Frames::new();
    assert!(frames.is_settled());
    open(&mut frames);
    assert!(!frames.is_settled(), "a frame is open");
    frames.close().expect("the frame closes");
    frames.enter_loop();
    assert!(!frames.is_settled(), "a loop is entered");
    frames.leave_loop().expect("the loop is left");
    frames.enter_handler(CAUGHT);
    assert!(!frames.is_settled(), "a handler is entered");
    frames.leave_handler().expect("the handler is left");
    assert!(frames.is_settled());
}

#[test]
fn test_leaving_a_region_never_entered_is_refused() {
    let mut frames = Frames::new();
    assert_eq!(
        frames.leave_loop(),
        Err(ExitFault::RegionNotEntered {
            region: Region::Loop
        })
    );
    assert_eq!(
        frames.leave_handler(),
        Err(ExitFault::RegionNotEntered {
            region: Region::Handler
        })
    );
}

#[test]
fn test_close_below_an_open_region_is_refused_and_changes_nothing() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "a");
    frames.enter_loop();
    assert_eq!(
        frames.close(),
        Err(ExitFault::RegionOutlivesFrame {
            region: Region::Loop,
            floor: 1,
            depth: 0,
        })
    );
    assert_eq!(frames.depth(), 1, "the refused close popped nothing");
    frames.leave_loop().expect("the loop is left");
    assert_eq!(frames.close(), Ok(vec!["a"]));
}

/// Reddens when each region kind keeps its own stack and `leave_loop` pops the
/// loop from under a handler entered inside it.
#[test]
fn test_leave_loop_under_an_open_inner_handler_is_refused_and_changes_nothing() {
    let mut frames = Frames::new();
    frames.enter_loop();
    frames.enter_handler(CAUGHT);
    assert_eq!(
        frames.leave_loop(),
        Err(ExitFault::RegionsCrossed {
            leaving: Region::Loop,
            innermost: Region::Handler,
        })
    );
    assert!(frames.is_under_handler(), "the refusal changed nothing");
    assert_eq!(frames.leave_handler(), Ok(CAUGHT));
    assert_eq!(frames.leave_loop(), Ok(()));
    assert!(frames.is_settled());
}

#[test]
fn test_leave_handler_under_an_open_inner_loop_is_refused() {
    let mut frames = Frames::new();
    frames.enter_handler(CAUGHT);
    frames.enter_loop();
    assert_eq!(
        frames.leave_handler(),
        Err(ExitFault::RegionsCrossed {
            leaving: Region::Handler,
            innermost: Region::Loop,
        })
    );
    assert_eq!(frames.leave_loop(), Ok(()));
    assert_eq!(frames.leave_handler(), Ok(CAUGHT));
}

#[test]
fn test_close_below_an_open_handler_is_refused() {
    let mut frames = Frames::new();
    open(&mut frames);
    frames.enter_handler(CAUGHT);
    assert_eq!(
        frames.close(),
        Err(ExitFault::RegionOutlivesFrame {
            region: Region::Handler,
            floor: 1,
            depth: 0,
        })
    );
}

#[test]
fn test_every_fault_renders_a_message() {
    let faults = [
        ExitFault::NoOpenFrame,
        ExitFault::FrameNotOpen {
            frame: FrameSerial::NONE_OPEN,
        },
        ExitFault::RegionNotEntered {
            region: Region::Loop,
        },
        ExitFault::RegionsCrossed {
            leaving: Region::Loop,
            innermost: Region::Handler,
        },
        ExitFault::RegionOutlivesFrame {
            region: Region::Handler,
            floor: 2,
            depth: 1,
        },
        ExitFault::SerialsExhausted,
    ];
    for fault in faults {
        assert!(
            !fault.to_string().is_empty(),
            "{fault:?} renders as nothing"
        );
    }
}

// ── frames: a refused operation changes nothing ──────────────────────────

#[test]
fn test_close_a_second_time_is_refused_and_pops_nothing() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "a");
    assert_eq!(frames.close(), Ok(vec!["a"]));
    assert_eq!(frames.close(), Err(ExitFault::NoOpenFrame));
    assert_eq!(frames.depth(), 0);
}

#[test]
fn test_register_after_the_inner_block_closes_files_into_the_outer_block() {
    let mut frames = Frames::new();
    open(&mut frames);
    open(&mut frames);
    assert_eq!(frames.close(), Ok(Vec::new()));
    register(&mut frames, "late");
    assert_eq!(frames.innermost_entries(), Some(&["late"][..]));
    assert_eq!(frames.close(), Ok(vec!["late"]));
}

#[test]
fn test_register_in_a_block_reopened_at_the_same_depth_does_not_reach_the_old_serial() {
    let mut frames = Frames::new();
    let first = open(&mut frames);
    frames.close().expect("the frame closes");
    let sibling = open(&mut frames);
    assert_eq!(
        frames.register_in(first, "stale"),
        Err(ExitFault::FrameNotOpen { frame: first })
    );
    assert!(frames.is_open(sibling));
    assert!(frames.is_empty(), "the sibling took nothing");
}

#[test]
fn test_closing_an_inner_block_leaves_the_outer_open_under_its_own_serial() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    let inner = open(&mut frames);
    assert_eq!(frames.innermost(), Some(inner));
    frames.close().expect("the inner frame closes");
    assert!(frames.is_open(outer));
    assert!(
        !frames.is_open(inner),
        "the closed block answers to no serial"
    );
    assert_eq!(frames.innermost(), Some(outer));
}

#[test]
fn test_is_open_is_false_for_the_reserved_serial_even_with_frames_open() {
    let mut frames = Frames::new();
    open(&mut frames);
    assert!(!frames.is_open(FrameSerial::NONE_OPEN));
    assert_ne!(frames.innermost(), Some(FrameSerial::NONE_OPEN));
}

#[test]
fn test_innermost_of_a_stack_with_no_frame_open_is_none() {
    let mut frames = Frames::new();
    assert_eq!(frames.innermost(), None);
    assert_eq!(frames.innermost_entries(), None);
    open(&mut frames);
    frames.close().expect("the frame closes");
    assert_eq!(
        frames.innermost(),
        None,
        "a closed stack has no innermost block"
    );
}

#[test]
fn test_innermost_entries_read_the_outer_frame_once_the_inner_one_closes() {
    let mut frames = two_nested_blocks();
    assert_eq!(frames.innermost_entries(), Some(&["c"][..]));
    frames.close().expect("the inner frame closes");
    assert_eq!(frames.innermost_entries(), Some(&["a", "b"][..]));
}

#[test]
fn test_is_empty_is_about_owed_entries_and_not_about_open_frames() {
    let mut frames = Frames::new();
    open(&mut frames);
    assert!(frames.is_empty(), "an open frame owing nothing is empty");
    assert_eq!(frames.depth(), 1);
    assert!(!frames.is_settled(), "but the frame is still open");
}

#[test]
fn test_retract_removes_entries_without_leaving_any_region_or_frame() {
    let mut frames = two_nested_handlers(CAUGHT);
    assert_eq!(frames.retract(|entry| *entry == "inner_body"), 1);
    assert_eq!(frames.depth(), 3, "retraction closes no block");
    assert!(frames.is_under_handler(), "retraction leaves no handler");
    assert_eq!(frames.leave_handler(), Ok(CAUGHT));
}

#[test]
fn test_close_after_a_retraction_hands_back_only_the_surviving_entries() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "x");
    register(&mut frames, "y");
    frames.retract(|entry| *entry == "x");
    assert_eq!(frames.close(), Ok(vec!["y"]));
}

// ── regions: the innermost one answers, and leaving is single-use ───────

#[test]
fn test_leave_handler_hands_back_the_innermost_receiver_first() {
    let mut frames = two_nested_handlers(UNCAUGHT);
    assert_eq!(frames.leave_handler(), Ok(UNCAUGHT));
    assert_eq!(frames.leave_handler(), Ok(CAUGHT));
    assert!(!frames.is_under_handler());
}

#[test]
fn test_leave_handler_a_second_time_is_refused() {
    let mut frames = Frames::new();
    frames.enter_handler(CAUGHT);
    assert_eq!(frames.leave_handler(), Ok(CAUGHT));
    assert_eq!(
        frames.leave_handler(),
        Err(ExitFault::RegionNotEntered {
            region: Region::Handler
        })
    );
}

#[test]
fn test_raising_after_a_handler_is_left_releases_its_frames_as_if_it_never_existed() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "a");
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    register(&mut frames, "b");
    frames.close().expect("the inner frame closes");
    frames.leave_handler().expect("the handler is left");
    assert_eq!(
        frames.raising(|_| true),
        Raise {
            released: vec!["a"],
            withheld: Vec::new(),
        }
    );
}

#[test]
fn test_a_handler_entered_over_no_frame_of_its_own_releases_nothing_on_its_edge() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "before");
    frames.enter_handler(CAUGHT);
    assert_eq!(
        frames.raising(|receives| *receives == CAUGHT),
        Raise {
            released: Vec::new(),
            withheld: vec![vec!["before"]],
        }
    );
}

#[test]
fn test_raising_into_a_single_handler_owes_the_frames_outside_it_on_its_own_level() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "before");
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    register(&mut frames, "body");
    assert_eq!(
        frames.raising(|receives| *receives == CAUGHT),
        Raise {
            released: vec!["body"],
            withheld: vec![vec!["before"]],
        }
    );
}

#[test]
fn test_leaving_loop_runs_the_frames_its_body_opened_across_a_handler_inside_it() {
    let mut frames = Frames::new();
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "a");
    frames.enter_handler(CAUGHT);
    open(&mut frames);
    register(&mut frames, "b");
    assert_eq!(
        frames.leaving_loop(),
        Ok(vec![
            Step::Run("b"),
            Step::LeaveHandler(CAUGHT),
            Step::Run("a")
        ])
    );
}

#[test]
fn test_leaving_loop_entered_over_a_frame_runs_nothing_of_that_frame() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "before_loop");
    frames.enter_loop();
    assert_eq!(frames.leaving_loop(), Ok(Vec::new()));
}

#[test]
fn test_leaving_body_inside_a_loop_still_runs_the_frames_outside_it() {
    let mut frames = Frames::new();
    open(&mut frames);
    register(&mut frames, "outer");
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "inner");
    assert_eq!(frames.leaving_body(), runs(&["inner", "outer"]));
}

#[test]
fn test_close_is_refused_while_the_innermost_of_two_nested_loops_is_still_entered() {
    let mut frames = Frames::new();
    open(&mut frames);
    frames.enter_loop();
    open(&mut frames);
    frames.enter_loop();
    assert_eq!(
        frames.close(),
        Err(ExitFault::RegionOutlivesFrame {
            region: Region::Loop,
            floor: 2,
            depth: 1,
        })
    );
    assert_eq!(frames.depth(), 2, "the refused close popped nothing");
}

#[test]
fn test_a_loop_entered_before_a_frame_does_not_block_closing_that_frame() {
    let mut frames = Frames::new();
    frames.enter_loop();
    open(&mut frames);
    register(&mut frames, "body");
    assert_eq!(frames.close(), Ok(vec!["body"]));
    assert!(
        frames.leave_loop().is_ok(),
        "the loop is still entered and leaves cleanly"
    );
}

// ── messages and depth ────────────────────────────────────────────────

#[test]
fn test_region_outlives_frame_fault_reports_its_floor_and_its_depth() {
    let fault = ExitFault::RegionOutlivesFrame {
        region: Region::Loop,
        floor: 2,
        depth: 1,
    };
    let text = fault.to_string();
    assert!(text.contains("depth 2"), "{text}");
    assert!(text.contains("(depth 1)"), "{text}");
}

#[test]
fn test_each_region_renders_its_own_kind() {
    assert_eq!(Region::Loop.to_string(), "a loop");
    assert_eq!(Region::Handler.to_string(), "a handler");
}

#[test]
fn test_a_deep_nest_of_handlers_and_frames_names_every_frame_once_on_the_receiving_edge() {
    const DEPTH: usize = 64;
    let mut frames: ExitFrames<usize, bool> = ExitFrames::new();
    for level in 0..DEPTH {
        frames.enter_handler(level == 0);
        frames.open().expect("a serial is available");
        frames.register(level).expect("a frame is open");
    }
    let raise = frames.raising(|receives| *receives);
    assert_eq!(
        raise.released.len(),
        DEPTH,
        "every frame is on the receiving edge"
    );
    assert_eq!(
        raise.released.first(),
        Some(&(DEPTH - 1)),
        "the innermost frame runs first"
    );
    assert_eq!(
        raise.withheld.len(),
        DEPTH,
        "one level per enclosing handler"
    );
    assert!(
        raise.withheld.iter().all(Vec::is_empty),
        "the outer handlers sit above the receiving one and owe nothing"
    );
}

/// An open frame encloses the ones opened after it and itself, never the
/// reverse, and a closed or foreign serial is enclosed by nothing.
#[test]
fn test_encloses_orders_open_frames_by_nesting() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    let inner = open(&mut frames);

    assert!(frames.encloses(outer, inner));
    assert!(frames.encloses(outer, outer));
    assert!(!frames.encloses(inner, outer), "the inner block ends first");
}

#[test]
fn test_encloses_refuses_a_closed_or_unopened_frame() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    let inner = open(&mut frames);
    frames.close().expect("the inner frame is open");

    assert!(!frames.encloses(outer, inner), "a closed block is nowhere");
    assert!(!frames.encloses(inner, outer));
    assert!(!frames.encloses(outer, FrameSerial::NONE_OPEN));
}

#[test]
fn test_repeats_within_a_loop_entered_between_the_two_blocks() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    frames.enter_loop();
    let body = open(&mut frames);
    let nested = open(&mut frames);

    assert!(frames.repeats_within(outer, body));
    assert!(
        frames.repeats_within(outer, nested),
        "a block of the body too"
    );
    assert!(
        !frames.repeats_within(body, nested),
        "both run on each turn"
    );
    assert!(!frames.repeats_within(outer, outer));
    assert!(!frames.repeats_within(body, outer));
}

#[test]
fn test_repeats_within_a_plain_block_or_a_closed_loop_answers_no() {
    let mut frames = Frames::new();
    let outer = open(&mut frames);
    let branch = open(&mut frames);
    assert!(!frames.repeats_within(outer, branch));

    frames.enter_loop();
    let body = open(&mut frames);
    frames.close().expect("the body is open");
    frames.leave_loop().expect("the loop is entered");
    assert!(
        !frames.repeats_within(outer, body),
        "a closed block is nowhere"
    );
}
