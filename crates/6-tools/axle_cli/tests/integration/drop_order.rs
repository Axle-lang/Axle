//! The order in which a program's destructors run.
//!
//! Every object below is a `Tag` whose `drop()` appends its digit to a shared
//! log (`n = n * 10 + v`), so the exit code reads the whole sequence: locals in
//! reverse declaration order, an inner block before its enclosing scope, a
//! hand-written `drop()` before the fields it owns, a derived destructor before
//! its base's. A reordering changes the number, where a count would not.

use super::drop_support::assert_drop_count;

#[test]
fn test_locals_released_in_reverse_declaration_order() {
    assert_drop_count(
        "locals_released_in_reverse_declaration_order",
        21,
        r#"
fn scenario(log : Shared<Log>) : void { let a : Tag = new Tag(1, log); let b : Tag = new Tag(2, log); }
"#,
    );
}

#[test]
fn test_three_locals_reverse_order() {
    assert_drop_count(
        "three_locals_reverse_order",
        321,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Tag = new Tag(1, log); let b : Tag = new Tag(2, log); let c : Tag = new Tag(3, log);
}
"#,
    );
}

#[test]
fn test_explicit_drop_reorders_the_release() {
    assert_drop_count(
        "explicit_drop_reorders_the_release",
        12,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Tag = new Tag(1, log); let b : Tag = new Tag(2, log);
    drop a;
}
"#,
    );
}

#[test]
fn test_inner_block_released_before_the_outer_local() {
    assert_drop_count(
        "inner_block_released_before_the_outer_local",
        21,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Tag = new Tag(1, log);
    { let b : Tag = new Tag(2, log); }
}
"#,
    );
}

#[test]
fn test_owner_body_runs_before_its_fields_are_released() {
    assert_drop_count(
        "owner_body_runs_before_its_fields_are_released",
        51,
        r#"
class Owner {
    inner : Tag; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Tag(1, log); self.log = log; }
    drop() { self.log.n = self.log.n * 10 + 5; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_fields_released_in_reverse_declaration_order() {
    assert_drop_count(
        "owner_fields_released_in_reverse_declaration_order",
        21,
        r#"
class Owner {
    a : Tag; b : Tag;
    constructor(log : Shared<Log>) { self.a = new Tag(1, log); self.b = new Tag(2, log); }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_with_drop_fields_in_reverse_order_after_the_body() {
    assert_drop_count(
        "owner_with_drop_fields_in_reverse_order_after_the_body",
        521,
        r#"
class Owner {
    a : Tag; b : Tag; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.a = new Tag(1, log); self.b = new Tag(2, log); self.log = log; }
    drop() { self.log.n = self.log.n * 10 + 5; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_subclass_drop_runs_before_the_base_drop() {
    assert_drop_count(
        "subclass_drop_runs_before_the_base_drop",
        12,
        r#"
class Base {
    pub log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n * 10 + 2; }
}
class Sub extends Base {
    constructor(log : Shared<Log>) { super(log); }
    drop() { self.log.n = self.log.n * 10 + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Sub = new Sub(log); }
"#,
    );
}

#[test]
fn test_subclass_fields_then_base_drop_then_base_fields() {
    assert_drop_count(
        "subclass_fields_then_base_drop_then_base_fields",
        1324,
        r#"
class Base {
    pub log : Shared<Log>; bf : Tag;
    constructor(log : Shared<Log>) { self.log = log; self.bf = new Tag(4, log); }
    drop() { self.log.n = self.log.n * 10 + 2; }
}
class Sub extends Base {
    sf : Tag;
    constructor(log : Shared<Log>) { super(log); self.sf = new Tag(3, log); }
    drop() { self.log.n = self.log.n * 10 + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Sub = new Sub(log); }
"#,
    );
}
