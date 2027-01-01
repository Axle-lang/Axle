//! A struct, an enum or a `T[N]` built in an argument, which owns what it holds.
//!
//! ```text
//! read(Slot::Full(new Node(1)))        nobody releases the object
//!
//! let arg = Slot::Full(new Node(1));
//! read(arg);                           the block of `arg` releases it
//! ```
//!
//! Such a value has no address of its own to free: its release goes through its fields, the
//! payload of its variant or its elements, and is filed against a name.
//!
//! Entry: an argument, and who receives it. Exit: whether it takes a name.

use axle_hir::expr::HirExpr;

use super::{ArgsOwner, Binder};

impl Binder<'_> {
    /// Whether `arg` is a value made for the call and laid out in its own slot, whose
    /// parts own storage.
    ///
    /// A constructor keeps what it is handed, so the value is the object's. A choice is made
    /// for the call when each of its arms is: one that gives a name has an owner on that path.
    pub(super) fn owes_a_value(&self, owner: ArgsOwner, arg: &HirExpr) -> bool {
        let owns_storage = self.known.types.inline_value_owns_a_resource(&arg.ty);
        owner != ArgsOwner::Constructor && owns_storage && arg.is_made_where_it_is_written()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;

    use crate::tests::{self, user_fn};

    const SHAPES: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
enum Slot { Full(Node), Two(Node, Node), Num(i32), Empty }
enum Count { One(i32), None }
struct Pack { node : Node; k : i32; }
struct Point { x : i32; y : i32; }
class Keep { pub slot : Slot; Keep(own slot : Slot) { self.slot = slot; } }
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
@inline(never)
fn full(v : i32) : Slot { return Slot::Full(new Node(v)); }
@inline(never)
fn read(slot : Slot) : i32 { return match slot { Full(n) => n.v, Two(a, b) => a.v + b.v, Num(k) => k, Empty => 0, }; }
@inline(never)
fn sum(pack : Pack) : i32 { return pack.node.v + pack.k; }
@inline(never)
fn count(c : Count) : i32 { return match c { One(k) => k, None => 0, }; }
@inline(never)
fn far(p : Point) : i32 { return p.x + p.y; }
@inline(never)
fn pair(nodes : Node[2]) : i32 { return nodes[0].v + nodes[1].v; }
@inline(never)
fn rows(nodes : Node[1][2]) : i32 { return nodes[0][0].v; }
@inline(never)
fn digits(ns : i32[2]) : i32 { return ns[0] + ns[1]; }
";

    /// How many arguments `job`, whose body is `body`, names.
    fn named_by_job(body: &str) -> usize {
        let job = format!("fn job(n : i32) : i32 {{ {body} }}");
        let program = tests::analyze_code_uninlined(&format!("{SHAPES}{job}"));
        let locals = &user_fn(&program, "job").locals;
        let is_named_argument = |name: &str| name.starts_with(naming::OWN_ARGUMENT_TEMP_PREFIX);
        locals
            .iter()
            .filter(|local| is_named_argument(&local.name))
            .count()
    }

    #[test]
    fn test_owned_value_built_in_an_argument_is_named() {
        let bodies = [
            "return read(Slot::Full(new Node(n)));",
            "return read(Slot::Full(made(n)));",
            "return read(Slot::Two(new Node(n), made(n)));",
            "return read(full(n));",
            "return sum(Pack { node: new Node(n), k: n });",
            "let node = made(n); return read(Slot::Full(node));",
            "return read(n > 1 ? Slot::Full(new Node(n)) : Slot::Empty);",
            "return read(n > 1 ? full(n) : (n > 0 ? Slot::Num(n) : full(2)));",
            "return pair([new Node(n), new Node(2)]);",
            "return pair([made(n), new Node(2)]);",
            "let node = made(n); return pair([node, made(n)]);",
            "return rows([[new Node(n)], [made(n)]]);",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 1, "{body}");
        }
    }

    #[test]
    fn test_value_that_owns_nothing_is_left_in_the_argument() {
        let bodies = [
            "return count(Count::One(n));",
            "return far(Point { x: n, y: 2 });",
            "return digits([n, 2]);",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 0, "{body}");
        }
    }

    /// The name, or the object that keeps the value, releases it already.
    #[test]
    fn test_value_with_an_owner_is_left_in_the_argument() {
        let bodies = [
            "let slot = full(n); return read(slot);",
            "let slot = full(n); return read(n > 1 ? slot : Slot::Empty);",
            "let nodes = [new Node(n), made(n)]; return pair(nodes);",
            "let keep = new Keep(Slot::Full(new Node(n))); return n;",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 0, "{body}");
        }
    }

    /// Arrays of numbers own nothing, however deeply a call nests them.
    #[test]
    fn test_array_of_numbers_nested_in_calls_is_never_named() {
        let bodies = [
            "return digits([n, digits([n, 2])]);",
            "return far(Point { x: n, y: digits([n, 1]) });",
            "return digits([digits([1, n]), 2]);",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 0, "{body}");
        }
        assert_eq!(named_by_job("return read(Slot::Full(new Node(n)));"), 1);
    }

    /// Each owning argument takes its own name, whichever of the calls it reaches.
    #[test]
    fn test_owning_arguments_of_separate_calls_each_take_a_name() {
        let cases = [
            (
                "return read(Slot::Full(new Node(n))) + pair([new Node(n), made(2)]);",
                2,
            ),
            ("return sum(Pack { node: made(n), k: digits([n, 2]) });", 1),
        ];
        for (body, expected) in cases {
            assert_eq!(named_by_job(body), expected, "{body}");
        }
    }
}
