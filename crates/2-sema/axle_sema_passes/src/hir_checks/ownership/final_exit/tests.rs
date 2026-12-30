//! The walk over real programs, finished by the whole pipeline: a balanced one
//! is silent, and the same one with a release taken out, doubled or moved to one
//! branch is not.

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirIfStmt, HirStmt, HirStmtKind};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::ProgramCallees;
use crate::tests::{analyze_code_uninlined, user_fn};

use super::solve::Finding;

/// `make` keeps the objects on the heap: a `new` read in its own frame would be
/// reclaimed with it.
const NODE: &str = "\
class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() { print(self.v); } }
fn make(v : i32) : Node { let n = new Node(v); if (v > 9) { n.v = 9; } return n; }
fn look(n : Node) : i32 { return n.v; }
";

/// Two objects are live at the end, one of them read through a second name.
const TWO_OBJECTS: &str = "\
fn work(k : i32) : i32 {
    let a = make(k);
    let b = make(k + 1);
    let seen = b;
    return look(a) + look(seen);
}
fn main() : i32 { return work(1); }
";

/// One object, and two ways out of the body.
const TWO_EXITS: &str = "\
fn work(k : i32) : i32 {
    let a = make(k);
    if (k > 2) { return look(a); }
    return look(a) + 1;
}
fn main() : i32 { return work(1); }
";

/// The flag, and not the graph, says which path released `a`.
const RELEASED_BY_HAND_ON_ONE_PATH: &str = "\
fn work(k : i32) : i32 {
    let a = make(k);
    if (k > 2) { let seen = look(a); drop a; return seen; }
    return look(a);
}
fn main() : i32 { return work(1); }
";

/// What the check finds.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    NotFollowed,
    Wrong {
        leaks: usize,
        second_releases: usize,
    },
}

const CLEAN: Verdict = Verdict::Wrong {
    leaks: 0,
    second_releases: 0,
};

fn program(source: &str) -> HirProgram {
    analyze_code_uninlined(&format!("{NODE}{source}"))
}

fn verdict(program: &HirProgram, function: &HirFunction) -> Verdict {
    let facts = OwnershipFacts::build(program);
    let callees = ProgramCallees::solved_returns(program, &facts);
    let Some(found) = super::misdeeds(function, callees.returns()) else {
        return Verdict::NotFollowed;
    };
    let leaks = found
        .iter()
        .filter(|misdeed| matches!(misdeed.finding, Finding::NeverReleased { .. }))
        .count();
    Verdict::Wrong {
        leaks,
        second_releases: found.len() - leaks,
    }
}

fn verdict_of(source: &str) -> Verdict {
    let program = program(source);
    verdict(&program, user_fn(&program, "work"))
}

/// The place of the first release among `stmts`.
fn first_release(stmts: &[HirStmt]) -> usize {
    stmts
        .iter()
        .position(|stmt| stmt.kind.released_storage().is_some())
        .expect("the fixture releases among these statements")
}

/// The `if` of `function`'s body.
fn choice_of(function: &mut HirFunction) -> &mut HirIfStmt {
    let mut stmts = function.body.stmts.iter_mut();
    stmts
        .find_map(|stmt| match &mut stmt.kind {
            HirStmtKind::If(choice) => Some(choice),
            _ => None,
        })
        .expect("the fixture branches")
}

#[test]
fn test_final_exit_a_balanced_body_is_silent() {
    assert_eq!(verdict_of(TWO_OBJECTS), CLEAN);
    assert_eq!(verdict_of(TWO_EXITS), CLEAN);
    assert_eq!(verdict_of(RELEASED_BY_HAND_ON_ONE_PATH), CLEAN);
}

#[test]
fn test_final_exit_a_release_taken_out_is_a_leak() {
    let program = program(TWO_OBJECTS);
    let mut broken = user_fn(&program, "work").clone();
    broken.body.stmts.remove(first_release(&broken.body.stmts));
    let expected = Verdict::Wrong {
        leaks: 1,
        second_releases: 0,
    };
    assert_eq!(verdict(&program, &broken), expected);
}

