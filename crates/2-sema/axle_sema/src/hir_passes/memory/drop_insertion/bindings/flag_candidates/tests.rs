//! The candidate scan over real front-end bodies: which locals a flag serves.

use std::collections::HashSet;

use axle_hir::{naming, LocalId, TypeIndices};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;

use super::{flag_candidates, Departures};
use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};
use crate::hir_passes::memory::drop_insertion::bindings::call_moves::CallMoves;
use crate::hir_passes::memory::drop_insertion::bindings::moved_out::{
    collect_moved_out, TeardownFacts,
};
use crate::hir_passes::memory::drop_insertion::bindings::owner_set::OwnerSet;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh;
use crate::tests;

/// The callee every case hands its argument to.
const SINK: &str = "fn sink(own xs : i64[]) : void {}
";

/// The names of the locals of `caller` the scan accepts, as the author wrote
/// them: the scan reads the body after the pass ran, and a temporary the pass
/// minted (the snapshot a split store declares) is no binding of the author's.
fn candidate_names(source: &str) -> Vec<String> {
    let program = tests::analyze_code_uninlined(source);
    let facts = OwnershipFacts::build(&program);
    let f = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    let destructors: HashSet<_> = TypeIndices::compute(&program)
        .destructors
        .keys()
        .copied()
        .collect();
    let rebound_locals = axle_hir::collect_binding_writes(&f.body).locals;
    let strings = OwnedStringProducers::build(&program);
    let callees = CalleeVerdicts::new(&program, HashSet::new());
    let calls = CallMoves {
        facts: &facts,
        results: ResultProofs {
            ownership: &facts,
            strings: &strings,
            callees: &callees,
        },
        handle_classes: &program.stdlib_handle_teardowns,
    };
    let moved = collect_moved_out(
        &f.body,
        calls,
        TeardownFacts {
            destructors: &destructors,
            rebound_locals: &rebound_locals,
        },
    );
    let dispatch = TraitDispatch::of(&program);
    let returns_owned_fresh = returns_fresh::compute(&program, &facts, &dispatch);
    let results = CalleeReturns {
        facts: &facts,
        proven: &returns_owned_fresh,
        dispatch: &dispatch,
    };
    let departures = Departures {
        all: &moved.all,
        flaggable: &moved.flaggable,
    };
    let found = flag_candidates(&f.body, calls, results, departures);
    let members: HashSet<LocalId> = found.iter().flat_map(OwnerSet::members).collect();
    f.locals
        .iter()
        .filter(|local| members.contains(&local.id))
        .filter(|local| !naming::is_compiler_temporary(&local.name))
        .map(|local| local.name.clone())
        .collect()
}

/// A move in a branch of the declaring block is conditional: the case a flag
/// exists for.
#[test]
fn test_flag_candidates_accepts_a_move_in_one_branch() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
    );
    assert_eq!(candidate_names(&source), vec!["a".to_string()]);
}

/// A move on every path of the declaring block needs no flag.
#[test]
fn test_flag_candidates_refuses_a_move_in_the_declaring_block() {
    let source = format!(
        "{SINK}fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    sink(a);
    return 0;
}}
"
    );
    assert!(candidate_names(&source).is_empty());
}

/// A `let` initialiser runs whenever its statement does: a move there, in
/// the declaring block, needs no flag.
#[test]
fn test_flag_candidates_refuses_a_move_in_a_let_initialiser_of_the_declaring_block() {
    let source = format!(
        "{SINK}fn keep(own xs : i64[]) : i64 {{ return xs[0]; }}
fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let r : i64 = keep(a);
    return r;
}}
"
    );
    assert!(candidate_names(&source).is_empty());
}

/// A `return` value runs whenever its statement does: a move there, in the
/// declaring block, needs no flag.
#[test]
fn test_flag_candidates_refuses_a_move_in_a_return_of_the_declaring_block() {
    let source = format!(
        "{SINK}fn keep(own xs : i64[]) : i64 {{ return xs[0]; }}
fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    return keep(a);
}}
"
    );
    assert!(candidate_names(&source).is_empty());
}

/// Both operands of `+` run whenever the `+` does: a move under one, in
/// the declaring block, needs no flag.
#[test]
fn test_flag_candidates_refuses_a_move_under_an_arithmetic_operand() {
    let source = format!(
        "{SINK}fn keep(own xs : i64[]) : i64 {{ return xs[0]; }}
fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    return keep(a) + 1;
}}
"
    );
    assert!(candidate_names(&source).is_empty());
}

