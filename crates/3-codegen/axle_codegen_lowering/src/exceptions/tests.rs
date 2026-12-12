//! IR-shape tests for the exception lowering — the dispatch chain,
//! the empty-catch rethrow routing, and the `finally`-on-every-exit
//! contract. These verify the *form* of the emitted IR (block names,
//! `module.verify()` acceptance) that the end-to-end samples in
//! `tests/samples/control_flow/try_*` can only check by observable
//! behaviour.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ErrorMask, Rethrow};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn, WithheldLevel};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::{
    HirBlock, HirCatchClause, HirStmt, HirStmtKind, HirThrowStmt, HirTryCatchStmt,
};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::test_support::fn_from_stmts;

fn sp() -> Span {
    Span::dummy()
}

fn int_lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, sp())
}

fn expr_stmt(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), sp())
}

/// Unit-typed call to the function at raw id `fid` — the target is
/// already resolved (`HirCallTarget::Function`), mirroring what sema
/// hands codegen.
fn unit_call(fid: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(fid)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }),
    )
}

/// `fn <name>() { return; }` — an explicit terminator so the body
/// shape is independent of the implicit-return synthesis.
fn unit_fn(name: &str) -> axle_hir::program::HirFunction {
    fn_from_stmts(
        name,
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Return(None), sp())],
    )
}

/// The pointer-shaped class type a catch clause carries. Maps to an
/// opaque LLVM pointer, so no type-table registration is needed —
/// the dispatch chain only reads the id via `peel_class_id`.
fn owned_class_ty(raw: u32) -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(raw))))
}

fn catch_clause(exception_ty: HirType, body: HirBlock) -> HirCatchClause {
    HirCatchClause {
        exception_types: vec![exception_ty],
        variable: LocalId::new(0),
        variable_name: "e".into(),
        body,
        span: sp(),
        frame_field: None,
        // No handler built here is analysed for escape, so the conservative
        // default applies and the caught object stays unfreed.
        binding_owned: false,
    }
}

/// Byte offset of `needle` inside `scope`, panicking with the whole
/// module IR on a miss so the failure is diagnosable from the log.
fn pos_of(scope: &str, needle: &str, ir: &str) -> usize {
    scope
        .find(needle)
        .unwrap_or_else(|| panic!("expected `{needle}` on the unwind path — IR:\n{ir}"))
}

/// First IR line containing `needle` (definitions precede uses in a
/// basic block, so this is the defining instruction).
fn ir_line_with<'a>(ir: &'a str, needle: &str) -> &'a str {
    ir.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("expected `{needle}` in the IR:\n{ir}"))
}

/// Compile `fn f() : i32 { <try_stmt>; return 0; }`, asserting the IR
/// verifies, and return the IR text.
fn compile_try(try_stmt: HirTryCatchStmt) -> String {
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    let mut hir = HirProgram::new();
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("try/finally must compile");
    module.verify().expect("emitted IR must verify");
    module.ir_text()
}

/// A `try { return 1; } finally { }` carries no catch clauses: the
/// dispatch block must route straight to the rethrow tail (the class
/// load is skipped on the empty-chain early return) and the module
/// must verify.
#[test]
fn test_dispatch_chain_empty_catches_routes_to_rethrow() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![HirStmt::new(
            HirStmtKind::Return(Some(int_lit(1))),
            sp(),
        )]),
        catches: vec![],
        finally_block: Some(block(vec![])),
        rethrow: Default::default(),
    };
    let ir = compile_try(try_stmt);
    let rethrow = labels::LL_TRY_RETHROW;
    assert!(
        ir.contains(&format!("{rethrow}:")),
        "an empty-catch try must lay out its rethrow block — IR:\n{ir}"
    );
    assert!(
        ir.contains(&format!("label %{rethrow}")),
        "the dispatch block must branch to the rethrow block — IR:\n{ir}"
    );
}

/// A catch clause whose exception type is not a class must surface
/// the `CATCH_NON_CLASS_TYPE` internal error — sema rejects this
/// upstream, so reaching codegen is a drift, and silently skipping
/// the clause would leave its handler block orphaned in the CFG.
#[test]
fn test_dispatch_chain_non_class_catch_type_is_internal_err() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![catch_clause(HirType::I32, block(vec![]))],
        finally_block: None,
        rethrow: Default::default(),
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    let mut hir = HirProgram::new();
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::new();
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("a non-class catch type must fail codegen");
    assert!(
        errs.iter().any(|e| matches!(
            e,
            CodegenError::Internal { message }
                if message == msg::CATCH_NON_CLASS_TYPE
        )),
        "expected the CATCH_NON_CLASS_TYPE internal error, got: {errs:?}"
    );
}

/// A `try { } finally { F }` where `F` is non-empty must run `F` on
/// the normal-completion edge: the emitted module verifies and the
/// finally body's statement is present in the IR.
#[test]
fn test_try_finally_runs_finally_on_normal_completion() {
    // finally body: `return 7;` — a distinctive constant the IR keeps.
    let finally = block(vec![HirStmt::new(
        HirStmtKind::Return(Some(int_lit(7))),
        sp(),
    )]);
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![],
        finally_block: Some(finally),
        rethrow: Default::default(),
    };
    let ir = compile_try(try_stmt);
    assert!(
        ir.contains("ret i32 7"),
        "the finally body's `return 7` must be emitted — IR:\n{ir}"
    );
}

