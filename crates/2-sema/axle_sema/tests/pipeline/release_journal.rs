//! What the decision journal says about a name whose type does not settle
//! whether its exit frees what it holds: applied and refused alike.

use axle_hir_core::stamp::Reason;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::analyze_code;

const NODE: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
fn made(v : i32) : Node { return new Node(v); }
";

const BOX: &str = "class Box { pub item : Node;
    Box(c : i32) { if (c > 0) { self.item = made(1); } self.item = made(2); } }
";

/// The release lines filed while `NODE` and `source` are analysed, beside the
/// program they are about.
struct Filed {
    program: HirProgram,
    lines: Vec<Decision>,
}

impl Filed {
    fn of(source: &str) -> Self {
        let recording = recorder().expect("a fresh thread is not recording");
        let program = analyze_code(&format!("{NODE}{source}")).expect("the fixture compiles");
        let lines = recording
            .take()
            .into_iter()
            .filter(|decision| decision.subject == Subject::NameRelease)
            .collect();
        Filed { program, lines }
    }

    /// The refusals filed on a node or a name of the function `name`.
    fn refused_in(&self, name: &str) -> Vec<&Decision> {
        let function = self
            .program
            .functions
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.id)
            .expect("the fixture declares the function");
        self.lines
            .iter()
            .filter(|line| line.function == Some(function))
            .filter(|line| matches!(line.outcome, Outcome::Declined(_)))
            .collect()
    }
}

/// The release outcomes filed while `NODE` and `source` are analysed.
fn release_outcomes(source: &str) -> Vec<Outcome> {
    Filed::of(source)
        .lines
        .into_iter()
        .map(|decision| decision.outcome)
        .collect()
}

#[test]
fn test_release_journal_a_choice_of_new_objects_is_filed_as_released() {
    let outcomes =
        release_outcomes("fn f(c : i32) : i32 { let n = c > 0 ? made(1) : made(2); return n.v; }");
    assert!(outcomes.contains(&Outcome::Applied(Reason::EveryBranchYieldsAnOwnedObject)));
}

#[test]
fn test_release_journal_a_choice_of_two_owners_is_filed_with_its_flag() {
    let outcomes = release_outcomes(
        "fn f(c : i32, lent : Node) : i32 { let n = c > 0 ? lent : made(2); return n.v; }",
    );
    assert!(outcomes.contains(&Outcome::Applied(Reason::TheBranchTakenSaysWhoReleases)));
}

#[test]
fn test_release_journal_a_loan_beside_an_alias_is_filed_with_its_flag() {
    let outcomes = release_outcomes(
        "fn f(c : i32, mut lent : Node) : i32 {
    var n = made(1); let kept = n;
    if (c > 0) { n = lent; }
    return n.v + kept.v;
}",
    );
    assert!(outcomes.contains(&Outcome::Applied(Reason::TheBranchTakenSaysWhoReleases)));
}

#[test]
fn test_release_journal_a_loan_copied_after_its_store_is_filed_as_refused() {
    let outcomes = release_outcomes(
        "fn f(c : i32, mut lent : Node) : i32 {
    var n = made(1);
    if (c > 0) { n = lent; }
    let kept = n;
    return n.v + kept.v;
}",
    );
    assert!(outcomes.contains(&Outcome::Declined(Blocker::LoanNoFlagFollows)));
}

/// The buffer goes, the objects stay: one line per array, however many exits free it.
#[test]
fn test_release_journal_an_array_released_without_its_objects_is_filed_once() {
    let left = [
        "let a = new Node[2]; a[0] = item_of(b); if (c > 0) { return 1; } return a[0].v;",
        "let a = new Node[c]; a[0] = item_of(b); if (c > 0) { return 1; } return a[0].v;",
        "let a : Node[] = [item_of(b), made(1)]; if (c > 0) { return 1; } return a[0].v;",
    ];
    for body in left {
        let filed = Filed::of(&format!(
            "{BOX}fn item_of(b : Box) : Node {{ return b.item; }}
fn f(c : i32, b : Box) : i32 {{ {body} }}"
        ));
        let slots_left = Outcome::Declined(Blocker::SlotMayHaveAnotherOwner);
        let lines = filed.refused_in("f");
        let told = lines.iter().filter(|line| line.outcome == slots_left);
        assert_eq!(told.count(), 1, "{body}");
    }
}

