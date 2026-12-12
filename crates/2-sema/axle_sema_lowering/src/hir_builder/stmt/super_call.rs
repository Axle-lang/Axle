//! `super(args)` — resolves the base-class constructor the call reaches and
//! stamps it on the node, so codegen reads the field instead of re-walking the
//! `constructors` index per site.
//!
//! Every way the resolution can fail is a program the user must fix, and each
//! earns its own diagnostic at the `super(...)` span: no enclosing class
//! (E0001), a class with no base (E0040), a base chain with no constructor
//! anywhere on it (E0041). Nothing is left for codegen to report.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::HirExpr;
use axle_hir::program::HirTypeDef;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirSuperCall};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::expr::coerce::slot_fit;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::mem::ctor_check::{self, CtorChoice};
use crate::hir_builder::expr::mem::value_gestures;

pub(crate) fn super_call(ctx: &mut LowerCtx, args: &[AstExpression], span: Span) -> HirStmt {
    // The body lowerer pins `current_class` for every method and constructor
    // body and `with_self` injects `current_self_param`; a free function has
    // neither, and there is no base chain to resolve against.
    if ctx.fn_ctx.current_class.is_none() || ctx.fn_ctx.current_self_param.is_none() {
        let found = if ctx.fn_ctx.current_class.is_none() {
            "free function (no enclosing class)"
        } else {
            "method without `self` binding"
        };
        ctx.err(SemanticError::super_call_outside_method(found, span));
    }
    let mut hir_args: Vec<HirExpr> = args
        .iter()
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    let arg_types: Vec<HirType> = hir_args.iter().map(|a| a.ty.clone()).collect();
    let base_ctor = match resolve_super_target(ctx, &arg_types) {
        SuperTarget::Ctor(ctor_fid) => {
            super_arg_check(ctx, ctor_fid, &mut hir_args, span);
            Some(ctor_fid)
        }
        // E0001 reported the enclosing scope, above.
        SuperTarget::NotInAClass => None,
        SuperTarget::NoBase { class } => {
            let class = ctx.pretty_type(&HirType::User(class));
            ctx.err(SemanticError::super_in_class_without_base(&class, span));
            None
        }
        SuperTarget::NoCtorOnChain { base } => {
            let base = ctx.pretty_type(&HirType::User(base));
            ctx.err(SemanticError::super_base_has_no_constructor(&base, span));
            None
        }
        SuperTarget::Ambiguous { class, candidates } => {
            let name = ctx.pretty_type(&HirType::User(class));
            let rendered = ctor_check::render_candidates(ctx, class, &candidates);
            ctx.err(SemanticError::ambiguous_constructor(&name, &rendered, span));
            None
        }
    };
    HirStmt::new(
        HirStmtKind::SuperCall(HirSuperCall {
            args: hir_args,
            base_ctor,
        }),
        span,
    )
}

/// Validate `super(args)` against the base ctor signature, skipping the
/// implicit `self` slot at index 0 and routing each user arg through
/// `HirExpr::widen_into` so width-mismatched numerics land as `HirCast`
/// rather than raw under-typed values. Arity mismatches emit E0006, mirroring
/// `check_call_signature` on free-function calls, and the call-site grants are
/// judged against the base constructor's parameters.
fn super_arg_check(
    ctx: &mut LowerCtx,
    base_ctor: FunctionId,
    args: &mut [HirExpr],
    call_span: Span,
) {
    let Some(func) = ctx.program.functions.get(base_ctor.0 as usize) else {
        return;
    };
    let param_types: Vec<HirType> = func.params.iter().skip(1).map(|p| p.ty.clone()).collect();
    if param_types.len() != args.len() {
        ctx.err(SemanticError::wrong_argument_count(
            param_types.len(),
            args.len(),
            call_span,
        ));
        return;
    }
    for (arg, pty) in args.iter_mut().zip(param_types.iter()) {
        if slot_fit::fit_to_declared_slot(ctx, arg, pty).settles_assignability() {
            continue;
        }
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            ctx.err_argument_mismatch(&arg.ty, pty, arg.span);
            continue;
        }
        // A bounded parameter is laid out as its base integer; the window is what
        // `hold_to_window` holds the argument to, last.
        arg.widen_into(ctx.node_ids(), pty.peel_bounds());
        calls::signature::hold_to_window(ctx, arg, pty);
    }
    // The base constructor's parameters claim their rights as any callee's do,
    // so `super(mut reg)` and `super(own c)` are held to them like a call.
    ctx.value_gestures.grants.reach_arguments(args);
    value_gestures::check_arguments(ctx, base_ctor, args);
}