/// A bare `try { } finally { }` with neither catches nor an abrupt
/// exit still produces a verifiable module — the normal fall-through
/// routes through the finally block to the function exit.
#[test]
fn test_try_finally_empty_bodies_verify() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![],
        finally_block: Some(block(vec![])),
        rethrow: Default::default(),
    };
    // `compile_try` already asserts `module.verify()`; reaching here
    // without a panic is the assertion.
    let _ir = compile_try(try_stmt);
}

/// Catch-binding drop glue: a catch whose binding sema proved does not escape
/// (`binding_owned = true`) emits an `axle_exception_free` call on the
/// handler's normal-completion edge — the single owner the exception model had
/// been missing. A binding that may escape (`binding_owned = false`) emits
/// none: the object is deliberately leaked rather than dangled. Without the
/// fix the `true` half fails (no free is ever emitted).
#[test]
fn test_catch_owned_binding_frees_object_may_escape_does_not() {
    fn catch_ir(binding_owned: bool) -> String {
        let catch = HirCatchClause {
            exception_types: vec![owned_class_ty(1)],
            variable: LocalId::new(0),
            variable_name: "e".into(),
            body: block(vec![]),
            span: sp(),
            frame_field: None,
            binding_owned,
        };
        compile_try(HirTryCatchStmt {
            try_block: block(vec![]),
            catches: vec![catch],
            finally_block: None,
            rethrow: Default::default(),
        })
    }
    let owned = catch_ir(true);
    assert!(
        owned.contains(symbol::EXCEPTION_FREE),
        "an owned catch binding must free the caught object — IR:\n{owned}"
    );
    let may_escape = catch_ir(false);
    assert!(
        !may_escape.contains(symbol::EXCEPTION_FREE),
        "a may-escape catch binding must NOT free (leak-safe) — IR:\n{may_escape}"
    );
}

/// An abrupt exit out of a catch body abandons the caught object, and the exit
/// decides its fate. A `return` (and, by the same sweep, `break` / `continue`)
/// hands it to no one, so the handler must release it — the same
/// `axle_exception_free` the normal-completion edge emits. A `throw` of a *fresh*
/// exception takes the propagation path without re-taking the binding, so the
/// caught object dies with the frame and must be released there too. A `throw e`
/// rethrow is the opposite: it re-stashes that very pointer, handing the object
/// on, so it must NOT free.
///
/// The rethrow needs no special throw-edge code to stay unfreed: `throw e` reads
/// the binding bare, so `value_escapes_block` makes it escape and sema stamps
/// `binding_owned = false` — no owner is pushed, and the sweep has nothing to
/// release. The cases below carry those stamps.
#[test]
fn test_catch_abrupt_exit_frees_object_rethrow_does_not() {
    fn catch_body_ir(body_stmt: HirStmt, binding_owned: bool) -> String {
        let catch = HirCatchClause {
            exception_types: vec![owned_class_ty(1)],
            variable: LocalId::new(0),
            variable_name: "e".into(),
            body: block(vec![body_stmt]),
            span: sp(),
            frame_field: None,
            binding_owned,
        };
        compile_try(HirTryCatchStmt {
            try_block: block(vec![]),
            catches: vec![catch],
            finally_block: None,
            rethrow: Default::default(),
        })
    }
    fn fresh_throw(class: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    owned_class_ty(class),
                    HirExprKind::Local(LocalId::new(0)),
                ),
                thrown_class: Some(TypeId::new(class)),
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        )
    }
    // fn f() : i32 { try {} catch e : E { return 1; } return 0; }
    let returned = catch_body_ir(
        HirStmt::new(HirStmtKind::Return(Some(int_lit(1))), sp()),
        true,
    );
    assert!(
        returned.contains(symbol::EXCEPTION_FREE),
        "a `return` out of a catch body must free the caught object — IR:\n{returned}"
    );
    // fn f() : i32 { try {} catch e : E { throw Other(); } return 0; }
    // (class 2, so the thrown value is not the binding's class 1)
    let fresh = catch_body_ir(fresh_throw(2), true);
    assert!(
        fresh.contains(symbol::EXCEPTION_FREE),
        "a fresh `throw` out of a catch body abandons the caught object with no \
         next owner, so it must be freed — IR:\n{fresh}"
    );
    // fn f() : i32 { try {} catch e : E { throw e; } return 0; }
    // `binding_owned = false` is what sema stamps for a rethrow (the binding
    // escapes), so no owner is pushed and the throw edge releases nothing.
    let rethrown = catch_body_ir(
        HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    owned_class_ty(1),
                    HirExprKind::Local(LocalId::new(0)),
                ),
                thrown_class: Some(TypeId::new(1)),
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        ),
        false,
    );
    assert!(
        !rethrown.contains(symbol::EXCEPTION_FREE),
        "a rethrow hands the caught object on, so it must NOT be freed — IR:\n{rethrown}"
    );
}

