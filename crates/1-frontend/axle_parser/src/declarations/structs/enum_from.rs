//! `E::from(raw) : E | null` — the conversion from an enum's representation
//! back to the enum.
//!
//! `as` converts only where the conversion always succeeds: `Level::High as i8`
//! is a number. The way back can fail — `7` may name no variant — so it is a
//! function whose answer is nullable, synthesised here for every enum whose
//! variants carry no payload:
//!
//! ```text
//! pub static fn from(raw : T) : E | null {
//!     if (raw == (E::A as T)) { return E::A; }
//!     …
//!     return null;
//! }
//! ```
//!
//! `T` is the representation written after `as`, `i32` when none is. Each
//! comparison casts the variant rather than spelling its value, so the
//! discriminants sema computes (written, auto-incremented, folded from an
//! expression) are the ones compared. The method is pushed onto the enum's
//! methods and flagged on the declaration, so the formatter, which prints what
//! the author wrote, leaves it out (`EnumDecl::written_methods`).

use axle_ast::declaration::{EnumDecl, RawConversion, RAW_CONVERSION};
use axle_ast::declaration::{FunctionDecl, OwnershipKind, Parameter, Visibility};
use axle_ast::expression::{BinaryOp, Expression, ExpressionKind};
use axle_ast::statement::{Block, Statement, StatementKind};
use axle_ast::types::AxleType;
use axle_ast::Span;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The name of the conversion's one parameter.
const RAW: &str = "raw";

impl Parser {
    /// Give a payload-free enum its `from(raw)` conversion. An enum with a
    /// payload has no representation to convert from, and one that declares
    /// its own `from` is refused: the name has one meaning on every enum.
    pub(super) fn offer_raw_conversion(
        &mut self,
        decl: &mut EnumDecl,
        span: Span,
    ) -> Result<(), ParseError> {
        if decl.variants.iter().any(|v| !v.fields.is_empty()) {
            return Ok(());
        }
        if decl.methods.iter().any(|m| m.name == RAW_CONVERSION) {
            return Err(self.error_hint(
                messages::ERR_ENUM_FROM_DECLARED,
                messages::HINT_ENUM_FROM_DECLARED,
            ));
        }
        let raw_type = decl.backing.clone().unwrap_or(AxleType::I32);
        let mut statements: Vec<Statement> = decl
            .variants
            .iter()
            .map(|variant| self.return_if_raw_names(&decl.name, &variant.name, &raw_type, span))
            .collect();
        let null = self.make_expr(ExpressionKind::NullLiteral, span);
        statements.push(Statement::new(
            StatementKind::Return(Some(null)),
            span,
            self.next_id(),
        ));
        decl.methods.push(FunctionDecl {
            extern_from: None,
            name: RAW_CONVERSION.to_string(),
            span,
            params: vec![Parameter {
                name: RAW.to_string(),
                param_type: raw_type,
                ownership: OwnershipKind::Borrowed,
                span,
                noalias: false,
            }],
            return_type: AxleType::Nullable(Box::new(named(&decl.name))),
            return_clause_written: true,
            body: Block::new(statements, span),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            extern_link: None,
            is_static: true,
            generic_params: vec![],
            annotations: Vec::new(),
            visibility: Visibility::Public,
        });
        decl.raw_conversion = RawConversion::Synthesised;
        Ok(())
    }

    /// `if (raw == (E::V as T)) { return E::V; }`.
    fn return_if_raw_names(
        &mut self,
        owner: &str,
        variant: &str,
        raw_type: &AxleType,
        span: Span,
    ) -> Statement {
        let raw = self.make_expr(ExpressionKind::Identifier(RAW.to_string()), span);
        let compared = self.variant_path(owner, variant, span);
        let as_raw = self.make_expr(
            ExpressionKind::Cast {
                expr: Box::new(compared),
                target_type: raw_type.clone(),
            },
            span,
        );
        let condition = self.make_expr(
            ExpressionKind::Binary {
                left: Box::new(raw),
                op: BinaryOp::Eq,
                right: Box::new(as_raw),
            },
            span,
        );
        let found = self.variant_path(owner, variant, span);
        let ret = Statement::new(StatementKind::Return(Some(found)), span, self.next_id());
        Statement::new(
            StatementKind::If {
                condition,
                then_block: Block::new(vec![ret], span),
                else_block: None,
                else_if: None,
            },
            span,
            self.next_id(),
        )
    }

    /// `Owner::Variant`.
    fn variant_path(&mut self, owner: &str, variant: &str, span: Span) -> Expression {
        let namespace = self.make_expr(ExpressionKind::Identifier(owner.to_string()), span);
        self.make_expr(
            ExpressionKind::ScopedPath {
                namespace: Box::new(namespace),
                name: variant.to_string(),
                generic_args: vec![],
            },
            span,
        )
    }
}

/// A declaration's own type, named.
fn named(name: &str) -> AxleType {
    AxleType::Named {
        name: name.to_string(),
        generic_args: vec![],
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::DeclarationKind;
    use axle_ast::declaration::RawConversion;

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse(src: &str) -> Result<DeclarationKind, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map(|d| d.kind).map_err(|_| ())
    }

    #[test]
    fn test_raw_conversion_is_offered_to_a_payload_free_enum() {
        let Ok(DeclarationKind::Enum(e)) = parse("enum Level as i8 { Low = 1, High = 5 }") else {
            panic!("an enum");
        };
        assert_eq!(e.raw_conversion, RawConversion::Synthesised);
        let from = e.methods.iter().find(|m| m.name == "from").expect("from");
        assert!(from.is_static);
        assert_eq!(
            from.body.statements.len(),
            3,
            "one test per variant, then null"
        );
    }

    #[test]
    fn test_raw_conversion_is_not_offered_to_an_enum_with_a_payload() {
        let Ok(DeclarationKind::Enum(e)) = parse("enum Shape { Dot, Circle(i32) }") else {
            panic!("an enum");
        };
        assert_eq!(e.raw_conversion, RawConversion::NotOffered);
        assert!(e.methods.is_empty());
    }

    #[test]
    fn test_raw_conversion_refuses_an_enum_declaring_its_own_from() {
        let src = "enum Level { Low, static fn from(n : i32) : Level { return Level::Low; } }";
        assert!(parse(src).is_err());
    }
}
