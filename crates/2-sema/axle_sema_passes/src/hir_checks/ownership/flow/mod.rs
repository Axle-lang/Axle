//! Flow-sensitive ownership tracker — the branch- and loop-aware half of the
//! ownership checks.
//!
//! A flat counter cannot see a move taken on one CFG path and not another; this
//! walk follows every binding **and its fields** along the arms of a branch,
//! `meet`s the per-arm states at the join, iterates a loop's **cycle** — its
//! test, body and latch together — to a bounded fixpoint so a consume in
//! iteration N surfaces on the next turn's test as well as in the body, and
//! enters a handler from the join of the states at its `try`'s raising sites.
//!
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
//! - **E0501** — `own<T>` consumed multiple times along a path, under one name
//!   of the object or two ([`gifts`]), or any read of an enum local a `match`
//!   binder moved a payload out of (its union slot is cleared, so a later
//!   binding or pass by value would carry null). Branch awareness is what separates this from a flat count of consumes.
//! - **E0502** — a field's value handed to a new owner while the object it was
//!   read out of still releases that field at teardown. A `match` payload
//!   binder is such a field: it projects the scrutinee's union storage, so
//!   handing it to an owner while the enum's `DropEnumPayload` still runs is
//!   the same double release. A binder that
//!   `hir_passes::payload_binder_move` took over is exempt — sema cleared the
//!   union slot and the binder owns the payload.
//! - **E0504** — `own<T>` argument from a borrowed parameter, or from any other
//!   name of the object it lends (`let b = p; eat(own b)`).
//! - **E0505** — conditional consume: one branch consumed, another did not, and
//!   a later read merges into `MaybeConsumed`.
//! - **E0506** — use after `drop x`, or a `drop x` that does not cover every
//!   path that leaves `x`.
//! - **E0521** — `share x` of a value the function does not own whole: a
//!   borrowed parameter, a local naming its storage or held inside another
//!   binding, a field or an element; and `unshare s` of a reference the
//!   function does not hold: a parameter, a field or an element
//!   ([`transition_right`]).
//!
//! E0280 is retired; no path here mints it and its code is not reused.
//!
//! E0507 (free in an unreachable branch) needs full reachability analysis,
//! which this walk does not perform.
//!
//! The refcount nodes (`RefcountInc` / `RefcountDec`) are inserted after this
//! walk runs, so it neither counts nor checks them.
//!
//! Entry: the HIR is built and ownership-annotated. Exit: the codes above have
//! surfaced for every user function.
//!
//! Submodules: [`state`] (`BindingKey`, `BindingState`, the lattice + `meet`,
//! `seed_params`), [`tracker`] (the `Tracker` struct of deps + accumulators),
//! [`walk`] (the recursive walker), [`diagnostics`] (reads, lvalue writes and
//! the field-place keys), [`transfers`] (what a call, an allocation or a store
//! charges the place its value came from, and the partial move a binder
//! performs), [`binders`] (the `match` binders the scrutinee still releases,
//! which no transfer may hand to a second owner), [`field_chain`] (the place a
//! field read out of a binding is keyed by), [`element_views`] (loop variables
//! that view a container's element), [`dependents`] (what each name denotes:
//! another name's object, a field, or storage inside one),
//! [`explicit_drops`] (bindings released by hand with `drop`) and
//! [`transition_right`] (whether the function holds the release a `share` or
//! an `unshare` hands over).

mod binders;
mod binding_state;
mod dependents;
mod diagnostics;
mod element_views;
mod explicit_drops;
mod field_chain;
mod gifts;
mod one_site;
mod state;
mod tracker;
mod transfers;
mod transition_right;
mod walk;

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::place::result_sources::ResultSources;
use axle_sema_kernel::dataflow::loop_jumps::LoopJumps;

use crate::error::SemanticError;