/// A throw routed to a `try` nested **inside** a catch handler stays inside that
/// handler, so it must release the inner handler's object and *not* the outer
/// handler's — the per-`TryScope` floor's whole job.
///
/// Shape: an outer handler owns `outer_e`; its body holds a `try` (`T_B`) whose
/// body holds a `try` (whose handler `inner_x` owns an object) that throws a
/// fresh exception; `T_B`'s clause accepts it, so control stays inside the outer
/// handler. At that throw, `T_B`'s floor is `1` (the outer owner), so only
/// `inner_x` is released; without the floor both are, and the outer object is
/// then released a *second* time at the outer handler's own exit — a double free
/// no counter can see. The counts are the assertion: `2` is correct, `3` is the
/// double free, `1` is the throw edge releasing nothing.
#[test]
fn test_throw_to_a_try_inside_a_handler_leaves_the_outer_object_alone() {
    let i32ret = |v: i128| HirStmt::new(HirStmtKind::Return(Some(int_lit(v))), sp());
    let inner_x = HirCatchClause {
        exception_types: vec![owned_class_ty(3)],
        variable: LocalId::new(0),
        variable_name: "inner_x".into(),
        body: block(vec![HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    owned_class_ty(2),
                    HirExprKind::Local(LocalId::new(0)),
                ),
                thrown_class: Some(TypeId::new(2)),
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        )]),
        span: sp(),
        frame_field: None,
        binding_owned: true,
    };
    let t_c = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![inner_x],
        finally_block: None,
        rethrow: Default::default(),
    };
    // `q` is stamped non-owning, as sema would for a body that lets the binding
    // escape, so it releases nothing and the count stays a clean 2 (inner_x +
    // outer_e) rather than 3. A real-front-end IR test in `axle_cli`'s
    // integration suite pairs the fresh-throw case; this shape exists to pin the
    // per-`TryScope` floor, which no sample can read off a counter.
    let q = HirCatchClause {
        exception_types: vec![owned_class_ty(2)],
        variable: LocalId::new(1),
        variable_name: "q".into(),
        body: block(vec![]),
        span: sp(),
        frame_field: None,
        binding_owned: false,
    };
    let t_b = HirTryCatchStmt {
        try_block: block(vec![HirStmt::new(HirStmtKind::TryCatch(t_c), sp())]),
        catches: vec![q],
        finally_block: None,
        rethrow: Default::default(),
    };
    let outer_e = HirCatchClause {
        exception_types: vec![owned_class_ty(1)],
        variable: LocalId::new(2),
        variable_name: "outer_e".into(),
        body: block(vec![
            HirStmt::new(HirStmtKind::TryCatch(t_b), sp()),
            i32ret(0),
        ]),
        span: sp(),
        frame_field: None,
        binding_owned: true,
    };
    let t_a = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![outer_e],
        finally_block: None,
        rethrow: Default::default(),
    };
    let stmts = vec![HirStmt::new(HirStmtKind::TryCatch(t_a), sp()), i32ret(0)];
    let mut hir = HirProgram::new();
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the nested shape must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();

    assert_eq!(
        frees_outside_rethrow_blocks(&ir),
        2,
        "inner_x's object is released at its throw and outer_e's at the outer \
         handler's exit — `3` means the throw released the outer object too (a \
         double free), `1` means the throw released nothing — IR:\n{ir}"
    );
}

/// `axle_exception_free` call sites outside every `try.rethrow` block. The
/// rethrow tail of `T_B` (unreachable in the shape above, since its clause
/// accepts the fresh class) frees the outer object on the propagate path, which
/// is correct and would confound a whole-module count; the reachable exits are
/// what this guard reads.
fn frees_outside_rethrow_blocks(ir: &str) -> usize {
    let mut in_rethrow = false;
    let mut frees = 0;
    for line in ir.lines() {
        // A block label sits at column 0, is not a `;` comment, and carries a
        // `:`; the same line may trail a `; preds = …`. Any other column-0 line
        // (`define`, `declare`, an attribute group) leaves the flag as it was.
        let is_label = !line.starts_with(' ')
            && !line.starts_with('\t')
            && !line.starts_with(';')
            && line.contains(':');
        if is_label {
            in_rethrow = line.starts_with(labels::LL_TRY_RETHROW);
        } else if !in_rethrow
            && line.trim_start().starts_with("call ")
            && line.contains(symbol::EXCEPTION_FREE)
        {
            frees += 1;
        }
    }
    frees
}

/// A polled unwind with no enclosing try-scope but an active `finally`
/// must (1) take the exception into SSA — clearing the runtime
/// thread-local — BEFORE the finally body runs, so a call inside the
/// finally cannot re-observe the in-flight exception, and (2) re-arm it
/// via `__axle_throw` AFTER the finally, so the caller's poll still
/// sees it. The catch body is exactly that spot: its try-scope is
/// popped while the finally frame is still active.
#[test]
fn test_post_call_unwind_no_try_scope_clears_exception_before_finally() {
    // thrower() is marked may-throw (its call site keeps the poll); fin_marker()
    // is non-throwing (the finally-body marker). Compiled: `try {} catch e: E
    // { thrower(); } finally { fin_marker(); } return 0;`
    let mut hir = HirProgram::new();
    let thrower = hir.push_function(unit_fn("thrower"));
    hir.push_function(unit_fn("fin_marker"));
    hir.functions[thrower.0 as usize].set_escapes(ErrorMask::unnamed());
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![catch_clause(
            owned_class_ty(1),
            block(vec![expr_stmt(unit_call(0))]),
        )],
        finally_block: Some(block(vec![expr_stmt(unit_call(1))])),
        rethrow: Default::default(),
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("catch-body call must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();

    // Scope the ordering assertions to the unwind path. The label
    // *definition* (`post_call.unwind:`, with the colon) starts the
    // block, and the check's two blocks are appended after every other
    // block of `f`, so everything past this point belongs to it — the
    // rethrow-tail / normal-path copies of the finally print earlier.
    let unwind_label = format!("{}:", labels::LL_POST_CALL_UNWIND);
    let unwind_at = ir.find(&unwind_label).unwrap_or_else(|| {
        panic!("the may-throw call must emit a `{unwind_label}` block — IR:\n{ir}")
    });
    let tail = &ir[unwind_at..];
    let read_at = pos_of(tail, symbol::CURRENT_EXCEPTION_CLASS_ID, &ir);
    let clear_at = pos_of(tail, symbol::TAKE_EXCEPTION, &ir);
    let finally_at = pos_of(tail, "@fin_marker", &ir);
    let rearm_at = pos_of(tail, symbol::THROW, &ir);
    assert!(
        read_at < finally_at && clear_at < finally_at,
        "the exception must be taken into SSA (thread-local cleared) BEFORE \
         the finally body runs — IR:\n{ir}"
    );
    assert!(
        finally_at < rearm_at,
        "the exception must be re-armed via __axle_throw AFTER the finally \
         body — IR:\n{ir}"
    );
}

/// A `catch` on a base class must match the whole sema-stamped
/// subclass closure, not only the base id: the dispatch chain emits
/// one `icmp eq` per member of `subclass_closure[Base]`, reduced with
/// `or` into a single branch condition.
#[test]
fn test_match_any_id_unions_subclass_ids() {
    // Sema stamps subclass_closure[Base(9)] = [Base(9), Derived(11)];
    // codegen only reads the stamped union.
    let mut hir = HirProgram::new();
    hir.subclass_closure
        .insert(TypeId::new(9), vec![TypeId::new(9), TypeId::new(11)]);
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![catch_clause(owned_class_ty(9), block(vec![]))],
        finally_block: None,
        rethrow: Default::default(),
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));

    let ctx = Context::new();
    let module =
        compile_hir_to_module(&hir, &ctx, "t").expect("catch on a base class must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();

    let base_cmp = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(0, 0));
    assert!(
        base_cmp.contains("icmp eq i32") && base_cmp.trim_end().ends_with(", 9"),
        "the base id (9) must be compared — line: {base_cmp}\nIR:\n{ir}"
    );
    let sub_cmp = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(0, 1));
    assert!(
        sub_cmp.contains("icmp eq i32") && sub_cmp.trim_end().ends_with(", 11"),
        "the subclass id (11) must be compared too, not only the base id — \
         line: {sub_cmp}\nIR:\n{ir}"
    );
    assert!(
        ir.contains(&labels::ll_try_dispatch_or(0, 1)),
        "the per-id compares must be or-reduced into one dispatch condition — IR:\n{ir}"
    );
}

