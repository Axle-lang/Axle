//! `@derive(Eq, Hashable)` on a `struct` or an `enum`.
//!
//! A value type keeps its methods in a plain list, so the synthesised
//! `equals` / `hashCode` land there. A struct folds its fields exactly as a
//! class does. An enum compares the **tag, then the payload**: one outer
//! `match self` arm per variant, each holding an inner `match other` that is
//! `true` only for the same variant with equal payloads. A payload-free enum
//! needs none of this (it compares by tag), but deriving on one is accepted.
//!
//! Neither posts a trait conformance: the equality is the presence of the
//! `equals` method, which is what `==` resolves.

use axle_ast::declaration::FunctionDecl;
use axle_ast::declaration::{EnumDecl, EnumVariant, StructDecl};
use axle_ast::expression::{BinaryOp, Expression};
use axle_ast::pattern::Pattern;
use axle_ast::types::AxleType;
use axle_ast::Span;

use super::build::synth_arm;
use super::{eq, hashable};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The prefix of the names an outer `match self` arm binds a payload to.
const SELF_PAYLOAD: &str = "a";
/// The prefix of the names an inner `match other` arm binds a payload to.
const OTHER_PAYLOAD: &str = "b";
/// The parameter a derived `equals` compares `self` with.
const OTHER: &str = "other";

/// A trait `@derive` can synthesise on a value type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueDerive {
    Eq,
    Hashable,
}

impl ValueDerive {
    /// The derive `name` spells, or `None` for a trait a value type cannot
    /// derive.
    fn named(name: &str) -> Option<Self> {
        match name {
            eq::TRAIT => Some(ValueDerive::Eq),
            hashable::TRAIT => Some(ValueDerive::Hashable),
            _ => None,
        }
    }

    /// The method it synthesises.
    fn method(self) -> &'static str {
        match self {
            ValueDerive::Eq => eq::METHOD,
            ValueDerive::Hashable => hashable::METHOD,
        }
    }

    /// The refusal for a declaration that already writes that method.
    fn collision(self) -> &'static str {
        match self {
            ValueDerive::Eq => messages::ERR_DERIVE_EQ_COLLISION,
            ValueDerive::Hashable => messages::ERR_DERIVE_HASHABLE_COLLISION,
        }
    }
}

impl Parser {
    /// Expand `traits` on a struct.
    pub(super) fn derive_on_struct(
        &mut self,
        decl: &mut StructDecl,
        traits: &[String],
        span: Span,
    ) -> Result<(), ParseError> {
        if !traits.is_empty() && !decl.generic_params.is_empty() {
            return Err(self.error_at(messages::ERR_DERIVE_ON_GENERIC_VALUE, span));
        }
        let fields: Vec<String> = decl.fields.iter().map(|f| f.name.clone()).collect();
        for derive in self.value_derives(traits, &decl.methods, span)? {
            let body = match derive {
                ValueDerive::Eq => self.eq_body(&fields, span),
                ValueDerive::Hashable => self.hash_body(&fields, span),
            };
            let method = self.synth_value_method(derive, &decl.name, body, span);
            decl.methods.push(method);
        }
        Ok(())
    }

    /// Expand `traits` on an enum.
    pub(super) fn derive_on_enum(
        &mut self,
        decl: &mut EnumDecl,
        traits: &[String],
        span: Span,
    ) -> Result<(), ParseError> {
        for derive in self.value_derives(traits, &decl.methods, span)? {
            let body = match derive {
                ValueDerive::Eq => self.enum_eq_body(decl, span),
                ValueDerive::Hashable => self.enum_hash_body(decl, span),
            };
            let method = self.synth_value_method(derive, &decl.name, body, span);
            decl.methods.push(method);
        }
        Ok(())
    }

    /// The derives `traits` names, each refused when a value type cannot
    /// derive it or when `methods` already writes the method it synthesises.
    fn value_derives(
        &self,
        traits: &[String],
        methods: &[FunctionDecl],
        span: Span,
    ) -> Result<Vec<ValueDerive>, ParseError> {
        traits
            .iter()
            .map(|name| {
                let Some(derive) = ValueDerive::named(name) else {
                    return Err(self.error_at(messages::ERR_DERIVE_VALUE_TRAIT, span));
                };
                match methods.iter().any(|m| m.name == derive.method()) {
                    true => Err(self.error_at(derive.collision(), span)),
                    false => Ok(derive),
                }
            })
            .collect()
    }

    /// `equals(other : Owner) : bool` or `hashCode() : i64` around `body`.
    fn synth_value_method(
        &mut self,
        derive: ValueDerive,
        owner: &str,
        body: Expression,
        span: Span,
    ) -> FunctionDecl {
        let (other, returns) = match derive {
            ValueDerive::Eq => (Some(named_type(owner)), AxleType::Boolean),
            ValueDerive::Hashable => (None, AxleType::I64),
        };
        self.synth_method(derive.method(), other, returns, body, span)
    }

    /// `match self { E::V(a0, ..) => <variant_equality>, .. }`, or `true` for
    /// an enum with no variant.
    fn enum_eq_body(&mut self, decl: &EnumDecl, span: Span) -> Expression {
        if decl.variants.is_empty() {
            return self.synth_bool(true, span);
        }
        let arms = decl
            .variants
            .iter()
            .map(|variant| {
                let same = self.variant_equality(&decl.name, variant, span);
                synth_arm(
                    variant_pattern(&decl.name, variant, SELF_PAYLOAD),
                    same,
                    span,
                )
            })
            .collect();
        let scrutinee = self.synth_self(span);
        self.synth_match(scrutinee, arms, span)
    }

