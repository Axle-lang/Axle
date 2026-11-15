//! Array soundness matrix: object arrays, trait-typed arrays, string arrays and
//! buffers that are grown and replaced, each held to the value it reads back,
//! the exact drop count and a balanced allocation tally.
//!
//! A buffer replaced by a larger copy is the shape that exposes a release
//! ordered before the read of the old contents (a use-after-free) or one that
//! never runs (a leak per growth), so the growth scenarios read every element
//! of the new buffer back.

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_array_of_objects_filled_by_slot_reads_back_and_drops_each_once() {
    assert_sound(
        "sm_arr_obj_fill",
        Expect { drops: 3, value: 6 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Node[] = new Node[3];
    xs[0] = new Node(1, log);
    xs[1] = new Node(2, log);
    xs[2] = new Node(3, log);
    let mut s : i32 = 0;
    for (i of 0..3) { s = s + xs[i].v; }
    return s;
}
"#,
    );
}

#[test]
fn test_array_slot_overwritten_drops_the_displaced_object_and_keeps_the_rest() {
    assert_sound(
        "sm_arr_slot_overwrite",
        Expect {
            drops: 4,
            value: 12,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Node[] = new Node[3];
    xs[0] = new Node(1, log);
    xs[1] = new Node(2, log);
    xs[2] = new Node(3, log);
    xs[0] = new Node(10, log);
    return xs[0].v + xs[1].v;
}
"#,
    );
}

#[test]
fn test_array_slot_overwritten_in_a_loop_drops_every_displaced_object() {
    assert_sound(
        "sm_arr_slot_overwrite_loop",
        Expect { drops: 6, value: 4 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Node[] = new Node[2];
    xs[0] = new Node(0, log);
    xs[1] = new Node(0, log);
    for (i of 0..4) { xs[i % 2] = new Node(i + 1, log); }
    return xs[0].v + xs[1].v - 3;
}
"#,
    );
}