/// A call that throws into a `try` of the **same** frame replays the owned-local
/// releases sema stamped on it before the exception is handed to the dispatch.
///
/// Those releases are the ones the `try` body declared — sema bounds the stamp
/// at the body's first scope — and the dispatch edge is the only place left to
/// run them: the body never reaches its own scope exit. An edge running none
/// leaks every owned local the body still holds.
#[test]
fn test_post_call_unwind_into_same_frame_try_replays_stamped_releases() {
    // thrower() is may-throw (its call keeps the poll); cleanup_marker() stands
    // in for the stamped release. Compiled: `try { thrower(); } catch e: E {}
    // return 0;` with `unwind_cleanups = [cleanup_marker()]`.
    let mut hir = HirProgram::new();
    let thrower = hir.push_function(unit_fn("thrower"));
    hir.push_function(unit_fn("cleanup_marker"));
    hir.functions[thrower.0 as usize].set_escapes(ErrorMask::unnamed());
    let mut call = unit_call(0);
    if let HirExprKind::Call(c) = &mut call.kind {
        c.effect.site_mut().unwind_cleanups = axle_hir::expr::UnwindCleanups {
            stmts: vec![expr_stmt(unit_call(1))],
            id: axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
            ..Default::default()
        };
    }
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![expr_stmt(call)]),
        catches: vec![catch_clause(owned_class_ty(1), block(vec![]))],
        finally_block: None,
        rethrow: Default::default(),
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("a call in a try body must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();

    let unwind_label = format!("{}:", labels::LL_POST_CALL_UNWIND);
    let unwind_at = ir.find(&unwind_label).unwrap_or_else(|| {
        panic!("the may-throw call must emit a `{unwind_label}` block — IR:\n{ir}")
    });
    let tail = &ir[unwind_at..];
    pos_of(tail, "@cleanup_marker", &ir);
}

/// A program whose `f` raises through calls to a may-throw callee, some of which
/// owe a cleanup once their exception leaves the frame.
///
/// The callee is function 0 and `cleanup_marker`, which stands in for the owed
/// release, is function 1: its call sites in the IR are the releases. Function 2,
/// `finally_marker`, stands in for a `finally` body.
struct ExitReleaseScene {
    hir: HirProgram,
}

/// The ids of the functions an [`ExitReleaseScene`] declares ahead of `f`.
const THROWER: u32 = 0;
const CLEANUP_MARKER: u32 = 1;
const FINALLY_MARKER: u32 = 2;

/// The selectors the first two sites of a function register under: ids count
/// from one because `0` is the selector of an exception that owes nothing.
const FIRST_SITE_SELECTOR: u32 = 1;
const SECOND_SITE_SELECTOR: u32 = 2;

impl ExitReleaseScene {
    fn new() -> Self {
        let mut hir = HirProgram::new();
        let thrower = hir.push_function(unit_fn("thrower"));
        hir.push_function(unit_fn("cleanup_marker"));
        hir.push_function(unit_fn("finally_marker"));
        hir.functions[thrower.0 as usize].set_escapes(ErrorMask::unnamed());
        Self { hir }
    }

    /// A call to the callee whose exception, if it leaves the frame, owes the
    /// marker's release.
    fn call_owing_a_release(&self) -> HirExpr {
        self.call_owing(vec![expr_stmt(unit_call(CLEANUP_MARKER))])
    }

    /// A call to the callee, under one `try`, whose exception owes `withheld`
    /// when it leaves that `try`.
    fn call_owing(&self, withheld: Vec<HirStmt>) -> HirExpr {
        self.call_owing_per_try(vec![withheld])
    }

