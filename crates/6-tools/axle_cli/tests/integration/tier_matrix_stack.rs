//! Stack tier: an object or a small buffer no escape position reaches lives in
//! a slot of its frame, with no allocator call, and its `drop()` runs exactly
//! once at every way out of the block.
//!
//! The tier does not show in an exit code: a cell that went to the heap and one
//! that stayed in the frame compute the same sum. Each scenario therefore reads
//! the module codegen emitted for the slot and the absence of an allocator
//! call, runs the program for its value, and holds the allocator tally to
//! balance. The over-the-cap and handed-on twins are the non-vacuity half: a
//! guard that only looked at the frame-resident functions would pass on a
//! compiler that stopped placing anything in the frame.

use axle_common::abi::symbol;

use super::tier_matrix_support::{assert_balanced, assert_counted, counted_source, EmittedModule};

/// A one-field class with a mutating method, the object every frame-slot
/// scenario builds. Mutating after construction keeps the object a real
/// aggregate rather than a value a pass could fold into a scalar.
const CELL: &str = "class Cell {
    pub v : i64;
    constructor(v : i64) { self.v = v; }
    pub fn bump(mut self) : void { self.v = self.v + 1; }
}
";

/// An object confined to its block is an entry-block `alloca`, never `malloc`.
///
/// `confined(41)` builds a cell holding 41, `bump` makes it 42, and 42 is the
/// exit code. Heap placement would return the same number, so the module is
/// read for the slot.
#[test]
fn test_stack_confined_object_is_a_frame_slot_with_no_allocator_call() {
    const EXPECTED_EXIT: i32 = 42;
    const BODY: &str = r#"
@inline(never)
fn confined(k : i64) : i64 {
    let c : Cell = new Cell(k);
    c.bump();
    return c.v;
}

fn main() : i32 {
    return confined(41) as i32;
}
"#;
    let source = [CELL, BODY].concat();
    let module = EmittedModule::emit(&source, "stack_confined");
    let confined = module.function("confined");
    confined.assert_object_slots(1, "one allocation site, one slot");
    confined.assert_slots_in_entry_block("a slot outside the entry block grows the frame per use");
    confined.assert_reaches_no_allocator("a frame slot is reclaimed by the frame pop");
    assert_balanced("stack_confined", &source, EXPECTED_EXIT, 0);
}

/// A cell built in every iteration of a loop reuses one slot and keeps each
/// iteration's value.
///
/// Rounds 0..5 build cells holding 0, 1, 2, 3, 4; `bump` adds one to each, so
/// the sum is 1 + 2 + 3 + 4 + 5 = 15. A slot that carried a stale field across
/// iterations, or one reserved inside the loop, would change the number or the
/// slot count.
#[test]
fn test_stack_object_built_in_a_loop_reuses_one_slot_and_keeps_its_values() {
    const EXPECTED_EXIT: i32 = 15;
    const BODY: &str = r#"
@inline(never)
fn churn(rounds : i32) : i64 {
    let mut sum : i64 = 0;
    for (i of 0..rounds) {
        let c : Cell = new Cell(i as i64);
        c.bump();
        sum = sum + c.v;
    }
    return sum;
}

fn main() : i32 {
    return churn(5) as i32;
}
"#;
    let source = [CELL, BODY].concat();
    let module = EmittedModule::emit(&source, "stack_loop_slot");
    let churn = module.function("churn");
    churn.assert_object_slots(1, "the loop declares into one slot, not one per iteration");
    churn.assert_slots_in_entry_block("the shared slot is reserved once, at entry");
    churn.assert_reaches_no_allocator("every iteration's cell dies with the frame");
    assert_balanced("stack_loop_slot", &source, EXPECTED_EXIT, 0);
}

/// A struct is a value: building, passing and reading it touches no allocator.
///
/// `Pt { x: 3, y: 4 }` has area 3 * 4 = 12, which is the exit code.
#[test]
fn test_stack_struct_value_needs_no_allocation() {
    const EXPECTED_EXIT: i32 = 12;
    let source = r#"
struct Pt { x : i32; y : i32; }

@inline(never)
fn area(p : Pt) : i32 { return p.x * p.y; }

fn main() : i32 {
    let p : Pt = Pt { x: 3, y: 4 };
    return area(p);
}
"#;
    let module = EmittedModule::emit(source, "stack_struct");
    module
        .function("area")
        .assert_reaches_no_allocator("a struct travels by value");
    module
        .function("main")
        .assert_reaches_no_allocator("a struct literal is a value, not a block");
    assert_balanced("stack_struct", source, EXPECTED_EXIT, 0);
}

