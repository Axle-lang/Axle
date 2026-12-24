//! A call whose callee is written as a `::` path.
//!
//! Pipeline role: reached from [`super::free_function::function_call`] when
//! the callee is a `ScopedPath`. Entry: the namespace expression, the leaf
//! name, and the written arguments. Exit: the lowered call, or a diagnostic
//! and an error node.
//!
//! Split from the bare-identifier path because they answer different
//! questions.
//!
//! A bare name is resolved in one namespace; a `::` path is a
//! *sequence* of names that may address four different things — an
//! instantiation's static, a module alias, a dependency crate, or an enum
//! variant — and which one it is is decided by walking the segments. That
//! walk, and the four refusals it can end in, are this file.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::HirExpr;

use super::enum_ctor;
use super::free_function::build_function_call;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::{static_call, CalledMethod};
use crate::hir_builder::expr::primitive_members;
use crate::hir_builder::stdlib_class;

/// A `namespace::name<generic_args>(args)` call as written.
#[derive(Clone, Copy)]
pub(crate) struct ScopedCall<'a> {
    pub(crate) namespace: &'a AstExpression,
    pub(crate) name: &'a str,
    pub(crate) generic_args: &'a [axle_ast::types::AxleType],
    pub(crate) callee: &'a AstExpression,
    pub(crate) args: &'a [AstExpression],
    pub(crate) span: Span,
}

impl ScopedCall<'_> {
    /// Lower `path::name(args)`. A module-qualified or cross-crate function
    /// call is resolved first; otherwise the path is an enum-variant
    /// constructor (`Enum::Variant(args)`). Anything else is not callable.
    pub(crate) fn lower(self, ctx: &mut LowerCtx) -> HirExpr {
        scoped_path_call(ctx, self)
    }
}

fn scoped_path_call(ctx: &mut LowerCtx, call: ScopedCall<'_>) -> HirExpr {
    let ScopedCall {
        namespace,
        name,
        generic_args,
        callee,
        args,
        span,
    } = call;

    // `i8::from(x)`: the head is a type, so the member is looked up on the type
    // and no namespace is resolved.
    if let ExpressionKind::PrimitiveType(primitive) = &namespace.kind {
        return primitive_members::call(ctx, *primitive, name, args, span);
    }

    // `Box<i32>::kindName(…)` — the namespace names an **instantiation**, and
    // an instantiation is the only thing with bodies to call: a template's
    // methods are never emitted, which is what E0759 refuses the argument-less
    // form for. Resolved through the same door a `Box<i32>` annotation goes
    // through, so the call reaches the copy whose bodies exist.
    if !generic_args.is_empty() {
        if let ExpressionKind::Identifier(class_name) = &namespace.kind {
            // Peeled: a class type is `HeapOwned<User(id)>`, and the id is
            // what a static dispatch is keyed on.
            if let Some(instance) =
                stdlib_class::try_instantiate(ctx, class_name, generic_args, span)
                    .and_then(|ty| ty.peel_class_id())
            {
                return static_call::static_method_call(
                    ctx,
                    instance,
                    CalledMethod {
                        method: name,
                        method_span: callee.span,
                        args,
                        span,
                    },
                );
            }
        }

        // The head named no generic class. Fall through: the ordinary path
        // resolution below reports what it is instead, rather than this
        // inventing a second diagnostic for the same name.
    }

    // Rust-style module imports: when the leftmost identifier of the
    // chain is a registered module alias (`use std::math;` → `math`),
    // flatten to `"a::b::c::name"` and resolve against `functions_by_name`
    // (the qualified entries were pre-synthesised by
    // `synthesize_module_namespace`). The cross-crate case mirrors it
    // against a declared dependency's exported functions.
    if let Some(segments) = flatten_scoped_path(namespace, name) {
        let root = &segments[0];
        if ctx.naming.ids.lookup_module_alias(root).is_some() {
            return module_alias_call(ctx, &segments, callee, args, span);
        }
        if let Some(&dep_id) = ctx.crate_ctx.dep_aliases.get(root) {
            return cross_crate_call(ctx, call, dep_id, root, &segments);
        }
    }
    if let Some(call) = enum_ctor::try_path(ctx, namespace, name, args, span) {
        return call;
    }

    // Class static method via `::` — `ClassName::staticMethod(args)`,
    // `Console::println(…)`, `share x`, … When the namespace is a
    // bare identifier naming a class / intrinsic / builtin / vector type,
    // route to the same static dispatch as the `ClassName.method()` dot form.
    // Sits after the enum-variant check so `Enum::Variant` is
    // not mistaken for a (missing) static method.
    if let ExpressionKind::Identifier(class_name) = &namespace.kind {
        if let Some(call) = static_call::static_identifier_call(
            ctx,
            class_name,
            CalledMethod {
                method: name,
                method_span: callee.span,
                args,
                span,
            },
        ) {
            return call;
        }
    }

    // Not an enum variant or static method — diagnose the args, then the
    // bad callee.
    let lowered = convert_expression(ctx, callee);
    ctx.walk_args_for_errors(args);
    ctx.err_not_callable(&lowered);
    ctx.make_error(span, HirType::Error)
}

