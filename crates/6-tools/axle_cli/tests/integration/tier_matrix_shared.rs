//! `Shared<T>` tier: a refcounted block dies exactly when its last handle does,
//! wherever the handles went.
//!
//! The scenarios move handles into fields, arrays and returns, replace them in
//! loops and weaken them across a cycle. Every object logs through a `Tag`, so
//! the log reads the order of destruction as one number: a block destroyed
//! early, late or twice changes the number where a bare count would not. A
//! witness inside several scenarios builds an extra object when an invariant
//! is broken mid-way, which moves the log off its expected value.
//!
//! The counter sees none of these blocks: a shared block lives inside the
//! runtime, past the allocator redirect. The log is the only reading of a
//! shared block's lifetime, so these scenarios carry no allocation floor.

use super::tier_matrix_support::assert_counted;

/// No block of these scenarios passes through the counted allocator.
const NO_COUNTED_ALLOCATIONS: u64 = 0;

/// Handles held by two owners that die before the object's own handle do not
/// destroy it.
///
/// `ha` and `hb` each hold one extra handle, and they die with the inner
/// block, so at the check nothing has been destroyed and the log reads 0. At
/// function exit `b` dies first (tag 2: log 2) and `a` after it (tag 1: 21). A
/// count that reached zero with the holders destroyed the objects at the block
/// end, tripping the witness.
#[test]
fn test_shared_holders_dying_early_do_not_destroy_the_object() {
    const EXPECTED_LOG: i32 = 21;
    assert_counted(
        "shared_holders",
        EXPECTED_LOG,
        r#"
class Holder {
    node : Shared<Tag>;
    constructor(n : Shared<Tag>) { self.node = n; }
}

fn scenario(log : Shared<Log>) : void {
    let a : Shared<Tag> = share new Tag(1, log);
    let b : Shared<Tag> = share new Tag(2, log);
    {
        let ha : Holder = new Holder(a);
        let hb : Holder = new Holder(b);
    }
    if (log.n != 0) { let early : Tag = new Tag(9, log); }
}
"#,
        NO_COUNTED_ALLOCATIONS,
    );
}

/// A handle replaced in a loop destroys each object when its own last handle
/// goes, and the final one at scope exit.
///
/// Each round copies the current handle into `keep`, then points `cur` at a
/// fresh tag. `keep` dies at the end of the round and takes the previous tag
/// with it: round 1 destroys tag 0 (log 0), round 2 tag 1 (log 1), round 3
/// tag 2 (log 12), and `cur` holding tag 3 dies at exit: 123.
#[test]
fn test_shared_handle_replaced_in_a_loop_destroys_each_object_with_its_last_handle() {
    const EXPECTED_LOG: i32 = 123;
    assert_counted(
        "shared_loop",
        EXPECTED_LOG,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut cur : Shared<Tag> = share new Tag(0, log);
    for (i of 1..4) {
        let keep = cur;
        cur = share new Tag(i, log);
    }
}
"#,
        NO_COUNTED_ALLOCATIONS,
    );
}

/// A weak back-edge does not keep its target alive, and the cycle it breaks is
/// destroyed parent first.
///
/// `p` and `k` are strong handles; `k.up` weakly names `p`, and `p.kid` holds
/// `k`. At exit `k` dies first, leaving one strong handle through `p.kid`.
/// `p` then dies and is the last handle to the parent: the parent's `drop()`
/// logs 1, its field releases the kid, and the kid's `drop()` logs 2: 12. A
/// strong back-edge would keep both alive and leave the log at 0.
#[test]
fn test_shared_weak_back_edge_lets_the_cycle_die_parent_first() {
    const EXPECTED_LOG: i32 = 12;
    assert_counted(
        "shared_weak_edge",
        EXPECTED_LOG,
        r#"
class Parent {
    pub kid : Shared<Kid> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n * 10 + 1; }
}

class Kid {
    pub up : Weak<Parent> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n * 10 + 2; }
}

fn scenario(log : Shared<Log>) : void {
    let mut p : Shared<Parent> = share new Parent(log);
    let mut k : Shared<Kid> = share new Kid(log);
    k.up = downgrade p;
    p.kid = k;
}
"#,
        NO_COUNTED_ALLOCATIONS,
    );
}

/// One node stored in every slot of an array dies only after the array does.
///
/// Four slots alias tag 7, the local tag 1 dies first (log 1), the array's
/// element walk lowers the count four times without reaching zero, and the
/// original handle is the last: 17. An element walk that destroyed on its
/// first decrement would put 7 before 1: 71.
#[test]
fn test_shared_array_of_aliases_destroys_the_node_after_the_array() {
    const EXPECTED_LOG: i32 = 17;
    assert_counted(
        "shared_array_alias",
        EXPECTED_LOG,
        r#"
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Tag> = share new Tag(7, log);
    let mut xs : Shared<Tag>[] = new Shared<Tag>[4];
    for (i of 0..4) { xs[i as i64] = n; }
    let tail : Tag = new Tag(1, log);
}
"#,
        NO_COUNTED_ALLOCATIONS,
    );
}

/// A slot of a shared array that is overwritten releases the displaced handle
/// at the store, and the survivors at the array's end.
///
/// Nodes 1 and 2 fill the slots and node 3 replaces node 1: the log reads 1 at
/// the witness. At exit the walk releases nodes 3 and 2, so the final count is
/// 3. A displaced node that waited for the walk would leave the witness
/// unmet and add an extra drop; a leaked one would end at 2.
#[test]
fn test_shared_array_slot_overwrite_releases_the_displaced_handle_at_the_store() {
    const EXPECTED_DROPS: i32 = 3;
    assert_counted(
        "shared_slot_overwrite",
        EXPECTED_DROPS,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut xs : Shared<Node>[] = new Shared<Node>[2];
    xs[0] = share new Node(1, log);
    xs[1] = share new Node(2, log);
    xs[0] = share new Node(3, log);
    if (log.n != 1) { let extra : Node = new Node(0, log); }
}
"#,
        NO_COUNTED_ALLOCATIONS,
    );
}

/// A handle returned through two frames and copied by its caller keeps the
/// object alive until the last copy dies.
///
/// `l2` shares tag 3, `l1` forwards it, and the scenario holds it as `a` and
/// `b` beside a tag 1. At exit tag 1 dies first (log 1), then `b` and `a`; the
/// second of them is the last handle and destroys tag 3: 13.
#[test]
fn test_shared_handle_returned_through_two_frames_dies_with_its_last_copy() {
    const EXPECTED_LOG: i32 = 13;
    assert_counted(
        "shared_frames",
        EXPECTED_LOG,
        r#"
@inline(never)
fn l2(log : Shared<Log>) : Shared<Tag> {
    let s : Shared<Tag> = share new Tag(3, log);
    return s;
}

@inline(never)
fn l1(log : Shared<Log>) : Shared<Tag> {
    let t = l2(log);
    return t;
}

fn scenario(log : Shared<Log>) : void {
    let a = l1(log);
    let b = a;
    let mark : Tag = new Tag(1, log);
}
"#,
        NO_COUNTED_ALLOCATIONS,
    );
}
