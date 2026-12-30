//! A `Shared<T>` handle put in a returned literal is counted twice, once for the
//! literal and once for the local it was read from, and the exit gives the local's
//! back.
//!
//! A shared block is outside the allocation balance the run samples are held to,
//! so the direction is counted here: each raise on a path meets one release, and
//! the one the caller owes is the literal's.

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

const DECLARATIONS: &str = "class Obj { pub v : i32; Obj(v : i32) { self.v = v; } }
struct Pack { pub s : Shared<Obj>; pub n : i32; }
struct Twice { pub a : Shared<Obj>; pub b : Shared<Obj>; }
struct Nested { pub pack : Pack; }
enum Slot { Held(Shared<Obj>), Empty }
fn made(v : i32) : Shared<Obj> { return share new Obj(v); }
";

/// The counts one body moves, as statements.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    raised: usize,
    given_back: usize,
}

impl Counts {
    fn moved_by(program: &HirProgram, function: &str) -> Self {
        Self {
            raised: count_stmts(program, function, |kind| {
                matches!(kind, HirStmtKind::Expression(expr)
                    if matches!(expr.kind, HirExprKind::RefcountInc { .. }))
            }),
            given_back: count_stmts(program, function, |kind| {
                matches!(kind, HirStmtKind::Expression(expr)
                    if matches!(expr.kind, HirExprKind::RefcountDec { .. }))
            }),
        }
    }
}

/// The counts moved by `fn build(k : i32) : {returns} {{ let s = made(k); {body} }}`.
fn counts_of(returns: &str, body: &str) -> Counts {
    let source = format!(
        "{DECLARATIONS}
fn build(k : i32) : {returns} {{ let s = made(k); {body} }}
fn main() : i32 {{ let built = build(1); return 0; }}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    Counts::moved_by(&program, "build")
}

#[test]
fn test_returned_literal_gives_back_the_count_of_the_local_it_was_read_from() {
    let one_each = Counts {
        raised: 1,
        given_back: 1,
    };
    let literals = [
        ("Pack", "return Pack { s: s, n: 0 };"),
        ("Pack", "return Pack { s: s, n: s.v };"),
        ("Nested", "return Nested { pack: Pack { s: s, n: 0 } };"),
        ("Slot", "return Slot::Held(s);"),
        ("Slot", "let slot = Slot::Held(s); return slot;"),
    ];
    for (returns, body) in literals {
        assert_eq!(counts_of(returns, body), one_each, "{body}");
    }
}

/// Two fields hold two counts; the local still had one.
#[test]
fn test_returned_literal_holding_a_handle_twice_raises_two_and_gives_back_one() {
    let twice = Counts {
        raised: 2,
        given_back: 1,
    };
    assert_eq!(counts_of("Twice", "return Twice { a: s, b: s };"), twice);
}

/// The local's own count is the one that leaves: nothing moves.
#[test]
fn test_returned_handle_itself_moves_no_count() {
    let untouched = Counts {
        raised: 0,
        given_back: 0,
    };
    assert_eq!(counts_of("Shared<Obj>", "return s;"), untouched);
}

/// The path that gives nothing releases the handle too.
#[test]
fn test_returned_literal_on_one_path_gives_the_count_back_on_both() {
    let both = Counts {
        raised: 1,
        given_back: 2,
    };
    let body = "if (k > 0) { return Slot::Held(s); } return Slot::Empty;";
    assert_eq!(counts_of("Slot", body), both);
}
