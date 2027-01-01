//! A field given to a constructor: kept by the object it builds, or only read by its body.
//!
//! `List.refill` replaces the array each program below gives to a constructor.

use crate::tests::array_releases_in;

const LIST: &str = "class List {
    pub items : i64[];
    List() { self.items = new i64[4]; }
    pub fn refill(mut self) : void { self.items = new i64[8]; }
}
";

/// The arrays `List.refill` releases in a program made of `LIST` and `rest`.
fn releases_beside(rest: &str) -> usize {
    array_releases_in("List.refill", &format!("{LIST}{rest}"))
}

const READER: &str = "class Reader {
    pub n : i64;
    Reader(items : i64[]) { self.n = items.length; }
}
";

/// The constructor reads the array and the object keeps a number.
#[test]
fn test_constructor_that_reads_the_array_keeps_the_release() {
    let user = "fn run() : i64 {
    var list = new List();
    list.refill();
    let reader = new Reader(list.items);
    return reader.n;
}
";
    assert_eq!(releases_beside(&format!("{READER}{user}")), 1);
}

/// The constructor hands the array to a function, which only reads it either.
#[test]
fn test_constructor_that_relays_the_array_to_a_reader_keeps_the_release() {
    let rest = "fn count(items : i64[]) : i64 { return items.length; }
class Reader {
    pub n : i64;
    Reader(items : i64[]) { self.n = count(items); }
}
fn run() : i64 {
    var list = new List();
    let reader = new Reader(list.items);
    list.refill();
    return reader.n;
}
";
    assert_eq!(releases_beside(rest), 1);
}

/// The constructor refills the very object whose array it is reading.
#[test]
fn test_constructor_that_replaces_the_array_it_reads_withholds_the_release() {
    let rest = "class Reader {
    pub n : i64;
    Reader(items : i64[], mut list : List) { list.refill(); self.n = items[0]; }
}
fn run() : i64 {
    var list = new List();
    let reader = new Reader(list.items, mut list);
    return reader.n;
}
";
    assert_eq!(releases_beside(rest), 0);
}

/// The same constructor, given the array of another object.
#[test]
fn test_constructor_that_replaces_the_array_of_another_object_keeps_the_release() {
    let rest = "class Reader {
    pub n : i64;
    Reader(items : i64[], mut list : List) { list.refill(); self.n = items[0]; }
}
fn run() : i64 {
    let from = new List();
    var list = new List();
    let reader = new Reader(from.items, mut list);
    return reader.n;
}
";
    assert_eq!(releases_beside(rest), 1);
}

/// The base constructor runs on the object being built, which no argument of `super(…)`
/// names: the call is not proven to leave the array alone.
#[test]
fn test_base_constructor_that_replaces_an_array_withholds_the_release() {
    let rest = "class Base {
    pub data : i64[];
    pub n : i64;
    Base(items : i64[]) { self.data = new i64[4]; self.grow(); self.n = items[0]; }
    pub fn grow(mut self) : void { self.data = new i64[8]; }
}
class Sub extends Base { Sub(from : Base) { super(from.data); } }
";
    assert_eq!(array_releases_in("Base.grow", rest), 0);
}
