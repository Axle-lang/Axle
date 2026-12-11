//! Struct, class, enum, trait, `impl` block, and type alias parsing.
//!
//! Split by syntactic kind:
//! - [`class`] — `parse_class_decl`, constructor, class field
//! - [`struct_decl`] — `parse_struct_decl` + the shared struct-field
//!   parser
//! - [`enum_decl`] — `parse_enum_decl`
//! - [`type_alias`] — `parse_type_alias`
//!
//! Cross-cutting field and `: supertype` helpers stay here and are
//! reused by the specific parsers above.

mod class;
mod enum_decl;
mod enum_from;
mod exception;
mod struct_decl;
mod trait_decl;
mod trait_impl;
mod type_alias;

use axle_ast::declaration::{DeclarationKind, Mutability, Visibility};
use axle_ast::types::AxleType;
use axle_ast::Span;

use axle_lexer::Token;

use crate::declarations::functions::{FnModifiers, FnSite};
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The contextual word that names a class's or an exception's base class. It
/// is a word only right after the declared name, so it is not a keyword.
const EXTENDS: &str = "extends";

/// What a member-shaped probe found.
///
/// A named outcome rather than `Option<DeclarationKind>` because the negative
/// case carries something: the probe consumes a leading `static` before it can
/// know whether the member is a method, and a field is entitled to it. Returned
/// as `None` it was consumed and dropped — the modifier parsed and meant
/// nothing.
pub(crate) enum MemberProbe {
    /// A method-shaped member, already parsed with its modifiers applied.
    ///
    /// Boxed because a `DeclarationKind` is large and the sibling variant is a
    /// single flag: unboxed, every probe — including the far commoner field
    /// answer — would be sized for the method one.
    Method(Box<DeclarationKind>),
    /// Not a method. Carries the two modifiers the probe consumed on the way
    /// to finding that out: the caller either gives them a home or refuses
    /// them, and neither is re-read from the token stream.
    Field {
        is_static: bool,
        visibility: Visibility,
    },
}

/// Parsed field modifiers: visibility + mutability + the `readonly` flag
/// (sema-enforced). A named struct rather than a positional bool tuple
/// (CONV-015).
pub(crate) struct FieldModifiers {
    pub(crate) visibility: Visibility,
    pub(crate) mutability: Mutability,
    pub(crate) is_readonly: bool,
}

impl Parser {
    /// Parse the mutability + `readonly` modifier on a struct / class field.
    /// `readonly` follows the optional `const`. Visibility is **not** read
    /// here: the member probe consumed it before it could tell a field from a
    /// method, and re-reading it would be a second place the ladder is spelled.
    pub(crate) fn parse_field_modifiers(
        &mut self,
        visibility: Visibility,
    ) -> Result<FieldModifiers, ParseError> {
        let mutability = if self.match_token(&Token::Const) {
            Mutability::Immutable
        } else {
            Mutability::Mutable
        };

        let is_readonly = self.match_token(&Token::Readonly);

        Ok(FieldModifiers {
            visibility,
            mutability,
            is_readonly,
        })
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

    /// Try to parse a method-shaped member (`fn`, `extern "C" fn`, or
    /// `async fn`). Returns `None` when the next tokens look like a
    /// field — the caller is then responsible for parsing the field.
    /// Errors if `async` was consumed but no method shape follows.
    pub(crate) fn try_parse_member(&mut self, start: Span) -> Result<MemberProbe, ParseError> {
        // `[visibility] [static]`, the order languages that have both write them.
        // Read here rather than per branch because the probe must consume both
        // before telling a method from a field; consuming one on a path and
        // re-reading it on another is two grammars for one spelling.
        //
        // `parse_visibility` consumes nothing when there is no `pub`, so an
        // unmarked member is the absent case of the same grammar rather than a
        // second rule. Both answers carry the rung onward: a method's rides on
        // its `FunctionDecl`, a field's is handed back to the caller.
        let visibility = self.parse_visibility()?;
        let is_static = self.match_token(&Token::Static);

        // Inside a type body the retired spelling would be read as a field
        // named `native`, and the reader told the field is malformed.
        if let Some(e) = self.retired_native_spelling() {
            return Err(e);
        }

        if self.check(&Token::Extern) || self.check(&Token::Fn) {
            return Ok(MemberProbe::Method(Box::new(
                self.parse_fn_function_decl_with_modifiers(
                    start,
                    FnModifiers {
                        is_static,
                        visibility,
                        site: FnSite::TypeBody,
                        ..FnModifiers::default()
                    },
                )?,
            )));
        }
        let is_async = self.match_token(&Token::Async);
        if self.check(&Token::Extern) || self.check(&Token::Fn) {
            return Ok(MemberProbe::Method(Box::new(
                self.parse_fn_function_decl_with_modifiers(
                    start,
                    FnModifiers {
                        is_async,
                        is_static,
                        visibility,
                        site: FnSite::TypeBody,
                    },
                )?,
            )));
        }
        // `async` describes a body this member does not have. `static` does
        // have a meaning on a field — class-level storage — so it is handed
        // back rather than refused here; the caller knows whether it has a
        // class to put one in.
        self.deny_async(is_async, messages::ERR_ASYNC_ON_FIELD)?;
        Ok(MemberProbe::Field {
            is_static,
            visibility,
        })
    }

    /// Parse a `: A, B, …` supertype list of plain identifier names, or an
    /// empty list when no `:` clause is present. The struct / enum trait
    /// lists are name-only (no generic arguments), mirroring the surface
    /// they resolve against in sema.
    pub(crate) fn parse_supertype_names(&mut self) -> Result<Vec<String>, ParseError> {
        let mut list = vec![];
        if self.match_token(&Token::Colon) {
            loop {
                list.push(self.expect_identifier()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }
        Ok(list)
    }

    /// `extends Base`, or nothing. `extends` is a word only here, right after
    /// a class or exception name, so a variable named `extends` stays legal.
    pub(crate) fn parse_extends(&mut self) -> Result<Option<AxleType>, ParseError> {
        match self.peek() {
            Token::Identifier(word) if word == EXTENDS => {
                self.advance();
                Ok(Some(self.parse_type()?))
            }
            _ => Ok(None),
        }
    }

    /// `: TraitA, TraitB`, or an empty list: `:` means "implements" on every
    /// declaration.
    pub(crate) fn parse_implemented_traits(&mut self) -> Result<Vec<AxleType>, ParseError> {
        let mut traits = vec![];
        if self.match_token(&Token::Colon) {
            traits.push(self.parse_type()?);
            while self.match_token(&Token::Comma) {
                traits.push(self.parse_type()?);
            }
        }
        Ok(traits)
    }
}
