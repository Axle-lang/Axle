//! Where the environment of a closure lives, on programs that hand the closure and what
//! it captured around.

use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{EnvTier, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::tests::{analyze_code, user_fn};

const DECLARED: &str = "\
class P { pub v : i32; P(v : i32) { self.v = v; } }
struct Named { f : () => i32; n : i32; }
class Keeper {
    pub f : () => i32;
    pub named : Named;
    pub pair : (() => i32, i32);
    Keeper(f : () => i32) { self.f = f; self.named = Named { f: f, n: 0 }; self.pair = (f, 0); }
    pub fn put(mut self, f : () => i32) : void { self.f = f; }
}
class Reader { pub seen : i32; Reader(f : () => i32) { self.seen = f(); } }
trait Sink { fn take(mut self, f : () => i32) : i32; }
class Looks : Sink { pub fn take(mut self, f : () => i32) : i32 { return f(); } }
class Keeps : Sink {
    pub f : () => i32;
    Keeps() { self.f = () => 0; }
    pub fn take(mut self, f : () => i32) : i32 { self.f = f; return 0; }
}
fn zero() : i32 { return 0; }
@inline(never) fn call(f : () => i32) : i32 { return f(); }
@inline(never) fn relay(f : () => i32) : i32 { let g = f; return call(g) + call(f); }
@inline(never) fn same(f : () => i32) : () => i32 { return f; }
@inline(never) fn store(f : () => i32, mut k : Keeper) : void { k.f = f; }
@inline(never) fn store_later(f : () => i32, mut k : Keeper) : void { let g = f; store(g, mut k); }
@inline(never) fn store_struct(f : () => i32, mut k : Keeper) : void {
    let named = Named { f: f, n: 1 };
    k.named = named;
}
@inline(never) fn store_pair(f : () => i32, mut k : Keeper) : void { let p = (f, 1); k.pair = p; }
@inline(never) fn give(mut s : Sink, f : () => i32) : i32 { return s.take(f); }
";

#[derive(Default)]
struct Environments {
    tiers: Vec<EnvTier>,
    confined: Vec<bool>,
}

impl Environments {
    fn of(function: &HirFunction) -> Self {
        let mut found = Self::default();
        walk_hir_block(&mut found, &function.body);
        found
    }
}

impl HirVisit for Environments {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Closure(closure) = &expr.kind {
            self.tiers.push(closure.env_tier);
            self.confined.push(closure.escape == AllocEscape::Confined);
        }
        walk_hir_expr(self, expr);
    }
}

/// The environments made by a function whose body is `body`.
fn environments_in(body: &str) -> Environments {
    let source = format!(
        "{DECLARED}
fn scenario(n : i32, given : Shared<P>) : i32 {{
{body}
}}
fn main() : i32 {{ return 0; }}
"
    );
    let program = analyze_code(&source).unwrap_or_else(|errors| panic!("{body}\n{errors:?}"));
    Environments::of(user_fn(&program, "scenario"))
}

/// A callee that only calls the closure leaves it to the frame that made it.
#[test]
fn test_closure_environment_lent_to_a_call_stays_in_the_frame() {
    let bodies = [
        "return call(() => n);",
        "return relay(() => n);",
        "let f = () => n; return call(f) + f();",
        "return n > 2 ? call(() => n) : 0;",
        "var i = 0; while (i < call(() => n)) { i += 1; } return i;",
        "let r = new Reader(() => n); return r.seen;",
        "return call(() => given.v);",
        "let p = share new P(n); return call(() => p.v);",
    ];
    for body in bodies {
        assert_eq!(environments_in(body).tiers, [EnvTier::Stack], "{body}");
    }
}

/// A callee that stores the closure, in any wrapping, keeps its environment.
#[test]
fn test_closure_environment_a_callee_stores_leaves_the_frame() {
    let bodies = [
        "var k = new Keeper(zero); store(() => n, mut k); return 0;",
        "var k = new Keeper(zero); store_later(() => n, mut k); return 0;",
        "var k = new Keeper(zero); store_struct(() => n, mut k); return 0;",
        "var k = new Keeper(zero); store_pair(() => n, mut k); return 0;",
        "var k = new Keeper(zero); k.put(() => n); return 0;",
        "var k = new Keeper(zero); let f = () => n; store(f, mut k); return f();",
        "let kept = new Keeper(() => n); return kept.f();",
        "var s = new Keeps(); return give(mut s, () => n);",
    ];
    for body in bodies {
        let found = environments_in(body);
        assert_eq!(found.tiers, [EnvTier::Heap], "{body}");
        assert_eq!(found.confined, [false], "{body}");
    }
}

/// The value of the call may be the closure it was given.
#[test]
fn test_closure_environment_a_call_hands_back_leaves_the_frame() {
    let body = "let g = same(() => n); return g();";
    assert_eq!(environments_in(body).tiers, [EnvTier::Heap]);
}

/// The frame keeps the closure, and its environment takes a count of its own: the name it
/// was read from gives its count back first.
#[test]
fn test_closure_environment_over_a_handle_that_ends_earlier_takes_its_own_count() {
    let bodies = [
        "var p = share new P(n); let f = () => p.v; p = share new P(2); return f();",
        "var p = share new P(n); let f = () => p.v; if (n > 2) { p = share new P(2); } return f();",
        "var p = share new P(n); let r = call(() => p.v); p = share new P(2); return r;",
        "var t = 0; for (i of 0..n) { let p = share new P(i); t += call(() => p.v); } return t;",
        "if (n > 2) { let p = share new P(n); let f = () => p.v; return f(); } return 0;",
    ];
    for body in bodies {
        let found = environments_in(body);
        assert_eq!(found.tiers, [EnvTier::Heap], "{body}");
        assert_eq!(found.confined, [true], "{body}");
    }
}

/// A number is copied into the environment: what becomes of its name changes nothing.
#[test]
fn test_closure_environment_over_a_number_assigned_again_stays_in_the_frame() {
    let body = "var m = n; let f = () => m; m = 50; return f() + m;";
    assert_eq!(environments_in(body).tiers, [EnvTier::Stack]);
}
