//! Carrying a default body from the crate that declares a trait into the crate
//! that implements it.
//!
//! The body is lowered where the implementer lives, against the implementer, so
//! a name it writes is read in a namespace its author never saw: a function the
//! implementing crate did not import fails to resolve, and a function it
//! declared itself under the same name resolves to the wrong thing.
//!
//! The signature escapes this by being taken from the trait's resolved
//! contract; the body cannot, so only a body that names nothing but literals,
//! `self`, its own parameters and the methods and fields reached through them
//! is carried. A method call or field access resolves by the receiver's type,
//! which is the same type in either crate.
//!
//! Entry: the implementer, the trait id and the declared method. Exit: the
//! lowered function, or a typed error at the implementer saying what the body
//! uses that cannot be carried — never a missing graft.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;

use axle_ast::declaration::TraitMethod;
use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::statement::{Block, Statement, StatementKind};
use axle_hir::program::{HirFunction, HirTraitMethod, HirTypeDef};

use crate::error::msg::oop::carry_reason;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, DefaultReceiver, DependencyDefault};

/// Why a dependency trait's default body cannot be carried into this crate.
pub(super) enum CarryRefusal {
    /// The trait has type parameters, which each implementer binds: the resolved
    /// contract is written over parameters this graft has no arguments for.
    GenericTrait,
    /// The trait's resolved contract has no entry for the method.
    ContractMissing,
    /// The body uses a construct whose names are resolved by the implementing
    /// crate.
    Construct(&'static str),
}

impl CarryRefusal {
    /// The reason as the diagnostic states it.
    fn describe(&self) -> String {
        match self {
            Self::GenericTrait => carry_reason::generic_trait(),
            Self::ContractMissing => carry_reason::contract_missing(),
            Self::Construct(what) => carry_reason::construct(what),
        }
    }
}

/// A defaulted method of a trait declared by another crate, to be grafted onto
/// one implementer.
pub(super) struct DependencyGraft<'a> {
    /// The implementer's declared name, for the diagnostic and the function name.
    pub owner_name: &'a str,
    pub owner: TypeId,
    pub receiver: DefaultReceiver,
    pub trait_id: TypeId,
    pub method: &'a TraitMethod,
}

impl DependencyGraft<'_> {
    /// Lower the default body onto the implementer. A body that cannot be carried
    /// is reported at `span` and yields `None`; the reserved placeholder stays,
    /// and the error stops the build.
    pub(super) fn lower(&self, ctx: &mut LowerCtx, span: Span) -> Option<HirFunction> {
        let body = self.method.default_body.as_ref()?;
        let Inspection {
            trait_name,
            verdict,
        } = self.inspect(ctx, body);
        let contract = match verdict {
            Ok(contract) => contract,
            Err(refusal) => {
                ctx.err(SemanticError::trait_default_not_carried(
                    self.owner_name,
                    &trait_name,
                    &self.method.name,
                    &refusal.describe(),
                    span,
                ));
                return None;
            }
        };
        let key = naming::qualify(self.owner_name, &self.method.name);
        Some(function::convert_dependency_default_method(
            ctx,
            &DependencyDefault {
                key: &key,
                owner: self.owner,
                receiver: self.receiver,
                contract: &contract,
                method: self.method,
                body,
                serves: self.trait_id,
            },
            span,
        ))
    }

    /// Whether the body can be carried, and the contract entry to lower it
    /// against. The contract is cloned out of the program so lowering can borrow
    /// the context mutably.
    fn inspect(&self, ctx: &LowerCtx, body: &Block) -> Inspection {
        let HirTypeDef::Trait {
            name,
            type_params,
            methods,
            ..
        } = ctx.program.type_def(self.trait_id)
        else {
            return Inspection {
                trait_name: String::new(),
                verdict: Err(CarryRefusal::ContractMissing),
            };
        };
        let verdict = if !type_params.is_empty() {
            Err(CarryRefusal::GenericTrait)
        } else if let Some(contract) = methods.iter().find(|m| m.name == self.method.name) {
            let shape = BodyShape {
                params: contract.params.iter().map(|p| p.name.as_str()).collect(),
            };
            match shape.block(body) {
                Some(refusal) => Err(refusal),
                None => Ok(contract.clone()),
            }
        } else {
            Err(CarryRefusal::ContractMissing)
        };
        Inspection {
            trait_name: name.clone(),
            verdict,
        }
    }
}

