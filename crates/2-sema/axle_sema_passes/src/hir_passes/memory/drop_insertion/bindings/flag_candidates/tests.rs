//! The candidate scan over real front-end bodies: which locals a flag serves.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;

use axle_hir::stmt::HirStmtKind;

use super::{flag_candidates, Departures};
use crate::hir_passes::memory::drop_insertion::bindings::null_start::NullStarts;
use crate::hir_passes::memory::drop_insertion::bindings::owner_set::OwnerSet;
use crate::hir_passes::memory::drop_insertion::test_support::{flagged_names, with_program_tables};
use crate::tests;

/// The callee every case hands its argument to.
const SINK: &str = "fn sink(own xs : i64[]) : void {}
";

/// The names of the locals of `caller` the scan accepts, as the author wrote
/// them: the scan reads the body after the pass ran, and a temporary the pass
/// minted (the snapshot a split store declares) is no binding of the author's.
fn candidate_names(source: &str) -> Vec<String> {
    let program = tests::analyze_code_uninlined(source);
    let f = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    let rebound_locals = f.body.binding_writes().locals;
    let found = with_program_tables(&program, |tables| {
        let moved = tables.moved_locals(f, &rebound_locals, tables.departure_doors(None));
        let departures = Departures {
            all: &moved.all,
            flaggable: &moved.flaggable,
        };
        let results = tables.callee_returns();
        let types = tables.reclaimable_types();
        flag_candidates(
            f,
            tables.departure_doors(None),
            results,
            types,
            &NullStarts::of(f, results, types),
            departures,
        )
    });
    let members: HashSet<LocalId> = found.sets.iter().flat_map(OwnerSet::members).collect();
    f.locals
        .iter()
        .filter(|local| members.contains(&local.id))
        .filter(|local| !naming::is_compiler_temporary(&local.name))
        .map(|local| local.name.clone())
        .collect()
}

/// The names of the locals of `caller` the pass gave a flag.
///
/// A move off the spine is marked by wrapping the door's operand, so the body
/// the pass left no longer names the local at that door: the scan, which reads
/// the body as it enters the pass, is asked through the flag it decided.
fn flagged_caller_names(source: &str) -> Vec<String> {
    let program = tests::analyze_code_uninlined(source);
    let caller = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    flagged_names(caller)
}

/// A move in a branch of the declaring block is conditional: the case a flag
/// exists for.
#[test]
fn test_flag_candidates_accepts_a_move_in_one_branch() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) {{ sink(own a); }}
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    sink(own a);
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    let r : i64 = keep(own a);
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    return keep(own a);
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    return keep(own a) + 1;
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0 && keep(own a)) {{ return 1; }}
    return 0;
}}
"
    );
    assert_eq!(flagged_caller_names(&source), vec!["a".to_string()]);
}

/// A call whose callee returns a fresh array is storage the body solely
/// owns, so a conditional move of its result is a case for a flag.
#[test]
fn test_flag_candidates_accepts_a_fresh_call_result_moved_in_one_branch() {
    let source = format!(
        "{SINK}fn make() : i64[] {{
    var xs : i64[] = new i64[4];
    xs[0] = 1;
    return xs;
}}
fn caller(n : i64) : i64 {{
    let a : i64[] = make();
    if (n > 0) {{ sink(own a); }}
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
    var base : i64[] = new i64[4];
    base[0] = 1;
    let a : i64[] = same(base);
    if (n > 0) {{ sink(own a); }}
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
    var base : i64[] = new i64[4];
    var other : i64[] = new i64[4];
    base[0] = 1;
    let a : i64[] = either(base, other, n > 1);
    if (n > 0) {{ sink(own a); }}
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(own b); }}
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
    let n : i64 = take(own words);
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(own b); }}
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

/// A second store of the owner's block displaces a value the first one gave
/// the name alone.
#[test]
fn test_flag_candidates_accepts_an_alias_set_whose_member_is_stored_twice() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(own b); }}
    a = new i64[2];
    a = new i64[3];
    return 0;
}}
"
    );
    assert_eq!(
        candidate_names(&source),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// A store into one name of a shared value, with every departure
/// unconditional, still gives the names two values only flags keep apart.
#[test]
fn test_flag_candidates_accepts_an_alias_set_stored_into_and_moved_on_every_path() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    a = new i64[2];
    a = new i64[3];
    sink(own b);
    return a[0];
}}
"
    );
    assert_eq!(
        candidate_names(&source),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// A header's binding lives across the iterations: its conditional move in
/// the body is a case for a flag declared ahead of the loop.
#[test]
fn test_flag_candidates_accepts_a_for_header_binding_moved_in_one_branch() {
    let source = format!(
        "{SINK}fn caller(n : i64) : i64 {{
    var t : i64 = 0;
    for (let a : i64[] = new i64[4]; t < 1; t = t + 1) {{
        if (n > 0) {{ sink(own a); return 1; }}
    }}
    return 0;
}}
"
    );
    assert_eq!(candidate_names(&source), vec!["a".to_string()]);
}