/// How many lines of `f`, whose body is `body`, leave the slots of `Pair.nodes` unreleased.
fn slots_left(body: &str) -> usize {
    const DECLARED: &str = "struct Pair { nodes : Node[2] }
struct Sizes { all : i32[2] }
fn eat(own n : Node) : i32 { return n.v; }";
    let left = Outcome::Declined(Blocker::SlotMayHaveAnotherOwner);
    let filed = Filed::of(&format!("{DECLARED}\nfn f() : i32 {{ {body} }}"));
    let lines = filed.refused_in("f");
    lines
        .iter()
        .filter(|line| line.outcome == left && line.detail.contains("`Pair.nodes`"))
        .count()
}

/// The destructor belongs to the type, so the line is placed at the store that costs every
/// value of it the release of its slots.
#[test]
fn test_release_journal_a_store_that_shares_the_slots_of_a_field_is_filed_at_that_store() {
    let shared = "let a = made(1); let p = Pair { nodes: [a, made(2)] }; return a.v;";
    assert_eq!(slots_left(shared), 1);
    let owned = "let p = Pair { nodes: [made(1), made(2)] }; return p.nodes[0].v;";
    assert_eq!(slots_left(owned), 0);
    let numbers = "let n = [1, 2]; let s = Sizes { all: n }; return s.all[0];";
    assert_eq!(slots_left(numbers), 0);
}

#[test]
fn test_release_journal_an_object_given_away_from_a_slot_is_filed_where_it_is_given() {
    let given = "let p = Pair { nodes: [made(1), made(2)] }; return eat(own p.nodes[0]);";
    assert_eq!(slots_left(given), 1);
    let read = "let p = Pair { nodes: [made(1), made(2)] }; let n = p.nodes[0]; return n.v;";
    assert_eq!(slots_left(read), 0);
}

/// The part handed out took no count, so the one that keeps it alive is never given back.
#[test]
fn test_release_journal_a_handle_kept_for_a_part_of_its_object_is_filed() {
    let left = [
        "fn f() : Node { let s = shared(); return s.item; }",
        "fn f() : Node { let s = shared(); let n = s.item; return n; }",
        "fn f() : Node { let s = shared(); let t = s; let n = t.item; return n; }",
        "fn f(mut b : Held) : Node { let n = b.held.item; b.held = shared(); return n; }",
    ];
    for function in left {
        assert_eq!(counts_left(function), 1, "{function}");
    }
}

#[test]
fn test_release_journal_a_handle_that_leaves_with_its_count_is_not_filed() {
    let settled = [
        "fn f() : Shared<Box> { let s = shared(); return s; }",
        "fn f() : Shared<Box> { let s = shared(); let t = s; return t; }",
        "fn f() : i32 { let s = shared(); let n = s.item; return n.v; }",
        "fn f() : Held { let s = shared(); let b = new Held(s); return b; }",
    ];
    for function in settled {
        assert_eq!(counts_left(function), 0, "{function}");
    }
}

/// The handles filed as kept for a part of their object while `f` is analysed.
fn counts_left(f: &str) -> usize {
    let filed = Filed::of(&format!(
        "{BOX}class Held {{ pub held : Shared<Box>; Held(b : Shared<Box>) {{ self.held = b; }} }}
fn shared() : Shared<Box> {{ return share new Box(1); }}
{f}"
    ));
    filed
        .refused_in("f")
        .iter()
        .filter(|line| line.outcome == Outcome::Declined(Blocker::HandedOutPartHasNoCount))
        .count()
}

#[test]
fn test_release_journal_an_array_released_with_its_objects_files_no_refusal() {
    let filed = Filed::of("fn f() : i32 { let a = new Node[2]; a[0] = made(1); return a[0].v; }");
    assert!(filed.refused_in("f").is_empty());
}

