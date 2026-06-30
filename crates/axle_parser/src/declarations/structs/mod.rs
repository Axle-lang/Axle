//! Struct, class, enum, trait, `impl` block, and type alias parsing.
//!
//! Split by syntactic kind:
//! - [`class`] — `parse_class_decl`, constructor, class field
//! - [`struct_decl`] — `parse_struct_decl` + the shared struct-field
//!   parser
//! - [`enum_decl`] — `parse_enum_decl`
//! - [`type_alias`] — `parse_type_alias`
//!
//! Cross-cutting field/`implements` helpers stay here and are reused
//! by the specific parsers above.

mod class;
mod enum_decl;
mod exception;
mod struct_decl;
mod trait_decl;
mod type_alias;

use crate::declarations::functions::FnModifiers;
use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, Mutability, Visibility};
use axle_lexer::Token;

/// Parsed field modifiers: visibility + mutability + the `readonly`
/// (sema-enforced) and `volatile` (parsed, not yet enforced) flags.
/// A named struct rather than a positional bool tuple (CONV-015).
pub(crate) struct FieldModifiers {
    pub(crate) visibility: Visibility,
    pub(crate) mutability: Mutability,
    pub(crate) is_volatile: bool,
    pub(crate) is_readonly: bool,
}

impl Parser {
    /// Parse the visibility + mutability + `readonly` / `volatile`
    /// modifiers on a struct / class field. `readonly` and `volatile`
    /// may appear in any order after the optional `const`.
    pub(crate) fn parse_field_modifiers(&mut self) -> FieldModifiers {
        let visibility = if self.match_token(&Token::Pub) {
            Visibility::Public
        } else {
            Visibility::Private // Default: private
        };

        let mutability = if self.match_token(&Token::Const) {
            Mutability::Const
        } else {
            Mutability::Mutable
        };

        let mut is_readonly = false;
        let mut is_volatile = false;
        loop {
            if self.match_token(&Token::Readonly) {
                is_readonly = true;
            } else if self.match_token(&Token::Volatile) {
                is_volatile = true;
            } else {
                break;
            }
        }

        FieldModifiers {
            visibility,
            mutability,
            is_volatile,
            is_readonly,
        }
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

    /// Try to parse a method-shaped member (`fn`, `native fn`, or
    /// `async fn`). Returns `None` when the next tokens look like a
    /// field — the caller is then responsible for parsing the field.
    /// Errors if `async` was consumed but no method shape follows.
    pub(crate) fn try_parse_method(&mut self) -> Result<Option<DeclarationKind>, ParseError> {
        // Optional `static` modifier (class-level only). Consumed here so
        // the rest of the method-parsing path doesn't have to thread the
        // flag through every entry point.
        let is_static = self.match_token(&Token::Static);

        if self.check(&Token::Native) || self.check(&Token::Fn) || self.check(&Token::Inline) {
            return Ok(Some(self.parse_fn_function_decl_with_modifiers(
                FnModifiers {
                    is_static,
                    ..FnModifiers::default()
                },
            )?));
        }
        let is_async = self.match_token(&Token::Async);
        if self.check(&Token::Native) || self.check(&Token::Fn) || self.check(&Token::Inline) {
            return Ok(Some(self.parse_fn_function_decl_with_modifiers(
                FnModifiers {
                    is_async,
                    is_static,
                },
            )?));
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

    /// Parse a class's inheritance clause, supporting both forms:
    /// - new `: Base, TraitA, TraitB` — a unified supertype list. The
    ///   parser cannot tell a base class from a trait (both are type
    ///   names), so it returns `(None, list)`; sema classifies each entry.
    /// - legacy `extends Base implements I1, I2` — already split.
    ///
    /// The two are mutually exclusive (a `:` precludes `extends`/`implements`).
    pub(crate) fn parse_supertypes(
        &mut self,
    ) -> Result<(Option<axle_ast::AxleType>, Vec<axle_ast::AxleType>), ParseError> {
        if self.match_token(&Token::Colon) {
            let mut list = vec![self.parse_type()?];
            while self.match_token(&Token::Comma) {
                list.push(self.parse_type()?);
            }
            Ok((None, list))
        } else {
            let base = if self.match_token(&Token::Extends) {
                Some(self.parse_type()?)
            } else {
                None
            };
            Ok((base, self.parse_implements_list_as_types()?))
        }
    }
}
