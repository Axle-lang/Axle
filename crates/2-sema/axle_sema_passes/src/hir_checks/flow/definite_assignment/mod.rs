//! **E0010** read of a possibly-uninitialized local.
//!
//! A local declared without an initialiser (`let x : T;`) and *read* on a path
//! that reaches the read without an assignment parses and lowers cleanly, then
//! trips a codegen `internal_err` on its `Direct` slot. This pass turns that ICE
//! into a `compile_fail` and the codegen message into an unreachable invariant.
//!
//! ## Soundness contract
//!
//! Refuses a read that **some** path reaches unassigned: the forward dataflow
//! carries the locals "definitely assigned so far" and keeps the **intersection**
//! at a join, so one unassigned path is enough. An arm leaving the join
//! (`return`, `throw`, a terminal `break` / `continue`) does not constrain it.
//! After a loop, a local is assigned when every way out assigned it — the
//! failing test when the test can fail, and every `break`. The approximations
//! the walk makes refuse some valid programs, and never accept an unassigned
//! read.
//!
//! Only locals declared without an initialiser **and** given their value by one
//! store are tracked: a scalar, a pointer, a `T[]`, a function, a task, an enum. A
//! struct, a tuple or a fixed array is storage a program may fill part by part. A local whose address is taken is
//! dropped: a flow-only read could misjudge an assignment through the escaped
//! pointer. Each tracked local is reported at most once.

mod collect;

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirLValue;
use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::dataflow::must_assigned::MustAssigned;

use super::assignment_flow::{AssignmentFacts, AssignmentFlow, Definition};
use crate::error::SemanticError;

/// Run the definite-assignment rule over one function body of `program`.
pub(super) fn check_function(
    f: &HirFunction,
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
) {
    let tracked = collect::collect_tracked(f, program);
    if tracked.is_empty() {
        return;
    }
    let names: HashMap<LocalId, String> = f.locals.iter().map(|l| (l.id, l.name.clone())).collect();
    let facts = UninitializedReads {
        tracked,
        assigned_anywhere: collect::collect_assigned_anywhere(f),
        reported: HashSet::new(),
        names,
        errors,
    };
    AssignmentFlow::new(facts).visit_scope(&f.body);
}