#[test]
fn test_release_journal_a_closure_of_ones_own_is_filed_as_released() {
    let outcomes = release_outcomes(
        "fn adder(k : i32) : (i32) => i32 { let add = (x : i32) => x + k; return add; }
fn f(k : i32) : i32 { let add = adder(k); return add(1); }",
    );
    let released = Outcome::Applied(Reason::NobodyElseHoldsTheEnvironment);
    assert!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == released)
            .count()
            >= 2
    );
}

#[test]
fn test_release_journal_a_returned_parameter_is_filed_as_refused() {
    let outcomes = release_outcomes(
        "fn pick(c : i32, theirs : (i32) => i32) : (i32) => i32 {
    if (c > 0) { return theirs; }
    return (x : i32) => x + c;
}",
    );
    assert!(outcomes.contains(&Outcome::Declined(Blocker::EnvironmentHeldElsewhere)));
}

/// A constructor store whose predecessor sits in a branch cannot tell what it
/// displaces: the leak is filed with the clause that declined it.
#[test]
fn test_release_journal_a_store_after_a_branch_store_is_filed_with_its_clause() {
    let filed = Filed::of(&format!(
        "{BOX}fn f(c : i32) : i32 {{ let b = new Box(c); return b.item.v; }}"
    ));
    assert!(filed.lines.iter().any(|line| {
        line.outcome == Outcome::Declined(Blocker::DisplacedStoreUnplaced)
            && line.detail.contains("EarlierWriteUnplaced")
            && line.node.is_some()
            && line.function.is_some()
    }));
}

/// A `Shared` field reached through a call is not read a second time to release what it
/// held: the count left behind is filed. Through a plain index nothing is left.
#[test]
fn test_release_journal_a_shared_store_behind_a_call_is_filed_with_its_clause() {
    let store_at = |index: &str| {
        Filed::of(&format!(
            "class Hold {{ pub part : Shared<Node>; Hold() {{ self.part = share new Node(1); }} }}
@inline(never)
fn last(all : Hold[]) : i32 {{ return (all.length - 1) as i32; }}
fn f(mut all : Hold[]) : void {{ all[{index}].part = share new Node(2); }}"
        ))
    };
    let left_behind = |filed: &Filed| {
        filed.refused_in("f").iter().any(|line| {
            line.outcome == Outcome::Declined(Blocker::DisplacedStoreUnplaced)
                && line.detail.contains("ImpureReceiver")
        })
    };
    assert!(left_behind(&store_at("last(all)")));
    assert!(!left_behind(&store_at("0")));
}

/// A store into a `Shared` field is settled once, whichever place it stands in: two
/// verdicts on one store stop the compilation.
#[test]
fn test_release_journal_a_store_into_a_shared_field_is_settled_once() {
    let constructors = [
        "self.next = null;",
        "self.next = given;",
        "self.next = share new Node(1);",
        "self.next = null; self.next = given;",
        "self.next = given; self.next = null;",
        "if (c > 0) { self.next = given; } else { self.next = null; }",
        "for (i of 0..c) { self.next = given; }",
        "self.next = null; if (self.next == null) { self.next = given; }",
    ];
    for body in constructors {
        let filed = Filed::of(&format!(
            "class Hold {{ pub next : Shared<Node> | null; Hold(c : i32, given : Shared<Node> | null) {{ {body} }} }}"
        ));
        assert!(!filed.program.functions.is_empty(), "{body}");
    }
    let stores = [
        "h.next = null;",
        "h.next = share new Node(1);",
        "h.next = h.next;",
        "h.next = share new Node(2); h.next = null;",
        "while (h.next != null) { h.next = null; }",
        "all[held(all)].next = null;",
    ];
    for body in stores {
        let filed = Filed::of(&format!(
            "class Hold {{ pub next : Shared<Node> | null; Hold() {{ self.next = null; }} }}
@inline(never)
fn held(all : Hold[]) : i32 {{ return all.length as i32 - 1; }}
fn f(mut h : Hold, mut all : Hold[]) : void {{ h.next = null; all[0].next = null; {body} }}"
        ));
        assert!(!filed.program.functions.is_empty(), "{body}");
    }
}

