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

const CALLS_ITS_OWN_METHOD: &str = "\
class Table {
    vals : i32[];
    constructor(n : i32) {
        self.vals = new i32[n as i64];
        for (i of 0..n) { self.fill(i); }
    }
    fn fill(mut self, i : i32) : void { self.vals[i as i64] = i; }
    pub fn at(self, i : i32) : i32 { return self.vals[i as i64]; }
}
fn adopt(n : i32) : i32 { let t = new Table(n); return t.at(0); }
fn main() : i32 { return adopt(2); }
";

/// A constructor that calls a method of its own lends `self` to it and keeps no
/// copy: the allocation stays where its frame releases it.
#[test]
fn test_escape_constructor_calling_its_own_method_is_stack_promoted() {
    assert_eq!(adopt_tiers(CALLS_ITS_OWN_METHOD), vec![STACK]);
}

const CALLS_A_FIELD_METHOD: &str = "\
struct Spot {
    pub dir : string = \"\";
    pub fn root(self) : string {
        if (self.dir.byteLength > 0) { return self.dir; }
        return \"fallback\";
    }
}
class Boot {
    pub spot : Spot;
    pub problem : string = \"\";
    constructor(dir : string) {
        self.spot = Spot { dir: dir };
        let r : string = self.spot.root();
        self.problem = r;
    }
}
fn adopt(dir : string) : i32 { let b = new Boot(dir); return b.problem.byteLength as i32; }
fn main() : i32 { return adopt(\"x\") - 1; }
";

/// A constructor that calls a struct method on one of its fields lends the
/// object an address inside it, and a `string` result carries no address back:
/// the allocation stays where its frame releases it.
#[test]
fn test_escape_constructor_calling_a_field_method_is_stack_promoted() {
    assert_eq!(adopt_tiers(CALLS_A_FIELD_METHOD), vec![STACK]);
}

const HANDS_ITSELF_TO_A_KEEPER: &str = "\
class Registry {
    pub last : Pinned | null;
    constructor() { self.last = null; }
}
@inline(never)
fn park(mut reg : Registry, p : Pinned) : void { reg.last = p; }
class Pinned {
    pub tag : i32;
    constructor(mut reg : Registry) {
        self.tag = 7;
        park(reg, self);
    }
}
fn adopt(reg : Registry) : void { let p = new Pinned(reg); }
fn main() : i32 { return 0; }
";

/// Control: a callee that stores the receiver it is lent is a holder, so the
/// lending rule above clears no call that keeps `self`.
#[test]
fn test_escape_constructor_handing_itself_to_a_keeper_stays_on_the_heap() {
    assert_eq!(adopt_tiers(HANDS_ITSELF_TO_A_KEEPER), vec![HEAP]);
}
