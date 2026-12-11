//! Async lowering — rewrite every `async fn` into a coroutine state
//! machine, and every call to one into a [`HirExprKind::CoroCreate`].
//!
//! Pipeline role: a dedicated stage between `run_blocking_checks` and
//! `run_post_check` (skipped on the LSP path, and whenever blocking
//! checks errored).
//!
//! Entry invariant: every check saw the natural body — in particular
//! `drop_insertion` already materialised the cleanup statements (their
//! `HirExpr` operands travel through the frame rewrite verbatim), and
//! `async_check` rejected the shapes the flat machine cannot express (awaits in
//! loops / protected blocks, arena use, async main).
//!
//! Exit invariant: an async fn's sole parameter is its heap frame, its body is
//! the `while(true)` dispatch machine, `effective_return_type` is `I64` (the
//! resume ABI), `async_frame` carries the frame `TypeId`, no claim about the
//! declared return survives on `returns_fresh_alloc`, and no plain `Call` to an
//! async fn remains anywhere in the program — in a body or in the
//! unwind-cleanup list a raising node replays. A trait contract cannot be
//! `async`, so an `async` implementation of a trait method is refused by trait
//! conformance before this pass runs.
//!
//! The pass leans on three precedents: `self_tail_call` (structural
//! body rewrite + id minting), `synth_destructors` (post-freeze type
//! synthesis), and the spawn thunk's i64 widen conventions (read by
//! codegen off `async_frame` / `effective_return_type`).

mod departure_hoist;
mod extract;
mod flag_classes;
mod frame;
mod frame_release;
mod normalize;
mod release_nulling;
mod rewrite;
mod segments;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::naming::{ASYNC_FRAME_PARAM_ID, ASYNC_FRAME_PARAM_NAME};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop};

