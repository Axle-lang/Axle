//! What happens to a value between the line that makes it and the exit that
//! releases it.
//!
//! A text names the item through marks [`super::program`] fills: `{ty}`,
//! `{moved}` and `{given}` (the words of [`Item::moved_by`] and
//! [`Item::given_by`]) and `{read_d}`, the read of `d.item`.

use super::items::Item;

/// One route a value takes, ending on a read that must give 4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Journey {
    /// A named struct is stored in a field.
    StructStored,
    /// A struct literal is written at the store.
    LiteralStored,
    /// A callee stores the struct it is given.
    StructKept,
    /// A callee takes the struct and keeps nothing.
    StructEaten,
    /// A named struct is returned.
    StructReturned,
    /// The struct never leaves the frame.
    StructStays,
    /// The struct is stored on one path only.
    StructOnOnePath,
    /// Each turn stores a struct over the last one.
    StructInLoop,
    /// A constructor keeps the value.
    ObjectBuilt,
    /// Each turn stores a value over a field.
    ObjectFieldReplaced,
    /// An enum payload keeps the value.
    EnumBuilt,
    /// Each turn builds an enum over the last one.
    EnumReplaced,
    /// An array of objects keeps the values.
    ArraySlot,
    /// Each turn stores an object over a slot.
    ArraySlotReplaced,
    /// One slot of an array is dropped by hand.
    SlotDropped,
    /// A raise abandons the value before it is stored.
    ThrowBetween,
    /// Two names trade their values each turn.
    Swapped,
    /// Each turn stores a value over a name.
    Reassigned,
    /// A name is stored into on one path only.
    ReassignedOnOnePath,
    /// A choice picks one of two names.
    Chosen,
    /// A counted object holds the value under two names.
    SharedCell,
    /// A nullable field is filled, emptied and filled again.
    NullableField,
    /// A return leaves through a `finally`.
    TryFinally,
    /// A `defer` drops the owner.
    DeferredDrop,
    /// A static function builds the owner.
    StaticFactory,
    /// A generic class holds the owner.
    GenericBox,
    /// A loop is left with the value in hand.
    BreakAfterMake,
    /// Two names, each returned on its own path.
    ReturnedEarly,
}

