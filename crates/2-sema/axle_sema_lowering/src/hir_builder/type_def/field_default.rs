//! A struct field's `= <expr>` — and the one property it must have.
//!
//! Pipeline role: called by the struct lowerer at the point the declaration is
//! read, before the layout entry is recorded.
//!
//! Entry: the field's declared default, as source. Exit: either nothing, or
//! **E0760** naming the field.
//!
//! # Why a default has to be constant
//!
//! A struct default is not evaluated at the declaration: it stands in for what the
//! author would otherwise have written inside the literal, so it is lowered **at
//! each literal's site**, in that scope. That is what makes `Point { x: 1 }` mean
//! what `Point { x: 1, y: 0 }` means — and what makes a default that reads a *name*
//! read whatever that name means **there**:
//!
//! ```text
//! let g : i32 = 4;
//! struct S { a : i32 = g; need : i32; }
//! fn far() : i32 { let g : i32 = 99; return S { need: 1 }.a; }   // 99, not 4
//! ```
//!
//! The declaration says one thing and the program does another, with nothing red.
//! A *type* name is the exception: a `::` path or a nested literal spells one that
//! the declaring scope resolved, and [`declaring_scope_of`] carries that reading to
//! the site, where a crate that never imported the type — or declares another under
//! the same name — would otherwise misread it.
//!
//! The same holds for a call: `= mk()` runs once per construction, in the caller's
//! scope, and resolves to whichever `mk` that scope can see.
//!
//! So a default is restricted to expressions whose value does not depend on where
//! they are written: literals, operators over them, a `::` path (which no local can
//! shadow), and a literal of another struct built from those. An **array** literal
//! is admitted on the same terms — settled by its writing, each construction
//! allocates its own buffer, and the struct's synthesised destructor releases it
//! when the value dies. Everything else is refused where it is declared rather than
//! misread at every site.
//!
//! # A class field is a different question, and keeps its freedom
//!
//! A class is built by its constructor; its field default is lowered **there** —
//! one place, one scope, the class's own — so there is no site to disagree with and
//! no name to shadow. `px : i32[] = new i32[8]` stays legal on a class and is
//! refused on a struct, and that asymmetry is the mechanism, not an inconsistency.

use axle_ast::declaration::StructField;
use axle_ast::expression::{Expression, ExpressionKind};
use axle_hir_core::ids::TypeId;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Report **E0760** when `field`'s default is not a constant expression.
///
/// The default is left in place either way: it has already been reported, the
/// program will not be codegen'd, and dropping it would turn one diagnostic at
/// the declaration into a second one (E0743, missing field) at every literal
/// that relied on it.
pub(in crate::hir_builder) fn diagnose_non_constant_default(
    ctx: &mut LowerCtx,
    struct_name: &str,
    field: &StructField,
) {
    let Some(default) = field.default.as_deref() else {
        return;
    };
    if is_constant(default) {
        return;
    }
    let span = default.span;
    ctx.err(SemanticError::struct_field_default_not_constant(
        struct_name,
        &field.name,
        span,
    ));
}

/// The type names a constant default spells, each paired with the type the
/// declaring scope resolves it to.
///
/// A default is lowered at the literal's site, and the site may sit in a crate
/// that never imported what the default names: `Mode::On` written in a library
/// is read by an application that knows `Mode` by no name at all. The pair
/// travels with the struct so the site resolves the name the way the
/// declaration meant it. A name the declaring scope cannot resolve is left out
/// and reported where the site lowers it, as for any unknown type.
pub(in crate::hir_builder) fn declaring_scope_of(
    ctx: &LowerCtx,
    fields: &[StructField],
) -> Vec<(String, TypeId)> {
    let mut spelled = Vec::new();
    for default in fields.iter().filter_map(|f| f.default.as_deref()) {
        settle(default, &mut spelled);
    }
    let mut scope: Vec<(String, TypeId)> = Vec::new();
    for name in spelled {
        let known = scope.iter().any(|(bound, _)| *bound == name);
        if let (false, Some(id)) = (known, ctx.naming.ids.lookup_type(&name)) {
            scope.push((name, id));
        }
    }
    scope
}

