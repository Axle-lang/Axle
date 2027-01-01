//! Which appearances of a name park it, over bodies built by hand and real programs.
//! What each path of a body parks is asked in `before_return_tests.rs`.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayBulkMode, BulkBounds};

use axle_hir::expr::{
    CallEffect, HirAssignExpr, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirRangeBinary,
};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirArrayCopyStmt, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use super::*;

pub(super) const BUFFER: LocalId = LocalId::new(0);
pub(super) const ALIAS: LocalId = LocalId::new(1);
const SECOND_ALIAS: LocalId = LocalId::new(2);
const OWNED: ParamId = ParamId::new(0);

pub(super) fn sp() -> Span {
    Span::new(0, 1)
}

fn array_ty() -> HirType {
    HirType::HeapOwned(Box::new(HirType::I8))
}

pub(super) fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), array_ty(), kind)
}

pub(super) fn read(local: LocalId) -> HirExpr {
    expr(HirExprKind::Local(local))
}

fn read_param(param: ParamId) -> HirExpr {
    expr(HirExprKind::Param(param))
}

pub(super) fn statement(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, sp())
}

pub(super) fn declare(local: LocalId, init: HirExpr) -> HirStmt {
    statement(HirStmtKind::VariableDecl(HirVariableDecl {
        local,
        name: "l".into(),
        ty: array_ty(),
        init: Some(init),
        mutability: Mutability::Mutable,
    }))
}

pub(super) fn returns(local: LocalId) -> HirStmt {
    statement(HirStmtKind::Return(Some(read(local))))
}

/// `self.buf = <value>;` — the store that parks it.
fn store_value_in_field(value: HirExpr) -> HirStmt {
    let receiver = expr(HirExprKind::SelfExpr);
    let target = HirLValue::Field {
        receiver: Box::new(receiver),
        index: FieldIndex::new(0),
        origin: TypeId::new(1),
        bytes: Default::default(),
    };
    statement(HirStmtKind::Expression(expr(HirExprKind::Assign(
        HirAssignExpr {
            target,
            value: Box::new(value),
        },
    ))))
}

pub(super) fn store_in_field(local: LocalId) -> HirStmt {
    store_value_in_field(read(local))
}

/// A call expression naming `target`, with `args`.
pub(super) fn call(target: HirCallTarget, args: Vec<HirExpr>) -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target,
        args,
        callee_span: sp(),
        effect: CallEffect::default(),
    }))
}

/// `callee(<local>);`
fn pass_to_callee(local: LocalId) -> HirStmt {
    statement(HirStmtKind::Expression(call(
        HirCallTarget::Function(FunctionId::new(0)),
        vec![read(local)],
    )))
}

pub(super) fn parked(stmts: Vec<HirStmt>, retains: bool) -> ParkedLocals {
    let body = HirBlock::new(stmts, sp());
    let facts = OwnershipFacts::build(&HirProgram::new());
    ParkedLocals::of(&body, &facts, &|_, _| retains)
}

/// The local only returned is not parked: the shape the verdict exists for.
#[test]
fn test_parked_locals_a_local_only_returned_is_not_parked() {
    let found = parked(vec![declare(BUFFER, read(ALIAS)), returns(BUFFER)], true);
    assert!(!found.contains(BUFFER));
}

/// A store into a field names the local as the stored value.
#[test]
fn test_parked_locals_a_field_store_parks_the_local() {
    let found = parked(vec![store_in_field(BUFFER), returns(BUFFER)], false);
    assert!(found.contains(BUFFER));
}

/// An argument is parking only when the callee keeps it.
#[test]
fn test_parked_locals_an_argument_parks_only_when_the_callee_keeps_it() {
    let kept = parked(vec![pass_to_callee(BUFFER), returns(BUFFER)], true);
    let borrowed = parked(vec![pass_to_callee(BUFFER), returns(BUFFER)], false);
    assert!(kept.contains(BUFFER));
    assert!(!borrowed.contains(BUFFER));
}

/// Parking through a second name parks the first: one block, two names.
#[test]
fn test_parked_locals_a_rename_that_is_parked_parks_its_origin() {
    let found = parked(
        vec![
            declare(ALIAS, read(BUFFER)),
            store_in_field(ALIAS),
            returns(BUFFER),
        ],
        false,
    );
    assert!(found.contains(BUFFER));
}

