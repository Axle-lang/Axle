//! Object soundness matrix: an owned object crossing every position a program
//! can put it in (argument, return, field, branch value, reassignment, nested
//! scope, generic and trait carrier), held to the value it reads back, the exact
//! drop count and a balanced allocation tally.
//!
//! The value check is what a use-after-free breaks; the count is what a skipped
//! or repeated `drop()` breaks; the tally is what a leak or a double release
//! breaks. Each scenario holds all three, so a regression in any release path
//! turns at least one of them.

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_object_owned_argument_returned_unchanged_reads_back_and_drops_once() {
    assert_sound(
        "sm_obj_arg_roundtrip",
        Expect { drops: 1, value: 7 },
        r#"
fn pass(own n : Node) : Node { return n; }
fn scenario(log : Shared<Log>) : i32 {
    let a : Node = pass(new Node(7, log));
    return a.v;
}
"#,
    );
}

#[test]
fn test_object_chain_of_three_owned_passes_drops_once() {
    assert_sound(
        "sm_obj_arg_chain",
        Expect { drops: 1, value: 4 },
        r#"
fn pass(own n : Node) : Node { return n; }
fn scenario(log : Shared<Log>) : i32 {
    let a : Node = pass(pass(pass(new Node(4, log))));
    return a.v;
}
"#,
    );
}

#[test]
fn test_object_returned_from_either_branch_drops_each_result_once() {
    assert_sound(
        "sm_obj_branch_return",
        Expect {
            drops: 2,
            value: 12,
        },
        r#"
fn pick(c : bool, log : Shared<Log>) : Node {
    if (c) { return new Node(1, log); }
    return new Node(2, log);
}
fn scenario(log : Shared<Log>) : i32 {
    let a : Node = pick(true, log);
    let b : Node = pick(false, log);
    return a.v * 10 + b.v;
}
"#,
    );
}

#[test]
fn test_object_ternary_initialiser_drops_only_the_chosen_arm() {
    assert_sound(
        "sm_obj_ternary_init",
        Expect { drops: 1, value: 1 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let c : bool = true;
    let n : Node = c ? new Node(1, log) : new Node(2, log);
    return n.v;
}
"#,
    );
}

#[test]
fn test_object_ternary_initialiser_in_a_loop_drops_one_per_iteration() {
    assert_sound(
        "sm_obj_ternary_loop",
        Expect { drops: 4, value: 6 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut acc : i32 = 0;
    let mut i : i32 = 0;
    while (i < 4) {
        let n : Node = i % 2 == 0 ? new Node(i, log) : new Node(i, log);
        acc = acc + n.v;
        i = i + 1;
    }
    return acc;
}
"#,
    );
}

#[test]
fn test_object_nullish_fallback_initialiser_drops_the_fallback_once() {
    assert_sound(
        "sm_obj_coalesce_init",
        Expect { drops: 1, value: 1 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let m : Node = (null as Node | null) ?? new Node(1, log);
    return m.v;
}
"#,
    );
}

#[test]
fn test_object_nullish_fallback_returned_from_a_function_drops_once() {
    assert_sound(
        "sm_obj_coalesce_return",
        Expect { drops: 1, value: 1 },
        r#"
fn pick(log : Shared<Log>) : Node { return (null as Node | null) ?? new Node(1, log); }
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = pick(log);
    return n.v;
}
"#,
    );
}

#[test]
fn test_object_match_initialiser_drops_only_the_chosen_arm() {
    assert_sound(
        "sm_obj_match_init",
        Expect { drops: 1, value: 1 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let k : i32 = 1;
    let n : Node = match k { 1 => new Node(1, log), _ => new Node(2, log) };
    return n.v;
}
"#,
    );
}

#[test]
fn test_object_match_initialiser_in_a_loop_drops_one_per_iteration() {
    assert_sound(
        "sm_obj_match_loop",
        Expect { drops: 4, value: 6 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut acc : i32 = 0;
    let mut i : i32 = 0;
    while (i < 4) {
        let n : Node = match i { 0 => new Node(0, log), _ => new Node(i, log) };
        acc = acc + n.v;
        i = i + 1;
    }
    return acc;
}
"#,
    );
}

#[test]
fn test_object_match_returned_from_a_function_drops_once() {
    assert_sound(
        "sm_obj_match_return",
        Expect { drops: 1, value: 1 },
        r#"
fn pick(k : i32, log : Shared<Log>) : Node {
    return match k { 1 => new Node(1, log), _ => new Node(2, log) };
}
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = pick(1, log);
    return n.v;
}
"#,
    );
}

#[test]
fn test_object_fresh_temporary_handed_to_a_borrowing_constructor_drops_once() {
    assert_sound(
        "sm_obj_temp_to_borrowed_ctor",
        Expect { drops: 1, value: 5 },
        r#"
class Reader {
    pub v : i32;
    constructor(n : Node) { self.v = n.v; }
}
fn scenario(log : Shared<Log>) : i32 {
    let r : Reader = new Reader(new Node(5, log));
    return r.v;
}
"#,
    );
}

