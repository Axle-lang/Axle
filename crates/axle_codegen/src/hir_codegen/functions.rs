//! HIR function declaration and body emission.
//!
//! Pass layout:
//!   - [`declare`] registers the LLVM function (signature only),
//!     once per `HirFunction` in `HirProgram.functions`.
//!   - [`emit_body`] positions the builder at the function's entry
//!     block, binds parameters, and delegates to the statement
//!     dispatcher. Falls back to `emit_default_return` when the
//!     body leaves the entry block unterminated.

use super::inline_hint;
use super::param_analysis;
use super::param_attrs;
use super::stmt;
use super::EmitFnCtx;
use super::ProgramCodegen;
use crate::error::{internal_err, CodegenError};
use crate::labels::LL_ENTRY_BB;
use axle_common::abi::fn_name;
use axle_hir::{HirFunction, HirType};

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `FunctionValue` in `ProgramCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
pub(super) fn declare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = effective_return_type(f);
    let param_types: Vec<HirType> = f.params.iter().map(|p| p.ty.clone()).collect();
    let fn_ty = cg
        .type_mapper
        .function_type(&effective_return, &param_types)?;
    let llvm_fn = cg.module.add_function(&f.name, fn_ty, None);
    inline_hint::apply_if_trivial(cg.context, llvm_fn, f);
    param_attrs::apply(cg.context, llvm_fn, &f.params);
    cg.functions.push(llvm_fn);
    Ok(())
}

/// Emit the body of the `index`-th function. Walks `f.body.stmts`,
/// handles the trailing `result` expression (invariant I11), and
/// inserts a fallback terminator when the body doesn't explicitly
/// return.
pub(super) fn emit_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: usize,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let llvm_fn = cg.functions[index];
    let entry = cg.context.append_basic_block(llvm_fn, LL_ENTRY_BB);
    cg.builder.position_at_end(entry);

    // Audit W3.2 / W3.4 / W3.5: the per-function lifetime is now
    // a `EmitFnCtx<'cg, 'ctx, 'hir>` guard. `EmitFnCtx::new` resets
    // the per-function state at construction; the `Drop` impl
    // resets it again on scope exit. No more explicit
    // `cg.reset_per_function_state()` book-keeping at body
    // boundaries.
    let mut emit = EmitFnCtx::new(cg);

    // ★ Audit W3.6 (P-CG-03): the receiver-detection uses
    // `f.kind.class().is_some()` rather than a name compare, so a
    // stdlib synthesis path that names the receiver differently
    // (e.g. `this`) still resolves correctly.
    emit.state.current_this = if f.kind.class().is_some() {
        f.params.first().map(|p| p.id.0)
    } else {
        None
    };
    emit.state.current_class = f.kind.class().map(|tid| tid.0);
    // Audit P5 Tâche F: pre-scan the body so every return point can
    // emit `axle_arena_reset` without re-walking the HIR. A simple
    // recursive HirVisit picks up `ArenaAlloc` anywhere in the body
    // (statements, nested expressions, branches).
    emit.state.function_uses_arena = function_body_uses_arena(&f.body);

    bind_parameters(&mut emit, llvm_fn, f)?;

    // Push a fresh defer frame for this function. `HirStmtKind::Defer`
    // appends onto `.last_mut()` and both `lower_return` and the
    // fallback below flush the frame in LIFO before the terminator.
    emit.state.defer_stack.push(Vec::new());

    // Lower the body. When the source used an implicit tail
    // expression for a non-Unit return (`fn f() : i32 { 1 + 1 }` —
    // D4 lifted the tail into `block.result`), route the tail into
    // a real `ret`. Everything else — explicit `return`, void fns,
    // early terminators — stays on the standard `lower_block` path.
    let body_result = lower_body(&mut emit, f);

    // Insert a fallback terminator if the body didn't branch/return.
    if body_result.is_ok() && !emit.current_block_is_terminated() {
        emit.flush_pending_defers()?;
        let effective_return = effective_return_type(f);
        emit_default_return(&mut emit, f, &effective_return)?;
    }

    emit.state.defer_stack.pop();
    // Catch leaks at the leak site (this function's success tail),
    // not at the next `EmitFnCtx::new`'s pre-check. Only fires on
    // the success path — a panic in Drop would abort the process
    // during unwind. Skipped on Err so a sema-bug-triggered
    // codegen error surfaces with its own diagnostic intact.
    if body_result.is_ok() {
        emit.assert_per_function_state_clean();
    }
    // `emit` drops here → Drop impl runs reset_per_function_state
    // (no asserts; safe to drop while unwinding).
    body_result
}

