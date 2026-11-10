//! Flow-sensitive ownership tracker — the branch- and loop-aware half of the
//! ownership checks.
//!
//! A flat counter cannot see a move taken on one CFG path and not another; this
//! walk follows every binding **and its fields** along the arms of a branch,
//! `meet`s the per-arm states at the join, iterates a loop's **cycle** — its
//! test, body and latch together — to a bounded fixpoint so a consume in
//! iteration N surfaces on the next turn's test as well as in the body, and
//! enters a handler from the join of the states at its `try`'s raising sites.
//! Charging a transfer to the *field* rather than the root is what keeps the
//! object readable and its other fields usable; a field still charged when its
//! object's binding leaves scope, or at a `return` or the end of the body,
//! means two owners will release it.
//!
//! ## The lattice
//!
//! Each binding (local or parameter) sits in one of five states: `LiveOwned` /
//! `LiveBorrow` (a readable binding), `Consumed` (an `own<T>` passed / moved),
//! `Dropped` (an explicit `drop x`), `MaybeDropped` (a drop on some paths only,
//! reported where the binding leaves scope) and `MaybeConsumed` — the meet of two
//! branches that disagree, which is what makes the walk branch-aware.
//!
//! ## Diagnostics emitted
//!
//! - **E0501** — `own<T>` consumed multiple times along a path, or any read of
//!   an enum local a `match` binder moved a payload out of (its union slot is
//!   cleared, so a later binding or pass by value would carry null). Refines
//!   the counter-based [`super::consume`] with branch awareness.
//! - **E0502** — a field's value handed to a new owner while the object it was
//!   read out of still releases that field at teardown. A `match` payload
//!   binder is such a field: it projects the scrutinee's union storage, so
//!   handing it to an owner while the enum's `DropEnumPayload` still runs is
//!   the same double release. A binder that
//!   `hir_passes::payload_binder_move` took over is exempt — sema cleared the
//!   union slot and the binder owns the payload.
//! - **E0504** — `own<T>` argument from a `LiveBorrow` binding.
//! - **E0505** — conditional consume: one branch consumed, another did not, and
//!   a later read merges into `MaybeConsumed`.
//! - **E0506** — use after `drop x`, or a `drop x` that does not cover every
//!   path that leaves `x`.
//!
//! E0280 is an alias of E0501. E0507 (free in an unreachable branch)
//! needs full reachability analysis, which this walk does not perform. The
//! refcount nodes (`RefcountInc` / `RefcountDec`) are inserted after this walk
//! runs, so it neither counts nor checks them.
//!
//! Entry: the HIR is built and ownership-annotated. Exit: the codes above have
//! surfaced for every user function. Submodules: [`state`] (`BindingKey`,
//! `BindingState`, the lattice + `meet`, `seed_params`), [`tracker`] (the
//! `Tracker` struct of deps + accumulators), [`walk`] (the recursive walker),
//! [`diagnostics`] (reads, lvalue writes and the field-place keys),
//! [`transfers`] (what a call, an allocation or a store charges the place its
//! value came from, and the partial move a binder performs), [`binders`] (the
//! `match` binders the scrutinee still releases, which no transfer may hand to
//! a second owner).

mod binders;
mod diagnostics;
mod element_views;
mod explicit_drops;
mod field_aliases;
mod field_chain;
mod state;
mod tracker;
mod transfers;
mod walk;

use std::collections::{HashMap, HashSet};

use axle_hir::{HirFunction, HirProgram};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use crate::error::SemanticError;