use axle_hir::expr::{HirCallTarget, HirCoroCreate, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::cfg::unwind;

use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::result_may_borrow_arguments;

use departure_hoist::Departures;
use flag_classes::{CopyComponents, FlagClasses};
use frame_release::{FieldRelease, FrameSlots};
use release_nulling::ThrownFields;

/// Run the transform over the whole program.
///
/// A frame-synthesis drift (a "should be unreachable" invariant break in
/// the segmenter / frame builder) pushes a typed E0001 diagnostic into
/// `errors` rather than aborting, so the pass is infallible for the
/// pipeline: on drift the program is rejected before codegen, on the
/// happy path `errors` is untouched and the produced HIR is unchanged.
pub(crate) fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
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
    let mut frames = AsyncFrames::default();
    for idx in targets {
        let tid = lower_one(program, idx, &mut ids, errors);
        frames.by_function.insert(program.functions[idx].id, tid);
    }
    // A method call names its callee positionally (class + slot), not by
    // `FunctionId`, so the same frame is indexed twice: once per id for a
    // free-function target, once per slot for a method target. Without the
    // second index a `Klass::work()` call keeps a plain `Call` to what is now
    // `i64 work(frame*)`, and codegen hands it the user arguments — IR that
    // fails LLVM verification.
    let method_frames = frames.by_method_slot(program);
    // Every call site of an async fn — in sync bodies AND inside the
    // freshly-built machines (an async fn awaiting another) — becomes
    // a CoroCreate of its frame.
    let mut cs = CallSites {
        frames: &frames.by_function,
        method_frames: &method_frames,
    };
    for f in program.functions.iter_mut() {
        cs.rewrite_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

/// Rewrite one async fn into its machine; returns the frame TypeId.
fn lower_one(
    program: &mut HirProgram,
    idx: usize,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
) -> TypeId {
    let span = program.functions[idx].span;

    // Read once, before the body rewrite: the proof the value this fn resolves
    // to is its consumer's. It decides the result's own release AND whether the
    // frame takes its moved-in arguments over (step 3c).
    let result_hands_over = hands_result_over(&program.functions[idx]);

    // 1. Every await becomes its own `let __awN = await fut;`.
    normalize::run(&mut program.functions[idx], ids);

    // 2. Frame class: __state + params + locals (+ pend slots later).
    let mut layout = frame::build_for(program, idx, span);

    // 3. Local/Param → frame field; `let` → field store; `return e`
    //    → DONE store + return. The rewrite also reaches the unwind-cleanup
    //    lists the raising nodes carry, so those statements — which hold the
    //    same `Local` reads — are redirected onto the frame in the same walk.
    let mut body = mem::take(&mut program.functions[idx].body);
    rewrite::RefRewriter {
        layout: &layout,
        ids,
        current_span: span,
    }
    .run(&mut body);

    // 3b. Record what the frame owns and null each field at its releases — in
    //     the body and in the raising nodes' unwind-cleanup lists — while a
    //     release and its null are still adjacent (`release_nulling`'s `//!`).
    let slots = FrameSlots::of(layout.type_id);
    let mut released = release_nulling::run(&mut body, slots, ids);

    // The fields the descriptor frees unconditionally — the `owns_ffi_string`
    // locals — are the ones a `throw` must clear from the frame as it hands them
    // to its exception, or the teardown frees the buffer under the caught
    // exception. A field with a release statement keeps the omission path
    // (`handed_on_fields`), so only these are cleared here.
    let sole_owned: HashSet<u32> = layout.sole_owned_fields.iter().map(|d| d.field).collect();
    ThrownFields {
        owned: &sole_owned,
        slots,
    }
    .null_in(&mut body, ids, &mut program.functions[idx]);
    // A release behind a departure flag stays filed when the flag's set clears
    // the slots the value leaves (`departure_hoist`'s `//!`).
    let flags = FlagClasses::of(&body, slots, &program.functions[idx].locals, &layout.locals);
    let copies = CopyComponents::of(&body, slots);
    let departures = Departures {
        slots,
        flags: &flags,
        copies: &copies,
    }
    .clear_in(&mut body, ids, &mut program.functions[idx]);
    let handed_on = release_nulling::handed_on_fields(&body, slots, &flags, &copies, &departures);
    released.retain_fields(|field| !handed_on.contains(&field));

    // The layout's fields have no release in the body to find.
    let mut frame_drops = mem::take(&mut layout.sole_owned_fields);
    frame_drops.extend(released.values);

    // 3c. An argument moved into the frame is the frame's to release only when
    //     the callee's result cannot name it. A result that may alias an
    //     argument (`return h.n;`) leaves that argument with its caller, who
    //     keeps and releases it, so the frame files no drop for it — the Lent
    //     rule `drop_insertion::bindings::moved_out` reads from the same predicate at the
    //     call site, and the reason the two must agree: a field both the caller
    //     and the teardown release is freed twice.
    if !result_may_borrow_arguments(&program.functions[idx].return_type, result_hands_over) {
        frame_drops.extend(layout.moved_in_param_drops(
            &program.functions[idx].params,
            &handed_on,
            &program.stdlib_handle_classes,
        ));
    }
    let frame_drops = AsyncFrameDrop::one_per_field(frame_drops);
    let array_drops = AsyncFrameArrayDrop::one_per_field(released.arrays);

    // 4. Split at the awaits and assemble the dispatch machine.
    let machine = segments::build_machine(span, body.stmts, &mut layout, program, ids, errors);

    // 5. Signature: `i64 resume(frame*)`.
    let f = &mut program.functions[idx];
    f.body = machine;
    f.params = vec![HirParameter {
        id: ASYNC_FRAME_PARAM_ID,
        name: ASYNC_FRAME_PARAM_NAME.to_string(),
        ty: HirType::HeapOwned(Box::new(HirType::User(layout.type_id))),
        span: synth(span),
        ..HirParameter::default()
    }];
    f.set_effective_return_type(HirType::I64);

    // Read before the freshness stamp below is erased.
    let result_drop = if result_hands_over {
        AsyncDropKind::of_value(&f.return_type, &program.stdlib_handle_classes)
    } else {
        None
    };

    // The freshness proof was about the declared return, and the machine
    // emits a resume code in its place: kept, it puts `noalias` on an `i64`,
    // which LLVM rejects. `drop_insertion` read it before this pass ran, so
    // the caller loses nothing.
    f.set_returns_fresh_alloc(Stamped::conservative(false));
    f.set_async_frame(Some(layout.type_id));
    f.set_async_frame_drops(frame_drops);
    f.set_async_array_drops(array_drops);
    f.set_async_result_drop(result_drop);
    layout.type_id
}

/// `true` when the value `f` resolves to is its awaiter's to release — the
/// proof a cancel's release of an unawaited result is kept under.
///
/// The rule a launch's consumer is held to (`hir_analyses::memory::launch_result`),
/// read off `f`'s own stamps: a `Shared<T>` hands over one strong count, a
/// `string` a buffer `returns_owned_string` proved fresh, an owned object one
/// `returns_fresh_alloc` proved fresh. Anything else may alias storage its
/// real owner releases (`return h.n;`), so the cancel leaks it rather than
/// freeing it a second time.
fn hands_result_over(f: &HirFunction) -> bool {
    let value = f.return_type.peel_nullable();
    value.is_strong_refcounted()
        || (matches!(value, HirType::String) && f.returns_owned_string)
        || *f.returns_fresh_alloc
}

/// The frame minted for each async function lowered by [`run`].
#[derive(Default)]
struct AsyncFrames {
    by_function: HashMap<FunctionId, TypeId>,
}

impl AsyncFrames {
    /// The `(class, slot)` index of every frame.
    ///
    /// [`HirProgram::resolve_method`] reads a method target positionally: the
    /// slot is an index into the type's `methods` table. Building the reverse
    /// index once, before the rewrite loop takes `&mut` on the functions, is
    /// what lets a method call site be recognised without re-borrowing the
    /// program inside the walker.
    fn by_method_slot(
        &self,
        program: &HirProgram,
    ) -> HashMap<(TypeId, MethodId), (FunctionId, TypeId)> {
        let mut out = HashMap::new();
        for (tid, def) in program.types.iter() {
            // The same arms `HirProgram::resolve_method` reads: a trait or an
            // alias holds no method table a call site can index.
            let methods = match def {
                HirTypeDef::Class { methods, .. }
                | HirTypeDef::Exception { methods, .. }
                | HirTypeDef::Struct { methods, .. }
                | HirTypeDef::Enum { methods, .. } => methods,
                HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => continue,
            };
            for (slot, &fid) in methods.iter().enumerate() {
                if let Some(&frame) = self.by_function.get(&fid) {
                    out.insert((*tid, MethodId::new(slot as u32)), (fid, frame));
                }
            }
        }
        out
    }
}

/// Call-site rewriter: a call to an async fn — named by id (a free
/// function) or by class slot (a method, static or not) — becomes a
/// [`HirExprKind::CoroCreate`] of its frame, in a body or in the unwind-cleanup
/// list a raising node carries.
///
/// The expression's type is already `Future<T>` (stamped at call typing), and
/// the arguments travel verbatim: an instance method's receiver is `args[0]` on
/// both sides, because the frame's first field is the `self` parameter it
/// promoted.
struct CallSites<'a> {
    frames: &'a HashMap<FunctionId, TypeId>,
    method_frames: &'a HashMap<(TypeId, MethodId), (FunctionId, TypeId)>,
}

impl CallSites<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }
}

