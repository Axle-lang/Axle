//! `exception Name [: Base [, Trait…]] { body }` declarations.
//!
//! An `exception` uses the exact same body grammar as a `class` (fields,
//! methods, an explicit `constructor`), and differs by the keyword and an
//! implicit `Exception` base when no explicit one is given. There is no
//! `(params)` shorthand. The keyword produces its own [`ExceptionDecl`], which
//! sema lowers to the `HirTypeDef::Exception` circuit — the throwable fact is
//! the keyword, and the node is what carries it. In the `: …` clause the first
//! supertype is the base exception (an exception always derives an exception);
//! any entries after the first comma are traits.

use axle_ast::{AxleType, DeclarationKind, ExceptionDecl};
use axle_common::lang::exception_name;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

impl Parser {
    /// Parse an `exception` declaration, deriving `Exception` (or the
    /// explicit `: Base` target). The body uses the same grammar as a class
    /// body (`parse_class_body`).
    pub(crate) fn parse_exception_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Exception)?;
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;

        // A `: Base [, Trait…]` clause names the base exception first (an
        // exception always derives an exception) and any trailing traits;
        // with no clause it implicitly derives `exception_name::BASE`.
        // The root is the one declaration that cannot: a type never derives
        // itself, so `exception Exception { … }` is base-less — which is
        // exactly what `HirTypeDef::Exception { base: None }` models. The
        // injected name and the guard read the same constant, so the root
        // is identified by self-reference, never by a list of names.
        let (base, traits) = if self.match_token(&Token::Colon) {
            let base = Some(self.parse_type()?);
            let mut traits = vec![];
            while self.match_token(&Token::Comma) {
                traits.push(self.parse_type()?);
            }
            (base, traits)
        } else if name == exception_name::BASE {
            (None, vec![])
        } else {
            (
                Some(AxleType::Named {
                    name: exception_name::BASE.to_string(),
                    generic_args: vec![],
                    is_dyn: false,
                }),
                vec![],
            )
        };

        // `when T : Bound` groups gate on a type parameter; an exception has
        // none to gate on. Collected by the shared body parser, dropped here.
        let (members, _when_blocks) = self.parse_class_body()?;

        Ok(DeclarationKind::Exception(ExceptionDecl {
            name,
            base,
            traits,
            members,
            generic_params,
            annotations: Vec::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::{AxleType, ClassMember, DeclarationKind};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse_decl(src: &str) -> DeclarationKind {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().expect("parse").kind
    }

    #[test]
    fn test_exception_decl_keeps_its_body_and_derives_exception() {
        let DeclarationKind::Exception(c) = parse_decl(
            "exception NotFound { code : i32, msg : string, \
             constructor(code : i32, msg : string) { self.code = code; self.msg = msg; } \
             fn tag() : i32 { return 1; } }",
        ) else {
            panic!("expected an exception declaration");
        };
        assert_eq!(c.name, "NotFound");
        assert!(
            matches!(c.base, Some(AxleType::Named { ref name, .. }) if name == "Exception"),
            "implicit `Exception` base"
        );
        let fields = c
            .members
            .iter()
            .filter(|m| matches!(m, ClassMember::Field(_)))
            .count();
        let ctors = c
            .members
            .iter()
            .filter(|m| matches!(m, ClassMember::Constructor(_)))
            .count();
        let methods = c
            .members
            .iter()
            .filter(|m| matches!(m, ClassMember::Method(_)))
            .count();
        assert_eq!(fields, 2, "the two declared fields are kept");
        assert_eq!(ctors, 1, "the explicit constructor is kept");
        assert_eq!(methods, 1, "the body method is kept");
    }

    #[test]
    fn test_exception_decl_root_gets_no_implicit_base() {
        // The root of the throwable circuit is the one declaration the
        // implicit base cannot be injected into — it would derive itself
        // and form a one-node cycle (E0032). Base-less here is what
        // `HirTypeDef::Exception { base: None }` models downstream.
        let DeclarationKind::Exception(c) = parse_decl("exception Exception { message : string }")
        else {
            panic!("expected an exception declaration");
        };
        assert_eq!(c.name, "Exception");
        assert!(
            c.base.is_none(),
            "the root derives nothing — a type never derives itself"
        );
    }

    #[test]
    fn test_exception_decl_explicit_base() {
        let DeclarationKind::Exception(c) = parse_decl("exception BadInput : AppError {}") else {
            panic!("expected an exception declaration");
        };
        assert!(
            matches!(c.base, Some(AxleType::Named { ref name, .. }) if name == "AppError"),
            "explicit `: AppError` base"
        );
    }

    #[test]
    fn test_exception_body_constructor_kept() {
        let DeclarationKind::Exception(c) = parse_decl(
            "exception BadInput : AppError { constructor(message : string) { self.message = message; } }",
        ) else {
            panic!("expected an exception declaration");
        };
        let ctors = c
            .members
            .iter()
            .filter(|m| matches!(m, ClassMember::Constructor(_)))
            .count();
        assert_eq!(ctors, 1, "the explicit body constructor is kept");
        let fields = c
            .members
            .iter()
            .filter(|m| matches!(m, ClassMember::Field(_)))
            .count();
        assert_eq!(fields, 0, "no own fields — the ctor sets inherited ones");
    }

    #[test]
    fn test_exception_paren_shorthand_rejected() {
        // The `(params)` shorthand is gone: an `exception` uses class
        // body syntax, so a `(` after the name is a parse error.
        let tokens = tokenize("exception Foo(code : i32) {}").expect("lex");
        let mut parser = Parser::new(tokens);
        assert!(
            parser.parse_declaration().is_err(),
            "an `exception` declares fields/ctor in its body, not via a `(params)` shorthand"
        );
    }

    #[test]
    fn test_exception_missing_body_rejected() {
        let tokens = tokenize("exception Foo : RuntimeException").expect("lex");
        let mut parser = Parser::new(tokens);
        assert!(
            parser.parse_declaration().is_err(),
            "the `{{ … }}` body is mandatory — `exception Foo : RuntimeException` lacks it"
        );
    }

    #[test]
    fn test_exception_no_parens_parses_with_base() {
        let DeclarationKind::Exception(c) = parse_decl("exception Foo : RuntimeException {}")
        else {
            panic!("expected an exception declaration");
        };
        assert_eq!(c.name, "Foo");
        assert!(
            matches!(c.base, Some(AxleType::Named { ref name, .. }) if name == "RuntimeException"),
            "no-paren exception keeps its explicit `: RuntimeException` base"
        );
    }
}