/// `<target> = <value>;`
fn store_in_local(target: LocalId, value: HirExpr) -> HirExpr {
    expr(HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Local(target),
        value: Box::new(value),
    }))
}

/// `alias = buffer;` names the block a second time, and parks neither name
/// until one of them is.
#[test]
fn test_parked_locals_a_store_of_a_name_renames_it() {
    let rename = || statement(HirStmtKind::Expression(store_in_local(ALIAS, read(BUFFER))));
    let only_renamed = parked(vec![rename(), returns(ALIAS)], false);
    assert!(!only_renamed.contains(BUFFER));
    assert!(!only_renamed.contains(ALIAS));

    let parked_after = parked(
        vec![rename(), store_in_field(ALIAS), returns(BUFFER)],
        false,
    );
    assert!(parked_after.contains(BUFFER));
    assert!(parked_after.contains(ALIAS));
}

/// `keep(alias = buffer)` hands the value on, so it is not a mere rename.
#[test]
fn test_parked_locals_a_store_inside_an_argument_parks_the_name() {
    let passed = call(
        HirCallTarget::Function(FunctionId::new(0)),
        vec![store_in_local(ALIAS, read(BUFFER))],
    );
    let found = parked(
        vec![statement(HirStmtKind::Expression(passed)), returns(BUFFER)],
        true,
    );
    assert!(found.contains(BUFFER));
}

/// And the other way: a name bound after its origin was parked is parked.
#[test]
fn test_parked_locals_a_rename_of_a_parked_origin_is_parked() {
    let found = parked(
        vec![
            store_in_field(BUFFER),
            declare(ALIAS, read(BUFFER)),
            returns(ALIAS),
        ],
        false,
    );
    assert!(found.contains(ALIAS));
}

/// A local read in the callee position of an indirect call is the argument of
/// the call that produces the function value: `keeper(b)(i)` keeps `b`.
#[test]
fn test_parked_locals_a_local_in_an_indirect_callee_is_parked() {
    let producer = call(
        HirCallTarget::Function(FunctionId::new(0)),
        vec![read(BUFFER)],
    );
    let outer = call(HirCallTarget::Indirect(Box::new(producer)), Vec::new());
    let found = parked(
        vec![statement(HirStmtKind::Expression(outer)), returns(BUFFER)],
        true,
    );
    assert!(found.contains(BUFFER));
}

/// `drop <local>;`
fn drops(local: LocalId) -> HirStmt {
    statement(HirStmtKind::Free(read(local)))
}

/// A `drop` ends the block the name held; it hands it to nobody.
#[test]
fn test_parked_locals_a_dropped_local_is_not_parked() {
    let found = parked(
        vec![
            declare(BUFFER, expr(HirExprKind::Error)),
            drops(BUFFER),
            returns(BUFFER),
        ],
        false,
    );
    assert!(!found.contains(BUFFER));
}

/// A name that shares its block with a dropped one still reads released
/// storage, so the drop parks both.
#[test]
fn test_parked_locals_a_dropped_rename_parks_its_origin() {
    let found = parked(
        vec![declare(ALIAS, read(BUFFER)), drops(ALIAS), returns(BUFFER)],
        false,
    );
    assert!(found.contains(ALIAS));
    assert!(found.contains(BUFFER));
}

/// A parameter handed back and nothing else is not parked.
#[test]
fn test_parked_locals_a_param_only_returned_is_not_parked() {
    let body = vec![statement(HirStmtKind::Return(Some(read_param(OWNED))))];
    assert!(!parked(body, true).contains_param(OWNED));
}

/// A parameter stored in a field is parked, and so is the name it was
/// re-bound to.
#[test]
fn test_parked_locals_a_param_stored_in_a_field_is_parked_with_its_rename() {
    let found = parked(
        vec![
            store_value_in_field(read_param(OWNED)),
            declare(ALIAS, read_param(OWNED)),
            returns(ALIAS),
        ],
        false,
    );
    assert!(found.contains_param(OWNED));
    assert!(found.contains(ALIAS));
}

/// `<local>.field`: a value read out of the name, which is not the name.
fn field_of(local: LocalId) -> HirExpr {
    expr(HirExprKind::Field(axle_hir::expr::HirFieldExpr {
        receiver: Box::new(read(local)),
        index: FieldIndex::new(0),
        origin: TypeId::new(1),
        load_attrs: Default::default(),
        bytes: Default::default(),
        receiver_storage: Default::default(),
    }))
}