#[test]
fn test_object_fresh_temporary_handed_to_a_borrowing_function_drops_once() {
    assert_sound(
        "sm_obj_temp_to_borrowed_fn",
        Expect { drops: 3, value: 6 },
        r#"
fn peek(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : i32 {
    let a : i32 = peek(new Node(1, log));
    let b : i32 = peek(new Node(2, log));
    let c : i32 = peek(new Node(3, log));
    return a + b + c;
}
"#,
    );
}

#[test]
fn test_object_temporary_with_a_destructor_tail_digits_spell_the_order() {
    assert_sound(
        "sm_obj_temp_tag_order",
        Expect { drops: 5, value: 5 },
        r#"
class Reader {
    pub v : i32;
    constructor(t : Tag) { self.v = t.v; }
}
fn scenario(log : Shared<Log>) : i32 {
    let r : Reader = new Reader(new Tag(5, log));
    return r.v;
}
"#,
    );
}

#[test]
fn test_object_three_step_reassignment_drops_each_displaced_object() {
    assert_sound(
        "sm_obj_reassign_chain",
        Expect { drops: 3, value: 3 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut a : Node = new Node(1, log);
    a = new Node(2, log);
    a = new Node(3, log);
    return a.v;
}
"#,
    );
}

#[test]
fn test_object_reassignment_reads_the_old_value_before_it_is_displaced() {
    assert_sound(
        "sm_obj_reassign_reads_old",
        Expect {
            drops: 3,
            value: 11,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut a : Node = new Node(5, log);
    a = new Node(a.v + 1, log);
    a = new Node(a.v + 5, log);
    return a.v;
}
"#,
    );
}

#[test]
fn test_object_reassigned_in_a_loop_from_the_previous_value_drops_each_displaced() {
    assert_sound(
        "sm_obj_reassign_loop_prev",
        Expect { drops: 6, value: 5 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut cur : Node = new Node(0, log);
    for (i of 0..5) {
        cur = new Node(cur.v + 1, log);
    }
    return cur.v;
}
"#,
    );
}

#[test]
fn test_object_previous_equals_current_in_a_loop_drops_the_displaced_each_round() {
    assert_sound(
        "sm_obj_prev_eq_cur",
        Expect {
            drops: 6,
            value: 10,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut prev : Node = new Node(0, log);
    let mut acc : i32 = 0;
    for (i of 0..5) {
        let cur : Node = new Node(i + 1, log);
        acc = acc + prev.v;
        prev = cur;
    }
    return acc;
}
"#,
    );
}

#[test]
fn test_object_swapped_through_a_temporary_drops_each_once() {
    assert_sound(
        "sm_obj_swap",
        Expect {
            drops: 2,
            value: 21,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut a : Node = new Node(1, log);
    let mut b : Node = new Node(2, log);
    let t : Node = a;
    a = b;
    b = t;
    return a.v * 10 + b.v;
}
"#,
    );
}

#[test]
fn test_object_in_a_generic_box_drops_once_and_reads_back() {
    assert_sound(
        "sm_obj_generic_box",
        Expect { drops: 1, value: 9 },
        r#"
class Box<T> {
    pub(file) item : T;
    constructor(own item : T) { self.item = item; }
}
fn scenario(log : Shared<Log>) : i32 {
    let b : Box<Node> = new Box<Node>(new Node(9, log));
    return b.item.v;
}
"#,
    );
}

#[test]
fn test_object_through_a_generic_identity_drops_once() {
    assert_sound(
        "sm_obj_generic_identity",
        Expect { drops: 1, value: 8 },
        r#"
fn id<T>(own x : T) : T { return x; }
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = id<Node>(new Node(8, log));
    return n.v;
}
"#,
    );
}

#[test]
fn test_object_three_level_inheritance_runs_the_base_drop_once() {
    assert_sound(
        "sm_obj_inherit_three",
        Expect { drops: 1, value: 3 },
        r#"
class Base {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Mid : Base { constructor(v : i32, log : Shared<Log>) { super(v, log); } }
class Leaf : Mid { constructor(v : i32, log : Shared<Log>) { super(v, log); } }
fn scenario(log : Shared<Log>) : i32 {
    let l : Leaf = new Leaf(3, log);
    return l.v;
}
"#,
    );
}

#[test]
fn test_object_subclass_owning_a_second_object_drops_both_fields() {
    assert_sound(
        "sm_obj_subclass_fields",
        Expect { drops: 2, value: 3 },
        r#"
class Base {
    pub(file) n : Node;
    constructor(own n : Node) { self.n = n; }
}
class Sub : Base {
    pub(file) m : Node;
    constructor(log : Shared<Log>) { super(new Node(1, log)); self.m = new Node(2, log); }
}
fn scenario(log : Shared<Log>) : i32 {
    let s : Sub = new Sub(log);
    return s.n.v + s.m.v;
}
"#,
    );
}

#[test]
fn test_object_early_return_from_a_nested_block_drops_every_live_local() {
    assert_sound(
        "sm_obj_early_return_nested",
        Expect { drops: 6, value: 9 },
        r#"
fn f(log : Shared<Log>, k : i32) : i32 {
    let a : Node = new Node(1, log);
    if (k > 0) {
        let b : Node = new Node(2, log);
        if (k > 1) {
            let c : Node = new Node(3, log);
            return a.v + b.v + c.v + 5;
        }
        return a.v + b.v;
    }
    return a.v;
}
fn scenario(log : Shared<Log>) : i32 {
    return f(log, 2) + f(log, 1) + f(log, 0) - 6;
}
"#,
    );
}
