//! Async lowering — rewrite every `async fn` into a coroutine state
//! machine, and every call to one into a [`HirExprKind::CoroCreate`].
//!
//! Pipeline role: a dedicated stage between `run_blocking_checks` and
//! `run_post_check` (skipped on the LSP path, and whenever blocking
//! checks errored). Entry invariant: every check saw the natural
//! body — in particular `drop_insertion` already materialised the
//! cleanup statements (their `HirExpr` operands travel through the
//! frame rewrite verbatim), and `async_check` rejected the shapes the
//! flat machine cannot express (awaits in loops / protected blocks,
//! arena use, async main, spawn-of-async). Exit invariant: an async
//! fn's sole parameter is its heap frame, its body is the
//! `while(true)` dispatch machine, `effective_return_type` is `I64`
//! (the resume ABI), `async_frame` carries the frame `TypeId`, and no
//! plain `Call` to an async fn remains anywhere in the program.
//!
//! The pass leans on three precedents: `self_tail_call` (structural
//! body rewrite + id minting), `synth_dtor` (post-freeze type
//! synthesis), and the spawn thunk's i64 widen conventions (read by
//! codegen off `async_frame` / `effective_return_type`).

mod frame;
mod normalize;
mod rewrite;
mod segments;

use std::collections::HashMap;

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::naming::ASYNC_FRAME_PARAM_NAME;
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirCoroCreate, HirExpr, HirExprKind, HirParameter,
    HirProgram, HirType, NodeIdAllocator, ParamId, TypeId,
};

/// The rewritten resume function's sole parameter — the frame
/// pointer. Original parameter references are all rewritten to frame
/// fields before any `Param(FRAME_PARAM)` node is minted, so the id
/// can never collide.
const FRAME_PARAM: ParamId = ParamId::new(0);

/// Run the transform over the whole program.
pub(crate) fn run(program: &mut HirProgram) {
    let targets: Vec<usize> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.is_async && !f.is_native && f.async_frame.is_none())
        .map(|(i, _)| i)
        .collect();
    if targets.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    let mut frames: HashMap<FunctionId, TypeId> = HashMap::new();
    for idx in targets {
        let tid = lower_one(program, idx, &mut ids);
        frames.insert(program.functions[idx].id, tid);
    }
    // Every call site of an async fn — in sync bodies AND inside the
    // freshly-built machines (an async fn awaiting another) — becomes
    // a CoroCreate of its frame.
    let mut cs = CallSites { frames: &frames };
    for f in program.functions.iter_mut() {
        cs.rewrite_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

/// Rewrite one async fn into its machine; returns the frame TypeId.
fn lower_one(program: &mut HirProgram, idx: usize, ids: &mut NodeIdAllocator) -> TypeId {
    let span = program.functions[idx].span;

    // 1. Every await becomes its own `let __awN = await fut;`.
    normalize::run(&mut program.functions[idx], ids);

    // 2. Frame class: __state + params + locals (+ pend slots later).
    let mut layout = frame::build_for(program, idx, span);

    // 3. Local/Param → frame field; `let` → field store; `return e`
    //    → DONE store + return.
    let mut body = std::mem::take(&mut program.functions[idx].body);
    rewrite::RefRewriter {
        layout: &layout,
        ids,
        current_span: span,
    }
    .run(&mut body);

    // 4. Split at the awaits and assemble the dispatch machine.
    let machine = segments::build_machine(span, body.stmts, &mut layout, program, ids);

    // 5. Signature: `i64 resume(frame*)`.
    let f = &mut program.functions[idx];
    f.body = machine;
    f.params = vec![HirParameter {
        id: FRAME_PARAM,
        name: ASYNC_FRAME_PARAM_NAME.to_string(),
        ty: HirType::HeapOwned(Box::new(HirType::User(layout.type_id))),
        span: synth(span),
        ..HirParameter::default()
    }];
    f.effective_return_type = HirType::I64;
    f.async_frame = Some(layout.type_id);
    f.async_owned_string_fields = layout.owned_string_fields.clone();
    layout.type_id
}

/// Call-site rewriter: `Call(Function(async_fid), args)` →
/// `CoroCreate { resume, frame_type, args }`. The expression's type
/// is already `Future<T>` (stamped at call typing).
struct CallSites<'a> {
    frames: &'a HashMap<FunctionId, TypeId>,
}

