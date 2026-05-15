//! Struct, class, enum, interface, `impl` block, and type alias parsing.
//!
//! Split by syntactic kind:
//! - [`class`] — `parse_class_decl`, constructor, class field
//! - [`struct_decl`] — `parse_struct_decl` + the shared struct-field
//!   parser
//! - [`interface`] — `parse_interface_decl`
//! - [`enum_decl`] — `parse_enum_decl`
//! - [`type_alias`] — `parse_type_alias`
//! - [`impl_block`] — `parse_impl_block`
//!
//! Cross-cutting field/`implements` helpers stay here and are reused
//! by the specific parsers above.

mod class;
mod enum_decl;
mod impl_block;
mod interface;
mod struct_decl;
mod type_alias;

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, Mutability, Visibility};
use axle_lexer::Token;

impl Parser {
    /// Parse visibility + mutability + `volatile`/`final` modifiers on
    /// a struct / class field.
    pub(crate) fn parse_field_modifiers(&mut self) -> (Visibility, Mutability, bool) {
        let visibility = if self.match_token(&Token::Public) {
            Visibility::Public
        } else if self.match_token(&Token::Private) {
            Visibility::Private
        } else if self.match_token(&Token::Protected) {
            Visibility::Protected
        } else {
            Visibility::Private // Default: private
        };

        let mutability = if self.match_token(&Token::Const) {
            Mutability::Const
        } else {
            Mutability::Mutable
        };
        let is_volatile = self.match_token(&Token::Volatile);
        // Consume `final` modifier (immutability semantics handled in Phase 05+).
        let _is_final = self.match_token(&Token::Final);
        // `volatile` may also appear after `final`.
        let is_volatile = is_volatile || self.match_token(&Token::Volatile);

        (visibility, mutability, is_volatile)
    }

    /// Parse field separator (optional comma or semicolon between fields).
    ///
    /// Separators are optional — fields can be followed by closing
    /// brace, comma, semicolon, or EOF / next field with no separator.
    pub(crate) fn parse_field_separator(&mut self) -> Result<(), ParseError> {
        self.match_token(&Token::Comma);
        self.match_token(&Token::Semicolon);
        Ok(())
    }

    /// Try to parse a method-shaped member (any of: `native fn`, `fn`,
    /// `async [native] fn`, type-first `Type name(...)`, or
    /// `async Type name(...)`). Returns `None` when the next tokens look
    /// like a field — the caller is then responsible for parsing the
    /// field. Errors if `async` was consumed but no method shape follows.
    pub(crate) fn try_parse_method(&mut self) -> Result<Option<DeclarationKind>, ParseError> {
        // Optional `static` modifier (class-level only). Consumed
        // here so the rest of the method-parsing path doesn't have
        // to thread the flag through every entry point.
        let is_static = self.match_token(&Token::Static);

        if self.check(&Token::Native) || self.check(&Token::Fn) {
            return Ok(Some(
                self.parse_fn_function_decl_with_static(false, is_static)?,
            ));
        }
        let is_async = self.match_token(&Token::Async);
        if self.check(&Token::Native) || self.check(&Token::Fn) {
            return Ok(Some(
                self.parse_fn_function_decl_with_static(is_async, is_static)?,
            ));
        }
        if self.is_function_declaration() {
            return Ok(Some(
                self.parse_function_decl_with_static(is_async, is_static)?,
            ));
        }
        self.deny_async(is_async, "field")?;
        Ok(None)
    }

    /// Parse `implements A, B, …` with each element produced by `parse_one`.
    fn parse_implements_list_with<T>(
        &mut self,
        mut parse_one: impl FnMut(&mut Self) -> Result<T, ParseError>,
    ) -> Result<Vec<T>, ParseError> {
        let mut list = vec![];
        if self.match_token(&Token::Implements) {
            loop {
                list.push(parse_one(self)?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }
        Ok(list)
    }

    /// Parse `implements` list — returns plain identifier strings.
    pub(crate) fn parse_implements_list(&mut self) -> Result<Vec<String>, ParseError> {
        self.parse_implements_list_with(|p| p.expect_identifier())
    }

    /// Parse `implements` list — returns AxleType (for ClassDecl).
    pub(crate) fn parse_implements_list_as_types(
        &mut self,
    ) -> Result<Vec<axle_ast::AxleType>, ParseError> {
        self.parse_implements_list_with(|p| p.parse_type())
    }
}
