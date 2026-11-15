//! Shape soundness matrix: objects held by enum payloads, nullable fields,
//! constructors, containers and explicit `drop`, held to the value read back,
//! the exact drop count and a balanced allocation tally.
//!
//! Each carrier owns its payload by a different rule (a tag-keyed release for an
//! enum, a null test for a nullable field, a slot walk for a container), so a
//! release correct for one carrier says nothing about the next: every carrier
//! gets its own scenario.

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_shape_enum_payload_object_is_matched_and_released_once() {
    assert_sound(
        "sm_shape_enum_payload",
        Expect { drops: 1, value: 4 },
        r#"
enum Slot { Empty, Full(Node) }
fn scenario(log : Shared<Log>) : i32 {
    let s : Slot = Slot::Full(new Node(4, log));
    return match s { Slot::Full(n) => n.v, Slot::Empty => 0 };
}
"#,
    );
}
#[test]
fn test_shape_enum_string_payload_survives_a_by_value_pass() {
    assert_sound(
        "sm_shape_enum_string",
        Expect { drops: 0, value: 8 },
        r#"
enum Msg { Text(string), Code(i32), Empty }
fn classify(m : Msg) : i32 {
    return match m { Msg::Text(s) => s.length as i32, Msg::Code(c) => c, Msg::Empty => 0 };
}
fn scenario(log : Shared<Log>) : i32 {
    let a : Msg = Msg::Text("hello");
    let b : Msg = Msg::Code(3);
    return classify(a) + classify(b);
}
"#,
    );
}

#[test]
fn test_shape_owner_with_two_node_fields_reads_them_in_its_drop() {
    assert_sound(
        "sm_shape_dtor_reads_fields",
        Expect { drops: 5, value: 3 },
        r#"
class Pair {
    pub a : Node;
    pub b : Node;
    log : Shared<Log>;
    constructor(own x : Node, own y : Node, log : Shared<Log>) { self.a = x; self.b = y; self.log = log; }
    drop() { self.log.n = self.log.n * 10 + self.a.v + self.b.v; }
}
fn scenario(log : Shared<Log>) : i32 {
    let p : Pair = new Pair(new Node(1, log), new Node(2, log), log);
    return p.a.v + p.b.v;
}
"#,
    );
}

#[test]
fn test_shape_two_owners_in_sequence_each_release_their_own_node() {
    assert_sound(
        "sm_shape_two_owners",
        Expect { drops: 2, value: 3 },
        r#"
class Wrap {
    pub(file) n : Node;
    constructor(own n : Node) { self.n = n; }
}
fn scenario(log : Shared<Log>) : i32 {
    let w : Wrap = new Wrap(new Node(1, log));
    let w2 : Wrap = new Wrap(new Node(2, log));
    return w.n.v + w2.n.v;
}
"#,
    );
}

#[test]
fn test_shape_explicit_drop_of_an_owner_with_a_destructor_releases_its_field_too() {
    assert_sound(
        "sm_shape_drop_owner",
        Expect {
            drops: 101,
            value: 5,
        },
        r#"
class Outer {
    inner : Node;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; self.inner = new Node(5, log); }
    pub fn peek(self) : i32 { return self.inner.v; }
    drop() { self.log.n = self.log.n + 100; }
}
fn scenario(log : Shared<Log>) : i32 {
    let o : Outer = new Outer(log);
    let v : i32 = o.peek();
    drop o;
    return v;
}
"#,
    );
}

#[test]
fn test_shape_explicit_drop_of_an_array_element_runs_one_destructor() {
    assert_sound(
        "sm_shape_drop_element",
        Expect { drops: 2, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Node[] = new Node[2];
    xs[0] = new Node(1, log);
    xs[1] = new Node(2, log);
    drop xs[0];
    return xs[1].v;
}
"#,
    );
}

#[test]
fn test_shape_shared_nodes_in_a_list_after_a_removal_keep_the_rest_alive() {
    assert_sound(
        "sm_shape_list_removal",
        Expect { drops: 3, value: 3 },
        r#"
use std::collections::ArrayList;
fn scenario(log : Shared<Log>) : i32 {
    let l : ArrayList<Shared<Node>> = new ArrayList<Shared<Node>>();
    l.add(share new Node(1, log));
    l.add(share new Node(2, log));
    l.add(share new Node(3, log));
    let mut gone : i32 = 0;
    try {
        let taken : Shared<Node> = l.removeAt(0);
        gone = taken.v;
    } catch e : IndexOutOfBoundsException { return -1; }
    return l.size() as i32 + gone;
}
"#,
    );
}

#[test]
fn test_shape_map_value_overwritten_releases_the_displaced_shared_node() {
    assert_sound(
        "sm_shape_map_overwrite",
        Expect { drops: 2, value: 1 },
        r#"
use std::collections::HashMap;
fn scenario(log : Shared<Log>) : i32 {
    let m : HashMap<string, Shared<Node>> = new HashMap<string, Shared<Node>>();
    m.put("a", share new Node(1, log));
    m.put("a", share new Node(2, log));
    return m.size() as i32;
}
"#,
    );
}

#[test]
fn test_shape_tuple_of_scalars_returned_from_a_function_beside_an_owned_object() {
    assert_sound(
        "sm_shape_tuple_scalars",
        Expect {
            drops: 1,
            value: 19,
        },
        r#"
fn divmod(a : i32, b : i32, n : Node) : (i32, i32) {
    return (a / b + n.v - n.v, a % b);
}
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = new Node(1, log);
    let (q, r) = divmod(17, 5, n);
    return q * 5 + r + 2;
}
"#,
    );
}

#[test]
fn test_shape_struct_holding_an_owned_object_releases_it_with_the_struct() {
    assert_sound(
        "sm_shape_struct_holder",
        Expect { drops: 1, value: 9 },
        r#"
struct Ref { node : Shared<Node>; tag : i32; }
fn scenario(log : Shared<Log>) : i32 {
    let r : Ref = Ref { node: share new Node(4, log), tag: 5 };
    return r.node.v + r.tag;
}
"#,
    );
}

#[test]
fn test_shape_explicit_drop_in_both_branches_runs_the_destructor_once() {
    assert_sound(
        "sm_shape_drop_both_branches",
        Expect { drops: 1, value: 1 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = new Node(1, log);
    let v : i32 = n.v;
    if (v == 1) { drop n; } else { drop n; }
    return v;
}
"#,
    );
}
