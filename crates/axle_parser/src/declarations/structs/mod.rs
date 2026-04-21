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
use axle_ast::Token;
use axle_ast::{Mutability, Visibility};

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

    /// Parse `implements` list — returns plain identifier strings.
    pub(crate) fn parse_implements_list(&mut self) -> Result<Vec<String>, ParseError> {
        let mut list = vec![];
        if self.match_token(&Token::Implements) {
            loop {
                list.push(self.expect_identifier()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }
        Ok(list)
    }

    /// Parse `implements` list — returns AxleType (for ClassDecl).
    pub(crate) fn parse_implements_list_as_types(
        &mut self,
    ) -> Result<Vec<axle_ast::AxleType>, ParseError> {
        let mut list = vec![];
        if self.match_token(&Token::Implements) {
            loop {
                list.push(self.parse_type()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }
        Ok(list)
    }
}