    /// `match other { E::V(b0, ..) => a0 == b0 && .., _ => false }`, the inner
    /// match of one variant's equality arm.
    fn variant_equality(&mut self, owner: &str, variant: &EnumVariant, span: Span) -> Expression {
        let mut payload: Option<Expression> = None;
        for index in 0..variant.fields.len() {
            let left = self.synth_ident(&binding_name(SELF_PAYLOAD, index), span);
            let right = self.synth_ident(&binding_name(OTHER_PAYLOAD, index), span);
            let same = self.synth_binary(left, BinaryOp::Eq, right, span);
            payload = Some(match payload {
                None => same,
                Some(previous) => self.synth_binary(previous, BinaryOp::And, same, span),
            });
        }
        let same_variant = match payload {
            Some(expr) => expr,
            None => self.synth_bool(true, span),
        };
        let different = self.synth_bool(false, span);
        let arms = vec![
            synth_arm(
                variant_pattern(owner, variant, OTHER_PAYLOAD),
                same_variant,
                span,
            ),
            synth_arm(Pattern::Wildcard, different, span),
        ];
        let scrutinee = self.synth_ident(OTHER, span);
        self.synth_match(scrutinee, arms, span)
    }

    /// `match self { E::V(a0, ..) => <variant_hash>, .. }`, or `0` for an enum
    /// with no variant.
    fn enum_hash_body(&mut self, decl: &EnumDecl, span: Span) -> Expression {
        if decl.variants.is_empty() {
            return self.i64_lit(0, span);
        }
        let arms = decl
            .variants
            .iter()
            .enumerate()
            .map(|(position, variant)| {
                let hash = self.variant_hash(position, variant, span);
                synth_arm(
                    variant_pattern(&decl.name, variant, SELF_PAYLOAD),
                    hash,
                    span,
                )
            })
            .collect();
        let scrutinee = self.synth_self(span);
        self.synth_match(scrutinee, arms, span)
    }

    /// `((position * 31 + a0 as i64) * 31 + a1 as i64) …`: the variant's
    /// position, then each payload folded in, all in `i64`.
    fn variant_hash(&mut self, position: usize, variant: &EnumVariant, span: Span) -> Expression {
        let mut acc = self.i64_lit(position as i64, span);
        for index in 0..variant.fields.len() {
            let factor = self.i64_lit(hashable::FACTOR, span);
            let scaled = self.synth_binary(acc, BinaryOp::Mul, factor, span);
            let payload = self.synth_ident(&binding_name(SELF_PAYLOAD, index), span);
            let as_word = self.synth_cast(payload, AxleType::I64, span);
            acc = self.synth_binary(scaled, BinaryOp::Add, as_word, span);
        }
        acc
    }
}

/// `Owner::Variant(prefix0, prefix1, …)`.
fn variant_pattern(owner: &str, variant: &EnumVariant, prefix: &str) -> Pattern {
    Pattern::Variant {
        name: format!("{owner}::{}", variant.name),
        bindings: (0..variant.fields.len())
            .map(|index| binding_name(prefix, index))
            .collect(),
    }
}

/// The name a payload slot is bound to in a derived arm.
fn binding_name(prefix: &str, index: usize) -> String {
    format!("{prefix}{index}")
}

/// A declaration's own type as a parameter type.
fn named_type(name: &str) -> AxleType {
    AxleType::Named {
        name: name.to_string(),
        generic_args: vec![],
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::DeclarationKind;

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse(src: &str) -> Result<DeclarationKind, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map(|d| d.kind).map_err(|_| ())
    }

    fn struct_methods(kind: &DeclarationKind) -> Vec<String> {
        let DeclarationKind::Struct(s) = kind else {
            return vec![];
        };
        s.methods.iter().map(|m| m.name.clone()).collect()
    }

    fn enum_methods(kind: &DeclarationKind) -> Vec<String> {
        let DeclarationKind::Enum(e) = kind else {
            return vec![];
        };
        e.methods.iter().map(|m| m.name.clone()).collect()
    }

    #[test]
    fn test_derive_on_struct_injects_equals_and_hash_code() {
        let kind = parse("@derive(Eq, Hashable) struct P { x : i32; y : i32; }").expect("parse");
        assert_eq!(struct_methods(&kind), ["equals", "hashCode"]);
    }

    #[test]
    fn test_derive_on_enum_injects_equals_and_hash_code() {
        let kind = parse("@derive(Eq, Hashable) enum S { Dot, Circle(i32), Rect(i32, i32) }")
            .expect("parse");
        assert_eq!(enum_methods(&kind), ["equals", "hashCode"]);
    }

    #[test]
    fn test_derive_on_struct_refuses_a_class_only_trait() {
        assert!(parse("@derive(Ord) struct P { x : i32; }").is_err());
    }

    #[test]
    fn test_derive_on_generic_struct_is_refused() {
        assert!(parse("@derive(Eq) struct P<T> { x : T; }").is_err());
    }

    #[test]
    fn test_derive_on_struct_collision_with_manual_equals_is_error() {
        let src =
            "@derive(Eq) struct P { x : i32; fn equals(self, other : P) : bool { return true; } }";
        assert!(parse(src).is_err());
    }

    #[test]
    fn test_derive_on_enum_collision_with_manual_hash_code_is_error() {
        let src = "@derive(Hashable) enum S { Dot, fn hashCode(self) : i64 { return 0 as i64; } }";
        assert!(parse(src).is_err());
    }
}