/// The E0010 half of the assignment walk: which reads reach a tracked local
/// that some path leaves unassigned.
struct UninitializedReads<'a> {
    tracked: HashSet<LocalId>,
    /// Every local assigned somewhere in the function — the baseline a
    /// deferred body is checked against (see [`collect::collect_assigned_anywhere`]).
    assigned_anywhere: HashSet<LocalId>,
    reported: HashSet<LocalId>,
    names: HashMap<LocalId, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl AssignmentFacts for UninitializedReads<'_> {
    type Key = LocalId;

    /// A bare local is defined by an initialiser or a store to it. A compound
    /// or inc-dec counts as well: the ICE this rule guards is the pure-read
    /// path only. A store through a field, an element or a pointer defines
    /// nothing tracked.
    fn definitions(&self, site: Definition<'_>) -> Vec<LocalId> {
        let local = match site {
            Definition::Declaration(local) => local,
            Definition::Store(HirLValue::Local(local))
            | Definition::Update(HirLValue::Local(local)) => *local,
            Definition::Store(_) | Definition::Update(_) | Definition::SuperCall => {
                return Vec::new()
            }
        };
        self.tracked
            .contains(&local)
            .then_some(local)
            .into_iter()
            .collect()
    }

    /// Flag a read of a tracked local not yet proven assigned, once per local.
    fn read_local(&mut self, local: LocalId, span: Span, assigned: &MustAssigned<LocalId>) {
        if !self.tracked.contains(&local) || assigned.is_assigned(&local) {
            return;
        }
        if self.reported.insert(local) {
            let name = self.names.get(&local).cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::use_of_uninitialized_local(&name, span));
        }
    }

    /// A deferred body is checked against everything assigned anywhere: a local
    /// assigned later is fine, one never assigned still fires.
    fn deferred_baseline(&self) -> Option<MustAssigned<LocalId>> {
        Some(MustAssigned::of(self.assigned_anywhere.iter().copied()))
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirFunction, HirLocal};
    use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    fn sp() -> Span {
        Span::dummy()
    }

    fn local(name: &str, id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: name.into(),
            ty: HirType::I32,
            span: sp(),
            ..Default::default()
        }
    }

    /// `let <name> : i32;` — declared, no initialiser.
    fn uninit_decl(name: &str, id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: name.into(),
                ty: HirType::I32,
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn read_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `<name> = <value>;` to a bare local.
    fn assign_local(id: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn ret(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(value)), sp())
    }

    fn fun(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        }
    }

    fn run(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&fun(stmts, locals), &HirProgram::default(), &mut errors);
        errors
    }

    /// `let x : i32; return x;` — read before any assignment fires
    /// E0010 (the ICE the rule replaces with a clean diagnostic).
    #[test]
    fn test_definite_assignment_read_before_init_reports_e0010() {
        let errs = run(
            vec![uninit_decl("x", 0), ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert_eq!(errs.len(), 1, "got {:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0010);
        assert!(
            errs[0].message.contains('x'),
            "message names the local: {:?}",
            errs[0]
        );
    }

    /// `let x : i32; x = 5; return x;` — assigned before the read,
    /// so the read is clean. (The valid counter-example.)
    #[test]
    fn test_definite_assignment_assign_then_read_is_silent() {
        let errs = run(
            vec![
                uninit_decl("x", 0),
                assign_local(0, int_lit(5)),
                ret(read_local(0)),
            ],
            vec![local("x", 0)],
        );
        assert!(
            errs.is_empty(),
            "assigned before read must pass, got {:?}",
            errs
        );
    }

    /// `let x : i32 = 0; return x;` — an initialiser makes the local
    /// untracked, so no diagnostic.
    #[test]
    fn test_definite_assignment_initialised_decl_is_silent() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int_lit(0)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let errs = run(vec![decl, ret(read_local(0))], vec![local("x", 0)]);
        assert!(
            errs.is_empty(),
            "initialised local must pass, got {:?}",
            errs
        );
    }

    /// `let x : i32; if c { x = 1; } else { x = 2; } return x;` —
    /// assigned on every branch, so the merged read is clean. The
    /// key conservatism test: both arms join to "assigned".
    #[test]
    fn test_definite_assignment_conditional_init_both_branches_is_silent() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_local(0, int_lit(1))], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(
                    vec![assign_local(0, int_lit(2))],
                    sp(),
                ))),
            }),
            sp(),
        );
        let errs = run(
            vec![uninit_decl("x", 0), if_stmt, ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert!(
            errs.is_empty(),
            "init on both branches must pass, got {:?}",
            errs
        );
    }

    /// `let x : i32; if c { x = 1; } return x;` — only the `then`
    /// arm assigns; the fall-through path leaves `x` unassigned, so
    /// the merged read fires E0010.
    #[test]
    fn test_definite_assignment_conditional_init_one_branch_reports_e0010() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_local(0, int_lit(1))], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let errs = run(
            vec![uninit_decl("x", 0), if_stmt, ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert_eq!(errs.len(), 1, "got {:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0010);
    }

    /// `let x : i32; if c { x = 1; } else { return 0; } return x;` —
    /// the `else` arm diverges (returns), so it drops out of the
    /// join; the only surviving path assigned `x`. Clean.
    #[test]
    fn test_definite_assignment_diverging_branch_drops_from_join() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_local(0, int_lit(1))], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(vec![ret(int_lit(0))], sp()))),
            }),
            sp(),
        );
        let errs = run(
            vec![uninit_decl("x", 0), if_stmt, ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert!(
            errs.is_empty(),
            "diverging else must drop from the join, got {:?}",
            errs
        );
    }

    /// A read is reported once per local even when the local is read
    /// twice unassigned — no cascade.
    #[test]
    fn test_definite_assignment_reports_each_local_once() {
        let errs = run(
            vec![
                uninit_decl("x", 0),
                HirStmt::new(HirStmtKind::Expression(read_local(0)), sp()),
                ret(read_local(0)),
            ],
            vec![local("x", 0)],
        );
        assert_eq!(errs.len(), 1, "one diag per local, got {:?}", errs);
    }

    // ── end-to-end through the real front-end (source → E0010) ───────────
    //
    // The hand-built-HIR tests above prove the dataflow's join logic in
    // isolation; these go through the real lexer/parser/sema pipeline so a
    // surface-syntax construct (`&&`, `??`, `try/catch`, `match`, `defer`)
    // is proven to lower into the HIR shape the dataflow actually expects:
    // a hand-built HIR only proves agreement with one's own model of sema,
    // not with sema.

    fn codes_of(errs: &[SemanticError]) -> Vec<ErrorCode> {
        errs.iter().map(|e| e.code).collect()
    }

    /// `c && (x = 1)` — the RHS of a short-circuit `&&` runs only when the
    /// LHS is true, so a read past the expression sees `x` unassigned on
    /// the LHS-false path. Must fire E0010, not be masked by a
    /// straight-line walk of the RHS.
    #[test]
    fn test_definite_assignment_shortcircuit_and_rhs_only_assign_reports_e0010() {
        let src = "\
fn choose(c : bool) : i32 {\n\
    var x : i32;\n\
    let ok : bool = c && ((x = 1) > 0);\n\
    if (ok) { return 1; }\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `c ?? (x = 1)` — the RHS of `??` runs only when the LHS is `null`,
    /// exactly like the `&&`/`||` RHS: a read past it is not definitely
    /// assigned.
    #[test]
    fn test_definite_assignment_nullcoalesce_rhs_only_assign_reports_e0010() {
        let src = "\
fn choose(c : i32 | null) : i32 {\n\
    var x : i32;\n\
    let ok : i32 = c ?? (x = 1);\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `try { x = 1; } catch { }` — a throw can occur at any point inside
    /// the try body, so the assignment is only guaranteed on the
    /// normal-completion path; the catch handler runs from the pre-try
    /// state. The join must not let the try-only assignment survive.
    #[test]
    fn test_definite_assignment_try_only_assign_reports_e0010() {
        let src = "\
exception Boom extends IOException {}\n\
fn attempt() : i32 {\n\
    var x : i32;\n\
    try {\n\
        x = 1;\n\
    } catch e : Boom {\n\
    }\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `try { x = 1; } catch { x = 2; }` — every path through the
    /// try/catch assigns `x`, so the join keeps it: no diagnostic. Pairs
    /// with the try-only-assign case above as the valid counter-example.
    #[test]
    fn test_definite_assignment_try_and_catch_both_assign_is_silent() {
        let src = "\
exception Boom extends IOException {}\n\
fn attempt() : i32 {\n\
    var x : i32;\n\
    try {\n\
        x = 1;\n\
    } catch e : Boom {\n\
        x = 2;\n\
    }\n\
    return x;\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "assigned on every try/catch path must pass, got {:?}",
            hir.err()
        );
    }

    /// `match n { v if v > 0 => (x = 1), _ => (x = 2) }` — every arm assigns
    /// `x` and the match is exhaustive (lowering refuses one that is not), so
    /// no path skips the arms and the post-match read is definitely assigned.
    #[test]
    fn test_definite_assignment_exhaustive_match_every_arm_assigns_is_silent() {
        let src = "\
fn choose(n : i32) : i32 {\n\
    var x : i32;\n\
    let dummy : i32 = match n {\n\
        v if v > 0 => (x = 1),\n\
        _ => (x = 2),\n\
    };\n\
    return x;\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "an exhaustive match whose every arm assigns must pass, got {:?}",
            hir.err()
        );
    }

    /// The same shape with one arm that leaves `x` unassigned still reports.
    #[test]
    fn test_definite_assignment_exhaustive_match_one_arm_skips_reports_e0010() {
        let src = "\
fn choose(n : i32) : i32 {\n\
    var x : i32;\n\
    let dummy : i32 = match n {\n\
        v if v > 0 => (x = 1),\n\
        _ => 0,\n\
    };\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// A match that does not cover its scrutinee never reaches the flow walk:
    /// lowering refuses it first, whatever the listed arms assign.
    #[test]
    fn test_definite_assignment_non_exhaustive_match_is_refused_before_flow() {
        let src = "\
fn choose(n : i32) : i32 {\n\
    var x : i32;\n\
    let dummy : i32 = match n {\n\
        1 => (x = 1),\n\
    };\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the match");
        let codes = codes_of(&errs);
        assert!(
            codes.contains(&ErrorCode::E0001)
                && format!("{errs:?}").contains("does not cover every value"),
            "the refusal comes from exhaustiveness, got {errs:?}"
        );
        assert!(
            !codes.contains(&ErrorCode::E0010),
            "the flow check never sees the refused match, got {errs:?}"
        );
    }

    /// `defer sink = x;` reads `x` before the scope's own `x = 5;`
    /// textually runs — but a `defer` body executes at scope exit, so it
    /// observes the whole-function `assigned_anywhere` baseline, not the
    /// in-order state at its own position. Must NOT fire E0010.
    #[test]
    fn test_definite_assignment_defer_read_of_later_assigned_is_silent() {
        let src = "\
fn f() : i32 {\n\
    var x : i32;\n\
    var sink : i32 = 0;\n\
    defer sink = x;\n\
    x = 5;\n\
    return sink;\n\
}\n\
";
        let hir = analyze_code(src);
        assert!(
            hir.is_ok(),
            "a defer read of a locally-later-assigned local must pass, got {:?}",
            hir.err()
        );
    }

    /// `defer sink = x;` where `x` is never assigned anywhere in the
    /// function — the `assigned_anywhere` baseline is empty for `x`, so
    /// the defer read is a genuine E0010. The true-positive twin of the
    /// previous test.
    #[test]
    fn test_definite_assignment_defer_read_of_never_assigned_reports_e0010() {
        let src = "\
fn f() : i32 {\n\
    var x : i32;\n\
    var sink : i32 = 0;\n\
    defer sink = x;\n\
    return sink;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `while (c) { x = 1; }` — the body may run zero times, so its
    /// assignment never survives to the post-loop state even though the
    /// loop, textually, always contains the assignment.
    #[test]
    fn test_definite_assignment_while_body_assign_does_not_survive_loop() {
        let src = "\
fn f(c : bool) : i32 {\n\
    var x : i32;\n\
    while (c) {\n\
        x = 1;\n\
    }\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }
}

/// Source-level init-before-use, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    /// Only the `then` branch assigns, so the fall-through reaches the read with
    /// `x` still unset.
    const ASSIGNED_IN_ONE_BRANCH: &str = r#"
fn pick(flag : bool) : i32 {
    var x : i32;
    if (flag) {
        x = 7;
    }
    return x;
}
fn main() : i32 {
    return pick(true);
}
"#;

    const ASSIGNED_IN_BOTH_BRANCHES: &str = r#"
fn pick(flag : bool) : i32 {
    var x : i32;
    if (flag) {
        x = 7;
    } else {
        x = 9;
    }
    return x;
}
fn main() : i32 {
    return pick(true);
}
"#;

    const READ_WITH_NO_ASSIGNMENT: &str = r#"
fn read_first() : i32 {
    var x : i32;
    return x;
}
fn main() : i32 {
    return read_first();
}
"#;

    const ASSIGNED_BEFORE_THE_READ: &str = r#"
fn assign_then_read() : i32 {
    var x : i32;
    x = 4;
    return x;
}
fn main() : i32 {
    return assign_then_read();
}
"#;

    /// The assignment is in the `try` only; a throw before it enters the handler
    /// with `x` unset.
    const ASSIGNED_ONLY_IN_THE_TRY: &str = r#"
exception Boom {}

fn attempt() : i32 {
    var x : i32;
    try {
        x = 1;
    } catch e : Boom {
    }
    return x;
}
fn main() : i32 {
    return attempt();
}
"#;

    /// The `else` leaves the function, so only the `then` path reaches the read
    /// and it has assigned `x`.
    const ASSIGNED_OR_RETURNED: &str = r#"
fn pick(c : bool) : i32 {
    var x : i32;
    if (c) {
        x = 1;
    } else {
        return 0;
    }
    return x;
}
fn main() : i32 {
    return pick(true);
}
"#;

    #[test]
    fn test_definite_assignment_assigned_in_one_branch_then_read_is_e0010() {
        assert_eq!(refusals(ASSIGNED_IN_ONE_BRANCH), vec![ErrorCode::E0010]);
    }

    #[test]
    fn test_definite_assignment_assigned_in_both_branches_then_read_is_accepted() {
        assert!(
            accepts(ASSIGNED_IN_BOTH_BRANCHES),
            "{:?}",
            refusals(ASSIGNED_IN_BOTH_BRANCHES)
        );
    }

    #[test]
    fn test_definite_assignment_read_with_no_assignment_is_e0010() {
        assert_eq!(refusals(READ_WITH_NO_ASSIGNMENT), vec![ErrorCode::E0010]);
    }

    #[test]
    fn test_definite_assignment_assigned_before_the_read_is_accepted() {
        assert!(
            accepts(ASSIGNED_BEFORE_THE_READ),
            "{:?}",
            refusals(ASSIGNED_BEFORE_THE_READ)
        );
    }

    #[test]
    fn test_definite_assignment_assigned_only_in_try_then_read_is_e0010() {
        assert_eq!(refusals(ASSIGNED_ONLY_IN_THE_TRY), vec![ErrorCode::E0010]);
    }

    #[test]
    fn test_definite_assignment_other_branch_returns_then_read_is_accepted() {
        assert!(
            accepts(ASSIGNED_OR_RETURNED),
            "{:?}",
            refusals(ASSIGNED_OR_RETURNED)
        );
    }

    const HELD: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
fn made(n : i32) : Node { var k = 0; while (k < n) { k++; } return new Node(k); }
fn shared(n : i32) : Shared<Node> !Exception {
    if (n > 9) { throw Exception(\"no\"); }
    return share new Node(n);
}
enum Shape { Square(i32), Dot }
fn side(s : Shape) : i32 { return match s { Shape::Square(n) => n, Shape::Dot => 0, }; }
fn one() : i32 { return 1; }
";

    fn job(body: &str) -> String {
        format!("{HELD}fn job(c : bool, held : Shared<Node>) : i32 {{ {body} }}")
    }

    /// The null a release starts such a name at is the compiler's, and assigns nothing.
    #[test]
    fn test_definite_assignment_an_owned_name_filled_in_one_branch_is_refused() {
        let bodies = [
            "var n : Node; if (c) { n = made(1); } return n.v;",
            "var n : Shared<Node>; if (c) { n = share new Node(1); } return n.v;",
            "var n : i32[]; if (c) { n = new i32[2]; } return n[0];",
            "var n : () => i32; if (c) { n = one; } return n();",
            "var n : Shape; if (c) { n = Shape::Dot; } return side(n);",
        ];
        for body in bodies {
            assert_eq!(refusals(&job(body)), vec![ErrorCode::E0010], "{body}");
        }
    }

    /// A struct, a tuple and a fixed array are storage from their declaration on, which a
    /// program fills part by part.
    #[test]
    fn test_definite_assignment_storage_filled_part_by_part_is_accepted() {
        let bodies = [
            "var n : i32[2]; n[0] = 1; return n[0];",
            "var n : Pair; n.a = 1; return n.a;",
        ];
        for body in bodies {
            let source = format!("struct Pair {{ a : i32; b : i32; }} {}", job(body));
            assert!(accepts(&source), "{body}");
        }
    }

    /// The count a store gives back reads the old handle, and is no read of the program.
    #[test]
    fn test_definite_assignment_a_shared_name_filled_on_every_path_is_accepted() {
        let bodies = [
            "var n : Shared<Node>; if (c) { n = held; } else { n = share new Node(1); } return n.v;",
            "var n : Shared<Node>; if (c) { return 0; } n = held; return n.v;",
            "let n = shared(1) catch _ { share new Node(2); }; return n.v;",
        ];
        for body in bodies {
            assert!(accepts(&job(body)), "{body}");
        }
    }
}