#[test]
fn test_release_journal_a_refused_loan_names_the_binding() {
    let filed = Filed::of(
        "fn f(c : i32, mut lent : Node) : i32 {
    var n = made(1);
    if (c > 0) { n = lent; }
    let kept = n;
    return n.v + kept.v;
}",
    );
    assert!(filed
        .refused_in("f")
        .iter()
        .any(|line| line.is_about_name("n")));
}

#[test]
fn test_release_journal_a_released_object_files_no_refusal() {
    let filed = Filed::of("fn f() : i32 { let n = made(1); return n.v; }");
    assert!(filed.refused_in("f").is_empty(), "{:?}", filed.lines);
}

#[test]
fn test_release_journal_an_object_released_each_turn_files_no_refusal() {
    let filed = Filed::of(
        "fn f() : i32 { var total = 0; for (i of 0..3) { let n = made(i); total = total + n.v; }
    return total; }",
    );
    assert!(filed.refused_in("f").is_empty(), "{:?}", filed.lines);
}

#[test]
fn test_release_journal_an_object_released_in_a_branch_files_no_refusal() {
    let filed =
        Filed::of("fn f(c : i32) : i32 { if (c > 0) { let n = made(1); return n.v; } return 0; }");
    assert!(filed.refused_in("f").is_empty(), "{:?}", filed.lines);
}

#[test]
fn test_release_journal_an_owned_parameter_released_by_its_callee_files_no_refusal() {
    let filed = Filed::of(
        "fn eat(own n : Node) : i32 { return n.v; }
fn f() : i32 { return eat(made(1)); }",
    );
    assert!(filed.refused_in("eat").is_empty(), "{:?}", filed.lines);
    assert!(filed.refused_in("f").is_empty(), "{:?}", filed.lines);
}

const ARRAYS: &str = "fn mk(v : i32) : i32[] { var x = new i32[4]; x[0] = v; return x; }
";

/// One program whose storage nobody releases, and the premise the journal must
/// name for it.
struct Unreleased {
    body: &'static str,
    blocker: Blocker,
}

impl Unreleased {
    fn assert_filed(&self) {
        let filed = Filed::of(&format!("{ARRAYS}{}", self.body));
        let found: Vec<Outcome> = filed
            .refused_in("f")
            .iter()
            .map(|line| line.outcome)
            .collect();
        assert!(
            found.contains(&Outcome::Declined(self.blocker)),
            "{:?} is not among {found:?} for\n{}",
            self.blocker,
            self.body
        );
    }
}

/// An owner declared by the loop header has no place for a snapshot.
#[test]
fn test_release_journal_a_header_owner_mixed_by_turns_is_filed() {
    Unreleased {
        body: "fn f(n : i32) : i32 {
    var b = mk(2);
    var k = 0;
    for (var a = mk(1); k < n; k = k + 1) {
        if (k == 1) { return a[0]; }
        a = b;
    }
    return b[0];
}",
        blocker: Blocker::LoanTurnsNotHeldApart,
    }
    .assert_filed();
}

/// An outer name keeps reading a value declared in a block that ends first.
#[test]
fn test_release_journal_a_value_read_past_its_block_is_filed() {
    Unreleased {
        body: "fn f(p : i32[], n : i32) : i32 {
    var a = p;
    for (k of 0..n) { let c = mk(7); a = c; }
    return a[0];
}",
        blocker: Blocker::LoanOwnerEndsFirst,
    }
    .assert_filed();
}

/// An array lent on one path, with no flag to follow it, is released on none.
#[test]
fn test_release_journal_a_loan_on_one_path_is_filed_for_an_array() {
    Unreleased {
        body: "fn f(c : i32, p : i32[]) : i32 {
    var a = mk(1);
    if (c > 0) { a = p; }
    let kept = a;
    return a[0] + kept[0];
}",
        blocker: Blocker::LoanNoFlagFollows,
    }
    .assert_filed();
}