    /// A call to the callee whose exception owes one list per enclosing `try`
    /// as it leaves each, the innermost first.
    fn call_owing_per_try(&self, levels: Vec<Vec<HirStmt>>) -> HirExpr {
        let mut call = unit_call(THROWER);
        if let HirExprKind::Call(c) = &mut call.kind {
            c.effect.site_mut().unwind_cleanups.withheld = levels
                .into_iter()
                .map(|stmts| WithheldLevel { stmts })
                .collect();
        }
        call
    }

    /// One call to the cleanup marker, as a release statement.
    fn a_release(&self) -> Vec<HirStmt> {
        vec![expr_stmt(unit_call(CLEANUP_MARKER))]
    }

    /// `try { body } catch (E) {} finally { finally_marker(); }`.
    fn try_over_finally(&self, body: Vec<HirStmt>) -> HirStmt {
        let try_stmt = HirTryCatchStmt {
            try_block: block(body),
            catches: vec![catch_clause(owned_class_ty(1), block(vec![]))],
            finally_block: Some(block(vec![expr_stmt(unit_call(FINALLY_MARKER))])),
            rethrow: Default::default(),
        };
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp())
    }

    /// A call to the callee that owes nothing.
    fn call_owing_nothing(&self) -> HirExpr {
        unit_call(THROWER)
    }

    /// `try { body } catch (E) {}`, whose clause accepts none of what is thrown
    /// here, so the exception may reach the rethrow tail.
    fn try_over(&self, body: Vec<HirStmt>) -> HirStmt {
        let try_stmt = HirTryCatchStmt {
            try_block: block(body),
            catches: vec![catch_clause(owned_class_ty(1), block(vec![]))],
            finally_block: None,
            rethrow: Default::default(),
        };
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp())
    }

    /// Compile `f` with `statements` followed by `return 0`, verify the module,
    /// and answer its IR text.
    fn ir_of_f(mut self, statements: Vec<HirStmt>) -> String {
        let mut stmts = statements;
        stmts.push(HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()));
        self.hir
            .push_function(fn_from_stmts("f", HirType::I32, stmts));
        let ctx = Context::new();
        let module = compile_hir_to_module(&self.hir, &ctx, "t")
            .expect("a function with an exit release must compile");
        module.verify().expect("emitted IR must verify");
        module.ir_text()
    }
}

/// The releases sema withheld below a `try` run at the rethrow that leaves the
/// frame — in the block for the site that registered them — and not on the edge
/// into the dispatch chain.
///
/// The site's own list is empty here, so the only call to `cleanup_marker` the
/// program can contain is the exit release's; its position after the site's
/// label is what says the release follows the dispatch rather than precedes it.
#[test]
fn test_post_call_withheld_releases_run_in_the_exit_release_of_the_leaving_rethrow() {
    let scene = ExitReleaseScene::new();
    let try_stmt = scene.try_over(vec![expr_stmt(scene.call_owing_a_release())]);
    let ir = scene.ir_of_f(vec![try_stmt]);

    let site_label = format!("{}:", labels::ll_try_exit_release_site(FIRST_SITE_SELECTOR));
    let site_at = ir.find(&site_label).unwrap_or_else(|| {
        panic!("the site must register an exit-release block `{site_label}` — IR:\n{ir}")
    });
    assert!(
        !ir[..site_at].contains("call void @cleanup_marker"),
        "nothing runs the withheld release before the exit release — IR:\n{ir}"
    );
    pos_of(&ir[site_at..], "call void @cleanup_marker", &ir);
}

/// Two sites of one `try` each get a block of their own, told apart by the
/// selector the exception carries: a list shared by both would run the second
/// site's release for the first site's exception.
#[test]
fn test_post_call_two_sites_owing_a_release_get_one_block_each() {
    let scene = ExitReleaseScene::new();
    let try_stmt = scene.try_over(vec![
        expr_stmt(scene.call_owing_a_release()),
        expr_stmt(scene.call_owing_a_release()),
    ]);
    let ir = scene.ir_of_f(vec![try_stmt]);

    for selector in [FIRST_SITE_SELECTOR, SECOND_SITE_SELECTOR] {
        let label = format!("{}:", labels::ll_try_exit_release_site(selector));
        assert!(ir.contains(&label), "missing `{label}` — IR:\n{ir}");
    }
    let third = format!(
        "{}:",
        labels::ll_try_exit_release_site(SECOND_SITE_SELECTOR + 1)
    );
    assert!(
        !ir.contains(&third),
        "only two sites owe a release — IR:\n{ir}"
    );
}

/// A `try` none of whose sites owes a release emits no exit-release block at
/// all: the selector slot is written, but nothing branches on it.
#[test]
fn test_post_call_sites_owing_nothing_emit_no_exit_release_block() {
    let scene = ExitReleaseScene::new();
    let try_stmt = scene.try_over(vec![expr_stmt(scene.call_owing_nothing())]);
    let ir = scene.ir_of_f(vec![try_stmt]);

    let site_label = format!("{}:", labels::ll_try_exit_release_site(FIRST_SITE_SELECTOR));
    assert!(
        !ir.contains(&site_label),
        "a site that owes nothing registers nothing — IR:\n{ir}"
    );
    assert!(
        !ir.contains(labels::LL_TRY_EXIT_RELEASE_JOIN),
        "with nothing registered there is nothing to join — IR:\n{ir}"
    );
}

