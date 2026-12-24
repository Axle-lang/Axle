//! Hover says who holds a value and when it is released.

mod common;

use common::hover_on;

const SOURCE: &str = "\
class Node { pub(file) n : i32; constructor(n : i32) { self.n = n; } }
fn reads(node : Node) : i32 { return node.n; }
fn writes(mut changed : Node) : void { changed.n = 2; }
fn takes(own given : Node) : i32 { return given.n; }
fn names(label : string, count : i32) : i32 { return count; }
fn main() : i32 {
    let kept = new Node(1);
    let counted = share new Node(2);
    let fixed = 3;
    var moving = 4;
    moving = moving + fixed;
    return moving + reads(kept) + counted.n;
}
";

#[test]
fn test_hover_owned_local_says_when_it_is_released() {
    let text = hover_on(SOURCE, "let kept");
    assert!(text.contains("*local binding*"), "{text}");
    assert!(text.contains("**Owned** · released at the end"), "{text}");
}

#[test]
fn test_hover_shared_local_says_its_last_holder_releases_it() {
    let text = hover_on(SOURCE, "let counted");
    assert!(text.contains("**Shared** · released when"), "{text}");
}

#[test]
fn test_hover_parameter_says_how_it_came_in() {
    let borrowed = hover_on(SOURCE, "reads(node");
    assert!(borrowed.contains("**Borrowed** · read only"), "{borrowed}");
    let written = hover_on(SOURCE, "mut changed");
    assert!(written.contains("**Borrowed as `mut`**"), "{written}");
    let taken = hover_on(SOURCE, "own given");
    assert!(taken.contains("**Taken with `own`**"), "{taken}");
    let text = hover_on(SOURCE, "names(label");
    assert!(text.contains("**Borrowed**"), "{text}");
}

/// Nobody releases a number: a section about it would be noise on most hovers.
#[test]
fn test_hover_number_has_no_memory_section() {
    for place in ["let fixed", "string, count"] {
        let text = hover_on(SOURCE, place);
        assert!(text.contains("i32"), "{text}");
        assert!(!text.contains("---"), "{text}");
    }
}

#[test]
fn test_hover_reassigned_local_says_so() {
    let text = hover_on(SOURCE, "var moving");
    assert!(text.contains("**Reassigned** in this function"), "{text}");
}