/// Every loop whose storages are all released stays silent, a swap included.
#[test]
fn test_release_journal_loops_that_release_everything_file_no_refusal() {
    const BODIES: [&str; 4] = [
        "for (k of 0..n) { let t = a; a = b; b = t; }",
        "for (k of 0..n) { let t = a; a = b; total = total + t[0]; }",
        "for (k of 0..n) { a = mk(k); }",
        "for (k of 0..n) { let c = mk(k); total = total + c[0]; }",
    ];
    for body in BODIES {
        let filed = Filed::of(&format!(
            "{ARRAYS}fn f(n : i32) : i32 {{
    var total = 0;
    var a = mk(1);
    var b = mk(2);
    {body}
    return total + a[0] + b[0];
}}"
        ));
        assert!(
            filed.refused_in("f").is_empty(),
            "{body}: {:?}",
            filed.lines
        );
    }
}

/// The refusals `f` earns for a value no name holds.
fn unnamed_in_f(body: &str) -> usize {
    let filed = Filed::of(&format!(
        "fn read(n : Node) : i32 {{ return n.v; }}
fn keep(own n : Node) : i32 {{ return n.v; }}
fn both(a : Node, b : Node) : i32 {{ return a.v + b.v; }}
struct Pack {{ item : Node; }}
fn pack(v : i32) : Pack {{ return Pack {{ item: made(v) }}; }}
fn weigh(a : Node, b : Pack) : i32 {{ return a.v + b.item.v; }}
class Held {{ item : Node; Held() {{ self.item = new Node(1); }}
    pub fn view(self) : Node {{ return self.item; }} }}
fn f(c : i32) : i32 {{ {body} }}"
    ));
    filed
        .refused_in("f")
        .iter()
        .filter(|line| line.outcome == Outcome::Declined(Blocker::TemporaryHasNoName))
        .count()
}

/// `view` acts, so nothing after it may run before it, and the name of a struct
/// has no null to wait at.
#[test]
fn test_release_journal_a_struct_behind_an_operand_that_acts_is_filed_as_unnamed() {
    let body = "let h = new Held(); return weigh(h.view(), pack(2));";
    assert_eq!(unnamed_in_f(body), 1);
}

#[test]
fn test_release_journal_an_object_behind_an_operand_that_acts_files_nothing() {
    let body = "let h = new Held(); return both(h.view(), made(2));";
    assert_eq!(unnamed_in_f(body), 0);
}

/// A value that runs on one path, or on every turn, is named where it stands.
#[test]
fn test_release_journal_a_temporary_named_in_place_files_nothing() {
    let shapes = [
        "return c > 0 ? read(made(1)) : 0;",
        "if (c > 0 && read(made(1)) == 1) { return 1; } return 0;",
        "return match c { 0 => read(made(1)), _ => 0 };",
        "var i = 0; while (i < read(made(3))) { i = i + 1; } return i;",
        "return c > 0 ? made(1).v : 0;",
    ];
    for shape in shapes {
        assert_eq!(unnamed_in_f(shape), 0, "{shape}");
    }
}

#[test]
fn test_release_journal_a_temporary_with_an_owner_files_nothing() {
    let shapes = [
        "return read(made(1));",
        "return made(1).v;",
        "made(1); return 0;",
        "let n = made(1); return c > 0 ? read(n) : 0;",
        "return c > 0 ? keep(made(1)) : 0;",
    ];
    for shape in shapes {
        assert_eq!(unnamed_in_f(shape), 0, "{shape}");
    }
}

/// The slots of an array the index replaces, or of an array a call hands out, cannot
/// be spelled a second time.
#[test]
fn test_release_journal_a_dropped_slot_left_set_is_filed() {
    let helpers = "fn row() : Node[] { return new Node[2]; }
fn last(a : Node[]) : i32 { return a.length as i32 - 1; }
";
    let left_set = |body: &str| {
        let filed = Filed::of(&format!("{helpers}fn f(n : i32) : i32 {{ {body} }}"));
        filed
            .refused_in("f")
            .iter()
            .filter(|line| line.detail.contains("not emptied"))
            .count()
    };

    let replaced = "var a = row(); drop a[last(a = row())]; return 0;";
    assert_eq!(left_set(replaced), 1);
    let named = "var a = row(); drop a[last(a)]; return 0;";
    assert_eq!(left_set(named), 0);
}