/// Run the flow-sensitive ownership tracker on a single function.
///
/// `program` is read for the type table, so a field a transfer charged can be
/// named as the source wrote it.
pub(super) fn check_function(
    facts: &OwnershipFacts,
    sources: &ResultSources,
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // Build (id → name) maps for nicer diagnostics.
    let local_names: HashMap<LocalId, String> =
        f.locals.iter().map(|l| (l.id, l.name.clone())).collect();
    let param_names: HashMap<ParamId, String> =
        f.params.iter().map(|p| (p.id, p.name.clone())).collect();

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
        loop_jumps: LoopJumps::default(),
        reported_charges: Vec::new(),
        scrutinee_owned_binders: binders::ScrutineeOwnedBinders::collect(
            program, &f.body, &f.locals,
        ),
        explicit_drops: explicit_drops::ExplicitDrops::collect(&f.body),
        element_views: element_views::ElementViews::collect(&f.body),
        reported_partial_drops: HashSet::new(),
        sources,
        owning_bindings: dependents::owning_bindings(program, f),
        receiver: f.receiver_param(),
        store_sites: HashSet::new(),
        ended_by_gift_of: HashMap::new(),
    };

    walk::walk_block(&mut tracker, &f.body, &mut state);

    tracker.leave_function(&mut state);
    // One place read twice at one span (a hand-built or lowered body can repeat
    // one) is one misuse: the loop fixpoint already dedupes its rounds, and the
    // walk itself can meet the same dead binding twice at a shared span.
    SemanticError::drop_repeats(errors, from);
}

/// [`check_function`] with the facts derived from `program`, which is what
/// every test needs: a hand-built callee is only reachable through the tables
/// built from the program that holds it.
#[cfg(test)]
pub(super) fn run(program: &HirProgram, f: &HirFunction) -> Vec<SemanticError> {
    let mut errors = Vec::new();
    check_function(
        &OwnershipFacts::build(program),
        &ResultSources::of_program(program),
        program,
        f,
        &mut errors,
    );
    errors
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::SlotClass;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirMatch, HirMatchArm};
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirLocal, HirParameter, HirProgram};
    use axle_hir::stmt::{
        HirBlock, HirCatchClause, HirElse, HirStmt, HirStmtKind, HirThrowStmt, HirTryCatchStmt,
        HirVariableDecl,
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
    /// `SemanticError::drop_repeats`, exactly one diagnostic must reach the
    /// caller.
    #[test]
    fn loop_fixpoint_emits_each_diagnostic_once() {
        use axle_hir::stmt::HirWhileStmt;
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
        use axle_hir::expr::{HirAssignExpr, HirLValue};
        use axle_hir::stmt::HirWhileStmt;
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
        use axle_hir::stmt::HirIfStmt;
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
        use axle_hir::stmt::HirWhileStmt;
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
        use axle_hir::stmt::HirForLoopStmt;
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
                    variant_index: VariantIndex::new(0),
                    discriminant: 0,
                    bindings: vec![(FieldIndex::new(0), binder)],
                },
                guard: None,
                body: arm_body,
                span: sp(),
            },
            HirMatchArm {
                pattern: HirPattern::EnumVariant {
                    enum_ty,
                    variant_index: VariantIndex::new(1),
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
                scrutinee: Box::new(typed_local(u32::from(scrutinee), HirType::User(enum_ty))),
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
        let arm_body = call_string_callee(typed_local(u32::from(binder), HirType::String));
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
        let arm_body = call_string_callee(typed_local(u32::from(binder), HirType::String));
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
            call_string_callee(typed_local(u32::from(binder), HirType::String)),
        );
        let second = match_over_payload_binder(
            scrutinee,
            second_binder,
            call_string_callee(typed_local(u32::from(second_binder), HirType::String)),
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
        let arm_body = call_string_callee(typed_local(u32::from(binder), HirType::I32));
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

/// Source-level refusals of the ownership tracker. Each program goes through the
/// real front end, so the checks run on the HIR the drop plan and the lowering
/// produce, not on a hand-built body that might never reach them.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const DOUBLE_TRANSFER: &str = r#"
class Box {
    value : i32;
    Box(v : i32) { self.value = v; }
}
fn take(own w : Box) : void { drop w; }
fn drop_twice(own w : Box) : void {
    take(own w);
    take(own w);
}
fn main() : void {
    let w : Box = new Box(9);
    drop_twice(own w);
}
"#;

    const CONSUMED_ON_BOTH_ARMS: &str = r#"
class Widget {
    pub(file) id : i32;
    Widget(v : i32) { self.id = v; }
}
fn take(own w : Widget) : void { drop w; }
fn drop_both(cond : bool, own w : Widget) : void {
    if (cond) {
        take(own w);
    } else {
        take(own w);
    }
    println(w.id);
}
fn main() : void {
    let w : Widget = new Widget(7);
    drop_both(true, own w);
}
"#;

    const CONSUMED_ON_ONE_ARM: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn maybe_drop(cond : bool) : void {
    let b : Box = new Box(0);
    if (cond) {
        drop_it(own b);
    }
    println(b.value);
}
fn main() : void { maybe_drop(true); }
"#;

    /// The same one-armed consume with the read moved into the arm that did not
    /// consume: no read follows the join, so the conditional state is harmless.
    const CONSUMED_ON_ONE_ARM_READ_ON_THE_OTHER: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn maybe_drop(cond : bool) : void {
    let b : Box = new Box(0);
    if (cond) {
        drop_it(own b);
    } else {
        println(b.value);
    }
}
fn main() : void { maybe_drop(true); }
"#;

    const READ_AFTER_DROP: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    let b : Box = new Box(1);
    drop b;
    println(b.value);
}
"#;

    const READ_BEFORE_DROP: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    let b : Box = new Box(1);
    println(b.value);
    drop b;
}
"#;

    const DROP_INSIDE_A_LOOP: &str = r#"