/// Behind `&&` the call runs on some paths only: a flag marks it.
#[test]
fn test_flag_candidates_accepts_a_move_behind_a_short_circuit() {
    let source = format!(
        "{SINK}fn keep(own xs : i64[]) : bool {{ return xs[0] > 0; }}
fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0 && keep(a)) {{ return 1; }}
    return 0;
}}
"
    );
    assert_eq!(candidate_names(&source), vec!["a".to_string()]);
}

/// A call whose callee returns a fresh array is storage the body solely
/// owns, so a conditional move of its result is a case for a flag.
#[test]
fn test_flag_candidates_accepts_a_fresh_call_result_moved_in_one_branch() {
    let source = format!(
        "{SINK}fn make() : i64[] {{
    let mut xs : i64[] = new i64[4];
    xs[0] = 1;
    return xs;
}}
fn caller(n : i64) : i64 {{
    let a : i64[] = make();
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
    );
    assert_eq!(candidate_names(&source), vec!["a".to_string()]);
}

/// A callee that hands back its argument delivers storage the caller's own
/// binding already names: the result is a second name of that binding, in its
/// set, and the one flag of the set answers a move through either name.
#[test]
fn test_flag_candidates_joins_a_call_result_naming_its_argument_to_that_set() {
    let source = format!(
        "{SINK}fn same(xs : i64[]) : i64[] {{ return xs; }}
fn caller(n : i64) : i64 {{
    let mut base : i64[] = new i64[4];
    base[0] = 1;
    let a : i64[] = same(base);
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
    );
    assert_eq!(
        candidate_names(&source),
        vec!["base".to_string(), "a".to_string()]
    );
}

/// A callee that may hand back either of two arguments names no single one:
/// its result is no member of either set, and moving it withholds both.
#[test]
fn test_flag_candidates_refuses_a_call_result_naming_one_of_two_arguments() {
    let source = format!(
        "{SINK}fn either(xs : i64[], ys : i64[], first : bool) : i64[] {{
    if (first) {{ return xs; }}
    return ys;
}}
fn caller(n : i64) : i64 {{
    let mut base : i64[] = new i64[4];
    let mut other : i64[] = new i64[4];
    base[0] = 1;
    let a : i64[] = either(base, other, n > 1);
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
    );
    assert!(!candidate_names(&source).contains(&"a".to_string()));
}

/// A name copying the owner joins its set: a move through either is the
/// conditional move of the one value.
#[test]
fn test_flag_candidates_accepts_an_alias_moved_in_one_branch() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(b); }}
    return 0;
}}
"
    );
    assert_eq!(
        candidate_names(&source),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// A string-array literal is a block whose buffer temp the binding copies
/// through the block's tail. The temp's block ends before the binding is
/// used, so a set owned by the temp cannot carry the binding's flag, and a
/// move at the binding's own depth is not conditional.
#[test]
fn test_flag_candidates_a_literal_moved_at_its_binding_depth_is_not_flagged() {
    let source = "fn take(own words : string[]) : i64 { return words.length; }
fn caller() : i64 {
    let words : string[] = [\"ab\", \"cd\"];
    let n : i64 = take(words);
    return n;
}
";
    assert!(candidate_names(source).is_empty());
}

/// A store into a member of a set, written as a statement of the owner's
/// block, gives that name a value of its own while the other keeps the old
/// one: the walk splits the value there, and each half keeps a flag.
#[test]
fn test_flag_candidates_accepts_an_alias_set_whose_member_is_stored_in_the_declaring_block() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(b); }}
    a = new i64[2];
    return 0;
}}
"
    );
    assert_eq!(
        candidate_names(&source),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// A store under a branch splits the value on some paths only: no static
/// release order follows that, so the set keeps no flag.
#[test]
fn test_flag_candidates_refuses_an_alias_set_whose_member_is_stored_in_a_branch() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(b); }}
    if (n > 1) {{ a = new i64[2]; }}
    return 0;
}}
"
    );
    assert!(candidate_names(&source).is_empty());
}

/// A second store into the same member would split a value the first one
/// already split.
#[test]
fn test_flag_candidates_refuses_an_alias_set_whose_member_is_stored_twice() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(b); }}
    a = new i64[2];
    a = new i64[3];
    return 0;
}}
"
    );
    assert!(candidate_names(&source).is_empty());
}

/// A header's binding lives across the iterations: its conditional move in
/// the body is a case for a flag declared ahead of the loop.
#[test]
fn test_flag_candidates_accepts_a_for_header_binding_moved_in_one_branch() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    let mut t : i64 = 0;
    for (let a : i64[] = new i64[4]; t < 1; t = t + 1) {{
        if (n > 0) {{ sink(a); return 1; }}
    }}
    return 0;
}}
"
    );
    assert_eq!(candidate_names(&source), vec!["a".to_string()]);
}
