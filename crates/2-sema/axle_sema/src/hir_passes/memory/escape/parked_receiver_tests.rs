//! An allocation whose constructor parks the object it builds escapes the frame
//! through the constructor, however the result is used afterwards.

use super::tests::tiers;
use crate::tests::{analyze_code, user_fn};

const HEAP: &str = "heap";
const STACK: &str = "stack";

/// The tier of every allocation in function `adopt` of `source`.
fn adopt_tiers(source: &str) -> Vec<&'static str> {
    let program = analyze_code(source).expect("the fixture compiles");
    tiers(user_fn(&program, "adopt"))
}

const PARKS_THEN_RAISES: &str = "\
exception Boom : RuntimeException { constructor(m : string) { super(m); } }
@inline(never)
fn refuse() : string ! Boom { throw Boom(\"refused\"); }
class Registry {
    pub last : Pinned | null;
    constructor() { self.last = null; }
}
class Pinned {
    pub tag : i32;
    constructor(mut reg : Registry) ! Boom {
        self.tag = 7;
        reg.last = self;
        let reason = refuse();
    }
}
fn adopt(reg : Registry) : void ! Boom { let p = new Pinned(reg); }
fn main() : i32 { return 0; }
";

/// The constructor stores `self` into a field of its argument, so the holder
/// frees the block and a frame slot cannot stand in for it.
#[test]
fn test_escape_constructor_parking_its_receiver_then_raising_stays_on_the_heap() {
    assert_eq!(adopt_tiers(PARKS_THEN_RAISES), vec![HEAP]);
}

const PARKS_WITHOUT_RAISING: &str = "\
class Registry {
    pub last : Pinned | null;
    constructor() { self.last = null; }
}
class Pinned {
    pub tag : i32;
    constructor(mut reg : Registry) {
        self.tag = 7;
        reg.last = self;
    }
}
fn adopt(reg : Registry) : void { let p = new Pinned(reg); }
fn main() : i32 { return 0; }
";

/// The verdict is the constructor's, not the unwind path's: the same parking
/// constructor with nothing raised keeps its allocation off the stack too.
#[test]
fn test_escape_constructor_parking_its_receiver_without_raising_stays_on_the_heap() {
    assert_eq!(adopt_tiers(PARKS_WITHOUT_RAISING), vec![HEAP]);
}

const KEEPS_NOTHING: &str = "\
class Registry {
    pub last : Pinned | null;
    constructor() { self.last = null; }
}
class Pinned {
    pub tag : i32;
    constructor(mut reg : Registry) {
        self.tag = 7;
        reg.last = null;
    }
}
fn adopt(reg : Registry) : void { let p = new Pinned(reg); }
fn main() : i32 { return 0; }
";

/// Control: the same shape with no copy of `self` leaving the constructor stays
/// promotable, so the rule above is the parking and not the argument.
#[test]
fn test_escape_constructor_keeping_nothing_is_still_stack_promoted() {
    assert_eq!(adopt_tiers(KEEPS_NOTHING), vec![STACK]);
}