/// Run the flow-sensitive ownership tracker on a single function.
///
/// `program` is read for the type table, so a field a transfer charged can be
/// named as the source wrote it.
pub(super) fn check_function(
    facts: &OwnershipFacts,
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // Build (id → name) maps for nicer diagnostics.
    let local_names: HashMap<u32, String> =
        f.locals.iter().map(|l| (l.id.0, l.name.clone())).collect();
    let param_names: HashMap<u32, String> =
        f.params.iter().map(|p| (p.id.0, p.name.clone())).collect();

    let mut state = state::State::default();
    state::seed_params(&f.params, &mut state);
    let from = errors.len();

    let mut tracker = tracker::Tracker {
        facts,
        program,
        local_names: &local_names,
        param_names: &param_names,
        params: &f.params,
        errors,
        deferred_frames: Vec::new(),
        raise_scopes: Vec::new(),
        reported_charges: Vec::new(),
        scrutinee_owned_binders: binders::ScrutineeOwnedBinders::collect(
            program, &f.body, &f.locals,
        ),
        field_aliases: field_aliases::FieldAliases::collect(&f.body),
        explicit_drops: explicit_drops::ExplicitDrops::collect(&f.body),
        element_views: element_views::ElementViews::collect(&f.body),
        reported_partial_drops: HashSet::new(),
    };

    walk::walk_block(&mut tracker, &f.body, &mut state);

    tracker.leave_function(&mut state);
    // One place read twice at one span (a hand-built or lowered body can repeat
    // one) is one misuse: the loop fixpoint already dedupes its rounds, and the
    // walk itself can meet the same dead binding twice at a shared span.
    state::dedupe_errors_from(errors, from);
}

