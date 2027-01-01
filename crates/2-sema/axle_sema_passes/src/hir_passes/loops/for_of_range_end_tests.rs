use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{BoundsCheckPolicy, RangeSignedness};

use axle_hir::expr::{HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr, HirRangeBinary};
use axle_hir::program::HirLocal;
use axle_hir::stmt::HirLoopMeta;

use super::*;
use crate::tests::{analyze_code, user_fn};

fn sp() -> Span {
    Span::new(0, 1)
}

/// The local every fixture bounds its loop by.
const BOUND: u32 = 7;
/// A local the fixtures store through or into.
const STORED: u32 = 9;
/// The induction every fixture loop counts with.
const INDUCTION: LocalId = LocalId::new(3);
/// The field index and owner a field-end fixture reads.
const FIELD_INDEX: u32 = 1;
const FIELD_OWNER: TypeId = TypeId::new(1);

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
}

fn local(id: u32) -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(id)))
}

fn literal(value: i64) -> HirExpr {
    expr(HirExprKind::IntLiteral(value.into()))
}

fn call() -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: Vec::new(),
        callee_span: sp(),
        effect: Default::default(),
    }))
}

/// `bound.f`: a field read off the bound local.
fn field_end() -> HirExpr {
    expr(HirExprKind::Field(HirFieldExpr::new(
        Box::new(local(BOUND)),
        FieldIndex::new(FIELD_INDEX),
        FIELD_OWNER,
    )))
}

fn statement(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), sp())
}

/// `<target> = 0;`
fn store_into(target: HirLValue) -> HirStmt {
    statement(expr(HirExprKind::Assign(HirAssignExpr {
        target,
        value: Box::new(literal(0)),
    })))
}

/// `*stored = 0;`
fn store_through_a_pointer() -> HirStmt {
    store_into(HirLValue::Deref(Box::new(local(STORED))))
}

/// `stored[0] = 0;`
fn store_into_an_element() -> HirStmt {
    store_into(HirLValue::Index {
        receiver: Box::new(local(STORED)),
        idx: Box::new(literal(0)),
        idx_signedness: Default::default(),
        check: Default::default(),
        len_source: Default::default(),
        bytes: Default::default(),
    })
}

/// `&bound;`: the function hands out the bound's address.
fn take_the_bound_address() -> HirStmt {
    let address = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I64,
        HirExprKind::AddrOf(Box::new(local(BOUND))),
    );
    statement(address)
}

/// One function: `before`, then `for (i of start..end) { body }`, then `after`.
struct LoopFixture {
    before: Vec<HirStmt>,
    start: HirExpr,
    end: HirExpr,
    body: Vec<HirStmt>,
    after: Vec<HirStmt>,
    locals: Vec<HirLocal>,
}

/// The function the pass rewrote, and where its loop statement sits.
struct Rewritten {
    function: HirFunction,
    at: usize,
}

impl LoopFixture {
    /// `for (i of 0..end) {}`, alone in its function.
    fn counting_to(end: HirExpr) -> Self {
        Self {
            before: Vec::new(),
            start: literal(0),
            end,
            body: Vec::new(),
            after: Vec::new(),
            locals: Vec::new(),
        }
    }

    fn run(self) -> Rewritten {
        let iterable = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(self.start),
                hi: Box::new(self.end),
                signedness: RangeSignedness::default(),
            }),
        );
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(INDUCTION),
                iterable,
                body: HirBlock::new(self.body, sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: HirLoopMeta::default(),
            }),
            sp(),
        );
        let at = self.before.len();
        let stmts = self
            .before
            .into_iter()
            .chain([for_of])
            .chain(self.after)
            .collect();
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(stmts, sp()),
            locals: self.locals,
            ..Default::default()
        });
        run(&mut program);
        let function = program
            .functions
            .into_iter()
            .next()
            .expect("the fixture pushed one function");
        Rewritten { function, at }
    }
}

impl Rewritten {
    fn site(&self) -> &HirStmt {
        &self.function.body.stmts[self.at]
    }

    /// The statements the pass put ahead of the loop.
    fn declarations_ahead(&self) -> usize {
        let HirStmtKind::Block(block) = &self.site().kind else {
            return 0;
        };
        block.stmts.len() - 1
    }

    /// The loop itself, inside the block the pass wrapped it in or in place.
    fn loop_stmt(&self) -> &HirStmt {
        let site = self.site();
        let HirStmtKind::Block(block) = &site.kind else {
            return site;
        };
        block.stmts.last().expect("a bound loop closes its block")
    }