/// Storing a field's value parks that value, and the local it was read from
/// stays unparked.
#[test]
fn test_parked_locals_a_field_read_of_a_local_does_not_park_it() {
    let found = parked(
        vec![store_value_in_field(field_of(BUFFER)), returns(BUFFER)],
        false,
    );
    assert!(!found.contains(BUFFER));
}

/// A block returned by its tail hands back the tail, so the tail is not parked.
#[test]
fn test_parked_locals_a_block_tail_returned_by_name_is_not_parked() {
    let block = expr(HirExprKind::Block(Box::new(HirBlock::with_result(
        Vec::new(),
        read(BUFFER),
        sp(),
    ))));
    let found = parked(vec![statement(HirStmtKind::Return(Some(block)))], true);
    assert!(!found.contains(BUFFER));
}

/// A block in statement position is an intermediate value, so its tail is read
/// as a name and parks it.
#[test]
fn test_parked_locals_a_nested_block_tail_is_read_as_a_name() {
    let block = expr(HirExprKind::Block(Box::new(HirBlock::with_result(
        Vec::new(),
        read(BUFFER),
        sp(),
    ))));
    let found = parked(
        vec![statement(HirStmtKind::Expression(block)), returns(BUFFER)],
        false,
    );
    assert!(found.contains(BUFFER));
}

/// A chain of renames settles through every link: the parked end of the chain
/// parks each name before it, back to the origin.
#[test]
fn test_parked_locals_a_chain_of_renames_parks_the_origin_at_its_end() {
    let found = parked(
        vec![
            declare(ALIAS, read(BUFFER)),
            declare(SECOND_ALIAS, read(ALIAS)),
            store_in_field(SECOND_ALIAS),
            returns(BUFFER),
        ],
        false,
    );
    assert!(found.contains(SECOND_ALIAS));
    assert!(found.contains(ALIAS));
    assert!(found.contains(BUFFER));
}

/// A parameter passed to a callee that keeps nothing is not parked.
#[test]
fn test_parked_locals_a_param_passed_to_a_borrowing_callee_is_not_parked() {
    let pass = statement(HirStmtKind::Expression(call(
        HirCallTarget::Function(FunctionId::new(0)),
        vec![read_param(OWNED)],
    )));
    assert!(!parked(vec![pass], false).contains_param(OWNED));
}

/// A field read passed to a callee that keeps its argument parks the field's
/// value, not the local the field was read from.
#[test]
fn test_parked_locals_a_field_read_passed_to_a_keeping_callee_does_not_park_the_local() {
    let pass = statement(HirStmtKind::Expression(call(
        HirCallTarget::Function(FunctionId::new(0)),
        vec![field_of(BUFFER)],
    )));
    let found = parked(vec![pass, returns(BUFFER)], true);
    assert!(!found.contains(BUFFER));
}

/// `dst[0..n] = src[0..n]`, the statement `array_idioms` leaves behind.
fn bulk_copy(dst: LocalId, src: LocalId) -> HirStmt {
    statement(HirStmtKind::ArrayCopy(HirArrayCopyStmt {
        dst: read(dst),
        src: read(src),
        elem_ty: HirType::I8,
        range: HirRangeBinary {
            lo: Box::new(expr(HirExprKind::Error)),
            hi: Box::new(expr(HirExprKind::Error)),
            inclusive: false,
            signedness: Default::default(),
        },
        lower_mode: ArrayBulkMode::RuntimeIntrinsic,
        bounds: BulkBounds::Proven,
    }))
}

/// The copy loop's buffers are index receivers there: folded into a bulk
/// statement they still read elements and park nothing.
#[test]
fn test_parked_locals_a_bulk_copy_base_is_not_parked() {
    let found = parked(vec![bulk_copy(BUFFER, ALIAS), returns(BUFFER)], false);
    assert!(!found.contains(BUFFER));
    assert!(!found.contains(ALIAS));
}

/// Control: the same buffer stored in a field after the copy is parked, so
/// the bulk statement is not what clears it.
#[test]
fn test_parked_locals_a_bulk_copy_destination_stored_afterwards_is_parked() {
    let found = parked(
        vec![
            bulk_copy(BUFFER, ALIAS),
            store_in_field(BUFFER),
            returns(BUFFER),
        ],
        false,
    );
    assert!(found.contains(BUFFER));
}