/// A store of the caller's array leaves the name with nothing to free, on that
/// path only: with no flag the exit would free the caller's storage.
#[test]
fn test_flag_a_store_of_a_parameter_asks_for_a_flag() {
    let source = "fn caller(n : i64, mut theirs : i64[]) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { a = theirs; }
    return a[0];
}
";
    assert_eq!(flagged_caller_names(source), ["a"]);
}

#[test]
fn test_flag_a_store_of_a_field_asks_for_a_flag() {
    let source = "class Holder { pub kept : i64[]; Holder(kept : i64[]) { self.kept = kept; } }
fn caller(n : i64, mut holder : Holder) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { a = holder.kept; }
    return a[0];
}
";
    assert_eq!(flagged_caller_names(source), ["a"]);
}

/// One branch of the choice is the caller's, which is enough.
#[test]
fn test_flag_a_store_of_a_choice_with_a_parameter_asks_for_a_flag() {
    let source = "fn make() : i64[] { var made : i64[] = new i64[4]; made[0] = 2; return made; }
fn caller(n : i64, theirs : i64[]) : i64 {
    var a : i64[] = make();
    a = n > 0 ? theirs : make();
    return a[0];
}
";
    assert_eq!(flagged_caller_names(source), ["a"]);
}

/// Every stored value is this body's own, so the name always owes the release.
#[test]
fn test_flag_a_store_of_a_handed_over_result_needs_no_flag() {
    let source = "fn make() : i64[] { var made : i64[] = new i64[4]; made[0] = 2; return made; }
fn caller(n : i64) : i64 {
    var a : i64[] = make();
    if (n > 0) { a = make(); }
    return a[0];
}
";
    assert!(flagged_caller_names(source).is_empty());
}

/// `kept` reads the value `a` parts from, so `a` gets a flag of its own, set
/// while it holds the parameter.
/// `b` may name what the store into `a` displaces, whichever way the choice reached it.
#[test]
fn test_flag_a_value_a_choice_may_have_named_is_not_released_at_a_store() {
    let bodies = [
        "let b = c ? a : d; a = d; return b[0] + a[0];",
        "var b = d; b = c ? a : d; a = d; return b[0] + a[0];",
        "let b = c ? (c ? d : a) : d; a = d; return b[0] + a[0];",
        "var b = d; for i of 0..2 { a = new i64[2]; b = c ? a : d; } return b[0] + a[0];",
    ];
    for body in bodies {
        let source = format!(
            "fn caller(c : bool) : i64 {{ var a = new i64[2]; let d = new i64[2]; {body} }}
fn main() : i32 {{ return 0; }}"
        );
        assert_eq!(flagged_caller_names(&source), [""; 0], "{body}");
    }
}

/// The store comes first, so the choice reads the value it gave.
#[test]
fn test_flag_a_choice_after_the_store_leaves_the_join_alone() {
    let source = "fn caller(c : bool) : i64 {
    var a = new i64[2]; let d = new i64[2];
    a = d; let b = c ? a : d; return b[0];
}
fn main() : i32 { return 0; }";
    assert_eq!(flagged_caller_names(source), ["a", "d"]);
}

#[test]
fn test_flag_a_store_of_a_parameter_beside_an_alias_parts_the_name() {
    let source = "fn caller(n : i64, mut theirs : i64[]) : i64 {
    var a : i64[] = new i64[4];
    let kept : i64[] = a;
    if (n > 0) { a = theirs; }
    return a[0] + kept[0];
}
";
    assert!(flagged_caller_names(source).contains(&"a".to_string()));
}

/// The alias is made after the store, so it may name either value and no flag
/// follows it: nothing here may free the parameter, not even at a leak's cost.
#[test]
fn test_flag_a_loan_no_flag_can_follow_releases_nothing() {
    let source = "fn caller(n : i64, mut theirs : i64[]) : i64 {
    var a : i64[] = new i64[4];
    if (n > 0) { a = theirs; }
    let kept : i64[] = a;
    return a[0] + kept[0];
}
";
    let program = tests::analyze_code_uninlined(source);
    let caller = crate::tests::user_fn(&program, "caller");
    let released = caller.body.stmts.iter().any(|stmt| {
        matches!(
            stmt.kind,
            HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
        )
    });
    assert!(!released, "the exit frees what the caller still holds");
}