impl HirVisitMut for CallSites<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        self.rewrite_unwind_cleanups(expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let (resume, frame_type) = match call.target {
            HirCallTarget::Function(fid) => match self.frames.get(&fid) {
                Some(&frame) => (fid, frame),
                None => return,
            },
            HirCallTarget::Method { class, method } => {
                match self.method_frames.get(&(class, method)) {
                    Some(&pair) => pair,
                    None => return,
                }
            }
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => return,
        };
        let args = mem::take(&mut call.args);
        expr.kind = HirExprKind::CoroCreate(HirCoroCreate {
            resume,
            frame_type,
            args,
        });
    }
}

impl CallSites<'_> {
    /// Rewrite the statements a raising node replays on its unwind edge.
    ///
    /// The canonical walker does not descend a node-carried cleanup list, so a
    /// `defer work();` over an async `work` would leave a plain call to
    /// `i64 resume(frame*)`. Both lists a call carries are rewritten.
    fn rewrite_unwind_cleanups(&mut self, expr: &mut HirExpr) {
        let span = expr.span;
        if let HirExprKind::Call(call) = &mut expr.kind {
            let Some(site) = call.effect.site.as_mut() else {
                return;
            };
            let cleanups = &mut site.unwind_cleanups;
            if cleanups.stmts.is_empty() && cleanups.withheld.is_empty() {
                return;
            }
            self.rewrite_stmts(&mut cleanups.stmts, span);
            for level in &mut cleanups.withheld {
                self.rewrite_stmts(&mut level.stmts, span);
            }
            return;
        }
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut_keeping_set(expr) {
            self.rewrite_stmts(cleanups, span);
        }
    }

    fn rewrite_stmts(&mut self, stmts: &mut Vec<HirStmt>, span: Span) {
        let mut block = HirBlock::new(mem::take(stmts), span);
        self.rewrite_block(&mut block);
        *stmts = block.stmts;
    }
}