/// Resolve `alias::…::leaf(args)` against the pre-synthesised qualified
/// function table.
fn module_alias_call(
    ctx: &mut LowerCtx,
    segments: &[String],
    callee: &AstExpression,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let qualified = segments.join("::");
    let Some(fid) = ctx.naming.ids.lookup_function(&qualified) else {
        let unknown = ctx.naming.ids.undefined_function(&qualified, callee.span);
        ctx.err(unknown);
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Error);
    };
    build_function_call(ctx, fid, callee, args, span)
}

/// Resolve `dep::…::leaf(args)` against the declared dependency's exports,
/// rejecting a private or missing item.
fn cross_crate_call(
    ctx: &mut LowerCtx,
    call: ScopedCall<'_>,
    dep_id: axle_hir_core::ids::CrateId,
    root: &str,
    segments: &[String],
) -> HirExpr {
    let ScopedCall {
        callee, args, span, ..
    } = call;
    use crate::hir_builder::exports::CrateItem;
    let item = segments.last().cloned().unwrap_or_default();
    match ctx.crate_ctx.exports.resolve(dep_id, &item) {
        CrateItem::Function(fid) => build_function_call(ctx, fid, callee, args, span),
        CrateItem::Private => {
            ctx.err(SemanticError::crate_item_not_public(
                root,
                &item,
                callee.span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Error)
        }
        _ => {
            ctx.err(SemanticError::crate_item_not_found(
                root,
                &item,
                callee.span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Error)
        }
    }
}

/// Flatten a `ScopedPath` chain (`a::b::c::name`) into its segment
/// list `["a","b","c","name"]`. Returns `None` if any link in the
/// chain is not a bare identifier or another `ScopedPath` — the
/// caller falls back to the existing enum-variant / not-callable
/// diagnostics.
fn flatten_scoped_path(ns: &AstExpression, leaf: &str) -> Option<Vec<String>> {
    let mut segments: Vec<String> = vec![leaf.to_string()];
    let mut current = ns;
    loop {
        match &current.kind {
            ExpressionKind::Identifier(n) => {
                segments.push(n.clone());
                break;
            }
            ExpressionKind::ScopedPath {
                namespace, name, ..
            } => {
                segments.push(name.clone());
                current = namespace;
            }
            _ => return None,
        }
    }
    segments.reverse();
    Some(segments)
}

/// Source-level `::` call refusals: an unknown namespace, a static method and
/// an enum variant that the path names but the type does not declare, and the
/// payload arity of a declared variant.
#[cfg(test)]
mod source_path_tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    /// `Calc::twice` is a declared static method; `Calc::thrice` is not.
    const CALC_CLASS: &str =
        "class Calc { pub static fn twice(n : i32) : i32 { return n * 2; } }\n";

    /// `E::K` takes one payload; `E::Z` does not exist.
    const ENUM_E: &str = "enum E { Q, K(i64) }\n";

    fn assert_refused_with(source: &str, code: ErrorCode) {
        let errs = analyze_code(source).expect_err("the fixture must be refused");
        assert!(
            errs.iter().any(|e| e.code == code),
            "expected {code:?} among {errs:?}"
        );
    }

    fn assert_accepted(source: &str) {
        if let Err(errs) = analyze_code(source) {
            panic!("the fixture must be accepted, got {errs:?}");
        }
    }

    /// A namespace that names no type, module or crate is the one mistake: the
    /// call through it is not reported a second time.
    #[test]
    fn test_call_through_unknown_namespace_is_reported_once() {
        let errors = analyze_code("fn main() : i32 { return Missing::value(); }")
            .expect_err("nothing is named `Missing`");
        let codes: Vec<ErrorCode> = errors.iter().map(|e| e.code).collect();
        assert_eq!(codes, [ErrorCode::E0017], "{errors:?}");
    }

    #[test]
    fn test_static_call_naming_no_declared_method_is_refused() {
        let source = format!("{CALC_CLASS}fn main() : i32 {{ return Calc::thrice(2); }}");
        assert_refused_with(&source, ErrorCode::E0015);
    }

    #[test]
    fn test_static_call_naming_a_declared_method_is_accepted() {
        let source =
            format!("{CALC_CLASS}fn main() : i32 {{ let r : i32 = Calc::twice(2); return r; }}");
        assert_accepted(&source);
    }

    #[test]
    fn test_enum_path_naming_no_variant_is_refused() {
        let source = format!("{ENUM_E}fn main() : i32 {{ let e : E = E::Z(1); return 0; }}");
        assert_refused_with(&source, ErrorCode::E0015);
    }

    #[test]
    fn test_enum_variant_given_too_many_payloads_is_refused() {
        let source = format!("{ENUM_E}fn main() : i32 {{ let e : E = E::K(1, 2); return 0; }}");
        assert_refused_with(&source, ErrorCode::E0001);
    }

    #[test]
    fn test_enum_variant_with_its_declared_payload_is_accepted() {
        let source = format!("{ENUM_E}fn main() : i32 {{ let e : E = E::K(11); return 0; }}");
        assert_accepted(&source);
    }
}