    fn end(&self) -> &HirExprKind {
        let HirStmtKind::ForOf(for_of) = &self.loop_stmt().kind else {
            panic!("the fixture's statement is still its loop");
        };
        let HirExprKind::RangeBinary(range) = &for_of.iterable.kind else {
            panic!("the fixture counts over a range");
        };
        &range.hi.kind
    }
}

#[test]
fn test_run_binds_a_call_end() {
    let ran = LoopFixture::counting_to(call()).run();
    assert_eq!(ran.declarations_ahead(), 1);
    assert!(matches!(ran.end(), HirExprKind::Local(_)));
}

#[test]
fn test_run_binds_the_start_ahead_of_a_call_end() {
    let ran = LoopFixture {
        start: call(),
        ..LoopFixture::counting_to(call())
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 2);
}

#[test]
fn test_run_leaves_a_literal_end() {
    let ran = LoopFixture::counting_to(literal(10)).run();
    assert_eq!(ran.declarations_ahead(), 0);
    assert!(matches!(ran.end(), HirExprKind::IntLiteral(10)));
}

#[test]
fn test_run_leaves_a_local_end_the_body_never_writes() {
    let ran = LoopFixture::counting_to(local(BOUND)).run();
    assert_eq!(ran.declarations_ahead(), 0);
}

#[test]
fn test_run_binds_a_local_end_the_body_writes() {
    let ran = LoopFixture {
        body: vec![store_into(HirLValue::Local(LocalId::new(BOUND)))],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 1);
    assert!(!matches!(ran.end(), HirExprKind::Local(id) if *id == LocalId::new(BOUND)));
}

/// A field read the body cannot change stays in place, so the shape the
/// growth-copy recogniser and the bounds proofs read survives.
#[test]
fn test_run_leaves_a_field_end_a_quiet_body_cannot_change() {
    let ran = LoopFixture::counting_to(field_end()).run();
    assert_eq!(ran.declarations_ahead(), 0);
}

/// Reddens when a field end stays in place over a body that calls: the call
/// may change the field, and the end would then be read again.
#[test]
fn test_run_binds_a_field_end_when_the_body_calls() {
    let ran = LoopFixture {
        body: vec![statement(call())],
        ..LoopFixture::counting_to(field_end())
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 1);
    assert!(matches!(ran.end(), HirExprKind::Local(_)));
}

/// Reddens when only the end is bound ahead of a named start: the end is
/// then evaluated first, and a call in it can change what the start reads.
#[test]
fn test_run_binds_a_named_start_ahead_of_a_call_end() {
    let ran = LoopFixture {
        start: local(BOUND),
        ..LoopFixture::counting_to(call())
    }
    .run();
    assert_eq!(
        ran.declarations_ahead(),
        2,
        "the start is bound first, then the end"
    );
}

/// Reddens when a field end stays in place over a body that stores through
/// a pointer: the pointer may land on the field.
#[test]
fn test_run_binds_a_field_end_when_the_body_stores_through_a_pointer() {
    let ran = LoopFixture {
        body: vec![store_through_a_pointer()],
        ..LoopFixture::counting_to(field_end())
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 1);
    assert!(matches!(ran.end(), HirExprKind::Local(_)));
}

/// An array store cannot change a field: the growth copy's
/// `for (i of 0..self.len) next[i] = data[i]` keeps its end in place, which
/// the realloc recogniser reads.
#[test]
fn test_run_leaves_a_field_end_over_an_array_fill() {
    let ran = LoopFixture {
        body: vec![store_into_an_element()],
        ..LoopFixture::counting_to(field_end())
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 0);
}

/// Reddens when an end that reads a name stays in place over a store through
/// a pointer while the function hands out that name's address: the store
/// rewrites the bound without writing its name.
#[test]
fn test_run_binds_an_address_taken_end_when_the_body_stores_through_a_pointer() {
    let ran = LoopFixture {
        before: vec![take_the_bound_address()],
        body: vec![store_through_a_pointer()],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 1);
    assert!(matches!(ran.end(), HirExprKind::Local(id) if *id != LocalId::new(BOUND)));
}

/// The same for a call, which may hold the pointer.
#[test]
fn test_run_binds_an_address_taken_end_when_the_body_calls() {
    let ran = LoopFixture {
        before: vec![take_the_bound_address()],
        body: vec![statement(call())],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 1);
}

