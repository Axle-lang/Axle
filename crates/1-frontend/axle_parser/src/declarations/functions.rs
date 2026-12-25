//! Function, parameter, and exception parsing.

use axle_ast::declaration::{
    DeclarationKind, ExternAbi, ExternLink, FunctionDecl, OwnershipKind, Parameter, Visibility,
    TRAIT_PATH_SEP,
};
use axle_ast::statement::Block;
use axle_ast::types::AxleType;
use axle_ast::Span;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::{self, ERR_WHERE_CLAUSES_UNIMPLEMENTED, HINT_WHERE_CLAUSES};
use crate::parser::Parser;

/// Leading method modifiers consumed by the class-member loop and
/// handed to `parse_fn_function_decl_with_modifiers` as one named group
/// rather than a row of positional bools (CONV-015). `inline` and the
/// `extern "<abi>"` marker are consumed inside the parse itself and are
/// not part of this set.
#[derive(Clone, Copy, Default)]
pub(crate) struct FnModifiers {
    pub is_static: bool,
    /// The rung the member probe read before it could tell a method from a
    /// field. Threaded rather than re-read: one spelling, parsed once.
    pub visibility: Visibility,
    /// Where the function is declared: only a method of a type body may name
    /// the trait it serves (`fn Shape::v`).
    pub site: FnSite,
}

/// Where a function declaration stands.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FnSite {
    /// A free function of the module.
    #[default]
    Module,
    /// A member of a class, struct, enum or exception body.
    TypeBody,
}

/// Already-parsed signature pieces that `build_function_decl` finishes
/// into a `FunctionDecl`. Grouped to keep the finisher's arity sane.
pub(crate) struct FunctionHeader {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// The source wrote the `: T` clause.
    pub return_clause_written: bool,
    pub generic_params: Vec<axle_ast::declaration::GenericParam>,
    pub extern_abi: Option<ExternAbi>,
    pub is_static: bool,
    pub visibility: Visibility,
}

impl Parser {
    /// Parse function body after signature.
    /// Shared finisher handles: throws, where-clause check, body parsing, FunctionDecl construction.
    pub(crate) fn build_function_decl(
        &mut self,
        start: Span,
        header: FunctionHeader,
    ) -> Result<DeclarationKind, ParseError> {
        // Error set: `! E1, E2` declares the return type's failure
        // component, parsed right after the return type, before the body.
        // (The internal `throws` vec keeps its name; the surface
        // keyword is `!`.)
        let throws = if self.match_token(&Token::Not) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        if let Token::Identifier(w) = self.peek() {
            if w == "where" {
                return Err(self.error_hint(ERR_WHERE_CLAUSES_UNIMPLEMENTED, HINT_WHERE_CLAUSES));
            }
        }

        // What follows the signature is the only thing that can decide the
        // direction: `;` means the symbol lives elsewhere, `{ … }` means this
        // program defines it. An empty `Block` looks the same either way
        // downstream, so the answer is recorded in the marker here.
        let importing = header.extern_abi.is_some() && self.check(&Token::Semicolon);
        let extern_link = header.extern_abi.map(|abi| {
            if importing {
                ExternLink::Import(abi)
            } else {
                ExternLink::Export(abi)
            }
        });
        let body = if importing {
            self.expect(Token::Semicolon)?;
            Block::empty(self.current_span())
        } else {
            self.parse_block()?
        };

        let extent = start.merge(self.previous_span());
        Ok(DeclarationKind::Function(FunctionDecl {
            extern_from: None,
            name: header.name,
            span: extent,
            params: header.params,
            return_type: header.return_type,
            return_clause_written: header.return_clause_written,
            body,
            throws,
            is_synchronized: false,
            extern_link,
            is_static: header.is_static,
            generic_params: header.generic_params,
            annotations: Vec::new(),
            visibility: header.visibility,
        }))
    }

    /// Example: fn add(a: i32, b: i32) : i32 { return a + b; }
    /// Or: extern "C" fn exists() : bool;
    pub(crate) fn parse_fn_function_decl(
        &mut self,
        start: Span,
        visibility: Visibility,
    ) -> Result<DeclarationKind, ParseError> {
        self.parse_fn_function_decl_with_modifiers(
            start,
            FnModifiers {
                visibility,
                ..FnModifiers::default()
            },
        )
    }

    /// Like `parse_fn_function_decl` but lets the caller pass through
    /// the `static` modifier pre-consumed in the class member loop.
    pub(crate) fn parse_fn_function_decl_with_modifiers(
        &mut self,
        start: Span,
        mods: FnModifiers,
    ) -> Result<DeclarationKind, ParseError> {
        let extern_abi = self.parse_extern_marker()?;
        self.expect(Token::Fn)?;
        let name = self.parse_fn_name(mods.site)?;
        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;
        if let Some(refusal) = self.refuse_foreign_return_clause() {
            return Err(refusal);
        }

        // Return type is optional; defaults to void when no `:` clause follows.
        let return_clause_written = self.match_token(&Token::Colon);
        let return_type = if return_clause_written {
            self.parse_type()?
        } else {
            AxleType::Void
        };

        self.build_function_decl(
            start,
            FunctionHeader {
                name,
                params,
                return_type,
                return_clause_written,
                generic_params,
                extern_abi,
                is_static: mods.is_static,
                visibility: mods.visibility,
            },
        )
    }