/// A site inside a `try` nested in another hands what it owes on leaving the
/// frame to the outer `try` along with the exception: the release runs once, at
/// the outer rethrow, and the module verifies.
#[test]
fn test_post_call_withheld_release_of_a_nested_try_moves_to_the_outer_rethrow() {
    let scene = ExitReleaseScene::new();
    let owed_leaving_the_frame = vec![Vec::new(), scene.a_release()];
    let call = scene.call_owing_per_try(owed_leaving_the_frame);
    let inner = scene.try_over(vec![expr_stmt(call)]);
    let outer = scene.try_over(vec![inner]);
    let ir = scene.ir_of_f(vec![outer]);

    assert_eq!(
        ir.matches("call void @cleanup_marker").count(),
        1,
        "the release is replayed at one rethrow only — IR:\n{ir}"
    );
}

/// What a site owes on leaving the inner `try` runs at the inner rethrow, and
/// what it owes on leaving the frame at the outer one: one replay each, under
/// one selector, so the block of the site exists once per `try` left.
#[test]
fn test_post_call_each_nested_try_replays_its_own_level() {
    let scene = ExitReleaseScene::new();
    let call = scene.call_owing_per_try(vec![scene.a_release(), scene.a_release()]);
    let inner = scene.try_over(vec![expr_stmt(call)]);
    let outer = scene.try_over(vec![inner]);
    let ir = scene.ir_of_f(vec![outer]);

    assert_eq!(
        ir.matches("call void @cleanup_marker").count(),
        2,
        "one replay per `try` the exception leaves — IR:\n{ir}"
    );
}

/// A level owed on leaving the inner `try` alone is replayed there and nowhere
/// else: the outer rethrow has nothing left to run for that site.
#[test]
fn test_post_call_a_level_of_the_inner_try_is_not_replayed_by_the_outer_one() {
    let scene = ExitReleaseScene::new();
    let call = scene.call_owing_per_try(vec![scene.a_release(), Vec::new()]);
    let inner = scene.try_over(vec![expr_stmt(call)]);
    let outer = scene.try_over(vec![inner]);
    let ir = scene.ir_of_f(vec![outer]);

    assert_eq!(
        ir.matches("call void @cleanup_marker").count(),
        1,
        "the inner level runs once — IR:\n{ir}"
    );
}

/// A site whose levels do not number the `try` scopes around it is refused:
/// replayed one scope off, a level would release a local a handler still reads.
#[test]
fn test_post_call_levels_that_miss_a_try_are_refused() {
    let mut scene = ExitReleaseScene::new();
    let call = scene.call_owing(scene.a_release());
    let inner = scene.try_over(vec![expr_stmt(call)]);
    let outer = scene.try_over(vec![inner]);
    scene.hir.push_function(fn_from_stmts(
        "f",
        HirType::I32,
        vec![
            outer,
            HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
        ],
    ));
    let ctx = Context::new();
    assert!(
        compile_hir_to_module(&scene.hir, &ctx, "t").is_err(),
        "one level under two open `try` scopes must not compile"
    );
}

/// The instructions of the block labelled `label`, up to the blank line that
/// ends it.
fn block_text<'a>(ir: &'a str, label: &str) -> &'a str {
    let header = format!("{label}:");
    let start = ir
        .find(&header)
        .unwrap_or_else(|| panic!("expected a block `{header}` in the IR:\n{ir}"));
    let body = &ir[start + header.len()..];
    &body[..body.find("\n\n").unwrap_or(body.len())]
}

/// The `finally` of the `try` an exception leaves the frame through runs in the
/// rethrow block, and the releases the site withheld run after it, in the
/// site's own block. A release ahead of the `finally` would free locals the
/// `finally` body still reads.
#[test]
fn test_rethrow_leaving_the_frame_runs_the_finally_before_the_exit_release() {
    let scene = ExitReleaseScene::new();
    let try_stmt = scene.try_over_finally(vec![expr_stmt(scene.call_owing_a_release())]);
    let ir = scene.ir_of_f(vec![try_stmt]);

    let rethrow = block_text(&ir, labels::LL_TRY_RETHROW);
    assert!(
        rethrow.contains("call void @finally_marker"),
        "the finally runs inline in the rethrow block — IR:\n{ir}"
    );
    assert!(
        !rethrow.contains("call void @cleanup_marker"),
        "the withheld release is not run before the finally — IR:\n{ir}"
    );
    let site = block_text(&ir, &labels::ll_try_exit_release_site(FIRST_SITE_SELECTOR));
    assert!(
        site.contains("call void @cleanup_marker"),
        "the withheld release runs in the site's exit-release block — IR:\n{ir}"
    );
}

/// An exit release whose own statements leave the block (a `return`) lowers
/// nothing after that statement and does not branch on to the join: the module
/// verifies and the dead release never appears.
#[test]
fn test_exit_release_that_returns_skips_what_follows_it() {
    let scene = ExitReleaseScene::new();
    let withheld = vec![
        HirStmt::new(HirStmtKind::Return(Some(int_lit(1))), sp()),
        expr_stmt(unit_call(CLEANUP_MARKER)),
    ];
    let try_stmt = scene.try_over(vec![expr_stmt(scene.call_owing(withheld))]);
    let ir = scene.ir_of_f(vec![try_stmt]);

    let site = block_text(&ir, &labels::ll_try_exit_release_site(FIRST_SITE_SELECTOR));
    assert!(
        site.contains("ret i32 1"),
        "the release returns — IR:\n{ir}"
    );
    assert!(
        !ir.contains("call void @cleanup_marker"),
        "a statement after the return is unreachable and not lowered — IR:\n{ir}"
    );
}