#[test]
fn test_final_exit_a_release_written_twice_is_a_second_release() {
    let program = program(TWO_OBJECTS);
    let mut broken = user_fn(&program, "work").clone();
    let release = first_release(&broken.body.stmts);
    let again = broken.body.stmts[release].clone();
    broken.body.stmts.insert(release, again);
    let expected = Verdict::Wrong {
        leaks: 0,
        second_releases: 1,
    };
    assert_eq!(verdict(&program, &broken), expected);
}

/// What the check refuses in `program` once `work` is `broken`.
fn refusals(program: &HirProgram, broken: HirFunction) -> Vec<String> {
    let mut program = program.clone();
    let mut functions = program.functions.iter_mut();
    let work = functions.find(|function| function.id == broken.id);
    *work.expect("the program declares `work`") = broken;
    let mut errors = Vec::new();
    super::check(&program, &mut errors);
    errors.into_iter().map(|error| error.message).collect()
}

/// A second release is refused. A leak is not: the program answers right.
#[test]
fn test_final_exit_only_a_second_release_is_refused() {
    let program = program(TWO_OBJECTS);
    let balanced = user_fn(&program, "work").clone();
    let release = first_release(&balanced.body.stmts);

    let mut leaking = balanced.clone();
    leaking.body.stmts.remove(release);

    let mut doubled = balanced.clone();
    let again = doubled.body.stmts[release].clone();
    doubled.body.stmts.insert(release, again);

    assert!(refusals(&program, balanced).is_empty());
    assert!(refusals(&program, leaking).is_empty());
    let refused = refusals(&program, doubled);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].contains("a second time"), "{refused:?}");
}

/// The other exit still releases it, and this one is judged on its own.
#[test]
fn test_final_exit_a_release_missing_from_one_exit_is_a_leak() {
    let program = program(TWO_EXITS);
    let mut broken = user_fn(&program, "work").clone();
    let early = &mut choice_of(&mut broken).then_block.stmts;
    early.remove(first_release(early));
    let expected = Verdict::Wrong {
        leaks: 1,
        second_releases: 0,
    };
    assert_eq!(verdict(&program, &broken), expected);
}

/// Moved into a branch, it runs on some paths only. Whether the others can run
/// is not something the graph says, so nothing is claimed.
#[test]
fn test_final_exit_a_release_moved_into_a_branch_is_not_certain() {
    let source = "\
fn work(k : i32) : i32 {
    let a = make(k);
    var total = look(a);
    if (k > 2) { total = 1; }
    return total;
}
fn main() : i32 { return work(1); }
";
    let program = program(source);
    let mut broken = user_fn(&program, "work").clone();
    let at = first_release(&broken.body.stmts);
    let release = broken.body.stmts.remove(at);
    choice_of(&mut broken).then_block.stmts.push(release);
    assert_eq!(verdict(&program, &broken), CLEAN);
}

#[test]
fn test_final_exit_a_value_remade_by_each_turn_is_followed() {
    let source = "\
fn work(k : i32) : i32 {
    var total = 0;
    var i = 0;
    while (i < k) { let a = make(i); total = total + look(a); i = i + 1; }
    return total;
}
fn main() : i32 { return work(3); }
";
    assert_eq!(verdict_of(source), CLEAN);
}

#[test]
fn test_final_exit_a_value_given_away_is_accused_of_nothing() {
    let source = "\
class Holder { node : Node; Holder(own n : Node) { self.node = n; } }
fn work(k : i32) : Node {
    let kept = make(k);
    let h = new Holder(make(k));
    return kept;
}
fn main() : i32 { let n = work(1); return n.v; }
";
    assert_eq!(verdict_of(source), CLEAN);
}

/// A handler is entered with the releases of a replay list the walk does not
/// read.
#[test]
fn test_final_exit_a_body_with_a_handler_is_not_followed() {
    let source = "\
fn work(k : i32) : i32 {
    try { if (k > 1) { throw RuntimeException(\"no\"); } }
    catch e : RuntimeException { return 1; }
    return 0;
}
fn main() : i32 { return work(1); }
";
    assert_eq!(verdict_of(source), Verdict::NotFollowed);
}
