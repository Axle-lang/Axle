//! An array of one object is lent to a call that may replace the array of another.
//!
//! `Buf.push` replaces the buffer that `Buf.raw` returns. Each program below lends the
//! buffer of one `Buf` to a function that pushes into a `Buf`: the store releases what it
//! displaces when the two cannot be one object, and keeps it as soon as they may be.

use crate::tests::array_releases_in;

const BUF: &str = "class Buf {
    pub(file) data : i32[];
    pub(file) used : i32 = 0;
    Buf() { self.data = new i32[4]; }
    pub fn push(mut self, v : i32) : void { self.data = new i32[v]; self.used += 1; }
    pub fn raw(self) : i32[] { return self.data; }
}
fn pack(src : i32[], mut out : Buf) : i32 { out.push(8); return src[0]; }
";

/// The buffers `Buf.push` releases in a program made of `BUF` and `rest`.
fn releases_beside(rest: &str) -> usize {
    array_releases_in("Buf.push", &format!("{BUF}{rest}"))
}

#[track_caller]
fn assert_released(programs: &[&str]) {
    for rest in programs {
        assert_eq!(releases_beside(rest), 1, "{rest}");
    }
}

#[track_caller]
fn assert_kept(programs: &[&str]) {
    for rest in programs {
        assert_eq!(releases_beside(rest), 0, "{rest}");
    }
}

/// Two objects the same body builds, whatever the way the buffer is read.
#[test]
fn test_lent_buffer_of_another_local_is_released() {
    assert_released(&[
        "fn run() : i32 {
    let from = new Buf();
    var out = new Buf();
    return pack(from.data, mut out);
}
",
        "fn run() : i32 {
    let from = new Buf();
    var out = new Buf();
    return pack(from.raw(), mut out);
}
",
        "fn run() : i32 {
    let first = new Buf();
    let from = first;
    var out = new Buf();
    return pack(from.raw(), mut out);
}
",
    ]);
}

/// One object on both sides, under one name or two.
#[test]
fn test_lent_buffer_of_the_written_object_is_kept() {
    assert_kept(&[
        "fn run() : i32 { var b = new Buf(); return pack(b.data, mut b); }\n",
        "fn run() : i32 { var b = new Buf(); return pack(b.raw(), mut b); }\n",
        "fn run() : i32 { var b = new Buf(); let c = b; return pack(c.raw(), mut b); }\n",
        "fn run() : i32 { var b = new Buf(); var c = b; return pack(b.raw(), mut c); }\n",
        "fn run() : i32 {
    var b = new Buf();
    let c = b;
    let d = c;
    return pack(d.data, mut b);
}
",
    ]);
}

/// A name assigned later may be either object.
#[test]
fn test_lent_buffer_behind_a_name_that_changed_is_kept() {
    assert_kept(&[
        "fn run(c : bool) : i32 {
    var b = new Buf();
    var from = new Buf();
    if (c) { from = b; }
    return pack(from.raw(), mut b);
}
",
        "fn run(c : bool) : i32 {
    var b = new Buf();
    let other = new Buf();
    let from = c ? b : other;
    return pack(from.raw(), mut b);
}
",
    ]);
}

/// The other argument is what a method of the object returned: the object itself.
#[test]
fn test_lent_buffer_beside_what_a_method_returned_is_kept() {
    assert_kept(&["class Chain extends Buf {
    Chain() { super(); }
    pub fn me(self) : Chain { return self; }
}
fn run() : i32 { var c = new Chain(); return pack(c.raw(), c.me()); }
"]);
}

/// Parameters are as separate as what every caller hands them.
#[test]
fn test_lent_buffer_of_a_parameter_follows_its_callers() {
    let relay = "fn relay(from : Buf, mut out : Buf) : i32 { return pack(from.raw(), mut out); }
fn deeper(from : Buf, mut out : Buf) : i32 { return relay(from, mut out); }
";
    let apart = "fn run() : i32 {
    let from = new Buf();
    var out = new Buf();
    return deeper(from, mut out);
}
";
    let joined = "fn same() : i32 { var b = new Buf(); return deeper(b, mut b); }\n";
    let renamed = "fn same() : i32 { var b = new Buf(); let c = b; return deeper(c, mut b); }\n";
    assert_released(&[&format!("{relay}{apart}")]);
    assert_kept(&[
        &format!("{relay}{joined}"),
        &format!("{relay}{renamed}"),
        // One caller that joins them is enough, whatever the others do.
        &format!("{relay}{apart}{joined}"),
    ]);
}