/// The address-taken set is the whole function's: an `&bound` written after
/// the loop (inside an enclosing loop, it runs before the next entry) counts.
#[test]
fn test_run_binds_an_end_whose_address_is_taken_after_the_loop() {
    let ran = LoopFixture {
        body: vec![store_through_a_pointer()],
        after: vec![take_the_bound_address()],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 1);
}

/// An address-taken end over a body that only fills an array stays in place:
/// the element store cannot reach a scalar, and the shape is the one
/// `unzeroed_alloc` reads.
#[test]
fn test_run_leaves_an_address_taken_end_over_an_array_fill() {
    let ran = LoopFixture {
        before: vec![take_the_bound_address()],
        body: vec![store_into_an_element()],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 0);
}

/// Reddens when a store through a pointer binds every end that reads a name:
/// a name whose address the function never hands out cannot be its target.
#[test]
fn test_run_leaves_an_end_whose_address_is_never_taken_over_a_pointer_store() {
    let ran = LoopFixture {
        body: vec![store_through_a_pointer()],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 0);
}

/// Reddens when the loop an array `for-of` desugars into has its end bound:
/// its element read follows the array's name, and a fixed end would let it
/// outrun an array the body rebinds.
#[test]
fn test_run_leaves_the_end_of_an_array_walk_in_place() {
    let mut index = HirLocal::new(
        INDUCTION,
        naming::FOR_INDEX_LOCAL.to_string(),
        HirType::I64,
        sp(),
    );
    index.set_role(LocalRole::ArrayWalkIndex);
    let ran = LoopFixture {
        body: vec![store_into(HirLValue::Local(LocalId::new(BOUND)))],
        locals: vec![index],
        ..LoopFixture::counting_to(local(BOUND))
    }
    .run();
    assert_eq!(ran.declarations_ahead(), 0);
}

/// Whether `source`'s `main` declares the local that holds a bound end.
fn main_binds_a_range_end(source: &str) -> bool {
    let program = analyze_code(source).expect("the fixture analyses");
    user_fn(&program, "main")
        .locals
        .iter()
        .any(|local| local.name == naming::FOR_RANGE_END_LOCAL)
}

/// A constructor that shrinks the field the loop is bounded by: no `Call`
/// node names it, yet it runs on every iteration.
const CONSTRUCTOR_SHRINKS_THE_END: &str = "class Counter {
    pub n : i32;
    Counter(n : i32) { self.n = n; }
}
class Shrinker {
    pub seen : i32;
    Shrinker(c : Counter) { c.n = 1; self.seen = c.n; }
}
fn main() : i32 {
    let c = new Counter(5);
    var turns = 0;
    for (i of 0..c.n) {
        let s = new Shrinker(c);
        turns = turns + s.seen;
    }
    return turns;
}";

/// Reddens when a field end stays in place over a body whose constructor
/// can rewrite the field: the end would be read again after it shrank.
#[test]
fn test_run_binds_a_field_end_when_the_body_constructs() {
    assert!(main_binds_a_range_end(CONSTRUCTOR_SHRINKS_THE_END));
}

/// The end is a name the body never writes, but the function hands out its
/// address and the body stores through that pointer.
const POINTER_SHRINKS_THE_END: &str = "fn main() : i32 {
    var n : i32 = 5;
    var turns = 0;
    unsafe {
        var p = &n;
        for (i of 0..n) {
            *p = 1;
            turns = turns + 1;
        }
    }
    return turns;
}";

/// Reddens when an end the body rewrites through a pointer is left in place:
/// the loop would stop after the first turn. Taken through the front end, so
/// the `&n` the program writes is the one the rule reads.
#[test]
fn test_run_binds_an_end_the_body_rewrites_through_its_address() {
    assert!(main_binds_a_range_end(POINTER_SHRINKS_THE_END));
}

/// A loop in a capturing lambda bounded by a call. The lambda's body is hoisted
/// into a function of its own, which the rule reads like any other.
const LAMBDA_LOOPS_TO_A_CALL: &str = "fn limit() : i32 { return 3; }
fn main() : i32 {
    let k : i32 = 1;
    let f : (i32) => i32 = (x : i32) => {
        var t : i32 = 0;
        for (i of 0..limit()) { t = t + x + k; }
        return t;
    };
    return f(1) - 6;
}";