class Box {
    value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    let b : Box = new Box(42);
    var i : i32 = 0;
    while (i < 3) {
        drop b;
        i = i + 1;
    }
}
"#;

    const LOOP_TEST_CONSUMES: &str = r#"
class Box {
    value : i32;
    Box(v : i32) { self.value = v; }
}
fn take(own b : Box) : bool {
    drop b;
    return true;
}
fn main() : void {
    let x : Box = new Box(1);
    while (take(own x)) {
    }
}
"#;

    const BORROWED_FORWARDED_TO_OWN: &str = r#"
class Box {
    value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn forward(b : Box) : void {
    drop_it(own b);
}
fn main() : void {
    let owned : Box = new Box(42);
    forward(owned);
}
"#;

    const OWNED_FORWARDED_TO_OWN: &str = r#"
class Box {
    value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn forward(own b : Box) : void {
    drop_it(own b);
}
fn main() : void {
    let owned : Box = new Box(42);
    forward(own owned);
}
"#;

    const CATCH_READS_FREED_BINDING: &str = r#"
exception Boom extends RuntimeException {
    Boom(m : string) {
        super(m);
    }
}
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    let buf : Box = new Box(7);
    try {
        drop buf;
        throw Boom("gone");
    } catch e : Boom {
        let read : i32 = buf.value;
    }
}
"#;

