//! Every kind of owned value, sent down every route it can take, counted.
//!
//! The axes are the value ([`Item`]) and the route ([`Journey`]): stored by
//! name or by literal, given away, returned, thrown past, traded, dropped by
//! hand. Each pair is a program and a test of its own, so a red one names what
//! broke.
//!
//! A program must read back what it stored. Its destructor overwrites the value
//! and `churn` reuses freed blocks, so a value released too early is a wrong
//! answer rather than luck. It is counted at `O0`, where the tally is the
//! compiler's own release plan. A pair known to leak says by how many blocks
//! ([`Journey::leaked`]), so neither a second release nor a larger leak hides
//! behind it.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;

mod items;
mod journeys;

use items::Item;
use journeys::Journey;

/// The declarations every program shares; the marks are [`program`]'s.
const COMMON: &str = r#"
exception Boom { constructor(m : string) { super(m); } }

class Node {
    pub v : i32;
    pub words : i32[];
    constructor(v : i32) {
        self.v = v;
        self.words = new i32[4];
        self.words[0] = v;
    }
    drop() { self.v = -77; }
}
enum Slot { Empty, Full(Node), }
struct Inner { pub node : Node; pub tag : i32; }
class Holder {
    pub node : Node;
    constructor(own node : Node) { self.node = node; }
}

fn filled(v : i32) : i32[] {
    let xs : i32[] = new i32[4];
    xs[0] = v;
    return xs;
}
fn row(v : i32) : Node[] {
    let xs : Node[] = new Node[3];
    for (i of 0..3) { xs[i] = new Node(v); }
    return xs;
}
fn grid(v : i32) : i32[][] {
    let xs : i32[][] = new i32[][3];
    for (i of 0..3) { xs[i] = filled(v); }
    return xs;
}
fn peek(slot : Slot) : i32 {
    return match slot { Slot::Full(n) => n.v, Slot::Empty => 0, };
}
fn make(v : i32) : {ty} { return {made}; }

struct Pack { pub item : {ty}; pub weight : i32; }
class Shelf {
    pub kept : Pack;
    constructor() { self.kept = Pack { item: make(1), weight: 1 }; }
}
class Cell {
    pub item : {ty};
    constructor(own item : {ty}) { self.item = {moved}item; }
}

fn readItem(it : {ty}) : i32 { return {read_it}; }
fn readPack(p : Pack) : i32 { return {read_p}; }
fn readCell(c : Cell) : i32 { return {read_c}; }
fn churn() : i32 {
    var sum : i32 = 0;
    for (i of 0..6) {
        let n = new Node(900 + i);
        let xs = filled(900);
        sum = sum + n.v + xs[0];
    }
    return sum;
}
"#;

/// The enum whose payload is the item, for the values a payload accepts.
const PAYLOAD_ENUM: &str = r#"
enum Maybe { None, Some({ty}), }
fn readMaybe(m : Maybe) : i32 {
    return match m { Maybe::Some(it) => {read_it}, Maybe::None => 0, };
}
"#;

/// Runs the journey twice: a block the first run freed too early is one the
/// second allocates into.
const MAIN: &str = "
fn main() : i32 {
    if (run(true) != 4) { return 1; }
    if (run(true) != 4) { return 2; }
    return 0;
}
";

/// The program sending `item` down `journey`.
fn program(journey: Journey, item: Item) -> String {
    let payload_enum = match journey {
        Journey::EnumBuilt | Journey::EnumReplaced => PAYLOAD_ENUM,
        _ => "",
    };
    let body = journey.body();
    let helpers = journey.helpers();
    format!("{COMMON}{payload_enum}{helpers}\nfn run(flag : bool) : i32 {{{body}\n}}\n{MAIN}")
        .replace("{ty}", item.ty())
        .replace("{made}", item.made())
        .replace("{moved}", item.moved_by())
        .replace("{given}", item.given_by())
        .replace("{read_it}", &item.read("it"))
        .replace("{read_p}", &item.read("p.item"))
        .replace("{read_c}", &item.read("c.item"))
        .replace("{read_d}", &item.read("d.item"))
}

/// Run `journey` with `item` at both levels, and hold its tally.
fn assert_read_back_and_counted(journey: Journey, item: Item) {
    let source = program(journey, item);
    let tag = format!("journey_{journey:?}_{item:?}");
    let (allocs, frees) = tally_at(&source, &tag, OptLevel::O0);
    let leaked = journey.leaked(item);
    assert_eq!(
        allocs,
        frees + leaked,
        "{tag}: {allocs} allocations against {frees} releases, {leaked} known to leak"
    );
    let (allocs, frees) = tally_at(&source, &format!("{tag}_o2"), OptLevel::O2);
    assert!(
        frees <= allocs,
        "{tag} at O2: {allocs} allocations against {frees} releases"
    );
}

/// One test per item a journey accepts: `<journey>::<item>`.
macro_rules! journeys {
    ($($module:ident = $journey:ident [$($name:ident = $item:ident),* $(,)?];)*) => {
        $(mod $module {
            use super::*;
            $(#[test]
            fn $name() {
                assert_read_back_and_counted(Journey::$journey, Item::$item);
            })*
        })*
    };
}

journeys! {
    struct_stored = StructStored [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    literal_stored = LiteralStored [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    struct_kept = StructKept [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    struct_eaten = StructEaten [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    struct_returned = StructReturned [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    struct_stays = StructStays [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    struct_on_one_path = StructOnOnePath [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    struct_in_loop = StructInLoop [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    object_built = ObjectBuilt [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    object_field_replaced = ObjectFieldReplaced [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    enum_built = EnumBuilt [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    enum_replaced = EnumReplaced [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    array_slot = ArraySlot [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    array_slot_replaced = ArraySlotReplaced [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    slot_dropped = SlotDropped [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    throw_between = ThrowBetween [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    swapped = Swapped [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    reassigned = Reassigned [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    reassigned_on_one_path = ReassignedOnOnePath [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    chosen = Chosen [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    shared_cell = SharedCell [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    nullable_field = NullableField [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    try_finally = TryFinally [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    deferred_drop = DeferredDrop [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    static_factory = StaticFactory [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    generic_box = GenericBox [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    break_after_make = BreakAfterMake [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
    returned_early = ReturnedEarly [
        test_an_object_is_read_back_and_counted = Object,
        test_an_array_is_read_back_and_counted = Array,
        test_an_array_of_objects_is_read_back_and_counted = Objects,
        test_an_array_of_arrays_is_read_back_and_counted = Rows,
        test_a_shared_handle_is_read_back_and_counted = Shared,
        test_an_enum_payload_is_read_back_and_counted = EnumPayload,
        test_a_struct_is_read_back_and_counted = Struct,
        test_an_object_holding_another_is_read_back_and_counted = Holder,
    ];
}