/// The refusals filed on what the function `name` does with its inputs.
fn input_flow_of(name: &str, source: &str) -> Vec<Blocker> {
    let recording = recorder().expect("a fresh thread is not recording");
    let program = analyze_code(&format!("{NODE}{source}")).expect("the fixture compiles");
    let function = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .map(|f| f.id)
        .expect("the fixture declares the function");
    recording
        .take()
        .into_iter()
        .filter(|line| line.subject == Subject::InputFlow && line.function == Some(function))
        .filter_map(|line| match line.outcome {
            Outcome::Declined(blocker) => Some(blocker),
            Outcome::Applied(_) | Outcome::PassChangedProgram => None,
        })
        .collect()
}

const HOLDER: &str = "class Holder { item : Node; Holder() { self.item = made(1); }
    pub fn view(self) : Node { return self.item; }
    pub fn same(self) : Holder { return self; } }";

#[test]
fn test_input_flow_journal_a_result_that_may_be_part_of_an_argument_is_filed() {
    assert_eq!(
        input_flow_of("Holder.view", HOLDER),
        [Blocker::ResultMayNameAnInput]
    );
}

#[test]
fn test_input_flow_journal_a_result_with_a_known_origin_files_nothing() {
    assert!(input_flow_of("made", "").is_empty());
    assert!(input_flow_of("Holder.same", HOLDER).is_empty());
}

#[test]
fn test_input_flow_journal_a_constructor_that_parks_its_object_is_filed() {
    let parks = "class Hub { pub last : Child | null; Hub() { self.last = null; } }
class Child { Child(mut hub : Hub) { hub.last = self; } }";
    assert_eq!(
        input_flow_of("Child::__ctor", parks),
        [Blocker::ConstructorParksReceiver]
    );
    assert!(input_flow_of("Node::__ctor", parks).is_empty());
}

/// How many refusals `f` with `body` files because something else holds a part of an
/// object. The program must compile.
fn objects_with_a_part_held_elsewhere(body: &str) -> usize {
    let source = format!(
        "{NODE}class Hold {{ pub node : Node; Hold(v : i32) {{ self.node = new Node(v); }} }}
fn f(c : bool) : i32 {{ {body} }}"
    );
    let recording = recorder().expect("a fresh thread is not recording");
    analyze_code(&source).unwrap_or_else(|errors| panic!("{body}: {errors:?}"));
    recording
        .take()
        .iter()
        .filter(|line| line.outcome == Outcome::Declined(Blocker::PartHeldElsewhere))
        .count()
}

/// `p` reads the node after `h` names another object, so the first `Hold` is left to
/// leak, and the program compiles.
#[test]
fn test_release_journal_an_object_a_part_of_which_is_held_elsewhere_is_filed() {
    let bodies = [
        "let p = [h.node]; h = new Hold(2); return p[0].v + h.node.v;",
        "let p : Node[] = [h.node]; h = new Hold(2); return p[0].v + h.node.v;",
        "let p = [h.node]; if (c) { h = new Hold(2); } return p[0].v + h.node.v;",
        "let p = [h.node]; h = new Hold(2); h = new Hold(3); return p[0].v + h.node.v;",
        "let k = new Hold(5); k.node = h.node; h = new Hold(2); return k.node.v + h.node.v;",
        "let n = h.node; let p = [n]; h = new Hold(2); return p[0].v + h.node.v;",
        "var s = 0; for i of 0..3 { let p = [h.node]; h = new Hold(i); s = s + p[0].v; } return s;",
    ];
    for body in bodies {
        let filed = objects_with_a_part_held_elsewhere(&format!("var h = new Hold(1); {body}"));
        assert!(filed > 0, "{body}");
    }
}

/// A number read out of the object is no part of it.
#[test]
fn test_release_journal_an_object_read_for_a_number_files_no_held_part() {
    let numbers =
        "var h = new Hold(1); let p = [h.node.v]; h = new Hold(2); return p[0] + h.node.v;";
    assert_eq!(objects_with_a_part_held_elsewhere(numbers), 0);
}