    const CATCH_READS_UNTOUCHED_BINDING: &str = r#"
exception Boom extends RuntimeException {
    Boom(m : string) {
        super(m);
    }
}
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    let buf : Box = new Box(7);
    try {
        throw Boom("gone");
    } catch e : Boom {
        let read : i32 = buf.value;
    }
}
"#;

    const FIELD_HANDED_ON_WHILE_OBJECT_RELEASES_IT: &str = r#"
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) {
        self.buf = new i8[n];
    }
}
class Wrapper {
    pub(file) w : i8[];
    Wrapper(b : i8[]) {
        self.w = b;
    }
}
fn main() : i32 {
    let h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(h.buf);
    return w.w[0] as i32;
}
"#;

    const FIELD_REPLACED_BY_A_FRESH_BUFFER: &str = r#"
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) {
        self.buf = new i8[n];
    }
}
class Wrapper {
    pub(file) w : i8[];
    Wrapper(b : i8[]) {
        self.w = b;
    }
}
fn main() : i32 {
    let h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(new i8[8]);
    return w.w[0] as i32;
}
"#;

    /// Reassigning a consumed owned local restores it to live, so the read of the
    /// new value is not a use after the transfer.
    const REBOUND_AFTER_CONSUME: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn main() : void {
    var b : Box = new Box(1);
    drop_it(own b);
    b = new Box(2);
    println(b.value);
}
"#;

    #[test]
    fn test_ownership_flow_second_transfer_of_a_consumed_binding_is_e0501() {
        assert_eq!(refusals(DOUBLE_TRANSFER), vec![ErrorCode::E0501]);
    }

    #[test]
    fn test_ownership_flow_consume_on_both_arms_then_read_is_e0501() {
        assert_eq!(refusals(CONSUMED_ON_BOTH_ARMS), vec![ErrorCode::E0501]);
    }

    #[test]
    fn test_ownership_flow_consume_on_one_arm_then_read_is_e0505() {
        assert_eq!(refusals(CONSUMED_ON_ONE_ARM), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_ownership_flow_consume_on_one_arm_read_on_the_other_is_accepted() {
        assert!(
            accepts(CONSUMED_ON_ONE_ARM_READ_ON_THE_OTHER),
            "{:?}",
            refusals(CONSUMED_ON_ONE_ARM_READ_ON_THE_OTHER)
        );
    }

    #[test]
    fn test_ownership_flow_read_after_drop_is_e0506() {
        assert_eq!(refusals(READ_AFTER_DROP), vec![ErrorCode::E0506]);
    }

    #[test]
    fn test_ownership_flow_read_before_drop_is_accepted() {
        assert!(
            accepts(READ_BEFORE_DROP),
            "{:?}",
            refusals(READ_BEFORE_DROP)
        );
    }

    /// The second iteration reads a binding the first iteration dropped; only the
    /// loop fixpoint carries that state back to the body's head.
    #[test]
    fn test_ownership_flow_drop_inside_a_loop_is_e0506() {
        assert_eq!(refusals(DROP_INSIDE_A_LOOP), vec![ErrorCode::E0506]);
    }

    /// The test is a node of the cycle: the second turn reads the binding the
    /// first turn's call already consumed.
    #[test]
    fn test_ownership_flow_loop_test_consuming_its_binding_is_e0505() {
        assert_eq!(refusals(LOOP_TEST_CONSUMES), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_ownership_flow_own_argument_from_a_borrowed_parameter_is_e0504() {
        assert_eq!(refusals(BORROWED_FORWARDED_TO_OWN), vec![ErrorCode::E0504]);
    }

    #[test]
    fn test_ownership_flow_own_argument_from_an_owned_parameter_is_accepted() {
        assert!(
            accepts(OWNED_FORWARDED_TO_OWN),
            "{:?}",
            refusals(OWNED_FORWARDED_TO_OWN)
        );
    }

    /// A handler is entered from the state at its `try`'s raising sites, where
    /// the binding was already dropped.
    #[test]
    fn test_ownership_flow_catch_reads_a_binding_the_try_freed_is_e0506() {
        assert_eq!(refusals(CATCH_READS_FREED_BINDING), vec![ErrorCode::E0506]);
    }

    #[test]
    fn test_ownership_flow_catch_reads_an_untouched_binding_is_accepted() {
        assert!(
            accepts(CATCH_READS_UNTOUCHED_BINDING),
            "{:?}",
            refusals(CATCH_READS_UNTOUCHED_BINDING)
        );
    }

    /// The field's buffer goes to a second owner while the object it was read
    /// from still releases it at teardown.
    #[test]
    fn test_ownership_flow_field_handed_on_while_its_object_releases_it_is_e0502() {
        assert_eq!(
            refusals(FIELD_HANDED_ON_WHILE_OBJECT_RELEASES_IT),
            vec![ErrorCode::E0502]
        );
    }

    #[test]
    fn test_ownership_flow_field_replaced_by_a_fresh_buffer_is_accepted() {
        assert!(
            accepts(FIELD_REPLACED_BY_A_FRESH_BUFFER),
            "{:?}",
            refusals(FIELD_REPLACED_BY_A_FRESH_BUFFER)
        );
    }

    #[test]
    fn test_ownership_flow_rebind_after_consume_then_read_is_accepted() {
        assert!(
            accepts(REBOUND_AFTER_CONSUME),
            "{:?}",
            refusals(REBOUND_AFTER_CONSUME)
        );
    }

    /// A misuse can be reported at more than one span, so the count is not
    /// pinned; what is pinned is that the source is refused and that every
    /// diagnostic it draws is the one the misuse names.
    fn assert_refused_only_with(source: &str, expected: ErrorCode) {
        let codes = refusals(source);
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(codes.iter().all(|code| *code == expected), "{:?}", codes);
    }

    const CONSUME_THEN_READ_IN_THE_SAME_BLOCK: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn main() : void {
    let b : Box = new Box(1);
    drop_it(own b);
    println(b.value);
}
"#;

    const READ_THEN_CONSUME_IN_THE_SAME_BLOCK: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn main() : void {
    let b : Box = new Box(1);
    println(b.value);
    drop_it(own b);
}
"#;

    const CONSUMED_ON_THE_ELSE_ARM_ONLY_THEN_READ: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn maybe_drop(cond : bool) : void {
    let b : Box = new Box(0);
    if (cond) {
        println(b.value);
    } else {
        drop_it(own b);
    }
    println(b.value);
}
fn main() : void { maybe_drop(true); }
"#;

    const CONSUMED_THEN_READ_INSIDE_THE_SAME_ARM: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn maybe_drop(cond : bool) : void {
    let b : Box = new Box(0);
    if (cond) {
        drop_it(own b);
        println(b.value);
    }
}
fn main() : void { maybe_drop(true); }
"#;

    const CONSUMED_IN_AN_ARM_THAT_RETURNS: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn maybe_drop(cond : bool) : void {
    let b : Box = new Box(0);
    if (cond) {
        drop_it(own b);
        return;
    }
    println(b.value);
}
fn main() : void { maybe_drop(true); }
"#;

    const DROPPED_ON_BOTH_ARMS_THEN_NOTHING: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn settle(cond : bool, own b : Box) : void {
    if (cond) {
        drop b;
    } else {
        drop b;
    }
}
fn main() : void {
    let b : Box = new Box(1);
    settle(true, own b);
}
"#;

    const DROP_THEN_REASSIGN_THEN_READ: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    var b : Box = new Box(1);
    drop b;
    b = new Box(2);
    println(b.value);
}
"#;

    const DROP_TWICE: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn main() : void {
    let b : Box = new Box(1);
    drop b;
    drop b;
}
"#;

    const READ_OF_A_DROP_ON_SOME_PATHS: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn maybe_drop(cond : bool) : void {
    let b : Box = new Box(0);
    if (cond) {
        drop b;
    }
    println(b.value);
}
fn main() : void { maybe_drop(true); }
"#;

    const CONSUMED_IN_AN_OUTER_LOOP: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn main() : void {
    let b : Box = new Box(1);
    var i : i32 = 0;
    while (i < 3) {
        drop_it(own b);
        i = i + 1;
    }
}
"#;

    const LOOP_LOCAL_CONSUMED_EACH_TURN: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn main() : void {
    var i : i32 = 0;
    while (i < 3) {
        let b : Box = new Box(i);
        drop_it(own b);
        i = i + 1;
    }
}
"#;

    const SAME_BINDING_GIVEN_TWICE_TO_A_CONSTRUCTOR: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
class Pair {
    pub(file) first : Box;
    pub(file) second : Box;
    Pair(own first : Box, own second : Box) {
        self.first = first;
        self.second = second;
    }
}
fn main() : void {
    let b : Box = new Box(1);
    let p = new Pair(own b, own b);
}
"#;

    const SAME_BINDING_PASSED_TWICE_TO_OWN: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn pair(own a : Box, own b : Box) : void {
    drop a;
    drop b;
}
fn main() : void {
    let b : Box = new Box(1);
    pair(own b, own b);
}
"#;

    const DISTINCT_BINDINGS_PASSED_TO_OWN: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn pair(own a : Box, own b : Box) : void {
    drop a;
    drop b;
}
fn main() : void {
    let a : Box = new Box(1);
    let b : Box = new Box(2);
    pair(own a, own b);
}
"#;

    const CATCH_READS_A_BINDING_THE_TRY_CONSUMED: &str = r#"
exception Boom extends RuntimeException {
    Boom(m : string) {
        super(m);
    }
}
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn main() : void {
    let buf : Box = new Box(7);
    try {
        drop_it(own buf);
        throw Boom("gone");
    } catch e : Boom {
        let read : i32 = buf.value;
    }
}
"#;

    const FIELD_READ_AFTER_ITS_OBJECT_WAS_CONSUMED: &str = r#"
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) {
        self.buf = new i8[n];
    }
}
fn take(own h : Holder) : void { drop h; }
fn main() : i32 {
    let h : Holder = new Holder(8);
    take(own h);
    return h.buf[0] as i32;
}
"#;

    const FIELD_READ_BEFORE_ITS_OBJECT_IS_CONSUMED: &str = r#"
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) {
        self.buf = new i8[n];
    }
}
fn take(own h : Holder) : void { drop h; }
fn main() : i32 {
    let h : Holder = new Holder(8);
    let first : i8 = h.buf[0];
    take(own h);
    return first as i32;
}
"#;

    const SIBLING_FIELD_READ_AFTER_ITS_SIBLING_WAS_HANDED_ON: &str = r#"
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) {
        self.buf = new i8[n];
    }
}
class Pair {
    pub(file) l : Holder;
    pub(file) r : Holder;
    Pair(n : i64) {
        self.l = new Holder(n);
        self.r = new Holder(n);
    }
}
class Wrapper {
    pub(file) w : i8[];
    Wrapper(b : i8[]) {
        self.w = b;
    }
}
fn main() : i32 {
    var p : Pair = new Pair(8);
    let w : Wrapper = new Wrapper(p.l.buf);
    let sibling : i8 = p.r.buf[0];
    return w.w[0] as i32;
}
"#;

    const FIELD_REFILLED_AFTER_IT_WAS_HANDED_ON: &str = r#"
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) {
        self.buf = new i8[n];
    }
}
class Wrapper {
    pub(file) w : i8[];
    Wrapper(b : i8[]) {
        self.w = b;
    }
}
fn main() : i32 {
    var h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(h.buf);
    h.buf = new i8[8];
    return w.w[0] as i32;
}
"#;

    const BORROWED_PARAM_HANDED_TO_OWN_IN_AN_ARM: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn forward(b : Box, cond : bool) : void {
    if (cond) {
        drop_it(own b);
    }
}
fn main() : void {
    let x : Box = new Box(1);
    forward(x, true);
}
"#;

    const OWNED_PARAM_HANDED_TO_OWN_IN_AN_ARM: &str = r#"
