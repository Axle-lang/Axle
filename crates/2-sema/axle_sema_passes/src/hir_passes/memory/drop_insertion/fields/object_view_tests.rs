//! An object field read into a local, off real front-end output.
//!
//! The local names the object the field owns. A store into the field releases what it
//! displaces only where no such name can still be read: the local is looked at in
//! place, and nothing its function runs replaces the field or releases the holder.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Part {
    pub value : i32;
    pub next : Part | null;
    Part(value : i32) { self.value = value; self.next = null; }
    pub fn doubled(self) : i32 { return self.value * 2; }
    pub fn itself(self) : Part { return self; }
}
class Holder {
    pub part : Part | null;
    pub sure : Part;
    Holder() { self.part = null; self.sure = new Part(0); }
}
fn make(value : i32) : Part { return new Part(value); }
fn valueOf(p : Part | null) : i32 { return p?.value ?? 0; }
fn replace(mut h : Holder) : void { h.part = make(9); }
fn replaceSure(mut h : Holder) : void { h.sure = make(9); }
";

/// Whether the store of `store` releases the object it displaces, in a program that
/// also holds `user`. A release of `t`, the name a body makes, is its exit's.
fn releases_what_it_displaces(store: &str, user: &str) -> bool {
    let program =
        tests::analyze_code_uninlined(&format!("{HOLDER}{user}\nfn main() : i32 {{ return 0; }}"));
    let locals = &tests::user_fn(&program, store).locals;
    let made_here = locals.iter().find(|local| local.name == "t");
    let made_here = made_here.map(|local| local.id);
    let releases = tests::count_stmts(&program, store, |kind| match kind {
        HirStmtKind::DropOwnedObject { ptr, .. } => {
            ptr.reads_local().is_none() || ptr.reads_local() != made_here
        }
        _ => false,
    });
    releases > 0
}

/// A name that is only looked at, in a function that replaces nothing.
#[test]
fn test_object_view_looked_at_releases_the_replaced_object() {
    let bodies = [
        "let p = h.part; return 0;",
        "let p = h.part; if (p == null) { return 0; } return p.value;",
        "let p = h.part; if (p != null) { return p.value; } return 0;",
        "let p = h.part; return p?.value ?? 0;",
        "let p = h.part; return valueOf(p);",
        "let p = h.part; let q = p; return valueOf(q);",
        "let p = h.part; let next = p?.next; return valueOf(next);",
        "let p = c ? h.part : h.sure.next; return valueOf(p);",
        "let p = h.part; var s = 0; for i of 0..3 { s = s + valueOf(p); } return s;",
    ];
    for body in bodies {
        let job = format!("fn job(h : Holder, c : bool) : i32 {{ {body} }}");
        assert!(releases_what_it_displaces("replace", &job), "{body}");
    }
}

/// The same for a field that always holds an object.
#[test]
fn test_object_view_of_a_field_never_null_releases_the_replaced_object() {
    let bodies = [
        "let p = h.sure; return p.value;",
        "let p = h.sure; return p.doubled();",
        "let p = h.sure; return p.value + p.doubled() + valueOf(p);",
    ];
    for body in bodies {
        let job = format!("fn job(h : Holder) : i32 {{ {body} }}");
        assert!(releases_what_it_displaces("replaceSure", &job), "{body}");
    }
}

/// The name is read after the object may have been replaced.
#[test]
fn test_object_view_read_after_a_replacement_keeps_the_object() {
    let bodies = [
        "let p = h.part; replace(mut h); return valueOf(p);",
        "let p = h.part; let q = p; replace(mut h); return valueOf(q);",
        "let p = h.part; let next = p?.next; replace(mut h); return valueOf(next);",
        "let p = h.part; h.part = make(2); return valueOf(p);",
        "let p = h.part; for i of 0..2 { replace(mut h); } return p?.value ?? 0;",
        "let p = c ? h.part : h.sure.next; replace(mut h); return valueOf(p);",
    ];
    for body in bodies {
        let job = format!("fn job(mut h : Holder, c : bool) : i32 {{ {body} }}");
        assert!(!releases_what_it_displaces("replace", &job), "{body}");
    }
}

/// Giving the holder's name another holder releases the first one, and the object with
/// it, under the name.
#[test]
fn test_object_view_outliving_its_holder_keeps_the_object() {
    let user = "fn job() : i32 {
    var o = new Holder();
    let p = o.part;
    o = new Holder();
    return valueOf(p);
}";
    assert!(!releases_what_it_displaces("replace", user));
}

/// The name hands the object to whoever called the function.
#[test]
fn test_object_view_that_leaves_keeps_the_object() {
    let users = [
        "fn job(h : Holder) : Part | null { let p = h.part; return p; }",
        "fn job(h : Holder) : Part | null { let p = h.part; let q = p; return q; }",
        "fn job(h : Holder) : Part | null { let p = h.part; return p?.next; }",
        "fn job(h : Holder) : Part | null { let p = h.part; let next = p?.next; return next; }",
        "fn job(h : Holder) : Part { let p = h.part; if (p == null) { return make(1); } return p.itself(); }",
    ];
    for user in users {
        assert!(!releases_what_it_displaces("replace", user), "{user}");
    }
}