/// Reddens when a range in a lambda body is left to be read again on every
/// turn: the hoisted body is the one that must declare the bound end.
#[test]
fn test_run_binds_a_call_end_inside_a_lambda() {
    let program = analyze_code(LAMBDA_LOOPS_TO_A_CALL).expect("the fixture analyses");
    let binders: Vec<&str> = program
        .iter_user_functions()
        .filter(|f| {
            f.locals
                .iter()
                .any(|local| local.name == naming::FOR_RANGE_END_LOCAL)
        })
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(binders.len(), 1, "one body binds the end: {binders:?}");
    assert!(
        !binders.contains(&"main"),
        "the lambda's body binds it, not `main`: {binders:?}"
    );
}

/// The bounds stamps `source`'s `main` leaves on its indexed accesses, in walk
/// order, once the whole pipeline has run.
fn checks_in_main(source: &str) -> Vec<Stamped<BoundsCheckPolicy>> {
    let program = analyze_code(source).expect("the fixture analyses");
    let main = user_fn(&program, "main").id;
    program
        .indexed_accesses(|_| String::new())
        .into_iter()
        .filter(|access| access.at.function == main)
        .map(|access| access.check)
        .collect()
}

/// Whether every access `main` holds keeps its guard, and there is one.
fn main_guards_every_access(source: &str) -> bool {
    let checks = checks_in_main(source);
    let guarded = |check: &Stamped<BoundsCheckPolicy>| check.value == BoundsCheckPolicy::Checked;
    !checks.is_empty() && checks.iter().all(guarded)
}

/// The loop counts to the length of the array it reads, and the body rebinds
/// that array to a shorter one after reading it.
const REBIND_AFTER_THE_READ: &str = "fn main() : i32 {
    var xs : i32[] = [1, 2, 3, 4, 5];
    let ys : i32[] = [9];
    var s : i32 = 0;
    for (i of 0..xs.length) {
        s = s + xs[i];
        xs = ys;
    }
    return s;
}";

/// The same rebind, on the first turn only.
const REBIND_ON_THE_FIRST_TURN: &str = "fn main() : i32 {
    var xs : i32[] = [1, 2, 3, 4, 5];
    let ys : i32[] = [9];
    var s : i32 = 0;
    var k : i32 = 0;
    for (i of 0..xs.length) {
        s = s + xs[i];
        if (k == 0) { xs = ys; }
        k = k + 1;
    }
    return s;
}";

/// The rebind after a store through the index.
const REBIND_AFTER_THE_STORE: &str = "fn main() : i32 {
    var xs : i32[] = [1, 2, 3, 4, 5];
    let ys : i32[] = [9];
    for (i of 0..xs.length) {
        xs[i] = 7;
        xs = ys;
    }
    return 0;
}";

/// The array is never rebound: its length bounds every turn.
const NEVER_REBOUND: &str = "fn main() : i32 {
    let xs : i32[] = [1, 2, 3, 4, 5];
    var s : i32 = 0;
    for (i of 0..xs.length) {
        s = s + xs[i];
    }
    return s;
}";

/// Reddens when binding the end keeps the elision lowering drew from it: `i`
/// counts to the first array's length while `xs[i]` reads the shorter one.
#[test]
fn test_run_withdraws_the_length_proof_of_a_read_whose_array_the_body_rebinds() {
    assert!(main_guards_every_access(REBIND_AFTER_THE_READ));
}

/// Reddens when only an unconditional rebind withdraws the proof: a body that
/// may rebind the array binds the end all the same.
#[test]
fn test_run_withdraws_the_length_proof_under_a_conditional_rebind() {
    assert!(main_guards_every_access(REBIND_ON_THE_FIRST_TURN));
}

/// Reddens when the withdrawal reaches reads only: a store through the index
/// rests on the same proof.
#[test]
fn test_run_withdraws_the_length_proof_of_a_store() {
    assert!(main_guards_every_access(REBIND_AFTER_THE_STORE));
}

/// Reddens when the proof is withdrawn from a loop whose end stays in place:
/// an array the body never rebinds bounds every turn, and its access needs no
/// guard.
#[test]
fn test_run_keeps_the_length_proof_of_an_array_the_body_never_rebinds() {
    let symbolic_length_proof = Stamped::new(
        BoundsCheckPolicy::Elided,
        PassId::Lowering,
        Reason::SymbolicLengthGuard,
    );
    assert_eq!(checks_in_main(NEVER_REBOUND), vec![symbolic_length_proof]);
}