/// The declarations the lent-start cases share.
const NODE: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
fn step(n : Node) : Node { return new Node(n.v + 1); }
fn eat(own n : Node) : i32 { return n.v; }
";

/// The flagged names of `fn caller(p : Node, c : bool) : i32 { <body> }`.
fn flagged_over_a_lent_node(body: &str) -> Vec<String> {
    flagged_caller_names(&format!(
        "{NODE}fn caller(p : Node, c : bool) : i32 {{ {body} }}"
    ))
}

/// A name that starts on the caller's object and is given one of this body's on
/// some paths only: the flag says which of the two the exit finds.
#[test]
fn test_flag_candidates_lent_start_given_a_value_on_some_paths_is_flagged() {
    let bodies = [
        "var b = p; if (c) { b = new Node(3); } return b.v;",
        "var b = p; for i of 0..3 { b = step(b); } return b.v;",
        "var b = p; if (c) { return b.v; } b = new Node(3); if (c) { return eat(own b); } return b.v;",
        "var b = p; if (c) { b = new Node(3); } b = p; return b.v;",
        "var s = 0; for i of 0..3 { var b = p; if (i == 1) { b = new Node(i); } s += b.v; } return s;",
    ];
    for body in bodies {
        assert_eq!(flagged_over_a_lent_node(body), ["b"], "{body}");
    }
}

/// Nothing to tell apart: the name only ever holds what callers own, or its one
/// store runs on every path and nothing takes the value away.
#[test]
fn test_flag_candidates_lent_start_without_a_choice_of_owner_has_no_flag() {
    let bodies = [
        "var b = p; return b.v;",
        "var b = p; if (c) { b = p; } return b.v;",
        "var b = p; b = new Node(3); return b.v;",
        "let b = p; return b.v;",
    ];
    for body in bodies {
        assert!(flagged_over_a_lent_node(body).is_empty(), "{body}");
    }
}

const PACK: &str = "struct Pack { node : Node; }
enum Slot { Full(Node), Empty }
fn eat_pack(own p : Pack) : i32 { return p.node.v; }
";

/// The flagged names of `fn caller(c : bool) : i32 { <body> }`, with [`PACK`] in scope.
fn flagged_beside_a_pack(body: &str) -> Vec<String> {
    flagged_caller_names(&format!(
        "{NODE}{PACK}fn caller(c : bool) : i32 {{ {body} }}"
    ))
}

/// A struct or an enum has no null to say that nothing was stored yet: the flag does.
#[test]
fn test_flag_candidates_a_value_filled_on_some_paths_is_flagged() {
    let bodies = [
        "var p : Pack; if (c) { p = Pack { node: new Node(1) }; } else { p = Pack { node: new Node(2) }; } return p.node.v;",
        "var p : Slot; if (c) { p = Slot::Full(new Node(1)); } else { p = Slot::Empty; } return match p { Slot::Full(n) => n.v, Slot::Empty => 0 };",
        "var p : Pack; if (c) { return 7; } else { p = Pack { node: new Node(2) }; } return p.node.v;",
        "var p : Pack; if (c) { p = Pack { node: new Node(1) }; } return 4;",
        "var p : Pack; if (c) { p = Pack { node: new Node(1) }; } else { p = Pack { node: new Node(2) }; } return eat_pack(own p);",
        "var s = 0; for i of 0..3 { var p : Pack; if (c) { p = Pack { node: new Node(i) }; } else { p = Pack { node: new Node(9) }; } s += p.node.v; } return s;",
    ];
    for body in bodies {
        assert_eq!(flagged_beside_a_pack(body), ["p"], "{body}");
    }
}

#[test]
fn test_flag_candidates_a_value_whose_start_is_known_has_no_flag() {
    let bodies = [
        "var p : Pack; p = Pack { node: new Node(1) }; return p.node.v;",
        "var p = Pack { node: new Node(1) }; if (c) { p = Pack { node: new Node(2) }; } return p.node.v;",
        "var p : Slot; if (c) { p = Slot::Empty; } else { p = Slot::Empty; } return 0;",
    ];
    for body in bodies {
        let flagged = flagged_beside_a_pack(body);
        assert!(flagged.is_empty(), "{body}: {flagged:?}");
    }
}