/// What a `super(args)` site resolves to — the constructor to call, or the
/// link of the base chain that is missing.
///
/// The miss is a named variant rather than a `None` because the caller reports
/// a *different* diagnostic for each, and a collapsed `None` would have to
/// recover which one it was.
enum SuperTarget {
    /// The base constructor the call reaches.
    Ctor(FunctionId),
    /// No enclosing class — E0001's case, reported by the caller before this.
    NotInAClass,
    /// The enclosing class declares no base.
    NoBase { class: TypeId },
    /// No class from the base up the chain declares a constructor.
    NoCtorOnChain { base: TypeId },
    /// Several base constructors accept the arguments — reported as E0774.
    Ambiguous {
        /// The class on the chain that declares the candidates.
        class: TypeId,
        /// Every candidate that accepts the arguments.
        candidates: Vec<FunctionId>,
    },
}

/// Resolve the base-class constructor for a `super(args)` site, against the
/// constructor **set** of the nearest class on the base chain that declares one
/// (`super` over a class with several constructors resolves by arity, then by
/// argument types, exactly as `new` does).
fn resolve_super_target(ctx: &LowerCtx, arg_types: &[HirType]) -> SuperTarget {
    let Some(current_class) = ctx.fn_ctx.current_class else {
        return SuperTarget::NotInAClass;
    };
    let base = match ctx.program.types.get(current_class.0 as usize) {
        Some((_, HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. })) => *base,
        _ => None,
    };
    let Some(base) = base else {
        return SuperTarget::NoBase {
            class: current_class,
        };
    };
    // The constructor may live on a distant ancestor: `method_tables` holds only
    // declared methods, so the climb continues until a class with `__ctor`
    // registered (exception roots synthesise a real one, so `super(message)` on a
    // user exception resolves the base `Exception` ctor like any base). The climb
    // is bounded by `MAX_INHERITANCE_DEPTH`, the sibling base-chain walks' cap: a
    // cycle earns E0032, but that pass never severs the cyclic `base` link and
    // body lowering still runs — unbounded, this loop spins forever instead of
    // bottoming out on the cycle already rejected.
    let Some((decl_class, candidates)) = ctx.program.base_chain(base).find_map(|c| {
        let candidates = ctor_check::ctor_candidates_of(ctx, c);
        (!candidates.is_empty()).then_some((c, candidates))
    }) else {
        return SuperTarget::NoCtorOnChain { base };
    };
    match ctor_check::choose_ctor(ctx, &candidates, arg_types) {
        // A miss still names a representative, so `super_arg_check` reports the
        // arity or the argument mismatch against it.
        CtorChoice::Unique(fid) | CtorChoice::ArityMismatch(fid) | CtorChoice::NoMatch(fid) => {
            SuperTarget::Ctor(fid)
        }
        CtorChoice::Ambiguous(candidates) => SuperTarget::Ambiguous {
            class: decl_class,
            candidates,
        },
    }
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;

    use axle_ast::expression::{Expression, ExpressionKind};

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const BASE_WITH_WINDOW: &str = "class Base {\n\
        pub v : i32<0..28>;\n\
        constructor(w : i32<0..28>) { self.v = w; }\n\
        }\n";

    #[test]
    fn test_super_call_unknown_argument_into_a_bounded_parameter_is_refused() {
        let source = format!(
            "{BASE_WITH_WINDOW}class Child extends Base {{\n\
             constructor(x : i32) {{ super(x); }}\n\
             }}\n\
             fn main() : i32 {{ let c = new Child(9); return c.v; }}\n"
        );
        assert_eq!(refusals(&source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_super_call_guarded_argument_into_a_bounded_parameter_is_accepted() {
        let source = format!(
            "{BASE_WITH_WINDOW}class Child extends Base {{\n\
             constructor(x : i32) {{ super(x.min(27).max(0)); }}\n\
             }}\n\
             fn main() : i32 {{ let c = new Child(9); return c.v; }}\n"
        );
        assert!(accepts(&source));
    }

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn super_call_forwards_args() {
        let mut ctx = LowerCtx::new();
        let a = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = super_call(&mut ctx, &[a], sp());
        let HirStmtKind::SuperCall(HirSuperCall { args, .. }) = s.kind else {
            panic!();
        };
        assert_eq!(args.len(), 1);
    }

    #[test]
    fn super_call_outside_method_emits_diagnostic() {
        // A bare `LowerCtx` has no `current_class` / `current_self_param`,
        // so `super(...)` is outside any method — a typed diagnostic must
        // fire instead of deferring to codegen's `unsupported` path.
        let mut ctx = LowerCtx::new();
        let _ = super_call(&mut ctx, &[], sp());
        assert!(
            !ctx.errors.is_empty(),
            "super() outside a method must emit a diagnostic"
        );
        assert!(
            ctx.errors
                .iter()
                .any(|e| e.message.contains("free function") || e.message.contains("class")),
            "the diagnostic must explain the missing class context, got {:?}",
            ctx.errors
        );
    }
}
