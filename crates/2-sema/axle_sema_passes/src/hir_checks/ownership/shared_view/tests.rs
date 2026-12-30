//! What may be done with `*p` on a `Shared<T>`, and what keeps it.

use crate::error::ErrorCode;
use crate::tests::{accepts, refusals};

const CLASSES: &str = r#"
class Base { pub k : i32; Base() { self.k = 1; } }
class Box extends Base {
    pub n : i32;
    Box() { super(); self.n = 2; }
    pub fn get(self) : i32 { return self.n; }
}
class Keep { pub b : Box; Keep(own b : Box) { self.b = b; } }
class Look { pub v : i32; Look(b : Box) { self.v = b.n; } }
struct Pair { b : Box; n : i32; }
enum Slot { Full(Box), Empty }
fn read(b : Box) : i32 { return b.n; }
fn readBase(b : Base) : i32 { return b.k; }
fn readNullable(b : Box | null) : i32 { if (b == null) { return 0; } return b.n; }
fn bump(mut b : Box) : void { b.n = b.n + 1; }
fn eat(own b : Box) : i32 { return b.n; }
fn sum(a : i32[]) : i32 { return a[0]; }
fn make() : Shared<Box> { return share new Box(); }
"#;

fn body(statements: &str) -> String {
    format!(
        "{CLASSES}fn run(p : Shared<Box>, q : Shared<Box>, a : Shared<i32[]>, c : bool) : void {{ {statements} }}"
    )
}

#[test]
fn test_shared_view_lent_for_one_use_is_accepted() {
    let uses = [
        "read(*p);",
        "read((*p));",
        "read(*p); read(*p);",
        "read(*make());",
        "read(c ? *p : *q);",
        "readBase(*p);",
        "readNullable(*p);",
        "let mine = make(); bump(mut *mine);",
        "let v = (*p).n;",
        "let v = (*p).get();",
        "let mine = make(); (*mine).n = 4;",
        "*p;",
        "let l = new Look(*p);",
        "let v = sum(*a);",
        "let v = (*a)[0];",
        "let v = (*a).length;",
        "let f = spawn read(*p); await f;",
    ];
    for lent in uses {
        assert!(
            accepts(&body(lent)),
            "`{lent}`: {:?}",
            refusals(&body(lent))
        );
    }
}

#[test]
fn test_shared_view_kept_by_a_place_is_e0513_once() {
    let keeps = [
        "let b = *p;",
        "let b : Box = *p;",
        "let b : Base = *p;",
        "let b : Box | null = *p;",
        "let b = c ? *p : new Box();",
        "var b = new Box(); b = *p;",
        "let d = *a;",
        "let k = new Keep(new Box()); k.b = *p;",
        "let t = (*p, 1);",
        "let t = Pair { b: *p, n: 1 };",
        "let s = Slot::Full(*p);",
        "let xs = [*p];",
        "let v = eat(own *p);",
        "let k = new Keep(own *p);",
    ];
    for kept in keeps {
        assert_eq!(refusals(&body(kept)), [ErrorCode::E0513], "`{kept}`");
    }
}

/// Each branch lends an object of its own, and each is a loan to take back.
#[test]
fn test_shared_view_kept_on_both_branches_is_told_twice() {
    let kept = body("let b = c ? *p : *q;");
    assert_eq!(refusals(&kept), [ErrorCode::E0513, ErrorCode::E0513]);
}

#[test]
fn test_shared_view_leaving_the_function_is_e0513_once() {
    let results = [
        "return *p;",
        "if (p.n == 1) { return *p; } return new Box();",
        "return p.n == 1 ? *p : new Box();",
    ];
    for result in results {
        let source = format!("{CLASSES}fn give(p : Shared<Box>) : Box {{ {result} }}");
        assert_eq!(refusals(&source), [ErrorCode::E0513], "`{result}`");
    }
    let thrown = "fn fail(e : Shared<Exception>) : void ! Exception { throw *e; }";
    assert_eq!(refusals(thrown), [ErrorCode::E0513]);
}

#[test]
fn test_shared_view_given_to_the_base_constructor_is_e0513_once() {
    let child = "class Lent extends Keep { Lent(p : Shared<Box>) { super(own *p); } }";
    let source = format!("{CLASSES}{child}");
    assert_eq!(refusals(&source), [ErrorCode::E0513]);
}

/// The handle is the value to keep: every place that refuses the view takes it.
#[test]
fn test_shared_view_handle_itself_may_be_kept() {
    let keeps = [
        "let b = p; read(*b);",
        "var b = p; b = q; read(*b);",
        "let t = (p, 1);",
        "let xs = [p, q]; read(*xs[1]);",
    ];
    for kept in keeps {
        assert!(
            accepts(&body(kept)),
            "`{kept}`: {:?}",
            refusals(&body(kept))
        );
    }
}