/// A constant-count `new T[k]` under the cap is a frame buffer, and an unwritten
/// slot reads zero.
///
/// Eight zeroed `i64` slots sum to 0; storing 5 into slot 3 and adding it back
/// gives 0 + 5 = 5. Heap placement would pass the same arithmetic, so the
/// module is read for the `frame.arr` slot and the absence of any allocator
/// call.
#[test]
fn test_stack_small_constant_array_is_a_frame_buffer_that_reads_zero() {
    const EXPECTED_EXIT: i32 = 5;
    let source = r#"
@inline(never)
fn zeroed_then_written() : i64 {
    let mut buf = new i64[8];
    let mut total : i64 = 0;
    let mut j : i64 = 0;
    while (j < 8) { total = total + buf[j]; j = j + 1; }
    buf[3] = 5;
    return total + buf[3];
}

fn main() : i32 {
    return zeroed_then_written() as i32;
}
"#;
    let module = EmittedModule::emit(source, "stack_small_array");
    let probe = module.function("zeroed_then_written");
    probe.assert_array_slots(1, "a confined constant-count buffer is one frame slot");
    probe.assert_reaches_no_allocator("the frame holds the buffer");
    assert_balanced("stack_small_array", source, EXPECTED_EXIT, 0);
}

/// The cap separates the frame from the heap: a region of header plus data
/// within 32 KiB is a slot, a larger one that outlives its function is a libc
/// block.
///
/// `under_cap` is 4000 `i64` slots, 32 000 bytes of data plus the 16-byte
/// header, inside the cap; `over_cap` is 4200, 33 600 bytes plus the header,
/// past it, and is returned: a larger buffer confined to its function is an
/// arena bump, so only one that escapes shows the allocator the cap routes it
/// to. Both write 1 at slot 0 and 2 at their last slot and read back a zeroed
/// middle slot, so each sums to 1 + 2 + 0 = 3 and the exit code is 3 + 3 = 6.
#[test]
fn test_stack_array_past_the_cap_takes_the_heap_and_under_it_the_frame() {
    const EXPECTED_EXIT: i32 = 6;
    let source = r#"
@inline(never)
fn under_cap() : i64 {
    let mut buf = new i64[4000];
    buf[0] = 1;
    buf[3999] = 2;
    return buf[0] + buf[3999] + buf[2000];
}

@inline(never)
fn over_cap() : i64[] {
    let mut buf = new i64[4200];
    buf[0] = 1;
    buf[4199] = 2;
    return buf;
}

fn main() : i32 {
    let over : i64[] = over_cap();
    return (under_cap() + over[0] + over[4199] + over[2000]) as i32;
}
"#;
    let module = EmittedModule::emit(source, "stack_cap");
    let under = module.function("under_cap");
    under.assert_array_slots(1, "inside the cap the buffer is a frame slot");
    under.assert_reaches_no_allocator("no allocator call for a frame buffer");
    let over = module.function("over_cap");
    over.assert_array_slots(0, "past the cap the region does not fit a frame slot");
    over.assert_allocates_from_libc("a region past the cap and below the huge tier is libc's");
    over.assert_never_calls(symbol::FREE, "the caller owns the returned block");
    module.function("main").assert_calls(
        symbol::HUGE_FREE,
        "the caller releases the block through the dispatcher",
    );
    assert_balanced("stack_cap", source, EXPECTED_EXIT, 1);
}

/// A frame buffer declared in a loop is zeroed again each iteration.
///
/// Each round adds the round number to slot 0 and sums slot 0. Zeroed per
/// round, the slot holds 0, 1, 2, 3, 4 and the sum is 10. A slot carried over
/// without clearing would hold the running 0, 1, 3, 6, 10 and sum to 20.
#[test]
fn test_stack_array_declared_in_a_loop_is_cleared_every_iteration() {
    const EXPECTED_EXIT: i32 = 10;
    let source = r#"
@inline(never)
fn rezeroed(rounds : i32) : i64 {
    let mut total : i64 = 0;
    for (i of 0..rounds) {
        let mut buf = new i64[8];
        buf[0] = buf[0] + (i as i64);
        total = total + buf[0];
    }
    return total;
}

fn main() : i32 {
    return rezeroed(5) as i32;
}
"#;
    let module = EmittedModule::emit(source, "stack_rezero");
    let probe = module.function("rezeroed");
    probe.assert_array_slots(1, "one slot serves every iteration");
    probe.assert_slots_in_entry_block("the slot is reserved once, at entry");
    probe.assert_reaches_no_allocator("the frame holds every iteration's buffer");
    assert_balanced("stack_rezero", source, EXPECTED_EXIT, 0);
}

/// A stack object's `drop()` runs once, at the end of its own block, not at the
/// end of the function.
///
/// The inner `Node` drops when its block closes, so the log reads 1 at the
/// check. A drop deferred to function exit reads 0, builds the extra node and
/// ends at 2; a double drop reads 2 and also ends off 1.
#[test]
fn test_stack_object_drops_once_when_its_block_closes() {
    const EXPECTED_DROPS: i32 = 1;
    const SCENARIO: &str = r#"
@inline(never)
fn scenario(log : Shared<Log>) : void {
    {
        let a : Node = new Node(1, log);
    }
    if (log.n != 1) { let extra : Node = new Node(0, log); }
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_DROPS, SCENARIO), "stack_block");
    let scenario = module.function("scenario");
    scenario.assert_object_slots_at_least(1, "the block-local node is a frame slot");
    scenario.assert_never_calls(
        symbol::MALLOC,
        "no node of this scenario outlives its frame",
    );
    assert_counted("stack_block", EXPECTED_DROPS, SCENARIO, 0);
}