/// The accumulation shapes the scan is asked about, read off real
/// front-end output.
const LISTS: &str = "class Cell {
pub v : i64;
pub next : Cell | null;
Cell(v : i64, own next : Cell | null) {
    self.v = v;
    self.next = next;
}
}
fn build(n : i64) : Cell | null {
var head : Cell | null = null;
for (i of 0..n) {
    head = new Cell(i, own head);
}
return head;
}
fn handOff(n : i64) : Cell | null {
let head : Cell | null = new Cell(0, null);
let other : Cell | null = new Cell(n, own head);
return other;
}
class Tally {
pub v : i64;
pub next : Tally | null;
Tally(v : i64, next : Tally | null) {
    self.v = v;
    self.next = null;
}
}
fn rebuildIgnoring(n : i64) : Tally | null {
var head : Tally | null = null;
for (i of 0..n) {
    head = new Tally(i, head);
}
return head;
}
fn widened(v : i64) : Cell | null {
let l : Cell = new Cell(v, null);
return l;
}
fn main() : i32 { return 0; }
";

/// The ways two names of a returned value can be one object.
const TWINS: &str = "class Node {
pub v : i32;
Node(v : i32) { self.v = v; }
pub fn me(self) : Node { return self; }
}
enum Two { Both(Node, Node), Neither }
fn apart() : Two { let a = new Node(1); let b = new Node(2); return Two::Both(a, b); }
fn direct() : Two { let a = new Node(1); return Two::Both(a, a.me()); }
fn bothCalls() : Two { let a = new Node(1); return Two::Both(a.me(), a.me()); }
fn renamed() : Two { let a = new Node(1); let b = a.me(); return Two::Both(a, b); }
fn twiceRemoved() : Two { let a = new Node(1); let b = a.me().me(); return Two::Both(a, b); }
fn stored() : Two {
let a = new Node(1); var b = new Node(2); b = a.me(); return Two::Both(a, b);
}
fn alone() : Node { let a = new Node(1); let b = a.me(); return b; }
fn main() : i32 { return 0; }
";

/// A call that hands its argument back gives the object a second name, and
/// an enum holding both names would release it twice.
#[test]
fn test_parked_locals_an_object_a_returned_enum_holds_twice_through_a_call_is_parked() {
    for function in ["direct", "bothCalls", "renamed", "twiceRemoved", "stored"] {
        assert!(
            parks_in(TWINS, function, "a", Keeps::Nothing),
            "`{function}`"
        );
    }
}

/// Two objects under two names are two releases, and a second name returned
/// alone hands out one object once.
#[test]
fn test_parked_locals_distinct_objects_of_a_returned_enum_are_not_parked() {
    assert!(!parks_in(TWINS, "apart", "a", Keeps::Nothing));
    assert!(!parks_in(TWINS, "apart", "b", Keeps::Nothing));
    assert!(!parks_in(TWINS, "alone", "a", Keeps::Nothing));
}

const COMPARED: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
class Hold { pub n : Node | null; Hold() { self.n = null; } }
fn made(v : i32) : Node | null { return new Node(v); }
fn tested(k : i32) : Node | null { let n = made(k); if (n == null) { return null; } return n; }
fn unlike(k : i32) : Node | null { let n = made(k); let c = k > 0 && n != null; if (c) { return n; } return null; }
fn reversed(k : i32) : Node | null { let n = made(k); if (null == n) { return null; } return n; }
fn looped(k : i32) : Node | null { let n = made(k); var i = 0; while (n != null && i < k) { i = i + 1; } return n; }
fn chosen(k : i32) : Node | null { let n = made(k); let c = n == null ? 1 : 2; if (c > 1) { return n; } return null; }
fn matched(k : i32) : Node | null { let n = made(k); let c = match (n == null) { true => 0, _ => k, }; if (c > 1) { return n; } return null; }
fn negated(k : i32) : Node | null { let n = made(k); if (!(n == null || k < 0)) { return n; } return null; }
fn renamed(k : i32) : Node | null { let n = new Node(k); let w : Node | null = n; if (w == null) { return null; } return n; }
fn answered(k : i32) : bool { let n = made(k); return n == null; }
fn stored(k : i32, mut h : Hold) : i32 { let n = made(k); if (n == null) { return 0; } h.n = n; return 1; }
fn storedFirst(k : i32, mut h : Hold) : bool { let n = made(k); h.n = n; return h.n == null; }
fn called(k : i32) : Node | null { let n = made(k); if (same(n) == null) { return null; } return n; }
fn same(n : Node | null) : bool | null { return n == null; }
fn main() : i32 { return 0; }";