#[test]
fn test_array_of_trait_objects_dispatches_and_drops_every_element() {
    assert_sound(
        "sm_arr_dyn_trait",
        Expect {
            drops: 3,
            value: 21,
        },
        r#"
trait Shape { fn area(self) : i32; }
class Sq : Shape {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    fn area(self) : i32 { return self.v * self.v; }
    drop() { self.log.n = self.log.n + 1; }
}
class Rc : Shape {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    fn area(self) : i32 { return self.v * 2; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Shape[] = new Shape[3];
    xs[0] = new Sq(3, log);
    xs[1] = new Rc(4, log);
    xs[2] = new Sq(2, log);
    let mut s : i32 = 0;
    for (i of 0..3) { s = s + xs[i].area(); }
    return s;
}
"#,
    );
}

#[test]
fn test_trait_typed_local_reassigned_runs_each_concrete_drop_once() {
    assert_sound(
        "sm_arr_dyn_local_reassign",
        Expect {
            drops: 2,
            value: 10,
        },
        r#"
trait Shape { fn area(self) : i32; }
class Sq : Shape {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    fn area(self) : i32 { return self.v * self.v; }
    drop() { self.log.n = self.log.n + 1; }
}
class Rc : Shape {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    fn area(self) : i32 { return self.v * 2; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : i32 {
    let mut s : Shape = new Sq(1, log);
    s = new Rc(5, log);
    return s.area();
}
"#,
    );
}

#[test]
fn test_trait_typed_owned_parameter_is_released_by_the_callee_once() {
    assert_sound(
        "sm_arr_dyn_own_param",
        Expect {
            drops: 1,
            value: 16,
        },
        r#"
trait Shape { fn area(self) : i32; }
class Sq : Shape {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    fn area(self) : i32 { return self.v * self.v; }
    drop() { self.log.n = self.log.n + 1; }
}
fn take(own s : Shape) : i32 { return s.area(); }
fn scenario(log : Shared<Log>) : i32 {
    return take(new Sq(4, log));
}
"#,
    );
}

#[test]
fn test_array_element_read_into_a_local_does_not_release_the_slot() {
    assert_sound(
        "sm_arr_element_alias_read",
        Expect { drops: 2, value: 3 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Node[] = new Node[2];
    xs[0] = new Node(1, log);
    xs[1] = new Node(2, log);
    let m : Node = xs[0];
    return m.v + xs[1].v;
}
"#,
    );
}

#[test]
fn test_array_of_tags_overwritten_spells_the_destruction_order() {
    assert_sound(
        "sm_arr_tag_order",
        Expect {
            drops: 1423,
            value: 9,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Tag[] = new Tag[3];
    xs[0] = new Tag(1, log);
    xs[1] = new Tag(2, log);
    xs[2] = new Tag(3, log);
    xs[0] = new Tag(4, log);
    return xs[0].v + xs[1].v + xs[2].v;
}
"#,
    );
}

#[test]
fn test_array_of_strings_built_from_concatenations_balances() {
    assert_sound(
        "sm_arr_strings",
        Expect {
            drops: 0,
            value: 12,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : string[] = new string[3];
    for (i of 0..3) { xs[i] = "ab" + "c" + i.toString(); }
    let mut n : i32 = 0;
    for (i of 0..3) { n = n + xs[i].length as i32; }
    return n;
}
"#,
    );
}

#[test]
fn test_string_built_by_repeated_concatenation_keeps_every_character() {
    assert_sound(
        "sm_arr_string_concat_loop",
        Expect {
            drops: 0,
            value: 100,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut s : string = "";
    let mut i : i32 = 0;
    while (i < 100) { s = s + "x"; i = i + 1; }
    return s.length as i32;
}
"#,
    );
}

#[test]
fn test_array_of_shared_handles_literal_drops_each_node_once() {
    assert_sound(
        "sm_arr_shared_literal",
        Expect { drops: 2, value: 3 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let a : Shared<Node>[] = [share new Node(1, log), share new Node(2, log)];
    return a[0].v + a[1].v;
}
"#,
    );
}

#[test]
fn test_array_rebound_to_a_fresh_buffer_each_round_balances() {
    assert_sound(
        "sm_arr_rebound_loop",
        Expect { drops: 0, value: 4 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut a : i64[] = new i64[4];
    let mut i : i32 = 0;
    while (i < 5) {
        a = new i64[4];
        a[0] = i as i64;
        i = i + 1;
    }
    return a[0] as i32;
}
"#,
    );
}

#[test]
fn test_array_declared_in_a_loop_body_balances_every_iteration() {
    assert_sound(
        "sm_arr_block_local_loop",
        Expect {
            drops: 0,
            value: 10,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut total : i32 = 0;
    let mut i : i32 = 0;
    while (i < 5) {
        let mut a : i64[] = new i64[8];
        a[0] = i as i64;
        total = total + a[0] as i32;
        i = i + 1;
    }
    return total;
}
"#,
    );
}

#[test]
fn test_array_held_by_a_returned_object_survives_the_factory_frame() {
    assert_sound(
        "sm_arr_field_factory",
        Expect {
            drops: 0,
            value: 45,
        },
        r#"
class Tree {
    pub(file) bounds : i64[];
    pub n : i64;
    constructor(b : i64[], n : i64) { self.bounds = b; self.n = n; }
}
fn make(n : i64) : Tree {
    let mut bounds : i64[] = new i64[8];
    bounds[0] = n;
    return new Tree(bounds, n);
}
fn scenario(log : Shared<Log>) : i32 {
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < 10) {
        let t : Tree = make(i);
        total = total + t.bounds[0];
        i = i + 1;
    }
    return total as i32;
}
"#,
    );
}

#[test]
fn test_array_returned_through_a_getter_chain_balances_across_many_calls() {
    assert_sound(
        "sm_arr_getter_chain",
        Expect {
            drops: 0,
            value: 40,
        },
        r#"
class Holder {
    pub(file) buf : i32[];
    constructor(buf : i32[]) { self.buf = buf; }
    pub fn take(self) : i32[] { return self.buf; }
}
fn make(n : i64) : Holder {
    let mut a : i32[] = new i32[n];
    a[0] = 4;
    return new Holder(a);
}
fn grab() : i32 {
    let h : Holder = make(4);
    let g : i32[] = h.take();
    return g[0];
}
fn scenario(log : Shared<Log>) : i32 {
    let mut t : i32 = 0;
    for (i of 0..10) { t = t + grab(); }
    return t;
}
"#,
    );
}