/// Whether `expr`'s value is settled by the expression alone.
fn is_constant(expr: &Expression) -> bool {
    settle(expr, &mut Vec::new())
}

/// [`is_constant`], with the type names the expression spells appended to
/// `spelled` on the way.
///
/// Exhaustive by construction: a new [`ExpressionKind`] breaks this match
/// rather than joining the permissive side of it. The direction matters — a
/// shape wrongly refused is a message the author reads, and a shape wrongly
/// admitted is a default that means something different at each site.
fn settle(expr: &Expression, spelled: &mut Vec<String>) -> bool {
    match &expr.kind {
        // Values that are what they are written as.
        ExpressionKind::IntLiteral(_)
        | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::StringLiteral(_)
        | ExpressionKind::CharLiteral(_)
        | ExpressionKind::BoolLiteral(_)
        | ExpressionKind::NullLiteral
        | ExpressionKind::SizeOf(_)
        | ExpressionKind::OffsetOf { .. } => true,

        // The head of `i8.MAX` names a type, which no local binding shadows; the
        // member after it is judged by its own node.
        ExpressionKind::PrimitiveType(_) => true,

        // Operators over constants, which is still a constant. The operands
        // are asked, so `1 + f()` is refused on the call and not on the `+`.
        ExpressionKind::Unary { operand, .. } => settle(operand, spelled),
        ExpressionKind::Binary { left, right, .. } => {
            settle(left, spelled) && settle(right, spelled)
        }
        ExpressionKind::Cast { expr, .. } => settle(expr, spelled),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => settle(condition, spelled) && settle(then_expr, spelled) && settle(else_expr, spelled),

        // `Enum::Variant`, `Class::CONSTANT` — a `::` path names something in
        // a namespace, and no local binding can shadow one. That is the whole
        // reason this is allowed where a bare identifier is not.
        ExpressionKind::ScopedPath { namespace, .. } => is_constant_path(namespace, spelled),

        // A literal of another struct, built from constants. The nested
        // defaults are that struct's own business — they were checked where
        // it was declared.
        ExpressionKind::StructInit {
            name,
            fields,
            spread,
            ..
        } => {
            spelled.push(name.clone());
            spread.is_none() && fields.iter().all(|f| settle(&f.value, spelled))
        }
        ExpressionKind::TupleInit(parts) => parts.iter().all(|part| settle(part, spelled)),

        // Reads a name the *literal's* scope resolves. This is the shape the
        // whole check exists for.
        ExpressionKind::Identifier(_) | ExpressionKind::SelfExpr => false,

        // An array the construction site builds, settled by its writing like any other
        // literal. Each construction allocates its own buffer — a default is evaluated
        // once per literal — and the synthesised destructor releases it when the value
        // dies. `ArrayRepeat` is `T[N]` / `T[N](v)`, whose count sema requires to be a literal.
        ExpressionKind::ArrayInit(elems) => elems.iter().all(|elem| settle(elem, spelled)),
        ExpressionKind::ArrayRepeat { value, count } => {
            settle(value, spelled) && settle(count, spelled)
        }

        // A spread reads a value the site supplies, and an interpolation
        // evaluates what it interpolates — both are the site's, not the
        // declaration's.
        ExpressionKind::Spread(_) | ExpressionKind::StringInterpolation(_) => false,

        // Everything that runs, reads, allocates, suspends, or assigns. Each
        // one either resolves a name in the literal's scope, has an effect
        // that would then happen once per construction, or both.
        ExpressionKind::FieldAccess { .. }
        | ExpressionKind::TupleAccess { .. }
        | ExpressionKind::SafeFieldAccess { .. }
        | ExpressionKind::IndexAccess { .. }
        | ExpressionKind::NamedArg { .. }
        | ExpressionKind::FunctionCall { .. }
        | ExpressionKind::MethodCall { .. }
        | ExpressionKind::SafeMethodCall { .. }
        | ExpressionKind::NewArray { .. }
        | ExpressionKind::New { .. }
        | ExpressionKind::ArenaAllocate { .. }
        | ExpressionKind::RefcountIncrement { .. }
        | ExpressionKind::RefcountDecrement { .. }
        | ExpressionKind::Spawn(_)
        | ExpressionKind::AsyncBlock(_)
        | ExpressionKind::Block(_)
        | ExpressionKind::AddressOf(_)
        | ExpressionKind::Dereference(_)
        | ExpressionKind::Share(_)
        | ExpressionKind::Unshare(_)
        | ExpressionKind::Downgrade(_)
        | ExpressionKind::Upgrade(_)
        | ExpressionKind::Copy(_)
        | ExpressionKind::Own(_)
        | ExpressionKind::Mutable(_)
        | ExpressionKind::TypeCheck { .. }
        | ExpressionKind::CatchExpr { .. }
        | ExpressionKind::Lambda { .. }
        | ExpressionKind::Assignment { .. }
        | ExpressionKind::CompoundAssignment { .. }
        | ExpressionKind::PostIncrement(_)
        | ExpressionKind::PostDecrement(_)
        | ExpressionKind::PreIncrement(_)
        | ExpressionKind::PreDecrement(_)
        | ExpressionKind::Await(_)
        | ExpressionKind::AwaitAll(_)
        | ExpressionKind::Match { .. }
        | ExpressionKind::MatchType { .. }
        | ExpressionKind::Error => false,
    }
}