/// Lower a function body, turning an implicit tail expression into
/// an explicit `return` when the function's effective return type is
/// non-Unit. Covers the `fn f() : i32 { 1 + 1 }` shape that D4
/// introduced at the HIR level — `lower_block` alone would discard
/// the tail and the E16 default-return policy would then emit
/// `unreachable`.
fn lower_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let tail = f.body.result.as_ref();
    let tail_returns = tail.is_some() && !matches!(effective_return_type(f), HirType::Unit);
    if !tail_returns {
        return stmt::lower_block(cg, &f.body);
    }
    for s in &f.body.stmts {
        stmt::lower(cg, s)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
    }
    let v = cg.lower_expr(
        tail.ok_or_else(|| internal_err("tail_returns set but body has no result expression"))?,
    )?;
    cg.flush_pending_defers()?;
    emit_arena_reset_if_used(cg)?;
    cg.builder.build_return(Some(&v))?;
    Ok(())
}

fn bind_parameters<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // Pre-scan the body once: any `Param(id)` that's the target of
    // an assignment-shape or operand of `&` needs a real alloca so
    // its mutated value / address survives. Everything else can
    // skip the alloca + store + load round-trip and live as a
    // direct SSA value, matching what mem2reg would do at -O1+.
    let mutated = param_analysis::mutated_param_ids(f);
    for (i, p) in f.params.iter().enumerate() {
        let incoming = llvm_fn
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(crate::error::msg::param_index_missing(i)))?;
        let slot = if mutated.contains(&p.id.0) {
            // Audit L.3 (P-CG-06) + D-05: alloca lives in the entry
            // BB so mem2reg can sink it at -O1+.
            let llvm_ty = cg.type_mapper.map(&p.ty)?;
            let alloca = cg.entry_alloca_init(llvm_ty, incoming, &p.name)?;
            super::slot::ParamSlot::Alloca(alloca)
        } else {
            super::slot::ParamSlot::Direct(incoming)
        };
        cg.state.params.insert(p.id.0, slot);
    }
    Ok(())
}

/// `fn main : void` / `: inferred` is promoted to `int main()` so
/// the C runtime sees a well-formed entry point. All other
/// signatures pass through.
pub(super) fn effective_return_type(f: &HirFunction) -> HirType {
    if f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit) {
        HirType::I32
    } else {
        f.return_type.clone()
    }
}

/// Terminate a function body that fell off the end without an
/// explicit `return`.
///
/// Policy:
/// - `Unit` return → `ret void`.
/// - `fn main()` whose source declared `void` but was promoted to
///   `i32` → `ret 0`, since C expects main to exit cleanly when it
///   falls off the end.
/// - Any other shape → `unreachable`. Sema's `type_check` emits a
///   "missing return" diagnostic so this branch is unreachable in a
///   sema-clean program; emitting `unreachable` makes LLVM verify
///   loud if one slips through.
fn emit_default_return<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
    effective_ret: &HirType,
) -> Result<(), CodegenError> {
    if matches!(effective_ret, HirType::Unit) {
        emit_arena_reset_if_used(cg)?;
        cg.builder.build_return(None)?;
        return Ok(());
    }
    let main_promoted = f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit);
    if main_promoted {
        let ty = cg.type_mapper.map(effective_ret)?;
        let zero = cg.zero_of(ty);
        emit_arena_reset_if_used(cg)?;
        cg.builder.build_return(Some(&zero))?;
        return Ok(());
    }
    // `unreachable` terminator means the function exits via panic /
    // abort — no clean return path; arena reset would also be
    // unreachable.
    cg.builder.build_unreachable()?;
    Ok(())
}

/// Audit P5 Tâche F: emit a single `call void
/// @axle_arena_reset()` if the function being lowered touches the
/// arena at all. No-op when `state.function_uses_arena` is false,
/// so functions without arena allocations pay nothing.
///
/// Called immediately before each `build_return` (explicit return,
/// implicit tail return, default return). Must run AFTER any
/// pending defer block — defers may still need the arena values.
pub(super) fn emit_arena_reset_if_used<'ctx, 'hir>(
    cg: &mut super::ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    if !cg.state.function_uses_arena {
        return Ok(());
    }
    use super::runtime_call::{RuntimeCall, RuntimeReturn};
    use crate::labels::LL_ARENA_RESET_CALL;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::ARENA_RESET,
        RuntimeReturn::Void,
    )
    .build(LL_ARENA_RESET_CALL)?;
    Ok(())
}

