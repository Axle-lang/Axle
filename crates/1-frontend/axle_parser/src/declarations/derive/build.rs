//! Shared AST builders for the `@derive` synthesisers.
//!
//! Every derived method is a single `return <expr>;` over the class's
//! fields, so the synthesisers in `eq.rs` / `ord.rs` / `hashable.rs` share
//! one set of node constructors here rather than each re-rolling `self.f`,
//! `other.f`, a binary op, or the method wrapper. Keeps the per-trait files
//! to just their folding logic.

use axle_ast::declaration::{ClassDecl, ClassMember};
use axle_ast::declaration::{FunctionDecl, OwnershipKind, Parameter, Visibility};
use axle_ast::expression::{BinaryOp, Expression, ExpressionKind, StringPart};
use axle_ast::pattern::Pattern;
use axle_ast::statement::{Block, MatchArm, Statement, StatementKind};
use axle_ast::types::AxleType;
use axle_ast::Span;

use crate::parser::Parser;

/// `<pattern> => <body>`, unguarded.
pub(super) fn synth_arm(pattern: Pattern, body: Expression, span: Span) -> MatchArm {
    MatchArm {
        pattern,
        guard: None,
        body,
        span,
    }
}

impl Parser {
    /// `self`
    pub(super) fn synth_self(&mut self, span: Span) -> Expression {
        self.make_expr(ExpressionKind::SelfExpr, span)
    }

    /// A bare identifier reference (`other`).
    pub(super) fn synth_ident(&mut self, name: &str, span: Span) -> Expression {
        self.make_expr(ExpressionKind::Identifier(name.to_string()), span)
    }

    /// `obj.field`
    pub(super) fn synth_field(&mut self, obj: Expression, field: &str, span: Span) -> Expression {
        self.make_expr(
            ExpressionKind::FieldAccess {
                object: Box::new(obj),
                field: field.to_string(),
            },
            span,
        )
    }

    /// `self.field` and `other.field` for the same field — the pair every
    /// synthesiser compares.
    pub(super) fn synth_self_other_fields(
        &mut self,
        field: &str,
        span: Span,
    ) -> (Expression, Expression) {
        let self_obj = self.synth_self(span);
        let self_f = self.synth_field(self_obj, field, span);
        let other_obj = self.synth_ident("other", span);
        let other_f = self.synth_field(other_obj, field, span);
        (self_f, other_f)
    }

