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
mod exception;
mod struct_decl;
mod trait_decl;
mod type_alias;

use crate::declarations::functions::FnModifiers;
use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, Mutability, Visibility};
use axle_lexer::Token;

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
    /// Not a method. `is_static` is the modifier the probe consumed on the way
    /// to finding that out; the caller either gives it a home or refuses it.
    Field { is_static: bool },
}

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
    pub(crate) fn parse_field_modifiers(&mut self) -> Result<FieldModifiers, ParseError> {
        let visibility = self.parse_visibility()?;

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

        Ok(FieldModifiers {
            visibility,
            mutability,
            is_volatile,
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
    pub(crate) fn try_parse_member(&mut self) -> Result<MemberProbe, ParseError> {
        // Optional `static` modifier (class-level only). Consumed here so
        // the rest of the method-parsing path doesn't have to thread the
        // flag through every entry point.
        let is_static = self.match_token(&Token::Static);

        // Inside a type body the retired spelling would be read as a field
        // named `native`, and the reader told the field is malformed.
        if let Some(e) = self.retired_native_spelling() {
            return Err(e);
        }

        if self.check(&Token::Extern) || self.check(&Token::Fn) || self.check(&Token::Inline) {
            return Ok(MemberProbe::Method(Box::new(
                self.parse_fn_function_decl_with_modifiers(FnModifiers {
                    is_static,
                    ..FnModifiers::default()
                })?,
            )));
        }
        let is_async = self.match_token(&Token::Async);
        if self.check(&Token::Extern) || self.check(&Token::Fn) || self.check(&Token::Inline) {
            return Ok(MemberProbe::Method(Box::new(
                self.parse_fn_function_decl_with_modifiers(FnModifiers {
                    is_async,
                    is_static,
                })?,
            )));
        }
        // `async` describes a body this member does not have. `static` does
        // have a meaning on a field — class-level storage — so it is handed
        // back rather than refused here; the caller knows whether it has a
        // class to put one in.
        self.deny_async(is_async, messages::ERR_ASYNC_ON_FIELD)?;
        Ok(MemberProbe::Field { is_static })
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

    /// Parse a class's supertype clause: `: Base, TraitA, TraitB` — a
    /// unified list. The parser cannot tell a base class from a trait (both
    /// are type names), so it returns `(None, list)` and sema classifies
    /// each entry (a registered class id becomes the base, the rest traits).
    /// With no `:` clause the list is empty.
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
            Ok((None, vec![]))
        }
    }
}