    /// A function's name: an identifier, or in a type body the trait the
    /// method serves before it (`Shape::v`, `geo::Shape::v`), kept whole.
    fn parse_fn_name(&mut self, site: FnSite) -> Result<String, ParseError> {
        let mut name = self.expect_identifier()?;
        while self.check(&Token::ColonColon) {
            if site == FnSite::Module {
                return Err(self.error_hint(
                    messages::ERR_QUALIFIED_FREE_FN,
                    messages::HINT_QUALIFIED_FREE_FN,
                ));
            }
            self.advance();
            name.push_str(TRAIT_PATH_SEP);
            name.push_str(&self.expect_identifier()?);
        }
        Ok(name)
    }

    /// Consume a leading `@noalias` annotation on a parameter, if
    /// present, and return whether it was found. Pulled out so the
    /// outer parameter loop stays a sequence of named steps —
    /// further per-param annotations can land here without growing
    /// the loop body.
    fn match_param_noalias_annotation(&mut self) -> bool {
        if !self.check(&Token::At) {
            return false;
        }
        let Token::Identifier(name) = self.peek_ahead(1) else {
            return false;
        };
        if name != "noalias" {
            return false;
        }
        self.advance(); // `@`
        self.advance(); // `noalias`
        true
    }

    /// Parse the comma-separated parameter list.
    ///
    /// Per-parameter syntax: `[mut|own] name : type`. `mut` / `own`
    /// are calling-convention prefix qualifiers; the type position
    /// holds an ordinary `AxleType` (refcounted handles are spelled
    /// as the `Shared<T>` type, not as a qualifier).
    pub(crate) fn parse_parameter_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
        let mut params = vec![];

        if !self.check(&Token::RParen) {
            loop {
                let param_start = self.current_span();

                // Optional `@noalias` annotation precedes the
                // ownership keyword. Promises LLVM the pointer
                // doesn't alias other params — the same invariant
                // C's `restrict` enables.
                let noalias = self.match_param_noalias_annotation();

                let ownership = self.parse_ownership_prefix();

                // Method receiver: `self` (with an optional `mut` / `own`
                // prefix) at the first parameter position of a class / struct /
                // enum / trait method. Encoded as a `self`-named parameter with
                // the `Inferred` sentinel type and the declared `OwnershipKind` —
                // sema's method lowering recognises that pair, strips it, and
                // injects the receiver, carrying the ownership for the
                // const-correctness check.
                if params.is_empty() && self.is_self_receiver() {
                    self.advance(); // consume `self`
                    params.push(Parameter {
                        name: "self".to_string(),
                        param_type: AxleType::Inferred,
                        ownership,
                        span: param_start,
                        noalias,
                    });
                    if !self.match_token(&Token::Comma) {
                        break;
                    }
                    continue;
                }

                self.refuse_type_before_parameter()?;
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let param_type = self.parse_type()?;

                params.push(Parameter {
                    name,
                    param_type,
                    ownership,
                    span: param_start,
                    noalias,
                });

                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }

        Ok(params)
    }

    /// A parameter written `Type name`: the name comes first, then its type.
    fn refuse_type_before_parameter(&self) -> Result<(), ParseError> {
        let ty = self.peek();
        let is_type = Self::is_type_token(&ty) || matches!(ty, Token::Identifier(_));
        match self.peek_ahead(1) {
            Token::Identifier(name) if is_type => Err(ParseError::with_hint(
                messages::type_before_parameter(&name),
                self.current_span(),
                messages::hint_type_before_parameter(&name, ty.to_string().trim_matches('`')),
            )),
            _ => Ok(()),
        }
    }

    /// `true` when the cursor is on a method receiver: the `self` keyword
    /// at the first parameter position (with an optional `mut` / `own`
    /// prefix already consumed). `self` is a reserved keyword, so it can
    /// never be an ordinary parameter name.
    fn is_self_receiver(&self) -> bool {
        matches!(self.peek(), Token::SelfKw)
    }

    /// Consume the optional `mut` / `own` prefix on a parameter
    /// name. Absent prefix → default `Borrowed`.
    fn parse_ownership_prefix(&mut self) -> OwnershipKind {
        if self.match_token(&Token::Mut) {
            OwnershipKind::Mutable
        } else if self.match_token(&Token::Own) {
            OwnershipKind::Owned
        } else {
            OwnershipKind::Borrowed
        }
    }

    /// Parse exception list (for throws)
    pub(crate) fn parse_exception_list(&mut self) -> Result<Vec<AxleType>, ParseError> {
        let mut exceptions = vec![];

        loop {
            exceptions.push(self.parse_type()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        Ok(exceptions)
    }
}
