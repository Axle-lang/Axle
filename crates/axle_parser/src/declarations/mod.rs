//! Declaration parsing — functions, structs, classes, enums, interfaces, imports, exports, and annotations.
//!
//! All parsing is implemented as methods on `Parser` via `impl` blocks.
//! Entry point is `Parser::parse_declaration()` which dispatches to specialized parsers:
//!
//! - **Functions**: `parse_fn_function_decl`, `parse_function_decl`, `build_function_decl`
//! - **Structs/Classes**: `parse_struct_decl`, `parse_class_decl`, `parse_struct_field`, `parse_class_field`
//! - **Other types**: `parse_enum_decl`, `parse_interface_decl`, `parse_impl_block`, `parse_type_alias`
//! - **Module level**: `parse_import`, `parse_export_list`
//! - **Annotations**: `parse_annotations`, `parse_annotation_arg`
//!
//! Error handling: all parsing errors are accumulated in `parser.errors` without panicking.
//! Speculative parsing (e.g., distinguishing function declarations from variable declarations)
//! uses `with_speculation()` for atomic backtracking.
//!
//! ## Module Organization
//!
//! - `annotations.rs` — Annotation parsing
//! - `functions.rs` — Function and parameter parsing
//! - `imports.rs` — Import and export declarations
//! - `structs.rs` — Struct, class, enum, interface, impl, and type alias parsing

pub(crate) mod annotations;
pub(crate) mod functions;
pub(crate) mod imports;
pub(crate) mod structs;
pub(crate) mod use_decl;

use crate::error::ParseError;
use crate::messages::ERR_EXPECTED_TYPE_AFTER_ASYNC;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{Declaration, DeclarationKind};

impl Parser {
    /// Check if the current token can be denied for async (syntactic check only)
    fn deny_async(&self, is_async: bool, decl_type: &str) -> Result<(), ParseError> {
        if is_async {
            Err(self.error(&format!("async cannot be applied to {}", decl_type)))
        } else {
            Ok(())
        }
    }

    /// Check if this looks like a function declaration (type name(...))
    /// by peeking ahead through type + identifier + checking for LParen
    fn is_function_declaration(&self) -> bool {
        // Save current position by checking lookahead pattern
        // If we see: [type] [identifier] [LParen] -> function
        // If we see: [type] [identifier] [=|;|,] -> variable

        // The current token should be a type keyword
        let peek_token = self.peek();
        if !Self::is_type_token(&peek_token) && !matches!(&peek_token, Token::Identifier(_)) {
            return false;
        }

        // Peek at tokens without consuming
        // This is a heuristic: check if peek_ahead(2) is LParen
        // (after type keyword, should be identifier, then LParen for function)
        let peek1 = self.peek_ahead(1);
        let peek2 = self.peek_ahead(2);
        match (&peek1, &peek2) {
            // type identifier LParen -> function
            (Token::Identifier(_), Token::LParen) => true,
            // type identifier Generic< -> function with generics
            (Token::Identifier(_), Token::Less) => true,
            // type identifier [anything else] -> variable
            _ => false,
        }
    }

    /// Parse top-level declaration
    pub fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
        let start = self.current_span();
        let id = self.next_id();

        let annotations = self.parse_annotations()?;
        let is_export = self.match_token(&Token::Export);

        // Handle export { X, Y }; syntax specially
        if is_export && self.check(&Token::LBrace) {
            let kind = self.parse_export_list()?;
            return Ok(Declaration {
                kind,
                span: start.merge(self.previous_span()),
                id,
                annotations,
                is_export: false, // ExportList is itself the declaration, not a modifier
            });
        }

        let is_async = self.match_token(&Token::Async);

        let kind = match self.peek() {
            Token::Fn => self.parse_fn_function_decl(is_async)?,
            // C++ style: type name(params) { body } or variable declaration
            token if Self::is_type_token(&token) || is_async => {
                if !is_async && !Self::is_type_token(&token) {
                    return Err(self.error(&format!("Expected declaration, got {:?}", self.peek())));
                }

                if is_async && !Self::is_type_token(&token) {
                    // Just async with no type after? This is an error
                    return Err(self.error(ERR_EXPECTED_TYPE_AFTER_ASYNC));
                }

                // At this point: either (async + type) or (just type)
                // We need to check if it's a function or variable
                // Heuristic: if we see type identifier LParen, it's a function
                // Otherwise it's a variable declaration

                // Try to determine if this is a function or variable
                // by looking at what comes after the identifier
                let is_function = self.is_function_declaration();

                if is_function {
                    self.parse_function_decl(is_async)?
                } else {
                    self.deny_async(is_async, "variable declaration")?;
                    let var_decl = self.parse_variable_decl()?;
                    DeclarationKind::Variable(var_decl)
                }
            }
            Token::Class => {
                self.deny_async(is_async, "class")?;
                self.parse_class_decl()?
            }
            Token::Struct => {
                self.deny_async(is_async, "struct")?;
                self.parse_struct_decl()?
            }
            Token::Interface => {
                self.deny_async(is_async, "interface")?;
                self.parse_interface_decl()?
            }
            Token::Enum => {
                self.deny_async(is_async, "enum")?;
                self.parse_enum_decl()?
            }
            Token::TypeAlias => {
                self.deny_async(is_async, "type alias")?;
                self.parse_type_alias()?
            }
            Token::Impl => {
                self.deny_async(is_async, "impl block")?;
                self.parse_impl_block()?
            }
            Token::Import => {
                // Retired — produces a targeted rewrite error.
                // Audit §6.2 Option (retire with guidance).
                self.deny_async(is_async, "import")?;
                self.parse_import_retired()?
            }
            Token::Use => {
                self.deny_async(is_async, "use")?;
                self.parse_use()?
            }
            _ if self.is_variable_decl_start() => {
                self.deny_async(is_async, "variable declaration")?;
                let var_decl = self.parse_variable_decl()?;
                DeclarationKind::Variable(var_decl)
            }
            _ => return Err(self.error(&format!("Expected declaration, got {:?}", self.peek()))),
        };

        let mut decl = Declaration::new(kind, start, id);
        decl.annotations = annotations;
        decl.is_export = is_export;
        Ok(decl)
    }
}