    /// `left <op> right`
    pub(super) fn synth_binary(
        &mut self,
        left: Expression,
        op: BinaryOp,
        right: Expression,
        span: Span,
    ) -> Expression {
        self.make_expr(
            ExpressionKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
            },
            span,
        )
    }

    /// `expr as <ty>`
    pub(super) fn synth_cast(&mut self, expr: Expression, ty: AxleType, span: Span) -> Expression {
        self.make_expr(
            ExpressionKind::Cast {
                expr: Box::new(expr),
                target_type: ty,
            },
            span,
        )
    }

    /// `cond ? then : else`
    pub(super) fn synth_ternary(
        &mut self,
        cond: Expression,
        then_expr: Expression,
        else_expr: Expression,
        span: Span,
    ) -> Expression {
        self.make_expr(
            ExpressionKind::Ternary {
                condition: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span,
        )
    }

    pub(super) fn synth_int(&mut self, v: i128, span: Span) -> Expression {
        self.make_expr(ExpressionKind::IntLiteral(v), span)
    }

    /// A template string from literal/expression parts. Embedded
    /// expressions acquire the same `*ToString` coercion `"a" + 42` gets,
    /// so non-string fields render without a manual conversion.
    pub(super) fn synth_interpolation(&mut self, parts: Vec<StringPart>, span: Span) -> Expression {
        self.make_expr(ExpressionKind::StringInterpolation(parts), span)
    }

    /// `new Class(args)` — an owning instance. Used by the `Clone`
    /// synthesiser to rebuild the receiver through its constructor.
    pub(super) fn synth_new(
        &mut self,
        class_name: &str,
        args: Vec<Expression>,
        span: Span,
    ) -> Expression {
        self.make_expr(
            ExpressionKind::New {
                class_name: class_name.to_string(),
                args,
                generic_args: vec![],
            },
            span,
        )
    }

    pub(super) fn synth_bool(&mut self, v: bool, span: Span) -> Expression {
        self.make_expr(ExpressionKind::BoolLiteral(v), span)
    }

    /// Wrap a body expression as a no-arg-or-`other`-arg method and push it
    /// onto the class. `other_ty` is `Some(Class)` for a method taking
    /// `other : Class` (Eq / Ord), `None` for a receiver-only method
    /// (Hashable). The body is the single `return <body_expr>;`.
    pub(super) fn synth_method_returning(
        &mut self,
        class: &mut ClassDecl,
        name: &str,
        other_ty: Option<AxleType>,
        return_type: AxleType,
        body_expr: Expression,
        span: Span,
    ) {
        let method = self.synth_method(name, other_ty, return_type, body_expr, span);
        class.members.push(ClassMember::Method(method));
    }

    /// The derived method itself, for a declaration that keeps its methods in
    /// a plain list (a struct, an enum) rather than among its members.
    pub(super) fn synth_method(
        &mut self,
        name: &str,
        other_ty: Option<AxleType>,
        return_type: AxleType,
        body_expr: Expression,
        span: Span,
    ) -> FunctionDecl {
        let ret = Statement::new(StatementKind::Return(Some(body_expr)), span, self.next_id());
        // A derived method is an instance method that only reads `self` (its
        // `self.field` comparisons) — so it declares a read-only `self`
        // receiver, encoded as the parser's `self`-named, `Inferred`-typed
        // sentinel, the shape a trait contract's `fn equals(self, …)` has.
        let mut params = vec![Parameter {
            name: "self".to_string(),
            param_type: AxleType::Inferred,
            ownership: OwnershipKind::Borrowed,
            span,
            noalias: false,
        }];
        if let Some(ty) = other_ty {
            params.push(Parameter {
                name: "other".to_string(),
                param_type: ty,
                ownership: OwnershipKind::Borrowed,
                span,
                noalias: false,
            });
        }
        FunctionDecl {
            extern_from: None,
            name: name.to_string(),
            span,
            params,
            return_type,
            return_clause_written: true,
            body: Block::new(vec![ret], span),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            extern_link: None,
            is_static: false,
            generic_params: vec![],
            annotations: Vec::new(),
            // A derived method exists so code outside the class can call it —
            // an `@derive` that generated an unreachable `equals` would
            // satisfy the trait and serve nobody.
            visibility: Visibility::Public,
        }
    }

    /// `match <scrutinee> { <arms> }`.
    pub(super) fn synth_match(
        &mut self,
        scrutinee: Expression,
        arms: Vec<MatchArm>,
        span: Span,
    ) -> Expression {
        self.make_expr(
            ExpressionKind::Match {
                value: Box::new(scrutinee),
                arms,
            },
            span,
        )
    }
}

/// The class's own type as a parameter type (`other : Class`).
pub(super) fn class_self_type(class: &ClassDecl) -> AxleType {
    AxleType::Named {
        name: class.name.clone(),
        generic_args: vec![],
    }
}

/// Record `: <trait_name>` (a trait supertype) on `class`. Each `@derive`
/// synthesiser calls this after injecting its method, so a derived
/// class is a real implementer of the backing capability trait
/// (`Eq` / `Ord` / `Hashable` / `ToString` / `Clone`) — its synthesised
/// body satisfies the conformance obligation, rather than the class
/// merely matching the contract structurally.
pub(super) fn implement_trait(class: &mut ClassDecl, trait_name: &str) {
    class.traits.push(AxleType::Named {
        name: trait_name.to_string(),
        generic_args: vec![],
    });
}

/// Field names in declaration order — what every derived method folds over.
pub(super) fn field_names(class: &ClassDecl) -> Vec<String> {
    class
        .members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Field(f) => Some(f.name.clone()),
            _ => None,
        })
        .collect()
}

/// `true` when the class already declares a method by this name — a
/// derived/manual collision the caller rejects.
pub(super) fn has_method(class: &ClassDecl, name: &str) -> bool {
    class
        .members
        .iter()
        .any(|m| matches!(m, ClassMember::Method(f) if f.name == name))
}