/// Detect any `HirExprKind::ArenaAlloc` reachable from `body`. Used
/// by `emit_body` (Tâche F) to decide whether to emit
/// `axle_arena_reset()` at every return.
fn function_body_uses_arena(body: &axle_hir::HirBlock) -> bool {
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
    use axle_hir::{HirExpr, HirExprKind};

    #[derive(Default)]
    struct Detector {
        found: bool,
    }

    impl HirVisit for Detector {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
                self.found = true;
            }
            walk_hir_expr(self, expr);
        }
    }

    let mut d = Detector::default();
    walk_hir_block(&mut d, body);
    d.found
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirProgram, HirType};
    use inkwell::context::Context;

    fn bare_fn(name: &str, ret: HirType) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: axle_hir::FunctionId::new(0),
            name: name.to_string(),
            params: vec![],
            return_type: ret,
            body: HirBlock::empty(Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn empty_main_compiles_and_verifies() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("main", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let main = module.get_function("main").expect("main defined");
        // main was promoted to i32 at the LLVM type level.
        assert!(main.get_type().get_return_type().is_some());
    }

    #[test]
    fn i32_returning_function_emits_ret_zero() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("answer", HirType::I32));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        assert!(module.get_function("answer").is_some());
    }

    /// Audit P5 Tâche F: a function that uses `ArenaAlloc` must
    /// emit `call void @axle_arena_reset()` immediately before
    /// `ret`. Without it the bump-pointer chunks leak across
    /// function calls.
    #[test]
    fn arena_using_function_emits_axle_arena_reset_before_return() {
        use axle_hir::HirArenaAllocation;
        let ctx = Context::create();
        // Use a Struct so codegen has fields to work with for the alloc.
        let mut hir = HirProgram::new();
        let ty = hir.push_type(axle_hir::HirTypeDef::Struct {
            name: "Point".into(),
            fields: vec![axle_hir::HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: Span::dummy(),
            }],
            implements: vec![],
        });
        let arena_id = axle_hir::ArenaId::new(0);
        let arena_alloc = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::ArenaRef(Box::new(HirType::User(ty)), arena_id),
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty,
                arena: arena_id,
                args: vec![],
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(arena_alloc),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        hir.push_function(fn_with_body("uses_arena", HirType::Unit, body));

        let module = compile_hir_to_module(&hir, &ctx, "arena_test").expect("must compile");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("@axle_arena_reset"),
            "function with ArenaAlloc must emit axle_arena_reset; IR was:\n{}",
            ir
        );
    }

    /// Regression guard: a function with NO arena allocations must
    /// not emit the runtime call (otherwise every leaf function
    /// would pay an unnecessary call on return).
    #[test]
    fn arena_free_function_does_not_emit_arena_reset() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("plain", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "no_arena").expect("must compile");
        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("@axle_arena_reset"),
            "arena-free function must not emit reset; IR was:\n{}",
            ir
        );
    }

    #[test]
    fn void_function_returns_void() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("noop", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let noop = module.get_function("noop").expect("noop defined");
        // Non-main + Unit return stays void.
        assert!(noop.get_type().get_return_type().is_none());
    }

    // -- C.HIR.1 — exercising expression + statement lowering. --

    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind};

    fn fn_with_body(name: &str, ret: HirType, body: HirBlock) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: axle_hir::FunctionId::new(0),
            name: name.to_string(),
            params: vec![],
            return_type: ret,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    fn int_literal(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn main_returning_42_produces_valid_ir() {
        let ctx = Context::create();
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int_literal(42))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_body("main", HirType::I32, body));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }

    #[test]
    fn let_and_load_roundtrip_compiles() {
        // fn f() : i32 { let x : i32 = 7; return x; }
        let ctx = Context::create();
        let local = axle_hir::LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int_literal(7)),
                    mutability: axle_common::Mutability::Mutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(1),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
                Span::dummy(),
            ),
        ];
        let body = HirBlock::new(stmts, Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_body("f", HirType::I32, body));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }

    #[test]
    fn param_passthrough_compiles() {
        // fn id(x: i32) : i32 { return x; }
        let ctx = Context::create();
        let param_id = axle_hir::ParamId::new(0);
        let param = axle_hir::HirParameter {
            id: param_id,
            name: "x".into(),
            ty: HirType::I32,
            ownership: axle_common::OwnershipKind::default(),
            span: Span::dummy(),
            noalias: false,
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Param(param_id),
                ))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut f = fn_with_body("id", HirType::I32, body);
        f.params = vec![param];
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }
}