/// [`check_function`] with the facts derived from `program`, which is what
/// every test needs: a hand-built callee is only reachable through the tables
/// built from the program that holds it.
#[cfg(test)]
pub(super) fn run(program: &HirProgram, f: &HirFunction) -> Vec<SemanticError> {
    let mut errors = Vec::new();
    check_function(&OwnershipFacts::build(program), program, f, &mut errors);
    errors
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirCatchClause, HirElse, HirExpr,
        HirExprKind, HirLocal, HirMatch, HirMatchArm, HirNodeId, HirParameter, HirPattern,
        HirProgram, HirStmt, HirStmtKind, HirThrowStmt, HirTryCatchStmt, HirType, HirVariableDecl,
        LocalId, ParamId, SlotClass, TypeId,
    };

    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::fn_with_locals as fn_with;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn one_local(id: u32) -> Vec<HirLocal> {
        vec![HirLocal {
            id: LocalId::new(id),
            name: "x".into(),
            ty: HirType::I32,
            span: sp(),
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            load_nonnull: false,
            ..Default::default()
        }]
    }

    #[test]
    fn use_after_free_emits_e0506() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0506);
    }

    /// `walk_loop_fixpoint` runs the cycle up to 8 times. Without
    /// dedup, every iteration re-emits the same `(code, span)`
    /// diagnostic — the user sees 8 copies of one E0506. After
    /// `dedupe_errors_from`, exactly one diagnostic must reach the
    /// caller.
    #[test]
    fn loop_fixpoint_emits_each_diagnostic_once() {
        use axle_hir::HirWhileStmt;
        // while (cond) { drop x; read(x); }
        // The lattice converges in 2 iterations: iter 1 sets x=Dropped,
        // iter 2 reads x → E0506. Without dedup, iter 3..8 keep firing.
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
                HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            ],
            sp(),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond,
                body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        let e0506_count = errors.iter().filter(|e| e.code == ErrorCode::E0506).count();
        assert_eq!(
            e0506_count, 1,
            "fixpoint must emit each (code, span) once; got {} copies of E0506: {:?}",
            e0506_count, errors,
        );
    }

    #[test]
    fn read_then_free_is_clean() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// Loop-rebind tracking. A local declared *outside* the loop,
    /// consumed in iteration N via `free`, then **rebound** at the
    /// start of iteration N+1, must NOT be flagged as use-after-free
    /// across the iteration boundary — the rebind restores
    /// `LiveOwned` before the read.
    ///
    /// Shape (flattened HIR):
    /// ```text
    /// while true {
    ///     x = local#0;     // re-bind (Assign restores LiveOwned)
    ///     read(x);
    ///     drop x;
    /// }
    /// ```
    /// The fixpoint widening must let the assign-then-free cycle
    /// converge without leaking `Dropped` across iterations.
    #[test]
    fn loop_rebind_does_not_flag_use_after_free() {
        use axle_hir::{HirAssignExpr, HirLValue, HirWhileStmt};
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(1),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(assign), sp()),
                HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
                HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            ],
            sp(),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond,
                body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        let e0506 = errors.iter().filter(|e| e.code == ErrorCode::E0506).count();
        assert_eq!(
            e0506, 0,
            "rebind at top of loop body must clear the `Dropped` state \
             before the read; got {} E0506: {:?}",
            e0506, errors,
        );
    }

    /// `throw <literal>;` — a raise that leaves the lattice untouched.
    fn throw_stmt() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::IntLiteral(0),
                ),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        )
    }

    /// `let x : i32;` — the declaration that puts local 0 in the lattice.
    ///
    /// Only a `VariableDecl` seeds a body-local; `seed_params` seeds parameters
    /// and the `locals` table alone carries no state, so a fixture that only
    /// lists the local leaves every key absent — and an absent key is a
    /// pre-flow value, readable everywhere, which would make a test pass without
    /// the walk ever looking at it.
    fn declare_x() -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: None,
                mutability: Mutability::Immutable,
            }),
            sp(),
        )
    }

    /// `consume(x);` — hands local 0 to the test program's `own` callee, which
    /// leaves it `Consumed`.
    fn consume_stmt() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(call_own_callee(local_expr(0))),
            sp(),
        )
    }

    /// A `catch e : E { body }` clause.
    fn catch_clause(body: HirBlock) -> HirCatchClause {
        HirCatchClause {
            exception_types: Vec::new(),
            variable: LocalId::new(90),
            variable_name: "e".into(),
            body,
            span: sp(),
            frame_field: None,
            binding_owned: false,
        }
    }

    /// `try { try_block } catch …`.
    fn try_stmt(try_block: HirBlock, catches: Vec<HirCatchClause>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block,
                catches,
                finally_block: None,
                rethrow: Default::default(),
            }),
            sp(),
        )
    }

    /// A block whose one statement reads local `id`.
    fn read_local_block(id: u32) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(local_expr(id)), sp())],
            sp(),
        )
    }

    /// A `bool` literal standing where a condition is evaluated.
    fn cond_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    /// A handler's entry is the join of the states at its `try`'s raising
    /// sites, not the state the block was entered with. `consume(x)` runs
    /// before the raise, so the handler reads a binding the block already
    /// handed on.
    #[test]
    fn test_walk_catch_entered_after_a_consume_reads_it_as_spent() {
        let try_block = HirBlock::new(vec![consume_stmt(), throw_stmt()], sp());
        let stmts = vec![
            declare_x(),
            try_stmt(try_block, vec![catch_clause(read_local_block(0))]),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&program_with_own_callee(), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0501);
    }

    /// Control: a `try` that never touched the binding leaves every raising
    /// site with it live, so the handler may read it — the join of one state
    /// is that state, and no widening happens where no site disagrees.
    #[test]
    fn test_walk_catch_of_an_untouched_binding_is_clean() {
        let try_block = HirBlock::new(vec![throw_stmt()], sp());
        let stmts = vec![
            declare_x(),
            try_stmt(try_block, vec![catch_clause(read_local_block(0))]),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// Two raising sites that disagree about a binding join into
    /// `MaybeConsumed`: one arm consumes it before its `throw`, the other
    /// throws with it live. A handler entered from either reads a binding that
    /// may already be gone.
    #[test]
    fn test_walk_catch_entry_joins_two_raising_sites() {
        use axle_hir::HirIfStmt;
        let consume_and_throw = HirBlock::new(vec![consume_stmt(), throw_stmt()], sp());
        let throw_only = HirBlock::new(vec![throw_stmt()], sp());
        let if_stmt = HirIfStmt {
            condition: cond_expr(),
            then_block: consume_and_throw,
            else_arm: Some(HirElse::Block(throw_only)),
        };
        let try_block = HirBlock::new(vec![HirStmt::new(HirStmtKind::If(if_stmt), sp())], sp());
        let stmts = vec![
            declare_x(),
            try_stmt(try_block, vec![catch_clause(read_local_block(0))]),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&program_with_own_callee(), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0505);
    }

    /// The loop header is a node of the cycle: the test is re-walked on what
    /// the body left, so a test that consumes its binding reads a spent one on
    /// the second turn. A test evaluated once, before the cycle, reads only the
    /// first turn's state and cannot see it.
    #[test]
    fn test_walk_while_condition_consuming_across_turns_is_refused() {
        use axle_hir::HirWhileStmt;
        let stmts = vec![
            declare_x(),
            HirStmt::new(
                HirStmtKind::While(HirWhileStmt {
                    condition: call_own_callee(local_expr(0)),
                    body: HirBlock::new(vec![], sp()),
                    bounds_prechecks: Vec::new(),
                    meta: Default::default(),
                }),
                sp(),
            ),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&program_with_own_callee(), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(
            errors[0].code,
            ErrorCode::E0505,
            "the header joins the first turn's live read with the later turns' spent one"
        );
    }

    /// A `for`'s update runs at the latch, after the body, so a consume it
    /// performs is read again by the next turn's test.
    #[test]
    fn test_walk_for_update_consuming_is_read_by_the_next_test() {
        use axle_hir::HirForLoopStmt;
        let stmts = vec![
            declare_x(),
            HirStmt::new(
                HirStmtKind::ForLoop(HirForLoopStmt {
                    init: None,
                    condition: Some(local_expr(0)),
                    update: Some(call_own_callee(local_expr(0))),
                    body: HirBlock::new(vec![], sp()),
                    bounds_prechecks: Vec::new(),
                    meta: Default::default(),
                }),
                sp(),
            ),
        ];
        let f = fn_with(stmts, one_local(0));
        let errors = run(&program_with_own_callee(), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0505);
    }

    fn param_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    /// Caller-side parameter `x` with the given ownership annotation —
    /// `seed_params` turns it into the entry lattice state
    /// (`Owned` → `LiveOwned`, `Borrowed`/`Mutable` → `LiveBorrow`).
    fn caller_param(ownership: OwnershipKind) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            ownership,
            span: sp(),
            ..Default::default()
        }
    }

    /// Program holding one callee `consume(own p: i32)` at
    /// `FunctionId(0)` — the `own` parameter is what drives the
    /// `apply_call_consume` transitions on the caller's bindings.
    fn program_with_own_callee() -> HirProgram {
        let mut callee = fn_with(vec![], vec![]);
        callee.params = vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::Owned,
            span: sp(),
            ..Default::default()
        }];
        let mut program = HirProgram::new();
        program.push_function(callee);
        program
    }

    /// `consume(arg)` — a call whose single argument feeds the `own`
    /// parameter of [`program_with_own_callee`]'s callee.
    fn call_own_callee(arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// Program holding one callee `consume(p)` whose single parameter is a
    /// `string` with the given ownership convention — the shape a payload
    /// binder handed to a callee is judged against.
    fn program_with_string_callee(ownership: OwnershipKind) -> HirProgram {
        let mut callee = fn_with(vec![], vec![]);
        callee.params = vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::String,
            ownership,
            span: sp(),
            ..Default::default()
        }];
        let mut program = HirProgram::new();
        program.push_function(callee);
        program
    }

    /// A local read at an explicit type — a payload binder carries its field's
    /// type, which is what decides whether losing it twice frees anything.
    fn typed_local(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// The call `consume(<arg>)` into `program_with_string_callee`'s callee.
    fn call_string_callee(arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// The local table of a match scene: the enum local `s` and the payload
    /// binder `g` declared at the variant field's type.
    fn match_scene_locals(binder_ty: HirType) -> (Vec<HirLocal>, LocalId, LocalId) {
        let enum_ty = TypeId::new(0);
        let scrutinee = LocalId::new(0);
        let binder = LocalId::new(1);
        let locals = vec![
            HirLocal {
                id: scrutinee,
                name: "s".into(),
                ty: HirType::User(enum_ty),
                span: sp(),
                slot_class: SlotClass::default(),
                ..Default::default()
            },
            HirLocal {
                id: binder,
                name: "g".into(),
                ty: binder_ty,
                span: sp(),
                slot_class: SlotClass::default(),
                ..Default::default()
            },
        ];
        (locals, scrutinee, binder)
    }

    /// `match s { Slot::Full(g) => <arm_body>, Slot::Empty => 0 }` as an
    /// expression, over the scene `match_scene_locals` built.
    fn match_over_payload_binder(
        scrutinee: LocalId,
        binder: LocalId,
        arm_body: HirExpr,
    ) -> HirExpr {
        let enum_ty = TypeId::new(0);
        let arms = vec![
            HirMatchArm {
                pattern: HirPattern::EnumVariant {
                    enum_ty,
                    variant_index: 0,
                    discriminant: 0,
                    bindings: vec![(0, binder)],
                },
                guard: None,
                body: arm_body,
                span: sp(),
            },
            HirMatchArm {
                pattern: HirPattern::EnumVariant {
                    enum_ty,
                    variant_index: 1,
                    discriminant: 1,
                    bindings: Vec::new(),
                },
                guard: None,
                body: local_expr(0),
                span: sp(),
            },
        ];
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(typed_local(scrutinee.0, HirType::User(enum_ty))),
                arms,
            }),
        )
    }

    /// The double free this rule exists for: the binder copies the enum's
    /// payload pointer, and handing it to an `own` parameter makes the callee
    /// release what the enum's scope-exit `DropEnumPayload` releases too.
    /// Without the binder state this transfer is invisible (the lattice reads
    /// `None`) and the program compiles to a double free.
    #[test]
    fn test_match_payload_binder_handed_to_own_is_e0502() {
        let (locals, scrutinee, binder) = match_scene_locals(HirType::String);
        let arm_body = call_string_callee(typed_local(binder.0, HirType::String));
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(match_over_payload_binder(scrutinee, binder, arm_body)),
            sp(),
        )];
        let f = fn_with(stmts, locals);
        let errors = run(&program_with_string_callee(OwnershipKind::Owned), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0502);
    }

    /// The supported twin: a callee that only borrows the binder reads the
    /// payload while the enum keeps it, so the one release is the enum's.
    #[test]
    fn test_match_payload_binder_read_by_a_borrowed_callee_is_clean() {
        let (locals, scrutinee, binder) = match_scene_locals(HirType::String);
        let arm_body = call_string_callee(typed_local(binder.0, HirType::String));
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(match_over_payload_binder(scrutinee, binder, arm_body)),
            sp(),
        )];
        let f = fn_with(stmts, locals);
        let errors = run(&program_with_string_callee(OwnershipKind::Borrowed), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// A second `match` over a scrutinee whose payload a stamped binder moved
    /// out binds the cleared union slot and hands null to a destructor. The
    /// first match reads the scrutinee before the move, so exactly the second
    /// is refused.
    #[test]
    fn test_second_match_over_a_moved_scrutinee_is_e0501() {
        let (mut locals, scrutinee, binder) = match_scene_locals(HirType::String);
        locals[0].payload_moved_out = true;
        locals[1].binder_owns_payload = true;
        // A second match binds its own fresh local, as sema mints one per arm.
        let second_binder = LocalId::new(2);
        locals.push(HirLocal {
            id: second_binder,
            name: "g2".into(),
            ty: HirType::String,
            span: sp(),
            binder_owns_payload: true,
            ..Default::default()
        });
        let first = match_over_payload_binder(
            scrutinee,
            binder,
            call_string_callee(typed_local(binder.0, HirType::String)),
        );
        let second = match_over_payload_binder(
            scrutinee,
            second_binder,
            call_string_callee(typed_local(second_binder.0, HirType::String)),
        );
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(first), sp()),
            HirStmt::new(HirStmtKind::Expression(second), sp()),
        ];
        let f = fn_with(stmts, locals);
        let errors = run(&program_with_string_callee(OwnershipKind::Owned), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0501);
    }

    /// A scalar payload owns nothing: transferring it copies the integer, so
    /// the enum's teardown and the callee cannot both release anything.
    #[test]
    fn test_match_scalar_payload_binder_handed_to_own_is_clean() {
        let (locals, scrutinee, binder) = match_scene_locals(HirType::I32);
        let arm_body = call_string_callee(typed_local(binder.0, HirType::I32));
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(match_over_payload_binder(scrutinee, binder, arm_body)),
            sp(),
        )];
        let f = fn_with(stmts, locals);
        let errors = run(&program_with_string_callee(OwnershipKind::Owned), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// `if true { consume(x); }` — consumes `x` on the then-path only;
    /// the missing else keeps the fall-through path live, so the join
    /// meets `Consumed × LiveOwned` into `MaybeConsumed`.
    fn conditional_consume_stmt() -> HirStmt {
        use axle_hir::stmt::HirIfStmt;
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Expression(call_own_callee(param_expr(0))),
                        sp(),
                    )],
                    sp(),
                ),
                else_arm: None,
            }),
            sp(),
        )
    }

    /// E0504 — the caller only borrows `x` (`LiveBorrow` entry state),
    /// so it cannot hand ownership to the callee's `own` parameter.
    #[test]
    fn test_flow_own_arg_from_borrowed_param_emits_e0504() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_own_callee(param_expr(0))),
            sp(),
        )];
        let mut f = fn_with(stmts, vec![]);
        f.params = vec![caller_param(OwnershipKind::Borrowed)];
        let errors = run(&program_with_own_callee(), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0504);
    }

    /// Boundary of E0504 — the identical call is legal when the caller
    /// itself owns the binding (`own x` parameter): the transfer is a
    /// silent `LiveOwned → Consumed` transition, no diagnostic.
    #[test]
    fn test_flow_own_arg_from_owned_param_is_clean() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_own_callee(param_expr(0))),
            sp(),
        )];
        let mut f = fn_with(stmts, vec![]);
        f.params = vec![caller_param(OwnershipKind::Owned)];
        let errors = run(&program_with_own_callee(), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// E0505 — `if c { consume(x); } read(x);`: one branch consumed,
    /// the fall-through didn't, and the later read observes the
    /// `MaybeConsumed` join.
    #[test]
    fn test_flow_read_after_conditional_consume_emits_e0505() {
        let read = HirStmt::new(HirStmtKind::Expression(param_expr(0)), sp());
        let mut f = fn_with(vec![conditional_consume_stmt(), read], vec![]);
        f.params = vec![caller_param(OwnershipKind::Owned)];
        let errors = run(&program_with_own_callee(), &f);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, ErrorCode::E0505);
    }

    /// Boundary of E0505 — the conditional consume itself is legal:
    /// `MaybeConsumed` only becomes a diagnostic on a later read, so
    /// the same `if` with no subsequent use of `x` stays clean.
    #[test]
    fn test_flow_conditional_consume_without_read_is_clean() {
        let mut f = fn_with(vec![conditional_consume_stmt()], vec![]);
        f.params = vec![caller_param(OwnershipKind::Owned)];
        let errors = run(&program_with_own_callee(), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }
}