/// A `throw` with nothing withheld, routed into a `try` of the same frame, writes
/// the selector that owes nothing beside the exception: a slot left at the
/// previous exception's selector would replay another site's release.
#[test]
fn test_throw_into_a_try_stores_the_owes_nothing_selector() {
    let rethrown = HirStmt::new(
        HirStmtKind::Throw(HirThrowStmt {
            value: HirExpr::new(
                HirNodeId::new(0),
                sp(),
                owned_class_ty(2),
                HirExprKind::Local(LocalId::new(0)),
            ),
            thrown_class: Some(TypeId::new(2)),
            value_owned: false,
            withheld: Vec::new(),
        }),
        sp(),
    );
    let inner = HirTryCatchStmt {
        try_block: block(vec![rethrown]),
        catches: vec![HirCatchClause {
            variable: LocalId::new(1),
            ..catch_clause(owned_class_ty(2), block(vec![]))
        }],
        finally_block: None,
        rethrow: Default::default(),
    };
    let outer = compile_try(HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![HirCatchClause {
            body: block(vec![HirStmt::new(HirStmtKind::TryCatch(inner), sp())]),
            ..catch_clause(owned_class_ty(1), block(vec![]))
        }],
        finally_block: None,
        rethrow: Default::default(),
    });
    assert!(
        outer.contains("store i32 0, ptr %try.exit_release"),
        "the throw must write the owes-nothing selector — IR:\n{outer}"
    );
}

/// Whether `ir` holds a call instruction to the runtime symbol `symbol`; a
/// declaration of it is not a call.
fn calls_runtime_symbol(ir: &str, symbol: &str) -> bool {
    let callee = format!("@{symbol}(");
    ir.lines()
        .any(|line| line.trim_start().starts_with("call ") && line.contains(&callee))
}

/// `fn f() : i32 { try {} catch e : C { throw e; } return 0; }` where `C` is an
/// exception class, registered as a stdlib one or not. The throw sits in the
/// catch body, so no `try` encloses it and it leaves the frame.
fn uncaught_throw_ir(class_is_stdlib: bool) -> String {
    let mut hir = HirProgram::new();
    let class = hir.push_type(HirTypeDef::Exception {
        name: "IoError".into(),
        base: None,
        traits: vec![],
        fields: vec![],
        methods: vec![],
        span: sp(),
    });
    if class_is_stdlib {
        hir.add_stdlib_exception_class(class);
    }
    let thrown = HirStmt::new(
        HirStmtKind::Throw(HirThrowStmt {
            value: HirExpr::new(
                HirNodeId::new(0),
                sp(),
                owned_class_ty(class.0),
                HirExprKind::Local(LocalId::new(0)),
            ),
            thrown_class: Some(class),
            value_owned: false,
            withheld: Vec::new(),
        }),
        sp(),
    );
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![catch_clause(owned_class_ty(class.0), block(vec![thrown]))],
        finally_block: None,
        // No rethrow tail: its propagation re-arms the runtime slot with the
        // by-id symbol, which would mask which route the throw itself took.
        rethrow: Rethrow::Never,
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("an uncaught throw must compile");
    module.verify().expect("emitted IR must verify");
    module.ir_text()
}

/// A stdlib exception thrown out of the frame goes by name, because its
/// `TypeId` here differs from the stdlib build's; any other class goes by id.
/// Without the by-name route the first half emits `__axle_throw`, and without
/// the registry check the control emits `axle_native_throw`.
#[test]
fn test_throw_out_of_frame_routes_a_stdlib_exception_by_name_and_others_by_id() {
    let by_name = uncaught_throw_ir(true);
    assert!(
        calls_runtime_symbol(&by_name, symbol::NATIVE_THROW),
        "a stdlib exception must leave through `{}` — IR:\n{by_name}",
        symbol::NATIVE_THROW
    );
    assert!(
        !calls_runtime_symbol(&by_name, symbol::THROW),
        "a stdlib exception must not leave by class id — IR:\n{by_name}"
    );

    let by_id = uncaught_throw_ir(false);
    assert!(
        calls_runtime_symbol(&by_id, symbol::THROW),
        "a user exception must leave through `{}` — IR:\n{by_id}",
        symbol::THROW
    );
    assert!(
        !calls_runtime_symbol(&by_id, symbol::NATIVE_THROW),
        "a user exception must not leave by name — IR:\n{by_id}"
    );
}

/// Clauses are tested in declaration order, each compared against the id it
/// accepts. The first clause's compare must carry its own id, so a clause cannot
/// be tested ahead of the one declared before it.
#[test]
fn test_dispatch_chain_tests_clauses_in_declaration_order() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![
            catch_clause(owned_class_ty(1), block(vec![])),
            HirCatchClause {
                variable: LocalId::new(1),
                ..catch_clause(owned_class_ty(2), block(vec![]))
            },
        ],
        finally_block: None,
        rethrow: Default::default(),
    };
    let ir = compile_try(try_stmt);
    let first = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(0, 0));
    assert!(
        first.trim_end().ends_with(", 1"),
        "the first clause must test its own id (1) first — line: {first}\nIR:\n{ir}"
    );
    let second = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(1, 0));
    assert!(
        second.trim_end().ends_with(", 2"),
        "the second clause must test its own id (2) — line: {second}\nIR:\n{ir}"
    );
}