/// Synthesised-node span: inherits the rewritten source position,
/// tagged as async lowering.
fn synth(from: Span) -> Span {
    Span::Inherited {
        from: from.primary(),
        reason: SyntheticReason::AsyncLowering,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::ScalarSignedness;

    use axle_hir::expr::{HirAwait, HirCallExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind, HirVariableDecl};
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
    use axle_hir::{pretty, visitor};

    use super::*;
    use crate::tests::analyze_code;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> axle_hir_core::ids::HirNodeId {
        HirNodeId::new(0)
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
                unwind: Default::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(awaited),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let sum = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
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
                exactness: Default::default(),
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
            locals: vec![axle_hir::program::HirLocal {
                id: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                span: sp(),
                ..axle_hir::program::HirLocal::default()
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
                HirExprKind::Param(id) if *id != ASYNC_FRAME_PARAM_ID => self.foreign_params += 1,
                HirExprKind::Await(_) => self.awaits += 1,
                HirExprKind::CoroCreate(_) => self.coro_creates += 1,
                _ => {}
            }
            visitor::walk_hir_expr(self, e);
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
        run(&mut p, &mut Vec::new());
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
        run(&mut p, &mut Vec::new());
        let s = scan(&p.functions[0].body);
        assert_eq!(s.locals, 0, "all locals rewritten to frame fields");
        assert_eq!(s.foreign_params, 0, "all params rewritten");
    }

    #[test]
    fn test_async_lowering_call_site_becomes_coro_create() {
        let mut p = two_fn_program();
        run(&mut p, &mut Vec::new());
        let s = scan(&p.functions[0].body);
        assert_eq!(s.coro_creates, 1, "g() rewritten to CoroCreate");
        // The single await survives, re-pointed at the pend slot.
        assert_eq!(s.awaits, 1);
    }

    #[test]
    fn test_async_lowering_frame_struct_layout() {
        let mut p = two_fn_program();
        run(&mut p, &mut Vec::new());
        let tid = p.functions[0].async_frame.expect("frame");
        let HirTypeDef::Struct { name, fields, .. } = p.type_def(tid) else {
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
        use axle_hir::expr::{HirAssignExpr, HirLValue};
        use axle_hir::stmt::HirIfStmt;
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
                unwind: Default::default(),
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
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_await], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(vec![assign_99], sp()))),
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
        run(&mut p, &mut Vec::new());
        let dump = pretty::pretty_hir(&p);
        // The pend slot must exist and the branches must keep their stores.
        assert!(dump.contains("__pend"), "pend slot missing:\n{}", dump);
        assert!(dump.contains("99"), "else-branch store lost:\n{}", dump);
    }

    /// Full-pipeline regression for the `block.result` shape: the body
    /// builder parks a block's trailing expression in `result`, so an
    /// if-branch whose only statement lands there must not lower as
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
    var r : i32 = 0;
    if (flag) {
        r = await double(x);
    } else {
        r = 99;
    }
    return r + 1;
}