/// A comparison looks at the name and answers a `bool`: nothing holds the object
/// afterwards.
#[test]
fn test_parked_locals_a_compared_name_is_not_parked() {
    let looking = [
        "tested", "unlike", "reversed", "looped", "chosen", "matched", "negated", "renamed",
        "answered",
    ];
    for function in looking {
        assert!(
            !parks_in(COMPARED, function, "n", Keeps::Everything),
            "{function}"
        );
    }
}

/// Comparing the name, or what it was stored into, does not undo the store. No `return` of
/// either function can hand the name back, so the walk alone is asked.
#[test]
fn test_parked_locals_a_compared_name_stored_elsewhere_stays_parked() {
    for function in ["stored", "storedFirst"] {
        let is_stored = with_local(COMPARED, function, "n", |body, facts, local| {
            let arguments = ArgumentFacts {
                facts,
                retains: &|_, _| false,
            };
            let scan = Scan::of_body(body, arguments);
            scan.parked.contains(&Binding::Local(local))
        });
        assert!(is_stored, "{function}");
    }
}

/// A call inside the comparison still answers for the name it is given.
#[test]
fn test_parked_locals_a_name_a_compared_call_keeps_is_parked() {
    assert!(parks_in(COMPARED, "called", "n", Keeps::Everything));
    assert!(!parks_in(COMPARED, "called", "n", Keeps::Nothing));
}

/// What every callee of a fixture does with its arguments.
#[derive(Clone, Copy, PartialEq)]
enum Keeps {
    Everything,
    Nothing,
}

/// Whether `function` of `LISTS` parks its local `name`, every argument
/// read as kept.
fn parks(function: &str, name: &str) -> bool {
    parks_in(LISTS, function, name, Keeps::Everything)
}

/// Takes out the releases the pass wrote: the scan runs before any of them.
struct WithoutReleases;

impl HirVisitMut for WithoutReleases {
    fn visit_block(&mut self, block: &mut HirBlock) {
        block
            .stmts
            .retain(|stmt| !matches!(stmt.kind, HirStmtKind::DropOwnedObject { .. }));
        walk_hir_block_mut(self, block);
    }
}

/// Whether `function` of `source` parks its local `name`.
fn parks_in(source: &str, function: &str, name: &str, keeps: Keeps) -> bool {
    with_local(source, function, name, |body, facts, local| {
        ParkedLocals::of(body, facts, &|_, _| keeps == Keeps::Everything).contains(local)
    })
}

/// What `answer` says of the local `name` of `function`, before any release is written.
fn with_local(
    source: &str,
    function: &str,
    name: &str,
    answer: impl FnOnce(&HirBlock, &OwnershipFacts, LocalId) -> bool,
) -> bool {
    let mut program = crate::tests::analyze_code_uninlined(source);
    for f in &mut program.functions {
        WithoutReleases.visit_block(&mut f.body);
    }
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .unwrap_or_else(|| panic!("the fixture declares `{function}`"));
    let local = f
        .locals
        .iter()
        .find(|l| l.name == name)
        .unwrap_or_else(|| panic!("`{function}` declares `{name}`"))
        .id;
    answer(&f.body, &OwnershipFacts::build(&program), local)
}

/// `head = new Cell(i, head)` puts the old list in the new cell and the
/// cell back under `head`: nothing else holds either.
#[test]
fn test_parked_locals_a_name_rebuilt_around_itself_is_not_parked() {
    assert!(!parks("build", "head"));
}

/// A constructor that ignores the argument leaves the old value live beside
/// the new object, so the name is parked.
#[test]
fn test_parked_locals_a_name_rebuilt_by_a_constructor_that_ignores_it_is_parked() {
    assert!(parks("rebuildIgnoring", "head"));
}

/// Built into an object stored under another name, the list has a second
/// holder.
#[test]
fn test_parked_locals_a_name_built_into_another_name_is_parked() {
    assert!(parks("handOff", "head"));
}

/// `return l` into a `Cell | null` return is `l` under a nullable widening:
/// the cast keeps the object, so the name is handed back, not parked.
#[test]
fn test_parked_locals_a_name_returned_through_a_nullable_widening_is_not_parked() {
    assert!(!parks("widened", "l"));
}
