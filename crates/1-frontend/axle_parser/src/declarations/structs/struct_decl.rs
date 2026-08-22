//! `struct Name { … }` declarations.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, FunctionDecl, StructDecl, StructField};
use axle_lexer::Token;

/// One parsed struct-body member — a field or a method — routed into the
/// matching collection by `parse_struct_decl`.
enum StructBodyMember {
    Field(StructField),
    Method(FunctionDecl),
}

impl Parser {
    /// Parse struct declaration: `struct Name [: Trait, ...] { field: type, ... }`.
    /// Every supertype of a struct is a trait. Also supports method
    /// declarations inside the struct body.
    pub(crate) fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        // `extern "C" struct Name { … }` — the marker is consumed here rather
        // than at the dispatch so the two spellings share one parser and one
        // recovery path.
        let extern_abi = self.parse_extern_marker()?;
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;
        let implements = self.parse_supertype_names()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Recover per member: a malformed field/method is recorded and
            // the body resyncs to the next member, so one stray token never
            // discards the whole struct. See `parse_class_body`.
            match self.parse_struct_member() {
                Ok(Some(StructBodyMember::Field(field))) => fields.push(field),
                Ok(Some(StructBodyMember::Method(method))) => methods.push(method),
                Ok(None) => {}
                Err(e) => {
                    self.add_error(e);
                    self.synchronize_in_type_body();
                }
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Struct(StructDecl {
            name,
            fields,
            methods,
            generic_params,
            implements,
            extern_abi,
            annotations: Vec::new(),
        }))
    }

    /// Parse one struct-body member — a method (`fn` shape) or a field.
    /// Returns `None` for a method shape that isn't a function (mirrors the
    /// inline form's silent skip; should not occur in practice).
    fn parse_struct_member(&mut self) -> Result<Option<StructBodyMember>, ParseError> {
        self.skip_doc_comments();
        let member_annotations = self.parse_annotations()?;

        match self.try_parse_method()? {
            Some(DeclarationKind::Function(method)) => Ok(Some(StructBodyMember::Method(method))),
            Some(_) => Ok(None),
            None => Ok(Some(StructBodyMember::Field(
                self.parse_struct_field(member_annotations)?,
            ))),
        }
    }
}