/// A multi-catch `X | Y` accepts a class from either member's closure, so each
/// member id gets its own compare and the two are or-reduced into one condition.
#[test]
fn test_multi_catch_compares_every_member_id() {
    let union = HirCatchClause {
        exception_types: vec![owned_class_ty(1), owned_class_ty(2)],
        ..catch_clause(owned_class_ty(1), block(vec![]))
    };
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![union],
        finally_block: None,
        rethrow: Default::default(),
    };
    let ir = compile_try(try_stmt);
    let first = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(0, 0));
    assert!(
        first.trim_end().ends_with(", 1"),
        "the first member id (1) must be compared — line: {first}\nIR:\n{ir}"
    );
    let second = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(0, 1));
    assert!(
        second.trim_end().ends_with(", 2"),
        "the second member id (2) must be compared, not only the first — line: {second}\nIR:\n{ir}"
    );
    assert!(
        ir.contains(&labels::ll_try_dispatch_or(0, 1)),
        "the member compares must be or-reduced into one dispatch condition — IR:\n{ir}"
    );
}

/// A catch on a class with three subclass members or-reduces the compares from the
/// second member onward: the first compare stands alone, so no `or` is named for
/// index zero, and the third member is reached through the `or` at index two.
#[test]
fn test_match_any_id_or_reduces_from_the_second_member() {
    let mut hir = HirProgram::new();
    hir.subclass_closure.insert(
        TypeId::new(9),
        vec![TypeId::new(9), TypeId::new(11), TypeId::new(12)],
    );
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![catch_clause(owned_class_ty(9), block(vec![]))],
        finally_block: None,
        rethrow: Default::default(),
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::new();
    let module =
        compile_hir_to_module(&hir, &ctx, "t").expect("catch on a base class must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();

    assert!(
        !ir.contains(&labels::ll_try_dispatch_or(0, 0)),
        "the first compare stands alone, so no `or` is named for index 0 — IR:\n{ir}"
    );
    assert!(
        ir.contains(&labels::ll_try_dispatch_or(0, 1))
            && ir.contains(&labels::ll_try_dispatch_or(0, 2)),
        "each later member must be or-reduced into the condition — IR:\n{ir}"
    );
    let third = ir_line_with(&ir, &labels::ll_try_dispatch_cmp_sub(0, 2));
    assert!(
        third.trim_end().ends_with(", 12"),
        "the third member id (12) must be compared — line: {third}\nIR:\n{ir}"
    );
}

/// A `try` sema proved rethrows nothing has no rethrow tail, so its last clause
/// is entered without a test: whatever arrives is some clause's, and a compare for
/// the last clause would repeat a decision sema already made.
#[test]
fn test_dispatch_chain_without_rethrow_enters_last_clause_untested() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![
            catch_clause(owned_class_ty(1), block(vec![])),
            HirCatchClause {
                variable: LocalId::new(1),
                ..catch_clause(owned_class_ty(2), block(vec![]))
            },
        ],
        finally_block: None,
        rethrow: Rethrow::Never,
    };
    let ir = compile_try(try_stmt);
    assert!(
        ir.contains(&labels::ll_try_dispatch_cmp_sub(0, 0)),
        "the first clause must still be tested — IR:\n{ir}"
    );
    assert!(
        !ir.contains(&labels::ll_try_dispatch_cmp_sub(1, 0)),
        "the last clause of a no-rethrow try must be entered without a compare — IR:\n{ir}"
    );
}

/// The unwind check exists only after a call to a callee that may throw: a call to
/// a callee sema did not mark keeps no poll, so the call stays a plain call.
#[test]
fn test_post_call_callee_not_may_throw_emits_no_unwind_check() {
    let mut hir = HirProgram::new();
    hir.push_function(unit_fn("quiet"));
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![expr_stmt(unit_call(0))]),
        catches: vec![catch_clause(owned_class_ty(1), block(vec![]))],
        finally_block: None,
        rethrow: Default::default(),
    };
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("a call in a try body must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();
    let unwind_label = format!("{}:", labels::LL_POST_CALL_UNWIND);
    assert!(
        !ir.contains(&unwind_label),
        "a call to a callee that is not may-throw must emit no `{unwind_label}` block — IR:\n{ir}"
    );
}

/// A `spawn` replays the owned-local releases sema stamped on its own node
/// before the exception propagates.
///
/// A launch raises when the platform refuses it a stack or a thread, and its
/// stamp rides `HirSpawn::unwind`, not a `CallEffect`: an edge reading `&[]`
/// would leave the caller's owned locals with no owner.
#[test]
fn test_post_call_unwind_replays_spawn_stamped_releases() {
    // fn worker() { return; }         — the launch target.
    // fn cleanup_marker() { return; } — stands in for the stamped release.
    // fn f() {
    //   spawn worker(); /* stamped: [cleanup_marker()] */
    // }
    let mut hir = HirProgram::new();
    let worker = hir.push_function(unit_fn("worker"));
    hir.push_function(unit_fn("cleanup_marker"));
    let mut spawn = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Unit,
        HirExprKind::Spawn(HirSpawn::task(Box::new(unit_call(worker.0)))),
    );
    if let HirExprKind::Spawn(s) = &mut spawn.kind {
        s.unwind.set(
            vec![expr_stmt(unit_call(1))],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );
    }
    hir.push_function(fn_from_stmts(
        "f",
        HirType::Unit,
        vec![
            expr_stmt(spawn),
            HirStmt::new(HirStmtKind::Return(None), sp()),
        ],
    ));

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t")
        .expect("a spawn carrying a stamped unwind edge must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();

    let unwind_label = format!("{}:", labels::LL_POST_CALL_UNWIND);
    let unwind_at = ir
        .find(&unwind_label)
        .unwrap_or_else(|| panic!("the spawn must emit a `{unwind_label}` block — IR:\n{ir}"));
    let tail = &ir[unwind_at..];
    pos_of(tail, "@cleanup_marker", &ir);
}