/// The namespace half of a `::` path: a chain of names, and nothing else.
///
/// `Enum::Variant` parses with an `Identifier` namespace, and `a::b::C` with a
/// nested `ScopedPath`. Anything else there — `f().X`, `self::X` — is a value
/// the site computes, so the path as a whole is not settled by its spelling.
fn is_constant_path(namespace: &Expression, spelled: &mut Vec<String>) -> bool {
    match &namespace.kind {
        ExpressionKind::Identifier(name) => {
            spelled.push(name.clone());
            true
        }
        ExpressionKind::ScopedPath { namespace, .. } => is_constant_path(namespace, spelled),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::{BinaryOp, FieldInit, UnaryOp};
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::types::AxleType;
    use axle_ast::NodeId;
    use axle_diagnostics::Span;

    use super::is_constant;

    fn at(kind: ExpressionKind) -> Expression {
        Expression::new(kind, Span::dummy(), NodeId::new(0))
    }

    fn int(v: i128) -> Expression {
        at(ExpressionKind::IntLiteral(v))
    }

    fn name(n: &str) -> Expression {
        at(ExpressionKind::Identifier(n.to_string()))
    }

    #[test]
    fn test_is_constant_every_literal_shape_is_accepted() {
        for kind in [
            ExpressionKind::IntLiteral(5),
            ExpressionKind::FloatLiteral(1.5),
            ExpressionKind::StringLiteral("hi".to_string()),
            ExpressionKind::CharLiteral('c'),
            ExpressionKind::BoolLiteral(true),
            ExpressionKind::NullLiteral,
        ] {
            assert!(is_constant(&at(kind)), "a literal is settled by itself");
        }
    }

    #[test]
    fn test_is_constant_operators_over_literals_are_accepted() {
        let negated = at(ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand: Box::new(int(1)),
        });
        assert!(is_constant(&negated));

        let sum = at(ExpressionKind::Binary {
            left: Box::new(int(2)),
            op: BinaryOp::Add,
            right: Box::new(int(3)),
        });
        assert!(is_constant(&sum));

        let cast = at(ExpressionKind::Cast {
            expr: Box::new(int(3)),
            target_type: AxleType::I64,
        });
        assert!(is_constant(&cast));
    }

    #[test]
    fn test_is_constant_operator_over_a_name_is_refused() {
        // The refusal is on the operand, not on the operator: `-g` is as
        // site-dependent as `g`, and an operator that answered for itself
        // would let every non-constant through behind one.
        let negated = at(ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand: Box::new(name("g")),
        });
        assert!(!is_constant(&negated));

        let sum = at(ExpressionKind::Binary {
            left: Box::new(int(1)),
            op: BinaryOp::Add,
            right: Box::new(name("g")),
        });
        assert!(!is_constant(&sum));
    }

    #[test]
    fn test_is_constant_bare_identifier_is_refused() {
        assert!(!is_constant(&name("g")));
        assert!(!is_constant(&at(ExpressionKind::SelfExpr)));
    }

    #[test]
    fn test_is_constant_scoped_path_is_accepted() {
        // `Mode::On` — no local binding can shadow a `::` path, which is the
        // whole reason this is the accepted way to name a constant.
        let path = at(ExpressionKind::ScopedPath {
            namespace: Box::new(name("Mode")),
            name: "On".to_string(),
            generic_args: Vec::new(),
        });
        assert!(is_constant(&path));

        let nested = at(ExpressionKind::ScopedPath {
            namespace: Box::new(path),
            name: "Inner".to_string(),
            generic_args: Vec::new(),
        });
        assert!(is_constant(&nested));
    }

    #[test]
    fn test_is_constant_scoped_path_off_a_computed_namespace_is_refused() {
        let computed = at(ExpressionKind::ScopedPath {
            namespace: Box::new(at(ExpressionKind::FunctionCall {
                callee: Box::new(name("mk")),
                args: Vec::new(),
                generic_args: Vec::new(),
            })),
            name: "X".to_string(),
            generic_args: Vec::new(),
        });
        assert!(!is_constant(&computed));
    }

    #[test]
    fn test_is_constant_struct_literal_of_constants_is_accepted() {
        let literal = at(ExpressionKind::StructInit {
            name: "Inner".to_string(),
            name_span: Span::dummy(),
            fields: vec![FieldInit {
                name: "z".to_string(),
                value: int(1),
                span: Span::dummy(),
                shorthand: false,
            }],
            spread: None,
        });
        assert!(is_constant(&literal));
    }

    #[test]
    fn test_is_constant_struct_literal_of_a_name_is_refused() {
        let literal = at(ExpressionKind::StructInit {
            name: "Inner".to_string(),
            name_span: Span::dummy(),
            fields: vec![FieldInit {
                name: "z".to_string(),
                value: name("g"),
                span: Span::dummy(),
                shorthand: false,
            }],
            spread: None,
        });
        assert!(!is_constant(&literal));
    }

    #[test]
    fn test_is_constant_struct_literal_with_a_spread_is_refused() {
        // `..base` reads a value, and the value is the site's.
        let literal = at(ExpressionKind::StructInit {
            name: "Inner".to_string(),
            name_span: Span::dummy(),
            fields: Vec::new(),
            spread: Some(Box::new(name("base"))),
        });
        assert!(!is_constant(&literal));
    }

    #[test]
    fn test_is_constant_call_is_refused() {
        let call = at(ExpressionKind::FunctionCall {
            callee: Box::new(name("mk")),
            args: Vec::new(),
            generic_args: Vec::new(),
        });
        assert!(!is_constant(&call));
    }

    /// An array literal is a constant: it is settled by its writing, each
    /// construction allocates its own buffer, and the struct's synthesised
    /// destructor releases it. The only ground for refusing one is ownership,
    /// and ownership has an answer.
    #[test]
    fn test_is_constant_array_literal_of_constants_is_accepted() {
        assert!(is_constant(&at(ExpressionKind::ArrayInit(vec![
            int(1),
            int(2)
        ]))));
    }

    /// And the elements are asked, so a name inside one is refused on the
    /// name — the same rule an operator's operand takes.
    #[test]
    fn test_is_constant_array_literal_of_a_name_is_refused() {
        assert!(!is_constant(&at(ExpressionKind::ArrayInit(vec![
            int(1),
            name("g")
        ]))));
    }
}