class Box {
    pub(file) value : i32;
    Box(v : i32) { self.value = v; }
}
fn drop_it(own b : Box) : void { drop b; }
fn forward(own b : Box, cond : bool) : void {
    if (cond) {
        drop_it(own b);
    }
}
fn main() : void {
    let x : Box = new Box(1);
    forward(own x, true);
}
"#;

    #[test]
    fn test_ownership_flow_consume_then_read_in_the_same_block_is_e0501() {
        assert_refused_only_with(CONSUME_THEN_READ_IN_THE_SAME_BLOCK, ErrorCode::E0501);
    }

    #[test]
    fn test_ownership_flow_read_then_consume_in_the_same_block_is_accepted() {
        assert!(
            accepts(READ_THEN_CONSUME_IN_THE_SAME_BLOCK),
            "{:?}",
            refusals(READ_THEN_CONSUME_IN_THE_SAME_BLOCK)
        );
    }

    #[test]
    fn test_ownership_flow_consume_on_the_else_arm_only_then_read_is_e0505() {
        assert_refused_only_with(CONSUMED_ON_THE_ELSE_ARM_ONLY_THEN_READ, ErrorCode::E0505);
    }

    #[test]
    fn test_ownership_flow_consume_then_read_inside_the_same_arm_is_e0501() {
        assert_refused_only_with(CONSUMED_THEN_READ_INSIDE_THE_SAME_ARM, ErrorCode::E0501);
    }

    /// The arm that consumes leaves the function, so the join after the `if`
    /// sees only the fall-through arm, where the binding is still live.
    #[test]
    fn test_ownership_flow_consume_in_an_arm_that_returns_then_read_is_accepted() {
        assert!(
            accepts(CONSUMED_IN_AN_ARM_THAT_RETURNS),
            "{:?}",
            refusals(CONSUMED_IN_AN_ARM_THAT_RETURNS)
        );
    }

    #[test]
    fn test_ownership_flow_drop_on_both_arms_of_an_owned_parameter_is_accepted() {
        assert!(
            accepts(DROPPED_ON_BOTH_ARMS_THEN_NOTHING),
            "{:?}",
            refusals(DROPPED_ON_BOTH_ARMS_THEN_NOTHING)
        );
    }

    /// Reassigning a dropped local gives it a new object, so the read after the
    /// assignment is not a read of the dropped one.
    #[test]
    fn test_ownership_flow_drop_then_reassign_then_read_is_accepted() {
        assert!(
            accepts(DROP_THEN_REASSIGN_THEN_READ),
            "{:?}",
            refusals(DROP_THEN_REASSIGN_THEN_READ)
        );
    }

    #[test]
    fn test_ownership_flow_drop_twice_is_e0506() {
        assert_refused_only_with(DROP_TWICE, ErrorCode::E0506);
    }

    #[test]
    fn test_ownership_flow_read_of_a_binding_dropped_on_some_paths_is_e0506() {
        assert_refused_only_with(READ_OF_A_DROP_ON_SOME_PATHS, ErrorCode::E0506);
    }

    /// The first turn consumes `b`; the second turn's call consumes it again.
    /// The report may be a use after a consume or a conditional one, depending
    /// on which the join of the two turns names, so both are accepted here.
    #[test]
    fn test_ownership_flow_consume_of_an_outer_binding_in_a_loop_is_refused() {
        let codes = refusals(CONSUMED_IN_AN_OUTER_LOOP);
        assert!(!codes.is_empty(), "the second turn must be refused");
        assert!(
            codes
                .iter()
                .all(|code| matches!(code, ErrorCode::E0501 | ErrorCode::E0505)),
            "{:?}",
            codes
        );
    }

    #[test]
    fn test_ownership_flow_loop_local_consumed_each_turn_is_accepted() {
        assert!(
            accepts(LOOP_LOCAL_CONSUMED_EACH_TURN),
            "{:?}",
            refusals(LOOP_LOCAL_CONSUMED_EACH_TURN)
        );
    }

    #[test]
    fn test_ownership_flow_same_binding_passed_twice_to_own_is_e0501() {
        assert_refused_only_with(SAME_BINDING_PASSED_TWICE_TO_OWN, ErrorCode::E0501);
    }

    #[test]
    fn test_ownership_flow_same_binding_given_twice_to_a_constructor_is_e0501() {
        assert_refused_only_with(SAME_BINDING_GIVEN_TWICE_TO_A_CONSTRUCTOR, ErrorCode::E0501);
    }

    #[test]
    fn test_ownership_flow_distinct_bindings_passed_to_own_is_accepted() {
        assert!(
            accepts(DISTINCT_BINDINGS_PASSED_TO_OWN),
            "{:?}",
            refusals(DISTINCT_BINDINGS_PASSED_TO_OWN)
        );
    }

    #[test]
    fn test_ownership_flow_catch_reads_a_binding_the_try_consumed_is_e0501() {
        assert_refused_only_with(CATCH_READS_A_BINDING_THE_TRY_CONSUMED, ErrorCode::E0501);
    }

    #[test]
    fn test_ownership_flow_field_read_after_its_object_was_consumed_is_e0501() {
        assert_refused_only_with(FIELD_READ_AFTER_ITS_OBJECT_WAS_CONSUMED, ErrorCode::E0501);
    }

    #[test]
    fn test_ownership_flow_field_read_before_its_object_is_consumed_is_accepted() {
        assert!(
            accepts(FIELD_READ_BEFORE_ITS_OBJECT_IS_CONSUMED),
            "{:?}",
            refusals(FIELD_READ_BEFORE_ITS_OBJECT_IS_CONSUMED)
        );
    }

    /// Handing `p.l.buf` on charges that one field; `p.r` is a distinct place and
    /// reading it is not a use of the moved value. The only misuse left is the
    /// double release at `p`'s teardown, so every diagnostic is E0502.
    #[test]
    fn test_ownership_flow_sibling_read_after_a_field_is_handed_on_is_only_e0502() {
        assert_refused_only_with(
            SIBLING_FIELD_READ_AFTER_ITS_SIBLING_WAS_HANDED_ON,
            ErrorCode::E0502,
        );
    }

    /// A store into the handed-on field itself puts a whole buffer back in it,
    /// so the object no longer releases the block the wrapper owns.
    #[test]
    fn test_ownership_flow_field_refilled_after_it_was_handed_on_is_accepted() {
        assert!(
            accepts(FIELD_REFILLED_AFTER_IT_WAS_HANDED_ON),
            "{:?}",
            refusals(FIELD_REFILLED_AFTER_IT_WAS_HANDED_ON)
        );
    }

    const HOLDERS: &str = "class Buf { Buf() { } }
