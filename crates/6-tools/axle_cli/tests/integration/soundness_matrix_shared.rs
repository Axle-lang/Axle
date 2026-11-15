//! `Shared<T>` and `Weak<T>` soundness matrix: handles aliased, reassigned,
//! swapped, stored, chosen by a branch and downgraded, held to the value read
//! through the surviving handle, the exact drop count of the pointee and a
//! balanced allocation tally.
//!
//! The count of the pointee's `drop()` is the observable of the reference
//! count: one drop however many handles existed means every increment met its
//! decrement; two means a handle was released twice, none means one was never
//! released.

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_shared_alias_in_a_second_local_drops_the_pointee_once() {
    assert_sound(
        "sm_sh_alias_local",
        Expect { drops: 1, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = a;
    return a.v + b.v;
}
"#,
    );
}

#[test]
fn test_shared_reassigned_handle_drops_the_displaced_pointee() {
    assert_sound(
        "sm_sh_reassign",
        Expect { drops: 2, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut a : Shared<Node> = share new Node(1, log);
    a = share new Node(2, log);
    return a.v;
}
"#,
    );
}

#[test]
fn test_shared_chosen_by_a_ternary_keeps_both_pointees_until_scope_end() {
    assert_sound(
        "sm_sh_ternary_pick",
        Expect { drops: 2, value: 1 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    let c : Shared<Node> = true ? a : b;
    return c.v;
}
"#,
    );
}

#[test]
fn test_shared_fresh_arm_of_a_ternary_drops_only_the_chosen_pointee() {
    assert_sound(
        "sm_sh_ternary_fresh",
        Expect { drops: 1, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let c : bool = false;
    let s : Shared<Node> = c ? share new Node(1, log) : share new Node(2, log);
    return s.v;
}
"#,
    );
}

#[test]
fn test_shared_field_replaced_in_a_loop_drops_each_displaced_pointee() {
    assert_sound(
        "sm_sh_field_chain",
        Expect { drops: 4, value: 3 },
        r#"
class Holder {
    pub cur : Shared<Node>;
    constructor(log : Shared<Log>) { self.cur = share new Node(0, log); }
}
fn scenario(log : Shared<Log>) : i32 {
    let mut h : Holder = new Holder(log);
    for (i of 0..3) { h.cur = share new Node(h.cur.v + 1, log); }
    return h.cur.v;
}
"#,
    );
}

#[test]
fn test_shared_two_handles_swapped_through_a_temporary_drop_each_pointee_once() {
    assert_sound(
        "sm_sh_swap",
        Expect {
            drops: 2,
            value: 21,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut x : Shared<Node> = share new Node(1, log);
    let mut y : Shared<Node> = share new Node(2, log);
    let t : Shared<Node> = x;
    x = y;
    y = t;
    return x.v * 10 + y.v;
}
"#,
    );
}

#[test]
fn test_shared_array_slots_overwritten_drop_every_displaced_pointee() {
    assert_sound(
        "sm_sh_array_overwrite",
        Expect {
            drops: 6,
            value: 33,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Shared<Node>[] = new Shared<Node>[3];
    for (i of 0..3) { xs[i] = share new Node(i, log); }
    for (i of 0..3) { xs[i] = share new Node(i + 10, log); }
    return xs[0].v + xs[1].v + xs[2].v;
}
"#,
    );
}

#[test]
fn test_shared_handle_made_in_a_loop_with_break_drops_every_round() {
    assert_sound(
        "sm_sh_loop_break",
        Expect { drops: 3, value: 3 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut i : i32 = 0;
    while (true) {
        let s : Shared<Node> = share new Node(i, log);
        i = i + 1;
        if (i == 3) { break; }
    }
    return i;
}
"#,
    );
}

#[test]
fn test_shared_node_kept_alive_by_the_second_holder_after_the_first_dies() {
    assert_sound(
        "sm_sh_second_holder",
        Expect { drops: 1, value: 7 },
        r#"
class Holder {
    pub n : Shared<Node>;
    constructor(n : Shared<Node>) { self.n = n; }
}
fn scenario(log : Shared<Log>) : i32 {
    let node : Shared<Node> = share new Node(7, log);
    let second : Holder = new Holder(node);
    {
        let first : Holder = new Holder(node);
    }
    return second.n.v;
}
"#,
    );
}

#[test]
fn test_weak_upgrade_while_the_strong_handle_lives_reads_the_pointee() {
    assert_sound(
        "sm_sh_weak_upgrade_alive",
        Expect { drops: 1, value: 6 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let s : Shared<Node> = share new Node(6, log);
    let w : Weak<Node> = downgrade s;
    let up : Shared<Node> | null = upgrade w;
    if (up != null) { return up.v; }
    return -1;
}
"#,
    );
}

#[test]
fn test_weak_upgrade_after_the_owner_died_in_an_inner_block_is_null() {
    assert_sound(
        "sm_sh_weak_after_death",
        Expect { drops: 1, value: 1 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut w : Weak<Node>;
    {
        let s : Shared<Node> = share new Node(1, log);
        w = downgrade s;
    }
    let back : Shared<Node> | null = upgrade w;
    if (back != null) { return 0; }
    return 1;
}
"#,
    );
}

#[test]
fn test_shared_unshare_of_the_sole_handle_yields_the_object_and_drops_once() {
    assert_sound(
        "sm_sh_unshare_sole",
        Expect { drops: 1, value: 5 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let s : Shared<Node> = share new Node(5, log);
    let o : Node | null = unshare s;
    if (o != null) { return o.v; }
    return -1;
}
"#,
    );
}

#[test]
fn test_shared_returned_from_a_factory_and_discarded_drops_once() {
    assert_sound(
        "sm_sh_factory_discarded",
        Expect { drops: 2, value: 0 },
        r#"
fn make(v : i32, log : Shared<Log>) : Shared<Node> { return share new Node(v, log); }
fn scenario(log : Shared<Log>) : i32 {
    make(1, log);
    let kept : Shared<Node> = make(2, log);
    return kept.v - 2;
}
"#,
    );
}

#[test]
fn test_shared_handed_to_a_borrowing_callee_that_aliases_it_drops_once() {
    assert_sound(
        "sm_sh_callee_alias",
        Expect { drops: 1, value: 8 },
        r#"
fn twice(s : Shared<Node>) : i32 {
    let again : Shared<Node> = s;
    return again.v + s.v;
}
fn scenario(log : Shared<Log>) : i32 {
    return twice(share new Node(4, log));
}
"#,
    );
}