impl CallSites<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }
}

impl HirVisitMut for CallSites<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let HirCallTarget::Function(fid) = call.target else {
            return;
        };
        let Some(&frame_type) = self.frames.get(&fid) else {
            return;
        };
        let args = std::mem::take(&mut call.args);
        expr.kind = HirExprKind::CoroCreate(HirCoroCreate {
            resume: fid,
            frame_type,
            args,
        });
    }
}

/// Synthesised-node span: inherits the rewritten source position,
/// tagged as async lowering (never `Span::dummy` in production).
fn synth(from: Span) -> Span {
    Span::Inherited {
        from: from.primary(),
        reason: SyntheticReason::AsyncLowering,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::visitor::{walk_hir_block, HirVisit};
    use axle_hir::{
        HirAwait, HirBlock, HirCallExpr, HirFunction, HirStmt, HirStmtKind, HirVariableDecl,
        LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> axle_hir::HirNodeId {
        axle_hir::HirNodeId::new(0)
    }

    /// `async fn f(x: i32): i32 { let r = await g(); return r + x; }`
    /// plus the async callee `g(): i32`.
    fn two_fn_program() -> HirProgram {
        let mut p = HirProgram::new();
        let g_call = HirExpr::new(
            node(),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let awaited = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(g_call),
                runtime: axle_hir::AwaitRuntime::Coro,
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(awaited),
                mutability: axle_ast::Mutability::Mutable,
            }),
            sp(),
        );
        let sum = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                op: axle_hir::ArithOp::Add,
                lhs: Box::new(HirExpr::new(
                    node(),
                    sp(),
                    HirType::I32,
                    HirExprKind::Local(LocalId::new(0)),
                )),
                rhs: Box::new(HirExpr::new(
                    node(),
                    sp(),
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                )),
                unified_ty: HirType::I32,
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(sum)), sp());
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "x".to_string(),
                ty: HirType::I32,
                ..HirParameter::default()
            }],
            return_type: HirType::I32,
            locals: vec![axle_hir::HirLocal {
                id: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                span: sp(),
                ..axle_hir::HirLocal::default()
            }],
            body: HirBlock::new(vec![decl, ret], sp()),
            span: sp(),
            ..Default::default()
        });
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "g".to_string(),
            is_async: true,
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        node(),
                        sp(),
                        HirType::I32,
                        HirExprKind::IntLiteral(7),
                    ))),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        p
    }

    struct RefScan {
        locals: usize,
        foreign_params: usize,
        awaits: usize,
        coro_creates: usize,
    }
    impl HirVisit for RefScan {
        fn visit_expr(&mut self, e: &HirExpr) {
            match &e.kind {
                HirExprKind::Local(_) => self.locals += 1,
                HirExprKind::Param(id) if *id != FRAME_PARAM => self.foreign_params += 1,
                HirExprKind::Await(_) => self.awaits += 1,
                HirExprKind::CoroCreate(_) => self.coro_creates += 1,
                _ => {}
            }
            axle_hir::visitor::walk_hir_expr(self, e);
        }
    }

    fn scan(body: &HirBlock) -> RefScan {
        let mut s = RefScan {
            locals: 0,
            foreign_params: 0,
            awaits: 0,
            coro_creates: 0,
        };
        walk_hir_block(&mut s, body);
        s
    }

    #[test]
    fn test_async_lowering_machine_shape_and_signature() {
        let mut p = two_fn_program();
        run(&mut p);
        let f = &p.functions[0];
        assert!(f.async_frame.is_some(), "frame stamped");
        assert_eq!(f.effective_return_type, HirType::I64);
        assert_eq!(f.params.len(), 1, "sole frame param");
        assert_eq!(f.body.stmts.len(), 1, "one while(true)");
        assert!(matches!(f.body.stmts[0].kind, HirStmtKind::While(_)));
    }

    #[test]
    fn test_async_lowering_no_original_refs_survive() {
        let mut p = two_fn_program();
        run(&mut p);
        let s = scan(&p.functions[0].body);
        assert_eq!(s.locals, 0, "all locals rewritten to frame fields");
        assert_eq!(s.foreign_params, 0, "all params rewritten");
    }

    #[test]
    fn test_async_lowering_call_site_becomes_coro_create() {
        let mut p = two_fn_program();
        run(&mut p);
        let s = scan(&p.functions[0].body);
        assert_eq!(s.coro_creates, 1, "g() rewritten to CoroCreate");
        // The single await survives, re-pointed at the pend slot.
        assert_eq!(s.awaits, 1);
    }

    #[test]
    fn test_async_lowering_frame_struct_layout() {
        let mut p = two_fn_program();
        run(&mut p);
        let tid = p.functions[0].async_frame.expect("frame");
        let axle_hir::HirTypeDef::Struct { name, fields, .. } = p.type_def(tid) else {
            panic!("frame must be a struct");
        };
        assert!(name.starts_with("__AsyncFrame$"));
        // __state + x + r + one pend slot.
        assert_eq!(fields.len(), 4, "{:?}", fields);
        assert_eq!(fields[0].name, "__state");
        assert_eq!(fields[0].ty, HirType::I64);
    }

    #[test]
    fn test_async_lowering_if_await_branches_survive() {
        use axle_hir::{HirAssignExpr, HirIfStmt, HirLValue};
        let mut p = two_fn_program();
        // Rebuild f's body: let r=0; if (x>0) { r = await g(); } else { r = 99; } return r;
        let cond = HirExpr::new(node(), sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let g_call = HirExpr::new(
            node(),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let awaited = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(g_call),
                runtime: axle_hir::AwaitRuntime::Coro,
            }),
        );
        let assign_await = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                node(),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(awaited),
                }),
            )),
            sp(),
        );
        let assign_99 = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                node(),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(HirExpr::new(
                        node(),
                        sp(),
                        HirType::I32,
                        HirExprKind::IntLiteral(99),
                    )),
                }),
            )),
            sp(),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(HirExpr::new(
                    node(),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                )),
                mutability: axle_ast::Mutability::Mutable,
            }),
            sp(),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_await], sp()),
                else_block: Some(HirBlock::new(vec![assign_99], sp())),
                else_if: None,
            }),
            sp(),
        );
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(0)),
            ))),
            sp(),
        );
        p.functions[0].body = HirBlock::new(vec![decl, if_stmt, ret], sp());
        run(&mut p);
        let dump = crate::pretty::pretty_hir(&p);
        // The pend slot must exist and the branches must keep their stores.
        assert!(dump.contains("__pend"), "pend slot missing:\n{}", dump);
        assert!(dump.contains("99"), "else-branch store lost:\n{}", dump);
    }

    /// Full-pipeline regression for the `block.result` bug: the body
    /// builder parks a block's trailing expression in `result`, so an
    /// if-branch whose only statement landed there used to lower as
    /// an EMPTY branch (no pend slot, contents dropped). Goes through
    /// `analyze_code` because the synthetic-HIR tests build branch
    /// statements in `stmts` and can't reproduce it.
    #[test]
    fn test_async_lowering_real_pipeline_keeps_branch_results() {
        let src = r#"
async fn double(x : i32) : i32 {
    await Async::sleep(0);
    return x * 2;
}

async fn pick(flag : bool, x : i32) : i32 {
    let r : i32 = 0;
    if (flag) {
        r = await double(x);
    } else {
        r = 99;
    }
    return r + 1;
}

fn main() : i32 {
    let a : i32 = await pick(true, 10);
    return a;
}
"#;
        let p = crate::tests::analyze_code(src).expect("must analyze");
        let dump = crate::pretty::pretty_hir(&p);
        assert!(dump.contains("__pend"), "pend slot missing:\n{}", dump);
        assert!(dump.contains("99"), "else-branch store lost:\n{}", dump);
    }

    #[test]
    fn test_async_lowering_sync_fn_untouched() {
        let mut p = two_fn_program();
        p.functions[0].is_async = false;
        // Only g is async now; f's body keeps its Call → CoroCreate
        // rewrite (it calls g) but is not itself a machine.
        run(&mut p);
        assert!(p.functions[0].async_frame.is_none());
        let s = scan(&p.functions[0].body);
        assert_eq!(s.coro_creates, 1);
        assert!(s.locals > 0, "sync body keeps its locals");
    }

    // ── Sprint-08 consolidation tests ────────────────────────────────────

    /// `add_pend_slot` must push the field into the frame struct for each
    /// await site (Audit 3, frame.rs S2 fix). Tests that after lowering an
    /// async fn with one suspension the frame has exactly the expected
    /// number of fields: __state + param + local + one pend slot = 4.
    ///
    /// The invariant being tested: `next_index` increments only AFTER the
    /// field is successfully pushed. A prior `if let` that silently no-oped
    /// on a missing Struct would have returned an index for a non-existent
    /// field, causing a `struct_gep` OOB in codegen.
    #[test]
    fn test_async_lowering_add_pend_slot_pushes_field() {
        // `two_fn_program` produces `async fn f(x: i32): i32 { let r = await g(); ... }`.
        // After lowering, the frame must contain exactly 4 fields:
        //   [0] __state (i64)
        //   [1] x      (param, i32)
        //   [2] r      (local, i32)
        //   [3] __pend_0 (Future<i32> — the single pend slot)
        let mut p = two_fn_program();
        run(&mut p);
        let tid = p.functions[0]
            .async_frame
            .expect("async frame must be stamped");
        let axle_hir::HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
            panic!("frame must be a Struct")
        };
        // __state + param + local + one pend slot = 4.
        assert_eq!(
            fields.len(),
            4,
            "frame must have exactly 4 fields after one suspension: {:?}",
            fields
        );
        // Field 3 is the pend slot (the handle type of g()'s Future<i32>).
        assert!(
            fields[3].name.starts_with("__pend"),
            "field 3 must be a __pend slot, got {:?}",
            fields[3]
        );
        assert_eq!(
            fields[3].ty,
            HirType::Future(Box::new(HirType::I32)),
            "pend slot must carry the awaited Future<i32> type"
        );
    }

    /// Two suspension sites must produce two contiguous pend fields in
    /// the frame (Audit 3). Verifies the sequential invariant that
    /// `next_index` increments strictly after each successful push.
    #[test]
    fn test_async_lowering_add_pend_slot_contiguous_indices() {
        use axle_hir::{HirCallExpr, HirCallTarget, HirStmtKind, HirVariableDecl};
        // Build a program with TWO awaits in sequence.
        let mut p = two_fn_program();
        // Replace f's body with: let r0 = await g(); let r1 = await g(); return r0 + r1;
        let make_await = |id_offset: u32| {
            let g_call = HirExpr::new(
                axle_hir::HirNodeId::new(id_offset),
                sp(),
                HirType::Future(Box::new(HirType::I32)),
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(1)),
                    args: vec![],
                    callee_span: sp(),
                    effect: Default::default(),
                }),
            );
            HirExpr::new(
                axle_hir::HirNodeId::new(id_offset + 1),
                sp(),
                HirType::I32,
                HirExprKind::Await(axle_hir::HirAwait {
                    future: Box::new(g_call),
                    runtime: axle_hir::AwaitRuntime::Coro,
                }),
            )
        };
        let decl0 = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r0".to_string(),
                ty: HirType::I32,
                init: Some(make_await(10)),
                mutability: axle_ast::Mutability::Mutable,
            }),
            sp(),
        );
        let decl1 = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "r1".to_string(),
                ty: HirType::I32,
                init: Some(make_await(20)),
                mutability: axle_ast::Mutability::Mutable,
            }),
            sp(),
        );
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                axle_hir::HirNodeId::new(30),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            ))),
            sp(),
        );
        // Add a second local to the function.
        p.functions[0].locals.push(axle_hir::HirLocal {
            id: LocalId::new(1),
            name: "r1".to_string(),
            ty: HirType::I32,
            span: sp(),
            ..axle_hir::HirLocal::default()
        });
        p.functions[0].body = HirBlock::new(vec![decl0, decl1, ret], sp());
        run(&mut p);
        let tid = p.functions[0]
            .async_frame
            .expect("async frame must be stamped");
        let axle_hir::HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
            panic!("frame must be a Struct")
        };
        // __state + x (param) + r0 + r1 (locals) + __pend_0 + __pend_1 = 6.
        let pend_fields: Vec<_> = fields
            .iter()
            .filter(|f| f.name.starts_with("__pend"))
            .collect();
        assert_eq!(
            pend_fields.len(),
            2,
            "two suspensions must produce two contiguous pend slots; all fields: {:?}",
            fields
        );
        // The pend field names must be __pend_N and __pend_N+1 (contiguous).
        let idx0 = pend_fields[0]
            .name
            .trim_start_matches("__pend_")
            .parse::<u32>()
            .unwrap();
        let idx1 = pend_fields[1]
            .name
            .trim_start_matches("__pend_")
            .parse::<u32>()
            .unwrap();
        assert_eq!(idx1, idx0 + 1, "pend slots must be contiguous");
    }

    /// `emit_suspension` must stamp `AwaitRuntime::Thread` on the re-entry
    /// `Await` node when the pend slot holds a `Task<T>` handle (Audit 2,
    /// segments.rs F-01 fix). This locks the sema→codegen contract that
    /// the runtime is read off the HIR field, not re-derived.
    #[test]
    fn test_async_lowering_task_pend_slot_gets_thread_runtime() {
        use axle_hir::{AwaitRuntime, HirAwait, HirStmtKind};
        // Build a program where f awaits a Task<i32> (e.g. a spawn result
        // that itself produces a Future<i32> — modelled directly as a
        // Future→Task mix: f is async and holds a `Task<i32>` pend slot).
        let mut p = two_fn_program();
        let g_call = HirExpr::new(
            node(),
            sp(),
            // Task<i32> — a joined spawn handle, not a coro future.
            HirType::Task(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let awaited = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(g_call),
                runtime: AwaitRuntime::Thread, // stamped by sema for Task<T>
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(awaited),
                mutability: axle_ast::Mutability::Mutable,
            }),
            sp(),
        );
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(0)),
            ))),
            sp(),
        );
        p.functions[0].body = HirBlock::new(vec![decl, ret], sp());
        run(&mut p);

        // After lowering, the machine must contain exactly one Await node.
        // Its AwaitRuntime must be Thread (not Coro) — verifying that
        // emit_suspension reads Task<T> and stamps Thread, not the
        // masked `_ => Coro` fallback.
        struct AwaitRuntimeCollector(Vec<AwaitRuntime>);
        impl HirVisit for AwaitRuntimeCollector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Await(aw) = &e.kind {
                    self.0.push(aw.runtime);
                }
                axle_hir::visitor::walk_hir_expr(self, e);
            }
        }
        let mut collector = AwaitRuntimeCollector(Vec::new());
        walk_hir_block(&mut collector, &p.functions[0].body);
        assert_eq!(collector.0.len(), 1, "exactly one Await in the machine");
        assert_eq!(
            collector.0[0],
            AwaitRuntime::Thread,
            "Task<T> pend slot must produce AwaitRuntime::Thread, not Coro"
        );
    }
}
