//! Declaration parsing — functions, structs, classes, enums,
//! interfaces, `use` directives, and annotations.
//!
//! All parsing is implemented as methods on `Parser` via `impl`
//! blocks. Entry point is `Parser::parse_declaration()` which
//! dispatches to specialised parsers:
//!
//! - **Functions**: `parse_fn_function_decl`, `parse_function_decl`,
//!   `build_function_decl`
//! - **Structs / Classes**: `parse_struct_decl`, `parse_class_decl`,
//!   `parse_struct_field`, `parse_class_field`
//! - **Other types**: `parse_enum_decl`, `parse_interface_decl`,
//!   `parse_impl_block`, `parse_type_alias`
//! - **Modules**: `parse_use`
//! - **Annotations**: `parse_annotations`, `parse_annotation_arg`
//!
//! Error handling: all parsing errors are accumulated in
//! `parser.errors` without panicking. Speculative parsing
//! (e.g. distinguishing function declarations from variable
//! declarations) uses `with_speculation()` for atomic backtracking.

pub(crate) mod annotations;
pub(crate) mod functions;
pub(crate) mod structs;
pub(crate) mod use_decl;

use crate::error::ParseError;
use crate::messages::{self, ERR_EXPECTED_TYPE_AFTER_ASYNC};
use crate::parser::Parser;
use axle_ast::{Declaration, DeclarationKind};
use axle_lexer::Token;

impl Parser {
    /// Emit a parse error if `is_async` is set. `message` is one of
    /// the `ERR_ASYNC_ON_*` constants — every declaration kind has
    /// its own pre-formatted entry in `messages.rs` so adding a
    /// new kind requires one new constant + one call site, not a
    /// duplicated label literal at the dispatch.
    fn deny_async(&self, is_async: bool, message: &str) -> Result<(), ParseError> {
        if is_async {
            Err(self.error(message))
        } else {
            Ok(())
        }
    }

    /// Check if this looks like a function declaration (type name(...))
    /// by peeking ahead through type + identifier + checking for LParen
    /// or generic-list `<`. Heuristic: a variable decl would have `= ; ,`
    /// after the identifier instead.
    fn is_function_declaration(&self) -> bool {
        let peek_token = self.peek();
        if !Self::is_type_token(&peek_token) && !matches!(&peek_token, Token::Identifier(_)) {
            return false;
        }
        matches!(
            (&self.peek_ahead(1), &self.peek_ahead(2)),
            (Token::Identifier(_), Token::LParen | Token::Less),
        )
    }

    /// Parse top-level declaration
    pub fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
        let start = self.current_span();
        let id = self.next_id();

        let annotations = self.parse_annotations()?;
        let is_async = self.match_token(&Token::Async);

        let kind = match self.peek() {
            Token::Fn => self.parse_fn_function_decl(is_async)?,
            // `native fn name(...) : T;` at top level — used by stdlib
            // modules (`std/system`, `std/process`, …) to declare
            // FFI-backed free functions before the prelude lands.
            // `parse_fn_function_decl` already consumes the `native`
            // keyword and stamps `is_native = true` on the AST.
            Token::Native => self.parse_fn_function_decl(is_async)?,
            // C++ style: type name(params) { body } or variable declaration.
            token if Self::is_type_token(&token) || is_async => {
                if !Self::is_type_token(&token) {
                    return Err(self.error(ERR_EXPECTED_TYPE_AFTER_ASYNC));
                }
                if self.is_function_declaration() {
                    self.parse_function_decl(is_async)?
                } else {
                    self.deny_async(is_async, messages::ERR_ASYNC_ON_VARIABLE_DECL)?;
                    DeclarationKind::Variable(self.parse_variable_decl()?)
                }
            }
            Token::Class => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_CLASS)?;
                self.parse_class_decl()?
            }
            Token::Struct => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_STRUCT)?;
                self.parse_struct_decl()?
            }
            Token::Interface => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_INTERFACE)?;
                self.parse_interface_decl()?
            }
            Token::Enum => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_ENUM)?;
                self.parse_enum_decl()?
            }
            Token::TypeAlias => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_TYPE_ALIAS)?;
                self.parse_type_alias()?
            }
            Token::Impl => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_IMPL_BLOCK)?;
                self.parse_impl_block()?
            }
            Token::Use => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_USE)?;
                self.parse_use()?
            }
            _ if self.is_variable_decl_start() => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_VARIABLE_DECL)?;
                let var_decl = self.parse_variable_decl()?;
                DeclarationKind::Variable(var_decl)
            }
            _ => return Err(self.error(&format!("Expected declaration, got {:?}", self.peek()))),
        };

        let mut decl = Declaration::new(kind, start, id);
        decl.annotations = annotations;
        Ok(decl)
    }
}