impl Journey {
    /// The declarations the journey adds to the common ones.
    pub(super) fn helpers(self) -> &'static str {
        match self {
            Journey::StructStored => {
                r#"
fn fill(mut s : Shelf) : void {
    let it = make(4);
    let p = Pack { item: {moved}it, weight: 2 };
    s.kept = own p;
}"#
            }
            Journey::LiteralStored => {
                r#"
fn fill(mut s : Shelf) : void {
    let it = make(4);
    s.kept = Pack { item: {moved}it, weight: 2 };
}"#
            }
            Journey::StructKept => {
                r#"
fn keep(mut s : Shelf, own p : Pack) : void {
    s.kept = own p;
}
fn fill(mut s : Shelf) : void {
    let it = make(4);
    let p = Pack { item: {moved}it, weight: 2 };
    keep(mut s, own p);
}"#
            }
            Journey::StructEaten => {
                r#"
fn eat(own p : Pack) : i32 {
    return readPack(p);
}"#
            }
            Journey::StructReturned => {
                r#"
fn build() : Pack {
    let it = make(4);
    let p = Pack { item: {moved}it, weight: 2 };
    return p;
}"#
            }
            Journey::StructOnOnePath => {
                r#"
fn fill(mut s : Shelf, yes : bool) : void {
    let it = make(4);
    let p = Pack { item: {moved}it, weight: 2 };
    if (yes) {
        s.kept = own p;
    }
}"#
            }
            Journey::StructInLoop => {
                r#"
fn fill(mut s : Shelf, v : i32) : void {
    let it = make(v);
    let p = Pack { item: {moved}it, weight: v };
    s.kept = own p;
}"#
            }
            Journey::ObjectBuilt => {
                r#"
fn build() : Cell {
    let it = make(4);
    return new Cell({given}it);
}"#
            }
            Journey::EnumBuilt => {
                r#"
fn build() : Maybe {
    let it = make(4);
    return Maybe::Some(it);
}"#
            }
            Journey::ThrowBetween => {
                r#"
fn risky(yes : bool) : i32 ! Boom {
    if (yes) {
        throw Boom("x");
    }
    return 0;
}
fn build(yes : bool) : Pack ! Boom {
    let it = make(4);
    let z = risky(yes);
    return Pack { item: {moved}it, weight: z };
}"#
            }
            Journey::NullableField => {
                r#"
class Nest {
    pub cell : Cell | null;
    constructor() {
        self.cell = null;
    }
}"#
            }
            Journey::TryFinally => {
                r#"
fn work(yes : bool) : i32 {
    let it = make(4);
    try {
        if (yes) {
            return readItem(it);
        }
    } finally {
        churn();
    }
    return 0;
}"#
            }
            Journey::DeferredDrop => {
                r#"
fn work() : i32 {
    let c = new Cell(make(4));
    defer {
        drop c;
    }
    churn();
    return readCell(c);
}"#
            }
            Journey::StaticFactory => {
                r#"
class Mill {
    constructor() {
    }
    pub static fn press(v : i32) : Cell {
        return new Cell(make(v));
    }
}"#
            }
            Journey::GenericBox => {
                r#"
class Crate<T> {
    pub item : T;
    constructor(own item : T) {
        self.item = item;
    }
}"#
            }
            Journey::ReturnedEarly => {
                r#"
fn pick(yes : bool) : {ty} {
    let a = make(4);
    let b = make(9);
    if (yes) {
        return {moved}a;
    }
    return {moved}b;
}"#
            }
            Journey::StructStays
            | Journey::ObjectFieldReplaced
            | Journey::EnumReplaced
            | Journey::ArraySlot
            | Journey::ArraySlotReplaced
            | Journey::SlotDropped
            | Journey::Swapped
            | Journey::Reassigned
            | Journey::ReassignedOnOnePath
            | Journey::Chosen
            | Journey::SharedCell
            | Journey::BreakAfterMake => "",
        }
    }

    /// The body of `fn run(flag : bool) : i32`.
    pub(super) fn body(self) -> &'static str {
        match self {
            Journey::StructStored => {
                r#"
    var s = new Shelf();
    fill(mut s);
    churn();
    return readPack(s.kept);"#
            }
            Journey::LiteralStored => {
                r#"
    var s = new Shelf();
    fill(mut s);
    churn();
    return readPack(s.kept);"#
            }
            Journey::StructKept => {
                r#"
    var s = new Shelf();
    fill(mut s);
    churn();
    return readPack(s.kept);"#
            }
            Journey::StructEaten => {
                r#"
    let it = make(4);
    let p = Pack { item: {moved}it, weight: 2 };
    let got = eat(own p);
    churn();
    return got;"#
            }
            Journey::StructReturned => {
                r#"
    let p = build();
    churn();
    return readPack(p);"#
            }
            Journey::StructStays => {
                r#"
    let it = make(4);
    let p = Pack { item: {moved}it, weight: 2 };
    churn();
    return readPack(p);"#
            }
            Journey::StructOnOnePath => {
                r#"
    var s = new Shelf();
    fill(mut s, flag);
    fill(mut s, !flag);
    churn();
    return readPack(s.kept);"#
            }
            Journey::StructInLoop => {
                r#"
    var s = new Shelf();
    for (k of 1..5) {
        fill(mut s, k);
        churn();
    }
    return readPack(s.kept);"#
            }
            Journey::ObjectBuilt => {
                r#"
    let c = build();
    churn();
    return readCell(c);"#
            }
            Journey::ObjectFieldReplaced => {
                r#"
    let c = new Cell(make(1));
    for (k of 2..5) {
        c.item = make(k);
        churn();
    }
    return readCell(c);"#
            }
            Journey::EnumBuilt => {
                r#"
    let m = build();
    churn();
    return readMaybe(m);"#
            }
            Journey::EnumReplaced => {
                r#"
    var m : Maybe = Maybe::None;
    for (k of 1..5) {
        m = Maybe::Some(make(k));
        churn();
    }
    return readMaybe(m);"#
            }
            Journey::ArraySlot => {
                r#"
    let xs : Cell[] = new Cell[3];
    for (i of 0..3) {
        xs[i] = new Cell(make(i + 2));
    }
    churn();
    return readCell(xs[2]);"#
            }
            Journey::ArraySlotReplaced => {
                r#"
    let xs : Cell[] = new Cell[2];
    xs[0] = new Cell(make(1));
    xs[1] = new Cell(make(1));
    for (k of 2..5) {
        xs[1] = new Cell(make(k));
        churn();
    }
    return readCell(xs[1]);"#
            }
            Journey::SlotDropped => {
                r#"
    let xs : Cell[] = new Cell[3];
    for (i of 0..3) {
        xs[i] = new Cell(make(i + 2));
    }
    drop xs[1];
    churn();
    return readCell(xs[2]);"#
            }
            Journey::ThrowBetween => {
                r#"
    var got : i32 = 0;
    for (k of 0..3) {
        try {
            let p = build(k == 1);
            got = readPack(p);
        } catch e : Boom {
            got = got + 0;
        }
    }
    churn();
    return got;"#
            }
            Journey::Swapped => {
                r#"
    var a = make(9);
    var b = make(4);
    for (k of 0..3) {
        let t = {moved}a;
        a = {moved}b;
        b = {moved}t;
    }
    churn();
    return readItem(a);"#
            }
            Journey::Reassigned => {
                r#"
    var a = make(1);
    for (k of 2..5) {
        a = make(k);
        churn();
    }
    return readItem(a);"#
            }
            Journey::ReassignedOnOnePath => {
                r#"
    var a = make(4);
    if (!flag) {
        a = make(9);
    }
    churn();
    return readItem(a);"#
            }
            Journey::Chosen => {
                r#"
    let a = make(4);
    let b = make(9);
    let c = flag ? {moved}a : {moved}b;
    churn();
    return readItem(c);"#
            }
            Journey::SharedCell => {
                r#"
    let c : Shared<Cell> = share new Cell(make(4));
    let d = c;
    churn();
    return {read_d};"#
            }
            Journey::NullableField => {
                r#"
    var n = new Nest();
    n.cell = new Cell(make(1));
    n.cell = null;
    n.cell = new Cell(make(4));
    churn();
    let c = n.cell;
    if (c == null) {
        return 0;
    }
    return readCell(c);"#
            }
            Journey::TryFinally => {
                r#"
    return work(flag);"#
            }
            Journey::DeferredDrop => {
                r#"
    return work();"#
            }
            Journey::StaticFactory => {
                r#"
    let c = Mill::press(4);
    churn();
    return readCell(c);"#
            }
            Journey::GenericBox => {
                r#"
    let c = new Crate<Cell>(new Cell(make(4)));
    churn();
    return readCell(c.item);"#
            }
            Journey::BreakAfterMake => {
                r#"
    var got : i32 = 0;
    for (k of 0..6) {
        let it = make(k);
        if (k == 4) {
            got = readItem(it);
            break;
        }
        if (k == 2) {
            continue;
        }
        churn();
    }
    return got;"#
            }
            Journey::ReturnedEarly => {
                r#"
    let it = pick(flag);
    let other = pick(!flag);
    churn();
    return readItem(it);"#
            }
        }
    }

    /// The blocks `item` leaks on this journey over the two runs, zero when the
    /// pair is balanced.
    pub(super) fn leaked(self, item: Item) -> u64 {
        self.leaks()
            .iter()
            .find(|(leaking, _)| *leaking == item)
            .map_or(0, |(_, blocks)| *blocks)
    }

    fn leaks(self) -> &'static [(Item, u64)] {
        match self {
            Journey::StructStored | Journey::LiteralStored | Journey::StructKept => &[
                (Item::Object, 4),
                (Item::Array, 2),
                (Item::Objects, 14),
                (Item::Rows, 14),
                (Item::Shared, 2),
                (Item::EnumPayload, 8),
                (Item::Struct, 4),
                (Item::Holder, 6),
            ],
            Journey::StructEaten => &[(Item::Rows, 6), (Item::EnumPayload, 4)],
            Journey::StructReturned => &[
                (Item::Object, 4),
                (Item::Array, 2),
                (Item::Objects, 14),
                (Item::Rows, 8),
                (Item::EnumPayload, 4),
                (Item::Holder, 6),
            ],
            Journey::StructStays | Journey::ReassignedOnOnePath | Journey::TryFinally => {
                &[(Item::Objects, 12), (Item::Rows, 6)]
            }
            Journey::StructOnOnePath => &[
                (Item::Object, 8),
                (Item::Array, 4),
                (Item::Objects, 28),
                (Item::Rows, 22),
                (Item::Shared, 4),
                (Item::EnumPayload, 12),
                (Item::Struct, 8),
                (Item::Holder, 12),
            ],
            Journey::StructInLoop => &[
                (Item::Object, 16),
                (Item::Array, 8),
                (Item::Objects, 56),
                (Item::Rows, 38),
                (Item::Shared, 8),
                (Item::EnumPayload, 20),
                (Item::Struct, 16),
                (Item::Holder, 24),
            ],
            Journey::ObjectBuilt
            | Journey::SharedCell
            | Journey::DeferredDrop
            | Journey::StaticFactory
            | Journey::GenericBox => &[(Item::Rows, 6)],
            Journey::ObjectFieldReplaced => {
                &[(Item::Objects, 36), (Item::Rows, 24), (Item::Struct, 12)]
            }
            Journey::EnumBuilt => &[(Item::Rows, 6), (Item::Shared, 2)],
            Journey::EnumReplaced => &[(Item::Rows, 24)],
            Journey::ArraySlot | Journey::SlotDropped => &[(Item::Rows, 18)],
            Journey::ArraySlotReplaced => &[
                (Item::Object, 18),
                (Item::Array, 12),
                (Item::Objects, 48),
                (Item::Rows, 42),
                (Item::Shared, 12),
                (Item::EnumPayload, 18),
                (Item::Struct, 18),
                (Item::Holder, 24),
            ],
            Journey::ThrowBetween => &[
                (Item::Object, 8),
                (Item::Array, 4),
                (Item::Objects, 40),
                (Item::Rows, 22),
                (Item::Shared, 4),
                (Item::EnumPayload, 8),
                (Item::Struct, 4),
                (Item::Holder, 12),
            ],
            Journey::Swapped => &[(Item::Objects, 24), (Item::Rows, 12), (Item::Struct, 8)],
            Journey::Reassigned => &[(Item::Objects, 48), (Item::Rows, 24)],
            Journey::Chosen => &[(Item::Objects, 24), (Item::Rows, 12), (Item::Struct, 4)],
            Journey::NullableField => &[
                (Item::Object, 6),
                (Item::Array, 4),
                (Item::Objects, 16),
                (Item::Rows, 16),
                (Item::Shared, 4),
                (Item::EnumPayload, 6),
                (Item::Struct, 6),
                (Item::Holder, 8),
            ],
            Journey::BreakAfterMake => &[(Item::Objects, 60), (Item::Rows, 30)],
            Journey::ReturnedEarly => &[(Item::Objects, 36), (Item::Rows, 18), (Item::Struct, 8)],
        }
    }
}
