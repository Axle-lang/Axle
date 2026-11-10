//! What each way out of a body runs, and what the stack refuses.

use super::{ExitFault, ExitFrames, FrameSerial, Raise, Region};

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
    assert_eq!(frames.leaving_body(), vec!["c", "b"]);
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
    assert_eq!(frames.leaving_body(), vec!["c", "b", "a"]);
}

#[test]
fn test_leaving_body_with_nothing_open_runs_nothing() {
    assert!(Frames::new().leaving_body().is_empty());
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
    assert_eq!(frames.leaving_loop(), Ok(vec!["in_branch", "in_body"]));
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
    assert_eq!(frames.leaving_loop(), Ok(vec!["inner_body"]));
    frames.close().expect("the inner body closes");
    frames.leave_loop().expect("the inner loop is left");
    assert_eq!(frames.leaving_loop(), Ok(vec!["outer_body"]));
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
