//! Declaration parsing — functions, structs, classes, enums,
//! interfaces, `use` directives, and annotations.
//!
//! All parsing is implemented as methods on `Parser` via `impl`
//! blocks. Entry point is `Parser::parse_declaration()` which
//! dispatches to specialised parsers:
//!
//! - **Functions**: `parse_fn_function_decl`, `build_function_decl`
//! - **Structs / Classes**: `parse_struct_decl`, `parse_class_decl`,
//!   `parse_struct_field`, `parse_class_field`
//! - **Other types**: `parse_enum_decl`, `parse_interface_decl`,
//!   `parse_impl_block`, `parse_type_alias`
//! - **Modules**: `parse_use`
//! - **Annotations**: `parse_annotations`, `parse_annotation_arg`
//!
//! Error handling: all parsing errors are accumulated in
//! `parser.errors` without panicking.

pub(crate) mod annotations;
pub(crate) mod functions;
pub(crate) mod structs;
pub(crate) mod use_decl;

use crate::error::ParseError;
use crate::messages::{self, ERR_EXPECTED_TYPE_AFTER_ASYNC};
use crate::parser::Parser;
use axle_ast::{Declaration, DeclarationKind, Visibility};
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

    /// Parse top-level declaration
    pub fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
        let start = self.current_span();
        let id = self.next_id();

        let annotations = self.parse_annotations()?;
        let visibility = self.parse_item_visibility();
        let is_async = self.match_token(&Token::Async);

        let kind = match self.peek() {
            Token::Fn => self.parse_fn_function_decl(is_async)?,
            // `native fn name(...) : T;` at top level — used by stdlib
            // modules (`std/system`, `std/process`, …) to declare
            // FFI-backed free functions before the prelude lands.
            // `parse_fn_function_decl` already consumes the `native`
            // keyword and stamps `is_native = true` on the AST.
            Token::Native => self.parse_fn_function_decl(is_async)?,
            // `inline fn …` — the `inline` keyword routes to the fn
            // parser, which consumes the hint before `fn`.
            Token::Inline => self.parse_fn_function_decl(is_async)?,
            // A leading type keyword at top level introduces a (type-first)
            // variable declaration; functions always use the `fn` form.
            token if Self::is_type_token(&token) || is_async => {
                if !Self::is_type_token(&token) {
                    return Err(self.error(ERR_EXPECTED_TYPE_AFTER_ASYNC));
                }
                self.deny_async(is_async, messages::ERR_ASYNC_ON_VARIABLE_DECL)?;
                DeclarationKind::Variable(self.parse_variable_decl()?)
            }
            // `abstract` only ever introduces a class; `parse_class_decl`
            // consumes the leading `abstract` keyword and stamps
            // `is_abstract` on the `ClassDecl`.
            Token::Class | Token::Abstract => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_CLASS)?;
                self.parse_class_decl()?
            }
            Token::Exception => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_EXCEPTION)?;
                self.parse_exception_decl()?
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

        // `pub` only names an exportable item; `use`/`impl` define none.
        if visibility == Visibility::Public {
            match &kind {
                DeclarationKind::Use(_) => return Err(self.error(messages::ERR_PUB_ON_USE)),
                DeclarationKind::ImplBlock(_) => {
                    return Err(self.error(messages::ERR_PUB_ON_IMPL_BLOCK))
                }
                _ => {}
            }
        }

        let mut decl = Declaration::new(kind, start, id);
        decl.annotations = annotations;
        decl.visibility = visibility;
        Ok(decl)
    }

    /// Consume an optional leading visibility marker on a top-level item.
    /// `pub` is canonical; `public` is the deprecated Java-style spelling
    /// accepted during migration. Absence is [`Visibility::Private`]
    /// (crate-private). `private` / `protected` are field-only markers and
    /// are not consumed here.
    fn parse_item_visibility(&mut self) -> Visibility {
        if self.match_token(&Token::Pub) || self.match_token(&Token::Public) {
            Visibility::Public
        } else {
            Visibility::Private
        }
    }
}

#[cfg(test)]
mod visibility_tests {
    use crate::Parser;
    use axle_ast::Visibility;
    use axle_lexer::tokenize;

    fn parse_one(src: &str) -> Result<axle_ast::Declaration, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map_err(|_| ())
    }

    #[test]
    fn test_parse_pub_function_marks_public() {
        let decl =
            parse_one("pub fn add(a : i32, b : i32) : i32 { return a + b; }").expect("parse");
        assert_eq!(decl.visibility, Visibility::Public);
    }

    #[test]
    fn test_parse_bare_function_defaults_crate_private() {
        let decl = parse_one("fn helper() : i32 { return 0; }").expect("parse");
        assert_eq!(decl.visibility, Visibility::Private);
    }

    #[test]
    fn test_parse_public_keyword_still_marks_public() {
        // The deprecated Java-style spelling stays accepted during migration.
        let decl = parse_one("public fn legacy() : i32 { return 0; }").expect("parse");
        assert_eq!(decl.visibility, Visibility::Public);
    }

    #[test]
    fn test_parse_pub_struct_marks_public() {
        let decl = parse_one("pub struct Point { x : i32 }").expect("parse");
        assert_eq!(decl.visibility, Visibility::Public);
    }

    #[test]
    fn test_parse_pub_use_rejected() {
        assert!(
            parse_one("pub use crate::math::add;").is_err(),
            "'pub' on a use declaration must be rejected"
        );
    }

    #[test]
    fn test_parse_pub_impl_rejected() {
        assert!(
            parse_one("pub impl Point { fn area() : i32 { return 0; } }").is_err(),
            "'pub' on an impl block must be rejected"
        );
    }
}
