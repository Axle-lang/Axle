//! The head taken off a linked list, counted: the field that held it receives a part of
//! it, so what followed the head is still the list's.
//!
//! The object taken off stays allocated: its `next` names what the list now holds, and
//! releasing it would release the rest of the list. Each case bounds that loss to the
//! objects it takes off.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;

/// A list of three elements, taken off by `pop`; `main` answers 0 when `sum` reads `left`
/// after other objects took the memory a wrong release gave back.
fn list_program(pop: &str, run: &str, left: i32) -> String {
    format!(
        r#"
class Node {{ pub v : i32; pub next : Node | null; Node(v : i32) {{ self.v = v; self.next = null; }} }}
class List {{
    pub head : Node | null;
    List() {{
        let first = new Node(1);
        let second = new Node(2);
        second.next = new Node(4);
        first.next = second;
        self.head = first;
    }}
    @inline(never) pub fn sum(self) : i32 {{
        var total = 0;
        var at = self.head;
        while (at != null) {{ total += at.v; at = at.next; }}
        return total;
    }}
    @inline(never) pub fn pop(mut self) : i32 {{ {pop} }}
}}
@inline(never) fn run(mut list : List) : void {{ {run} }}
fn main() : i32 {{
    var list = new List();
    run(mut list);
    let others = [new Node(100), new Node(200), new Node(300)];
    return list.sum() == {left} && others[0].v == 100 ? 0 : 1;
}}
"#
    )
}

/// Runs the program at both levels: nothing is released twice, and at most `taken`
/// objects stay allocated.
fn loses_only_what_it_takes_off(tag: &str, source: &str, taken: u64) {
    for (level, name) in [(OptLevel::O0, "o0"), (OptLevel::O2, "o2")] {
        let (allocs, frees) = tally_at(source, &format!("{tag}_{name}"), level);
        assert!(allocs > 0, "{tag} at {name}: nothing was allocated");
        assert!(
            frees <= allocs && allocs - frees <= taken,
            "{tag} at {name}: {frees} releases against {allocs} allocations"
        );
    }
}

#[test]
fn test_list_pop_in_a_method_keeps_what_followed_the_head() {
    let pops = [
        (
            "read_in_place",
            "let first = self.head; if (first != null) { self.head = first.next; } return 0;",
        ),
        (
            "through_a_name",
            "let first = self.head; if (first != null) { let rest = first.next; self.head = rest; } return 0;",
        ),
        (
            "returns_its_value",
            "let first = self.head; if (first == null) { return 0; } self.head = first.next; return first.v;",
        ),
    ];
    for (name, pop) in pops {
        let source = list_program(pop, "list.pop();", 6);
        loses_only_what_it_takes_off(&format!("list_pop_{name}"), &source, 1);
    }
}

#[test]
fn test_list_pop_twice_keeps_the_last_element() {
    let pop = "let first = self.head; if (first != null) { self.head = first.next; } return 0;";
    let source = list_program(pop, "list.pop(); list.pop();", 4);
    loses_only_what_it_takes_off("list_pop_twice", &source, 2);
}

/// The same store on a parameter, beside a method nobody calls.
#[test]
fn test_list_pop_through_a_parameter_keeps_what_followed_the_head() {
    let run = "let first = list.head; if (first != null) { list.head = first.next; }";
    let source = list_program("return 0;", run, 6);
    loses_only_what_it_takes_off("list_pop_param", &source, 1);
}
