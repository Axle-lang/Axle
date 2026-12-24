//! Which releases a body moves ahead of a loop, read from the HIR of whole
//! programs.

use axle_hir_core::ids::LocalId;

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::tests;

/// What every body calls.
const CALLEES: &str = "fn make(n : i32) : i32[] { return new i32[n]; }
fn eat(own xs : i32[]) : i32 { return xs[0]; }
fn look(xs : i32[]) : i32 { return xs[0]; }
fn same(xs : i32[]) : i32[] { return xs; }
";

/// The releases of `caller`, whose body starts with two owners `a` and `b`.
#[derive(Debug, Default)]
struct Releases {
    /// The names whose value a snapshot took, in the order they were taken.
    snapshots: Vec<String>,
    /// The names of the source something releases through.
    by_name: Vec<String>,
}

impl Releases {
    fn of(body: &str) -> Self {
        let program = tests::analyze_code_uninlined(&format!(
            "{CALLEES}fn caller(n : i32) : i32 {{
                var a = make(4);
                var b = make(4);
                {body}
            }}"
        ));
        let caller = program
            .functions
            .iter()
            .find(|f| f.name == "caller")
            .expect("the fixture declares `caller`");
        let mut walk = ReleaseWalk {
            caller,
            releases: Self::default(),
        };
        walk.visit_block(&caller.body);
        walk.releases
    }
}

struct ReleaseWalk<'a> {
    caller: &'a HirFunction,
    releases: Releases,
}

impl ReleaseWalk<'_> {
    /// The name the source gave `local`, `None` for one the compiler made.
    fn source_name(&self, local: LocalId) -> Option<String> {
        self.caller
            .locals
            .iter()
            .find(|known| known.id == local && !known.name.starts_with("__"))
            .map(|known| known.name.clone())
    }
}

impl HirVisit for ReleaseWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) if self.source_name(decl.local).is_none() => {
                let taken = decl.init.as_ref().and_then(|init| init.reads_local());
                let name = taken.and_then(|local| self.source_name(local));
                self.releases.snapshots.extend(name);
            }
            HirStmtKind::FreeArray { ptr, .. } => {
                let name = ptr
                    .peel_to_local()
                    .and_then(|local| self.source_name(local));
                self.releases.by_name.extend(name);
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

#[test]
fn test_hold_apart_a_return_ahead_of_a_copy_moves_both_releases() {
    let held = Releases::of("for (k of 0..n) { if (k == 1) { return a[0]; } a = b; } return a[0];");
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_while_and_a_do_while_move_both_releases() {
    let held = Releases::of(
        "var k = 0; while (k < n) { if (k == 1) { return a[0]; } a = b; k = k + 1; } return a[0];",
    );
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
    let held = Releases::of("var k = 0; do { if (k == 1) { return a[0]; } a = b; k = k + 1; } while (k < n); return a[0];");
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_counted_for_moves_both_releases() {
    let held = Releases::of(
        "for (var k = 0; k < n; k = k + 1) { if (k == 1) { return a[0]; } a = b; } return a[0];",
    );
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

/// The owners' block is the function's, and only a snapshot declared there reaches
/// its exits.
#[test]
fn test_hold_apart_a_loop_under_a_branch_takes_its_snapshots_ahead_of_the_branch() {
    let held = Releases::of(
        "if (n > 0) { for (k of 0..n) { if (k == 1) { return a[0]; } a = b; } } return a[0];",
    );
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_copy_handed_back_by_a_call_moves_both_releases() {
    let held =
        Releases::of("for (k of 0..n) { if (k == 1) { return a[0]; } a = same(b); } return a[0];");
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_swap_moves_nothing() {
    let held = Releases::of(
        "for (k of 0..n) { if (k == 1) { return a[0]; } let t = a; a = b; b = t; } return a[0];",
    );
    assert!(held.snapshots.is_empty(), "{held:?}");
    assert!(!held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_new_value_on_each_turn_moves_nothing() {
    let held = Releases::of(
        "for (k of 0..n) { if (k == 1) { return a[0]; } a = make(4); } return a[0] + b[0];",
    );
    assert!(!held.snapshots.contains(&"b".to_string()), "{held:?}");
    assert!(held.by_name.contains(&"b".to_string()), "{held:?}");
}

#[test]
fn test_hold_apart_a_copy_outside_a_loop_moves_nothing() {
    let held = Releases::of("a = b; return a[0];");
    assert!(!held.snapshots.contains(&"b".to_string()), "{held:?}");
}

/// `eat` receives the storage of `a` or of `b`, and releases it.
#[test]
fn test_hold_apart_a_target_given_away_afterwards_leaves_both_unreleased() {
    let held = Releases::of("for (k of 0..n) { a = b; } return eat(own a);");
    assert!(held.snapshots.is_empty(), "{held:?}");
    assert!(held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_second_name_given_away_leaves_both_unreleased() {
    let held = Releases::of("for (k of 0..n) { a = b; } let d = a; return eat(own d);");
    assert!(held.snapshots.is_empty(), "{held:?}");
    assert!(held.by_name.is_empty(), "{held:?}");
}

/// `b` leaves with its own storage on every path, so `a` keeps an exact release.
#[test]
fn test_hold_apart_a_source_given_away_afterwards_holds_the_target_alone() {
    let held = Releases::of("for (k of 0..n) { a = b; } return eat(own b);");
    assert_eq!(held.snapshots, ["a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

#[test]
fn test_hold_apart_a_target_lent_to_a_callee_does_not_leave() {
    let held = Releases::of("for (k of 0..n) { look(a); a = b; } return look(a);");
    assert_eq!(held.snapshots, ["b", "a"]);
    assert!(held.by_name.is_empty(), "{held:?}");
}

/// `a` reads what `b` left only when a turn ran, so it cannot take its release.
#[test]
fn test_hold_apart_a_source_refilled_after_the_loop_passes_nothing_to_the_target() {
    let held = Releases::of(
        "for (k of 0..n) { if (k == 1) { return a[0]; } a = b; } b = make(4); return a[0] + b[0];",
    );
    assert_eq!(held.snapshots[..2], ["b", "a"]);
    assert!(!held.by_name.contains(&"a".to_string()), "{held:?}");
}

/// The flag of `a` says at each exit whether it holds an array of its own.
#[test]
fn test_hold_apart_a_target_under_a_drop_flag_keeps_its_guarded_release() {
    let held = Releases::of("for (k of 0..n) { a = k == 1 ? make(4) : b; look(a); } return b[0];");
    assert!(!held.snapshots.contains(&"b".to_string()), "{held:?}");
    assert!(held.by_name.contains(&"a".to_string()), "{held:?}");
    assert!(held.by_name.contains(&"b".to_string()), "{held:?}");
}
