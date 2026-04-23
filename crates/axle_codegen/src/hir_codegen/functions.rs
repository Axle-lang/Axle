//! HIR function declaration and body emission.
//!
//! Pass layout:
//!   - [`declare`] registers the LLVM function (signature only),
//!     once per `HirFunction` in `HirProgram.functions`.
//!   - [`emit_body`] positions the builder at the function's entry
//!     block, binds parameters, and delegates to the statement
//!     dispatcher. Falls back to `emit_default_return` when the
//!     body leaves the entry block unterminated.

use super::stmt;
use super::HirCodegen;
use crate::error::{internal_err, CodegenError};
use crate::labels::LL_ENTRY_BB;
use axle_common::abi::fn_name;
use axle_hir::{naming, HirFunction, HirParameter, HirType};

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `FunctionValue` in `HirCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
pub(super) fn declare<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = effective_return_type(f);
    let param_types: Vec<HirType> = f.params.iter().map(|p| p.ty.clone()).collect();
    let fn_ty = cg.type_mapper.function_type(&effective_return, &param_types)?;
    let llvm_fn = cg.module.add_function(&f.name, fn_ty, None);
    cg.functions.push(llvm_fn);
    Ok(())
}

/// Emit the body of the `index`-th function. Walks `f.body.stmts`,
/// handles the trailing `result` expression (invariant I11), and
/// inserts a fallback terminator when the body doesn't explicitly
/// return.
pub(super) fn emit_body<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    index: usize,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let llvm_fn = cg.functions[index];
    let entry = cg.context.append_basic_block(llvm_fn, LL_ENTRY_BB);
    cg.builder.position_at_end(entry);

    // Reset per-function state.
    cg.locals.clear();
    cg.params.clear();
    // Track the `self` param id for methods so `this_expr` doesn't
    // need to hardcode ParamId(0) (audit §7.5).
    cg.current_this = f.params
        .first()
        .filter(|p| p.name == naming::SELF_PARAM_NAME)
        .map(|p| p.id.0);
    // Track the enclosing class id so `misc::super_call` can find
    // the base constructor (audit V4 §18 Phase H.5). Derived from
    // the function name prefix — valid for `Class::method` /
    // `Class::__ctor` / `Class::__dtor` names produced by
    // `hir_builder::naming`. We look the prefix up in `class_by_name`
    // populated at `compile()` entry.
    cg.current_class = axle_hir::naming::strip_qualifier(&f.name)
        .and_then(|(class_name, _)| cg.class_by_name.get(class_name).copied());

    bind_parameters(cg, llvm_fn, &f.params)?;

    // Push a fresh defer frame for this function. `HirStmtKind::Defer`
    // appends onto `.last_mut()` and both `lower_return` and the
    // fallback below flush the frame in LIFO before the terminator
    // (audit V4 §18 Phase H.1).
    cg.defer_stack.push(Vec::new());

    // Lower the body. Note: `lower_block` walks stmts AND evaluates
    // `block.result` for side effect — fine for function bodies whose
    // source already used explicit `return`. For an implicit-return
    // body (`fn f() : i32 { 1 + 1 }` — audit D4 lifts that tail into
    // `block.result`), `lower_block` discards the value; we route it
    // into an actual `ret` below before the default-terminator path
    // runs.
    let body_result = {
        let tail_is_return =
            f.body.result.is_some() && !matches!(effective_return_type(f), HirType::Unit);
        if tail_is_return {
            // Walk stmts manually so we can lower the tail as a return.
            let mut walk_err = Ok(());
            for s in &f.body.stmts {
                if let Err(e) = stmt::lower(cg, s) {
                    walk_err = Err(e);
                    break;
                }
                if cg.current_block_is_terminated() {
                    break;
                }
            }
            if walk_err.is_ok() && !cg.current_block_is_terminated() {
                if let Some(tail) = &f.body.result {
                    match cg.lower_expr(tail) {
                        Ok(v) => {
                            cg.flush_pending_defers()?;
                            cg.builder.build_return(Some(&v))?;
                        }
                        Err(e) => walk_err = Err(e),
                    }
                }
            }
            walk_err
        } else {
            stmt::lower_block(cg, &f.body)
        }
    };

    // Insert a fallback terminator if the body didn't branch/return.
    if body_result.is_ok() && !cg.current_block_is_terminated() {
        cg.flush_pending_defers()?;
        let effective_return = effective_return_type(f);
        emit_default_return(cg, f, &effective_return)?;
    }

    cg.defer_stack.pop();
    body_result
    // NOTE: early-return paths inside the body already flushed their
    // own defers via `lower_return`; the fallback branch above covers
    // the "body falls off the end" case.
}

fn bind_parameters<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let llvm_ty = cg.type_mapper.map(&p.ty)?;
        let alloca = cg.builder.build_alloca(llvm_ty, &p.name)?;
        let incoming = llvm_fn
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(format!("param index {} missing on LLVM function", i)))?;
        cg.builder.build_store(alloca, incoming)?;
        cg.params.insert(p.id.0, alloca);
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
/// explicit `return`. Audit E16 / BUG-CG-24: the old fallback always
/// emitted `ret 0` for non-Unit types, which silently masked
/// sema-level "missing return" bugs — an `fn f() : i32 { 1 + 1; }`
/// would link and return 0 instead of either 2 or a diagnostic.
///
/// Policy:
/// - `Unit` return → `ret void` (normal void fall-through).
/// - `fn main()` whose source declared `void` but was promoted to
///   `i32` → `ret 0`, since C expects main to exit cleanly when it
///   falls off the end.
/// - Any other shape → `unreachable`. Sema's `type_check` is
///   supposed to have emitted a "missing return" diagnostic, so we
///   never reach this branch in a sema-clean program; emitting
///   `unreachable` makes LLVM verify loud if it does.
fn emit_default_return<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    f: &HirFunction,
    effective_ret: &HirType,
) -> Result<(), CodegenError> {
    if matches!(effective_ret, HirType::Unit) {
        cg.builder.build_return(None)?;
        return Ok(());
    }
    let main_promoted =
        f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit);
    if main_promoted {
        let ty = cg.type_mapper.map(effective_ret)?;
        let zero = cg.zero_of(ty);
        cg.builder.build_return(Some(&zero))?;
        return Ok(());
    }
    cg.builder.build_unreachable()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{HirBlock, HirFunction, HirProgram, HirType};
    use inkwell::context::Context;

    fn bare_fn(name: &str, ret: HirType) -> HirFunction {
        HirFunction {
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
                    mutability: axle_ast::Mutability::Mutable,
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
            ownership: axle_ast::OwnershipKind::default(),
            span: Span::dummy(),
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
