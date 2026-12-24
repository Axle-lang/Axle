//! A call no declaration describes still shows a signature and what it does.

mod common;

use common::hover_on;

const SOURCE: &str = "\
fn word(buf : u8[]) : u64 { return getU64LE(buf, 0); }
fn spaces() : i8x16 { return i8x16::splat(' ' as i8); }
fn total(lanes : f32x8) : f32 { return lanes.sum(); }
fn first(text : string) : i32 { return text.byteAt(0); }
fn trusted(values : i32[]) : i32 { unsafe { return getUnchecked(values, 0); } }
fn wraps(a : i32, b : i32) : i32 { return a.wrappingAdd(b); }
fn clamps(a : i32, b : i32) : i32 { return a.saturatingAdd(b); }
fn reports(a : i32, b : i32) : i32 | null { return a.checkedMul(b); }
fn small(x : i64) : u8 { return narrowChecked<u8>(x); }
fn main() : i32 { return 0; }
";

/// The hover on `place` shows `signature`, and says `meaning` of it.
fn assert_described(place: &str, signature: &str, meaning: &str) {
    let text = hover_on(SOURCE, place);
    assert!(text.contains(signature), "{place}: {text}");
    assert!(text.contains(meaning), "{place}: {text}");
    assert!(
        !text.contains("__"),
        "{place} shows an internal name: {text}"
    );
}

#[test]
fn test_hover_word_access_is_described() {
    assert_described(
        "return getU64LE",
        "fn getU64LE(buf: u8[], i: i64) : u64",
        "little-endian",
    );
}

#[test]
fn test_hover_vector_operation_is_described() {
    let every_lane = "every lane holds `value`";
    assert_described(
        "i8x16::splat",
        "fn i8x16::splat(value: i8) : i8x16",
        every_lane,
    );
    assert_described("lanes.sum", "fn f32x8.sum() : f32", "sum of all lanes");
}

/// `text.byteAt` calls a library function that takes the text first: the author
/// sees the method they wrote.
#[test]
fn test_hover_string_method_is_shown_on_its_receiver() {
    let text = hover_on(SOURCE, "text.byteAt");
    assert!(text.contains("fn string.byteAt(i: i64) : i32"), "{text}");
    assert!(!text.contains("__string"), "{text}");
}

#[test]
fn test_hover_call_that_became_a_plain_node_is_described() {
    assert_described(
        "return getUnchecked",
        "fn getUnchecked(arr: i32[], i: i64) : i32",
        "Nothing checks the index",
    );
    assert_described(
        "narrowChecked",
        "narrowChecked<u8>",
        "stops when it does not",
    );
}

#[test]
fn test_hover_arithmetic_method_says_what_an_overflow_becomes() {
    assert_described(
        "a.wrappingAdd",
        "fn i32.wrappingAdd(other: i32) : i32",
        "wraps around",
    );
    assert_described("a.saturatingAdd", "fn i32.saturatingAdd", "closest bound");
    assert_described(
        "a.checkedMul",
        "(other: i32) : i32 | null",
        "reported as `null`",
    );
}