/// An early `return` drops the live stack locals in reverse declaration order,
/// each exactly once, and not the one declared after the return.
///
/// `a` holds tag 1 and `b` tag 2; `stop` is true so `c` is never built. The log
/// reads 0 * 10 + 2 = 2 after `b`, then 2 * 10 + 1 = 21 after `a`.
#[test]
fn test_stack_objects_drop_in_reverse_order_on_an_early_return() {
    const EXPECTED_LOG: i32 = 21;
    const SCENARIO: &str = r#"
@inline(never)
fn early(log : Shared<Log>, stop : bool) : i32 {
    let a : Tag = new Tag(1, log);
    let b : Tag = new Tag(2, log);
    if (stop) { return 7; }
    let c : Tag = new Tag(3, log);
    return 0;
}

fn scenario(log : Shared<Log>) : void { let r = early(log, true); }
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_LOG, SCENARIO), "stack_return");
    let early = module.function("early");
    early.assert_object_slots_at_least(2, "the tags built before the return are frame slots");
    early.assert_reaches_no_allocator("a tag that never leaves its frame needs no block");
    assert_counted("stack_return", EXPECTED_LOG, SCENARIO, 0);
}

/// `break` drops the iteration's stack local before the loop is left.
///
/// Iterations 0, 1, 2 build tags 1, 2, 3, each dropped when its iteration ends
/// or breaks: the log reads 1, 12, 123. A missed drop on the breaking
/// iteration reads 12.
#[test]
fn test_stack_object_drops_each_iteration_including_the_breaking_one() {
    const EXPECTED_LOG: i32 = 123;
    const SCENARIO: &str = r#"
@inline(never)
fn scenario(log : Shared<Log>) : void {
    let mut i : i32 = 0;
    while (true) {
        let a : Tag = new Tag(i + 1, log);
        if (i == 2) { break; }
        i = i + 1;
    }
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_LOG, SCENARIO), "stack_break");
    let scenario = module.function("scenario");
    scenario.assert_object_slots(1, "one declaration site, one slot for every iteration");
    scenario.assert_slots_in_entry_block("the loop's slot is reserved at entry");
    assert_counted("stack_break", EXPECTED_LOG, SCENARIO, 0);
}

/// A `throw` unwinds through two stack locals, dropping both once, newest first.
///
/// `risky` builds tags 1 and 2 and throws. The unwind drops `b` then `a`: the
/// log reads 2, then 2 * 10 + 1 = 21. The catch block adds nothing.
#[test]
fn test_stack_objects_drop_in_reverse_order_when_a_throw_unwinds() {
    const EXPECTED_LOG: i32 = 21;
    const SCENARIO: &str = r#"
exception Boom : RuntimeException { constructor(m : string) { super(m); } }

@inline(never)
fn risky(log : Shared<Log>) : void ! Boom {
    let a : Tag = new Tag(1, log);
    let b : Tag = new Tag(2, log);
    throw Boom("x");
}

fn scenario(log : Shared<Log>) : void {
    try { risky(log); } catch e : Boom { }
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_LOG, SCENARIO), "stack_throw");
    module.function("risky").assert_object_slots(
        2,
        "both tags are frame slots, the unwind reaches them there",
    );
    assert_counted("stack_throw", EXPECTED_LOG, SCENARIO, 0);
}

/// An object lent to a borrowing callee stays in the frame.
///
/// `lend(41)`: the cell holds 41, `read` returns it, plus 1 is 42. A callee that
/// only reads cannot retain its argument, so lending must not force the heap;
/// the `own` twin in the heap matrix is the half that forces it.
#[test]
fn test_stack_object_lent_to_a_borrowing_callee_stays_in_the_frame() {
    const EXPECTED_EXIT: i32 = 42;
    const BODY: &str = r#"
@inline(never)
fn read(c : Cell) : i64 { return c.v; }

@inline(never)
fn lend(k : i64) : i64 {
    let c : Cell = new Cell(k);
    return read(c) + 1;
}

fn main() : i32 {
    return lend(41) as i32;
}
"#;
    let source = [CELL, BODY].concat();
    let module = EmittedModule::emit(&source, "stack_lent");
    let lend = module.function("lend");
    lend.assert_object_slots(1, "a borrowing callee does not retain the cell");
    lend.assert_reaches_no_allocator("the lent cell lives and dies in its frame");
    assert_balanced("stack_lent", &source, EXPECTED_EXIT, 0);
}