/// The answer to "can this default body be carried", with the trait's name for
/// the diagnostic that follows a refusal.
struct Inspection {
    trait_name: String,
    verdict: Result<HirTraitMethod, CarryRefusal>,
}

/// The names a carried body may read: the method's own parameters.
struct BodyShape<'a> {
    params: HashSet<&'a str>,
}

impl BodyShape<'_> {
    fn block(&self, block: &Block) -> Option<CarryRefusal> {
        block.statements.iter().find_map(|s| self.statement(s))
    }

    fn statement(&self, stmt: &Statement) -> Option<CarryRefusal> {
        match &stmt.kind {
            StatementKind::Expression(e) | StatementKind::Throw(e) => self.expression(e),
            StatementKind::Return(value) => value.as_ref().and_then(|e| self.expression(e)),
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self
                .expression(condition)
                .or_else(|| self.block(then_block))
                .or_else(|| else_block.as_ref().and_then(|b| self.block(b)))
                .or_else(|| else_if.as_deref().and_then(|s| self.statement(s))),
            StatementKind::While {
                condition, body, ..
            }
            | StatementKind::DoWhile {
                body, condition, ..
            } => self.expression(condition).or_else(|| self.block(body)),
            StatementKind::Block(b) => self.block(b),
            StatementKind::Break | StatementKind::Continue => None,
            StatementKind::VariableDecl(_) => {
                Some(CarryRefusal::Construct("a local variable declaration"))
            }
            StatementKind::Destructure(_) => {
                Some(CarryRefusal::Construct("a destructuring declaration"))
            }
            StatementKind::ForLoop { .. } => Some(CarryRefusal::Construct("a `for` loop")),
            StatementKind::ForOf { .. } => Some(CarryRefusal::Construct("a `for … of` loop")),
            StatementKind::Defer(_) => Some(CarryRefusal::Construct("a `defer` statement")),
            StatementKind::Drop(_) => Some(CarryRefusal::Construct("a `drop` statement")),
            StatementKind::SuperCall { .. } => Some(CarryRefusal::Construct("a `super(…)` call")),
            StatementKind::TryCatch { .. } | StatementKind::TryResources { .. } => {
                Some(CarryRefusal::Construct("a `try` statement"))
            }
            StatementKind::Synchronized { .. } => {
                Some(CarryRefusal::Construct("a `synchronized` block"))
            }
            StatementKind::Unsafe(_) => Some(CarryRefusal::Construct("an `unsafe` block")),
            StatementKind::Declaration(_) => Some(CarryRefusal::Construct("a nested declaration")),
        }
    }

    fn all(&self, exprs: &[Expression]) -> Option<CarryRefusal> {
        exprs.iter().find_map(|e| self.expression(e))
    }

    fn expression(&self, expr: &Expression) -> Option<CarryRefusal> {
        match &expr.kind {
            ExpressionKind::IntLiteral(_)
            | ExpressionKind::FloatLiteral(_)
            | ExpressionKind::StringLiteral(_)
            | ExpressionKind::CharLiteral(_)
            | ExpressionKind::BoolLiteral(_)
            | ExpressionKind::NullLiteral
            | ExpressionKind::SelfExpr => None,
            ExpressionKind::Identifier(name) => (!self.params.contains(name.as_str())).then_some(
                CarryRefusal::Construct("a name other than the method's parameters"),
            ),
            ExpressionKind::Binary { left, right, .. } => {
                self.expression(left).or_else(|| self.expression(right))
            }
            ExpressionKind::Unary { operand: e, .. }
            | ExpressionKind::FieldAccess { object: e, .. }
            | ExpressionKind::SafeFieldAccess { object: e, .. }
            | ExpressionKind::TupleAccess { object: e, .. }
            | ExpressionKind::NamedArg { value: e, .. }
            | ExpressionKind::PostIncrement(e)
            | ExpressionKind::PostDecrement(e)
            | ExpressionKind::PreIncrement(e)
            | ExpressionKind::PreDecrement(e) => self.expression(e),
            ExpressionKind::IndexAccess { object, index } => {
                self.expression(object).or_else(|| self.expression(index))
            }
            ExpressionKind::MethodCall {
                object,
                args,
                generic_args,
                ..
            }
            | ExpressionKind::SafeMethodCall {
                object,
                args,
                generic_args,
                ..
            } => {
                if !generic_args.is_empty() {
                    return Some(CarryRefusal::Construct("explicit type arguments"));
                }
                self.expression(object).or_else(|| self.all(args))
            }
            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => self
                .expression(condition)
                .or_else(|| self.expression(then_expr))
                .or_else(|| self.expression(else_expr)),
            ExpressionKind::Assignment { target, value }
            | ExpressionKind::CompoundAssignment { target, value, .. } => {
                self.expression(target).or_else(|| self.expression(value))
            }
            ExpressionKind::TupleInit(items) | ExpressionKind::ArrayInit(items) => self.all(items),
            ExpressionKind::Block(b) => self.block(b),
            ExpressionKind::StringInterpolation(_) => {
                Some(CarryRefusal::Construct("string interpolation"))
            }
            ExpressionKind::ScopedPath { .. } => Some(CarryRefusal::Construct("a scoped path")),
            ExpressionKind::FunctionCall { .. } => {
                Some(CarryRefusal::Construct("a call to a free function"))
            }
            ExpressionKind::NewArray { .. }
            | ExpressionKind::SizeOf(_)
            | ExpressionKind::OffsetOf { .. }
            | ExpressionKind::PrimitiveType(_) => {
                Some(CarryRefusal::Construct("a type written by name"))
            }
            ExpressionKind::New { .. } | ExpressionKind::ArenaAllocate { .. } => {
                Some(CarryRefusal::Construct("an object allocation"))
            }
            ExpressionKind::RefcountIncrement { .. } | ExpressionKind::RefcountDecrement { .. } => {
                Some(CarryRefusal::Construct("a compiler-inserted refcount node"))
            }
            ExpressionKind::Spawn(_)
            | ExpressionKind::AsyncBlock(_)
            | ExpressionKind::Await(_)
            | ExpressionKind::AwaitAll(_) => Some(CarryRefusal::Construct("concurrency")),
            ExpressionKind::StructInit { .. } => Some(CarryRefusal::Construct("a struct literal")),
            ExpressionKind::Spread(_) | ExpressionKind::ArrayRepeat { .. } => {
                Some(CarryRefusal::Construct("an array constructor"))
            }
            ExpressionKind::AddressOf(_) | ExpressionKind::Dereference(_) => {
                Some(CarryRefusal::Construct("a raw pointer operation"))
            }
            ExpressionKind::Share(_)
            | ExpressionKind::Unshare(_)
            | ExpressionKind::Downgrade(_)
            | ExpressionKind::Upgrade(_)
            | ExpressionKind::Copy(_)
            | ExpressionKind::Own(_)
            | ExpressionKind::Mutable(_) => {
                Some(CarryRefusal::Construct("an ownership transition"))
            }
            ExpressionKind::Cast { .. } | ExpressionKind::TypeCheck { .. } => {
                Some(CarryRefusal::Construct("a type written by name"))
            }
            ExpressionKind::CatchExpr { .. } => Some(CarryRefusal::Construct("an inline `catch`")),
            ExpressionKind::Lambda { .. } => Some(CarryRefusal::Construct("a lambda")),
            ExpressionKind::Match { .. } | ExpressionKind::MatchType { .. } => {
                Some(CarryRefusal::Construct("a `match` expression"))
            }
            ExpressionKind::Error => Some(CarryRefusal::Construct("an unparsed expression")),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_lexer::tokenize;
    use axle_parser::parse;

    use super::*;

    /// The refusal the first defaulted method of the first trait in `source`
    /// draws, with `x` as its only parameter.
    fn refusal_of(source: &str) -> Option<CarryRefusal> {
        let program = parse(tokenize(source).expect("lex")).expect("parse");
        let body = program
            .declarations
            .iter()
            .find_map(|d| match &d.kind {
                axle_ast::declaration::DeclarationKind::Trait(t) => {
                    t.methods.iter().find_map(|m| m.default_body.as_ref())
                }
                _ => None,
            })
            .expect("the fixture trait has a default body");
        BodyShape {
            params: HashSet::from(["x"]),
        }
        .block(body)
    }

    #[test]
    fn test_body_shape_literal_return_is_carried() {
        assert!(refusal_of("trait T { fn f(self, x : i32) : i32 { return x + 1; } }").is_none());
    }

    #[test]
    fn test_body_shape_self_method_call_is_carried() {
        let source =
            "trait T { fn g(self) : i32; fn f(self, x : i32) : i32 { return self.g() + x; } }";
        assert!(refusal_of(source).is_none());
    }

    #[test]
    fn test_body_shape_free_function_call_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { return helper(x); } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    #[test]
    fn test_body_shape_local_declaration_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { let y = x; return y; } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    #[test]
    fn test_body_shape_unknown_identifier_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { return LIMIT; } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    /// A `defer` runs at the scope exit of the implementing crate, which the graft
    /// cannot reproduce, so it is refused rather than carried.
    #[test]
    fn test_body_shape_defer_statement_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { defer { x; } return x; } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    #[test]
    fn test_body_shape_try_statement_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { try { return x; } catch e : Error { return x; } } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    #[test]
    fn test_body_shape_unsafe_block_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { unsafe { return x; } } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    /// An allocation names a class the implementing crate resolves, so it is refused.
    #[test]
    fn test_body_shape_object_allocation_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { return new Holder(x); } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    #[test]
    fn test_body_shape_cast_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i64 { return x as i64; } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    /// Control flow over the parameters and `self` carries: its names are the
    /// method's own, so the implementing crate reads them the same way.
    #[test]
    fn test_body_shape_conditional_over_parameters_is_carried() {
        let source = "trait T { fn f(self, x : i32) : i32 { if (x > 0) { return x; } return 0; } }";
        assert!(refusal_of(source).is_none());
    }

    #[test]
    fn test_body_shape_loop_with_break_over_parameters_is_carried() {
        let source = "trait T { fn f(self, x : i32) : i32 { while (x > 0) { break; } return x; } }";
        assert!(refusal_of(source).is_none());
    }

    #[test]
    fn test_body_shape_field_read_through_self_is_carried() {
        let source = "trait T { fn f(self, x : i32) : i32 { return self.count + x; } }";
        assert!(refusal_of(source).is_none());
    }

    /// A compound assignment writes a name the trait does not declare, so the target
    /// is refused even though the value is a literal.
    #[test]
    fn test_body_shape_compound_assignment_to_a_free_name_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { y += 1; return x; } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }

    #[test]
    fn test_body_shape_throw_of_a_free_function_call_is_refused() {
        let source = "trait T { fn f(self, x : i32) : i32 { throw helper(x); } }";
        assert!(matches!(
            refusal_of(source),
            Some(CarryRefusal::Construct(_))
        ));
    }
}