class Holder { pub buf : Buf; Holder() { self.buf = new Buf(); } }
";

    /// A store read as a value names an object like the name it stored: the field
    /// read out of it still belongs to that object.
    #[test]
    fn test_ownership_flow_field_read_through_a_store_and_handed_on_is_e0502() {
        let through_a_name = format!(
            "{HOLDERS}fn run() : void {{
    var h = new Holder(); let other = new Holder(); let into = new Holder();
    into.buf = (h = other).buf;
}}"
        );
        assert_refused_only_with(&through_a_name, ErrorCode::E0502);
    }

    /// `h.buf = (h = new Holder()).buf` writes the object `h` held first, so the new
    /// one still owns the buffer it gave.
    #[test]
    fn test_ownership_flow_field_refilled_in_the_object_its_name_left_is_e0502() {
        let source = format!(
            "{HOLDERS}fn run() : void {{ var h = new Holder(); h.buf = (h = new Holder()).buf; }}"
        );
        assert_refused_only_with(&source, ErrorCode::E0502);
    }

    #[test]
    fn test_ownership_flow_borrowed_parameter_handed_to_own_in_an_arm_is_e0504() {
        assert_refused_only_with(BORROWED_PARAM_HANDED_TO_OWN_IN_AN_ARM, ErrorCode::E0504);
    }

    #[test]
    fn test_ownership_flow_owned_parameter_handed_to_own_in_an_arm_is_accepted() {
        assert!(
            accepts(OWNED_PARAM_HANDED_TO_OWN_IN_AN_ARM),
            "{:?}",
            refusals(OWNED_PARAM_HANDED_TO_OWN_IN_AN_ARM)
        );
    }
}