/// A function nothing calls is handed nothing, so it withholds nothing by itself.
#[test]
fn test_lent_buffer_in_a_function_nothing_calls_is_released() {
    assert_released(&[
        "fn idle(from : Buf, mut out : Buf) : i32 { return pack(from.raw(), mut out); }\n",
        "fn idle(from : Buf, mut out : Buf) : i32 { return pack(from.raw(), mut out); }
fn idler(from : Buf, mut out : Buf) : i32 { return idle(from, mut out); }
",
    ]);
    assert_kept(&["fn idle(mut b : Buf) : i32 { return pack(b.raw(), mut b); }\n"]);
}

/// A relay that only ever calls itself is vouched for by nobody.
#[test]
fn test_lent_buffer_of_a_recursive_parameter_is_kept_when_joined() {
    assert_kept(&["fn turn(from : Buf, mut out : Buf, n : i32) : i32 {
    if (n == 0) { return pack(from.raw(), mut out); }
    return turn(from, mut out, n - 1);
}
fn run() : i32 { var b = new Buf(); return turn(b, mut b, 3); }
"]);
}

/// The other argument holds the object the buffer was read out of.
#[test]
fn test_lent_buffer_of_an_object_inside_the_written_one_is_kept() {
    let holder = "class Box {
    pub buf : Buf;
    Box() { self.buf = new Buf(); }
}
fn fill(src : i32[], mut out : Box) : i32 { out.buf.push(8); return src[0]; }
";
    let inside = "fn run() : i32 { var b = new Box(); return fill(b.buf.raw(), mut b); }\n";
    let read_out = "fn run() : i32 {
    var b = new Box();
    let inner = b.buf;
    return fill(inner.raw(), mut b);
}
";
    let apart = "fn run() : i32 {
    let from = new Buf();
    var b = new Box();
    return fill(from.raw(), mut b);
}
";
    assert_kept(&[&format!("{holder}{inside}"), &format!("{holder}{read_out}")]);
    assert_released(&[&format!("{holder}{apart}")]);
}

/// A count is a second name.
#[test]
fn test_lent_buffer_of_a_shared_object_is_kept() {
    assert_kept(&["fn fill(src : i32[], mut out : Shared<Buf>) : i32 {
    out.push(8);
    return src[0];
}
fn run() : i32 {
    var b = share new Buf();
    let c = b;
    return fill(c.raw(), mut b);
}
"]);
}

/// A subclass is its base: the two names may be one object.
#[test]
fn test_lent_buffer_of_a_subclass_is_judged_as_its_base() {
    let wide = "class Wide extends Buf { Wide() { super(); } }\n";
    let same = "fn run() : i32 { var w = new Wide(); return pack(w.raw(), mut w); }\n";
    let as_its_base = "fn run() : i32 {
    var w = new Wide();
    var b : Buf = w;
    return pack(w.raw(), mut b);
}
";
    let apart = "fn run() : i32 {
    let from = new Wide();
    var out = new Wide();
    return pack(from.raw(), mut out);
}
";
    let beside_its_base = "fn run() : i32 {
    let from = new Wide();
    var out = new Buf();
    return pack(from.raw(), mut out);
}
";
    assert_kept(&[&format!("{wide}{same}"), &format!("{wide}{as_its_base}")]);
    assert_released(&[
        &format!("{wide}{apart}"),
        &format!("{wide}{beside_its_base}"),
    ]);
}

/// A subclass may hold what its base does not: the object named as the base hides it.
#[test]
fn test_lent_buffer_of_an_object_held_by_a_subclass_is_kept() {
    assert_kept(&["class Box { pub n : i32 = 0; }
class Full extends Box {
    pub buf : Buf;
    Full() { self.buf = new Buf(); }
}
fn fill(src : i32[], mut out : Box) : i32 {
    if (out is Full) { out.buf.push(8); }
    return src[0];
}
fn run() : i32 { var full = new Full(); return fill(full.buf.raw(), mut full); }
"]);
}

/// A function value may run a body nobody names here, whatever the object is.
#[test]
fn test_lent_buffer_beside_code_nobody_names_is_kept() {
    assert_kept(&[
        "fn apply(src : i32[], f : (i32) => i32) : i32 { return f(1) + src[0]; }
fn run() : i32 {
    let from = new Buf();
    let next = (n : i32) => n + 1;
    return apply(from.raw(), next);
}
",
    ]);
}