fn main() : i32 {
    var a : i32 = await pick(true, 10);
    return a;
}
"#;
        let p = analyze_code(src).expect("must analyze");
        let dump = pretty::pretty_hir(&p);
        assert!(dump.contains("__pend"), "pend slot missing:\n{}", dump);
        assert!(dump.contains("99"), "else-branch store lost:\n{}", dump);
    }

    #[test]
    fn test_async_lowering_sync_fn_untouched() {
        let mut p = two_fn_program();
        p.functions[0].is_async = false;
        // Only g is async now; f's body keeps its Call → CoroCreate
        // rewrite (it calls g) but is not itself a machine.
        run(&mut p, &mut Vec::new());
        assert!(p.functions[0].async_frame.is_none());
        let s = scan(&p.functions[0].body);
        assert_eq!(s.coro_creates, 1);
        assert!(s.locals > 0, "sync body keeps its locals");
    }

    /// `add_pend_slot` must push the field into the frame struct for each
    /// await site. After lowering an async fn with one suspension the frame
    /// has exactly the expected number of fields: __state + param + local +
    /// one pend slot = 4.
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
        run(&mut p, &mut Vec::new());
        let tid = p.functions[0]
            .async_frame
            .expect("async frame must be stamped");
        let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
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
    /// the frame. Verifies the sequential invariant that `next_index`
    /// increments strictly after each successful push.
    #[test]
    fn test_async_lowering_add_pend_slot_contiguous_indices() {
        use axle_hir::expr::{HirCallExpr, HirCallTarget};
        use axle_hir::stmt::{HirStmtKind, HirVariableDecl};
        // Build a program with TWO awaits in sequence.
        let mut p = two_fn_program();
        // Replace f's body with: let r0 = await g(); let r1 = await g(); return r0 + r1;
        let make_await = |id_offset: u32| {
            let g_call = HirExpr::new(
                HirNodeId::new(id_offset),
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
                HirNodeId::new(id_offset + 1),
                sp(),
                HirType::I32,
                HirExprKind::Await(axle_hir::expr::HirAwait {
                    future: Box::new(g_call),
                    unwind: Default::default(),
                }),
            )
        };
        let decl0 = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r0".to_string(),
                ty: HirType::I32,
                init: Some(make_await(10)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let decl1 = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "r1".to_string(),
                ty: HirType::I32,
                init: Some(make_await(20)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(30),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            ))),
            sp(),
        );
        // Add a second local to the function.
        p.functions[0].locals.push(axle_hir::program::HirLocal {
            id: LocalId::new(1),
            name: "r1".to_string(),
            ty: HirType::I32,
            span: sp(),
            ..axle_hir::program::HirLocal::default()
        });
        p.functions[0].body = HirBlock::new(vec![decl0, decl1, ret], sp());
        run(&mut p, &mut Vec::new());
        let tid = p.functions[0]
            .async_frame
            .expect("async frame must be stamped");
        let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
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

    /// An `await` in a value position — here a ternary branch — is NOT
    /// hoisted by `normalize` (it would break short-circuit / evaluation
    /// order). It stays inline, reaches `lower_compound::other =>`, and is
    /// kept verbatim. It therefore creates NO `__pend` slot: only
    /// segmented (statement-position) awaits do.
    #[test]
    fn test_async_lowering_await_in_ternary_stays_inline() {
        // `cond ? (await fetch(3)) : 0` is the only await in `pick` — it is
        // in value position, so it must remain an inline `Await` with no
        // pend slot allocated for it.
        let src = r#"
async fn fetch(k : i32) : i32 {
    await Async::sleep(0);
    return k * 2;
}

async fn pick(flag : bool) : i32 {
    var r : i32 = flag ? (await fetch(3)) : 0;
    return r;
}

fn main() : i32 {
    return await pick(true);
}
"#;
        let p = analyze_code(src).expect("must analyze");
        let dump = pretty::pretty_hir(&p);
        // The inline await survives in `pick`.
        assert!(dump.contains("await"), "inline await lost:\n{}", dump);
        // No async frame in the program carries a __pend slot — the only
        // awaits are `pick`'s inline ternary await and `fetch`'s segmented
        // `Async::sleep`. `fetch` segments its sleep (one pend), but
        // `pick`'s ternary await must NOT add one of its own.
        let pick = p
            .functions
            .iter()
            .find(|f| f.name == "pick")
            .expect("pick fn");
        let tid = pick.async_frame.expect("pick is async");
        let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
            panic!("frame must be a Struct");
        };
        let pend_in_pick = fields
            .iter()
            .filter(|f| f.name.starts_with("__pend"))
            .count();
        assert_eq!(
            pend_in_pick, 0,
            "ternary inline await must NOT allocate a pend slot in pick: {:?}",
            fields
        );
    }

    /// `await f(await g())` — the nested inner await is hoisted *before*
    /// the outer one (`normalize::hoist_in_expr` recurses into the future
    /// expression first), so the inner `__aw` temp gets the lower id and
    /// its declaration lands ahead of the outer's. This locks the
    /// documented innermost-first evaluation order.
    #[test]
    fn test_async_lowering_nested_await_hoist_order() {
        let mut ids = NodeIdAllocator::new(0);
        // `f`'s body is `return await wrap(await g());` — a nested await in
        // the future expression of an outer await:
        //   Return( Await( Call(wrap, [ Await(Call(g)) ]) ) )
        use axle_hir::expr::{HirAwait, HirCallExpr};
        use axle_hir::program::HirFunction;
        use axle_hir::stmt::{HirStmt, HirStmtKind};

        let inner_g = HirExpr::new(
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
        let inner_await = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(inner_g),
                unwind: Default::default(),
            }),
        );
        // wrap(inner_await) — wrap is async fn id 2, returns Future<i32>.
        let wrap_call = HirExpr::new(
            node(),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(2)),
                args: vec![inner_await],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let outer_await = HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(wrap_call),
                unwind: Default::default(),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(outer_await)), sp());

        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            return_type: HirType::I32,
            body: HirBlock::new(vec![ret], sp()),
            span: sp(),
            ..Default::default()
        });
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "g".to_string(),
            is_async: true,
            return_type: HirType::I32,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        p.push_function(HirFunction {
            id: FunctionId::new(2),
            name: "wrap".to_string(),
            is_async: true,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "x".to_string(),
                ty: HirType::I32,
                ..HirParameter::default()
            }],
            return_type: HirType::I32,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        // Drive only the normalize step on f so we can read the hoisted
        // `__aw` declaration order directly off the body.
        normalize::run(&mut p.functions[0], &mut ids);

        // Collect the `__aw` temp declarations in body order.
        let mut aw_ids: Vec<u32> = Vec::new();
        for stmt in &p.functions[0].body.stmts {
            if let HirStmtKind::VariableDecl(d) = &stmt.kind {
                if d.name.starts_with("__aw") {
                    aw_ids.push(d.local.0);
                }
            }
        }
        assert_eq!(
            aw_ids.len(),
            2,
            "two awaits must each hoist into their own __aw decl: {:?}",
            p.functions[0].body.stmts
        );
        // Innermost (g) hoists first → lower id, declared before the outer.
        assert!(
            aw_ids[0] < aw_ids[1],
            "inner await must hoist before outer (innermost-first): {:?}",
            aw_ids
        );
    }

    /// A `string` local handed to a `throw`'s exception on one path is still
    /// the coroutine frame's to release on the path that does not throw.
    ///
    /// The FFI-string analysis keeps the flag for an `async` body — the frame
    /// teardown owns the release, and `async_lowering` clears the slot as the
    /// throw hands the buffer on — so the local reaches `async_frame_drops`.
    /// Without that relaxation the analysis reads the exception allocation as
    /// an ordinary escape and drops the flag, and the descriptor names only the
    /// object field: the buffer leaks on every call.
    ///
    /// `safe` (same local, no `throw`) is the control — the entry it has always
    /// had must survive, or a fix that merely dropped every handed-on field
    /// would pass `outer` and leak `safe`.
    #[test]
    fn test_async_lowering_string_handed_to_throw_is_recorded() {
        // A stdlib exception, not a user `exception`: the `analyze_code`
        // harness carries the stdlib metadata but not the CLI's prelude that
        // registers the base `Exception` a user declaration would extend, so a
        // declared `exception Boom` fails E0014 here. `RuntimeException` is
        // resolved by name, exactly as `tests::same_frame_try_release` does.
        let src = r#"
use std::concurrent::Async;

async fn outer(fail : bool, tag : string) : i32 ! RuntimeException {
    let label : string = tag + "!";
    await Async::sleep(1);
    if (fail) {
        throw RuntimeException(label);
    }
    return label.length;
}

async fn safe(tag : string) : i32 {
    let label : string = tag + "!";
    await Async::sleep(1);
    return label.length;
}

fn main() : i32 {
    var f : Future<i32> = outer(false, "x");
    let g : Future<i32> = safe("y");
    try {
        var a : i32 = await f;
        var b : i32 = await g;
        return a + b - 4;
    } catch e : RuntimeException {
        return 7;
    }
}
"#;
        let p = analyze_code(src).expect("must analyze");
        for name in ["outer", "safe"] {
            let f = p
                .functions
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("{name} must be analysed"));
            let tid = f.async_frame.unwrap_or_else(|| panic!("{name} is async"));
            let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
                panic!("frame must be a Struct");
            };
            // The `label` local, by name: `tag` is also a `String` frame field
            // (the moved-in parameter), so the first `String` field is the
            // parameter, not the local the test is about.
            let label_field = fields
                .iter()
                .position(|field| field.name == "label")
                .unwrap_or_else(|| panic!("{name}'s frame must hold the `label` local"));
            assert_eq!(
                fields[label_field].ty,
                HirType::String,
                "{name}: `label` must be the String local",
            );
            assert!(
                f.async_frame_drops
                    .iter()
                    .any(|d| d.field == label_field as u32 && d.kind == AsyncDropKind::String),
                "{name}: the owned string local must reach the teardown descriptor: {:?}",
                f.async_frame_drops
            );
        }
    }

    /// A local sema flagged `owns_ffi_string` in an async fn must reach
    /// `async_frame_drops` at its frame-field index. The frame teardown is its
    /// *sole* releaser — nothing in the body frees it — so a missed entry
    /// leaks and a drifted index releases a non-pointer field (corruption).
    ///
    /// It is also the half `release_nulling` cannot find: that walker's
    /// evidence is a release statement in the body, and this field has none.
    ///
    /// The `ffi_string_ownership` row of the blocking table sets
    /// `HirLocal::owns_ffi_string` before `lower_async`, so by frame
    /// synthesis the flag is already on the local. This unit test models
    /// that ordering by stamping the flag on the local directly, then
    /// drives `async_lowering::run` and checks the frame records the field.
    #[test]
    fn test_async_lowering_owned_string_field_recorded() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::expr::{HirAwait, HirCallExpr};
        use axle_hir::program::HirFunction;
        use axle_hir::stmt::{HirStmt, HirStmtKind};

        let mut p = HirProgram::new();

        // Async fn `f` with a String local `s` that owns its FFI buffer and
        // lives across an `await g()`:
        //   let s : string = <owned>;   (owns_ffi_string = true)
        //   let r : i32 = await g();
        //   return r;
        let owned_init = HirExpr::new(
            node(),
            sp(),
            HirType::String,
            // A native String-returning call — the shape ffi_string_ownership
            // would have flagged; here the flag is set on the local directly.
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(2)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let decl_s = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: LocalId::new(0),
                name: "s".to_string(),
                ty: HirType::String,
                init: Some(owned_init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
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
                unwind: Default::default(),
            }),
        );
        let decl_r = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: LocalId::new(1),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(awaited),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                node(),
                sp(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(1)),
            ))),
            sp(),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            return_type: HirType::I32,
            locals: vec![
                axle_hir::program::HirLocal {
                    id: LocalId::new(0),
                    name: "s".to_string(),
                    ty: HirType::String,
                    span: sp(),
                    // The fact the `ffi_string_ownership` row stamps before
                    // `lower_async` reads it.
                    owns_ffi_string: true,
                    ..axle_hir::program::HirLocal::default()
                },
                axle_hir::program::HirLocal {
                    id: LocalId::new(1),
                    name: "r".to_string(),
                    ty: HirType::I32,
                    span: sp(),
                    ..axle_hir::program::HirLocal::default()
                },
            ],
            body: HirBlock::new(vec![decl_s, decl_r, ret], sp()),
            span: sp(),
            ..Default::default()
        });
        // Async callee `g`.
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "g".to_string(),
            is_async: true,
            return_type: HirType::I32,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        // Native String source `cwd` (id 2) — never lowered (native).
        p.push_function(HirFunction {
            id: FunctionId::new(2),
            name: "cwd".to_string(),
            is_native: true,
            return_type: HirType::String,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });

        run(&mut p, &mut Vec::new());

        let f = &p.functions[0];
        // The frame records exactly the `s` local's field index.
        assert_eq!(
            f.async_frame_drops.len(),
            1,
            "the one owned-string local must be recorded: {:?}",
            f.async_frame_drops
        );
        let tid = f.async_frame.expect("f is async");
        let HirTypeDef::Struct { fields, .. } = p.type_def(tid) else {
            panic!("frame must be a Struct");
        };
        let idx = f.async_frame_drops[0].field;
        let field = fields
            .get(idx as usize)
            .expect("recorded owned-string field index must be in range");
        // Frame layout: [0]=__state, [1]=s (String, the owned local).
        assert_eq!(
            field.ty,
            HirType::String,
            "recorded field {idx} must be the String local: {:?}",
            field
        );
        assert_eq!(field.name, "s", "recorded field must be the `s` local");
    }

    /// An unwind list is replayed on the exception path, where a plain call to a
    /// resume machine (`i64 resume(frame*)`) receives the user arguments and
    /// fails LLVM's call verification. The canonical walker does not descend the
    /// lists a raising node carries, so this reads them explicitly and asserts
    /// none still names an async fn. `defer work()` over an async `work` is the
    /// vehicle: the defer's statement lands in the call's replay list.
    #[test]
    fn test_async_lowering_unwind_lists_hold_no_plain_call_to_an_async_fn() {
        let src = r#"
async fn work() : i32 {
    await Async::sleep(0);
    return 1;
}
fn trigger(x : i32) : void ! RuntimeException {
    if (x > 0) { throw RuntimeException("x"); }
}
fn f(x : i32) : i32 ! RuntimeException {
    defer work();
    trigger(x);
    return 0;
}
fn main() : i32 {
    return 0;
}
"#;
        let p = analyze_code(src).expect("must analyze");
        let async_ids: HashSet<FunctionId> = p
            .functions
            .iter()
            .filter(|f| f.is_async)
            .map(|f| f.id)
            .collect();
        assert!(!async_ids.is_empty(), "the fixture must hold an async fn");

        /// A plain `Call` to one of `async_ids` anywhere in `block`.
        struct PlainCall<'a> {
            async_ids: &'a HashSet<FunctionId>,
            found: bool,
        }
        impl HirVisit for PlainCall<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(c) = &e.kind {
                    if let HirCallTarget::Function(fid) = c.target {
                        if self.async_ids.contains(&fid) {
                            self.found = true;
                        }
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        fn names_async(stmts: &[HirStmt], span: Span, async_ids: &HashSet<FunctionId>) -> bool {
            let block = HirBlock::new(stmts.to_vec(), span);
            let mut scan = PlainCall {
                async_ids,
                found: false,
            };
            walk_hir_block(&mut scan, &block);
            scan.found
        }

        struct Lists<'a> {
            async_ids: &'a HashSet<FunctionId>,
            found: bool,
            /// How many stamped lists the walk visited — a fixture with none
            /// proves nothing about the descent.
            visited: usize,
        }
        impl HirVisit for Lists<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let Some(stmts) = unwind::node_unwind_cleanups(e) {
                    self.visited += 1;
                    if names_async(stmts, e.span, self.async_ids) {
                        self.found = true;
                    }
                }
                if let HirExprKind::Call(c) = &e.kind {
                    let withheld = c.effect.unwind_replay().withheld;
                    if !withheld.is_empty() {
                        self.visited += 1;
                        let levels_name_async = withheld
                            .iter()
                            .any(|level| names_async(&level.stmts, e.span, self.async_ids));
                        if levels_name_async {
                            self.found = true;
                        }
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut scan = Lists {
            async_ids: &async_ids,
            found: false,
            visited: 0,
        };
        for f in &p.functions {
            walk_hir_block(&mut scan, &f.body);
        }
        assert!(
            scan.visited > 0,
            "the fixture must stamp at least one unwind list, or the descent is untested"
        );
        assert!(
            !scan.found,
            "an unwind list still holds a plain call to an async fn"
        );
    }

    /// The `__pend` slot names of the named async function's frame, in layout order.
    fn pend_slot_names(p: &HirProgram, function: &str) -> Vec<String> {
        let frame_ty = crate::tests::user_fn(p, function)
            .async_frame
            .expect("the function is lowered to a machine");
        let HirTypeDef::Struct { fields, .. } = p.type_def(frame_ty) else {
            panic!("a coroutine frame is a struct");
        };
        fields
            .iter()
            .filter(|field| field.name.starts_with("__pend"))
            .map(|field| field.name.clone())
            .collect()
    }

    /// An `else if` whose condition awaits is a suspension in the else arm. The
    /// normaliser hoists that await ahead of the `else if`, and the `else if`
    /// statement itself must come through the hoist whole, with its body.
    #[test]
    fn test_async_lowering_else_if_await_condition_keeps_its_branch_body() {
        let src = r#"
async fn truthy() : bool {
    await Async::sleep(0);
    return true;
}

async fn pick(a : bool) : i32 {
    var r : i32 = 0;
    if (a) {
        r = 11;
    } else if (await truthy()) {
        r = 77;
    }
    return r;
}

fn main() : i32 {
    return await pick(false);
}
"#;
        let p = analyze_code(src).expect("must analyze");
        let dump = pretty::pretty_hir(&p);
        assert!(dump.contains("77"), "the else-if body was lost:\n{dump}");
        assert_eq!(
            pend_slot_names(&p, "pick").len(),
            1,
            "the else-if's await is one suspension"
        );
    }

    /// The control for the test above: an `else if` whose condition is await-free
    /// and whose body awaits already segments, and is the only suspension in
    /// `pick`.
    #[test]
    fn test_async_lowering_else_if_await_body_segments_with_one_pend_slot() {
        let src = r#"
async fn double(x : i32) : i32 {
    await Async::sleep(0);
    return x * 2;
}

async fn pick(a : bool, x : i32) : i32 {
    var r : i32 = 0;
    if (a) {
        r = 1;
    } else if (a) {
        r = await double(x);
    }
    return r;
}

fn main() : i32 {
    return await pick(false, 3);
}
"#;
        let p = analyze_code(src).expect("must analyze");
        assert_eq!(pend_slot_names(&p, "pick").len(), 1);
    }

    /// Awaits on both arms of an `if` each get their own pend slot: the two
    /// suspensions resume in different arms, so their slots must not share a name.
    #[test]
    fn test_async_lowering_two_branch_awaits_allocate_distinct_pend_slots() {
        let src = r#"
async fn double(x : i32) : i32 {
    await Async::sleep(0);
    return x * 2;
}

async fn triple(x : i32) : i32 {
    await Async::sleep(0);
    return x * 3;
}

async fn pick(flag : bool, x : i32) : i32 {
    var r : i32 = 0;
    if (flag) {
        r = await double(x);
    } else {
        r = await triple(x);
    }
    return r + 1;
}

fn main() : i32 {
    return await pick(true, 10);
}
"#;
        let p = analyze_code(src).expect("must analyze");
        const BRANCH_AWAITS: usize = 2;
        let names = pend_slot_names(&p, "pick");
        let mut distinct = names.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            names.len(),
            BRANCH_AWAITS,
            "one pend slot per branch await: {names:?}"
        );
        assert_eq!(
            distinct.len(),
            BRANCH_AWAITS,
            "the slots carry distinct names: {names:?}"
        );
    }
}
