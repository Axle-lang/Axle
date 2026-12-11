//! Declaration parsing — functions, structs, classes, enums,
//! traits, `use` directives, and annotations.
//!
//! All parsing is implemented as methods on `Parser` via `impl`
//! blocks. Entry point is `Parser::parse_declaration()` which
//! dispatches to specialised parsers:
//!
//! - **Functions**: `parse_fn_function_decl`, `build_function_decl`
//! - **Structs / Classes**: `parse_struct_decl`, `parse_class_decl`,
//!   `parse_struct_field`
//! - **Other types**: `parse_enum_decl`, `parse_trait_decl`,
//!   `parse_type_alias`
//! - **Modules**: `parse_use`
//! - **Annotations**: `parse_annotations`, `parse_annotation_arg`
//!
//! Error handling: all parsing errors are accumulated in
//! `parser.errors` without panicking.

pub(crate) mod annotations;
pub(crate) mod derive;
pub(crate) mod extern_marker;
pub(crate) mod functions;
pub(crate) mod structs;
pub(crate) mod use_decl;

use axle_ast::declaration::EmptyExternBlock;
use axle_ast::declaration::{Annotation, Declaration, DeclarationKind, Visibility};
use axle_ast::{NodeId, Span};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::{self, ERR_EXPECTED_TYPE_AFTER_ASYNC};
use crate::parser::Parser;
use crate::statements::variables::VarDeclSite;

/// What one top-level item parsed to.
pub(crate) enum TopLevelItem {
    /// The declarations the item expanded to: one, or one per member of an
    /// `extern … from` block.
    Declarations(Vec<Declaration>),
    /// An `extern … from` block that wrote no member, and so expanded to no
    /// declaration.
    EmptyExternBlock(EmptyExternBlock),
}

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
        self.parse_annotated_declaration(start, id, annotations)
    }

    /// One top-level item: a declaration, or an `extern "<abi>" from "<lib>"`
    /// block, which is the one form that yields *many* — the reason it is
    /// routed here and not inside [`Self::parse_declaration`], whose contract
    /// is one declaration per call.
    ///
    /// The annotations are read once and handed to whichever parser the token
    /// after them selects, so the block and the ordinary path share one
    /// reading of the annotation grammar.
    pub(crate) fn parse_top_level_item(&mut self) -> Result<TopLevelItem, ParseError> {
        let start = self.current_span();
        let annotations = self.parse_annotations()?;
        if self.at_extern_block() {
            return self.parse_extern_block(start, annotations);
        }
        // Minted here, past the block branch: a block's members each take their
        // own id, so one minted for the block would be burned unused.
        let id = self.next_id();
        self.parse_annotated_declaration(start, id, annotations)
            .map(|declaration| TopLevelItem::Declarations(vec![declaration]))
    }

    /// The declaration that follows `annotations`, already consumed.
    fn parse_annotated_declaration(
        &mut self,
        start: Span,
        id: NodeId,
        annotations: Vec<Annotation>,
    ) -> Result<Declaration, ParseError> {
        let visibility = self.parse_visibility()?;
        let is_async = self.match_token(&Token::Async);

        // The retired spelling reaches here as an identifier, which every
        // arm below would misread as the start of something else.
        if let Some(e) = self.retired_native_spelling() {
            return Err(e);
        }
        // `function f() { … }` and `loop { … }` at file scope: named here, or the
        // declaration parsers below would each misread the first word.
        if let Some(e) = self.refuse_foreign_statement() {
            return Err(e);
        }

        let kind = match self.peek() {
            Token::Fn => self.parse_fn_function_decl(start, is_async, visibility)?,
            // `extern "<abi>"` qualifies three things, and the keyword after the
            // ABI string says which: a *call* crossing to the other side
            // (`extern "C" fn`) or a *layout* that came from there
            // (`extern "C" struct` / `class`, whose fields keep C order). Each
            // parser consumes the marker itself, so the dispatch only routes —
            // including the malformed marker, which earns its diagnostic there.
            Token::Extern if self.extern_marker_precedes(&Token::Struct) => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_STRUCT)?;
                self.parse_struct_decl()?
            }
            Token::Extern if self.extern_marker_precedes(&Token::Class) => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_CLASS)?;
                self.parse_class_decl()?
            }
            Token::Extern => self.parse_fn_function_decl(start, is_async, visibility)?,
            // A leading type keyword at top level reaches the constant parser,
            // which refuses it by name: a file-scope item is declared with
            // `const`, and functions always use the `fn` form.
            token if Self::is_type_token(&token) || is_async => {
                if !Self::is_type_token(&token) {
                    return Err(self.error(ERR_EXPECTED_TYPE_AFTER_ASYNC));
                }
                self.deny_async(is_async, messages::ERR_ASYNC_ON_VARIABLE_DECL)?;
                DeclarationKind::Variable(self.parse_variable_decl(VarDeclSite::FileScope)?)
            }
            Token::Class => {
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
            Token::Trait => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_TRAIT)?;
                self.parse_trait_decl()?
            }
            Token::Enum => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_ENUM)?;
                self.parse_enum_decl()?
            }
            Token::TypeAlias => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_TYPE_ALIAS)?;
                self.parse_type_alias()?
            }
            Token::Use => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_USE)?;
                self.parse_use()?
            }
            _ if self.at_impl_block() => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_IMPL)?;
                self.parse_impl_decl()?
            }
            _ if self.is_variable_decl_start() => {
                self.deny_async(is_async, messages::ERR_ASYNC_ON_VARIABLE_DECL)?;
                let var_decl = self.parse_variable_decl(VarDeclSite::FileScope)?;
                DeclarationKind::Variable(var_decl)
            }
            // A well-formed statement that is simply in the wrong place
            // (`test(5);` / `if …` / an assignment at file scope) gets an
            // actionable diagnostic rather than the cryptic generic one,
            // which stays reserved for genuinely malformed input.
            _ if self.starts_statement() => {
                return Err(self.error_hint(
                    messages::ERR_STATEMENT_AT_TOP_LEVEL,
                    messages::HINT_STATEMENT_AT_TOP_LEVEL,
                ))
            }
            Token::RBrace => {
                return Err(self.error_hint(
                    messages::ERR_UNMATCHED_CLOSING_BRACE,
                    messages::HINT_UNMATCHED_CLOSING_BRACE,
                ))
            }
            _ => return Err(self.error(&messages::expected_declaration(&self.peek()))),
        };

        let mut kind = kind;
        self.expand_derives(&mut kind, &annotations, start)?;
        // A declaration's annotations are copied onto the item too, so a consumer
        // holding only the item reads them as one holding the `Declaration` would.
        // Load-bearing for a *method*, which has no enclosing `Declaration` at all.
        match &mut kind {
            DeclarationKind::Function(f) => f.annotations.clone_from(&annotations),
            DeclarationKind::Class(c) => c.annotations.clone_from(&annotations),
            DeclarationKind::Exception(e) => e.annotations.clone_from(&annotations),
            DeclarationKind::Struct(s) => s.annotations.clone_from(&annotations),
            DeclarationKind::Trait(t) => t.annotations.clone_from(&annotations),
            _ => {}
        }

        let mut decl = Declaration::new(kind, start, id);
        // The marker points at the first token; the extent runs to the last
        // one the item consumed, which is what a consumer of the item as a
        // region needs.
        decl.extent = start.merge(self.previous_span());
        decl.annotations = annotations;
        decl.visibility = visibility;
        Ok(decl)
    }

    /// Whether the upcoming token begins a *statement* — a recognizable
    /// construct (a call / assignment, `if`, `for`, `while`, `return`,
    /// `match`, a block, …) that is valid inside a function body but
    /// misplaced at the top level. Declaration-leading tokens are handled
    /// by the dispatch above, so reaching here with one of these means the
    /// user wrote runnable code at file scope.
    fn starts_statement(&self) -> bool {
        matches!(
            self.peek(),
            Token::Identifier(_)
                | Token::IntLiteral(_)
                | Token::FloatLiteral(_)
                | Token::StringLiteral(_)
                | Token::True
                | Token::False
                | Token::Null
                | Token::If
                | Token::For
                | Token::While
                | Token::Do
                | Token::Match
                | Token::Return
                | Token::Break
                | Token::Continue
                | Token::Throw
                | Token::Try
                | Token::Defer
                | Token::Unsafe
                | Token::SelfKw
                | Token::Super
                | Token::New
                | Token::Spawn
                | Token::Await
                | Token::LBrace
                | Token::LParen
        )
    }

    /// Consume an optional leading visibility marker — `pub`, or a
    /// `pub(X)` narrowed to `file`, `crate` or `derived`. Its absence is
    /// [`Visibility::Private`]: the smallest scope enclosing the
    /// declaration.
    ///
    /// One parser for items and for fields, so the two cannot come to
    /// accept different spellings of the same ladder.
    pub(crate) fn parse_visibility(&mut self) -> Result<Visibility, ParseError> {
        if !self.match_token(&Token::Pub) {
            return Ok(Visibility::Private);
        }
        if !self.match_token(&Token::LParen) {
            return Ok(Visibility::Public);
        }
        let scope = match self.peek() {
            Token::Identifier(name) => name.clone(),
            _ => return Err(self.error(messages::ERR_UNKNOWN_VISIBILITY_SCOPE)),
        };
        let narrowed = match scope.as_str() {
            "file" => Visibility::File,
            "crate" => Visibility::Crate,
            "derived" => Visibility::Derived,
            _ => return Err(self.error(messages::ERR_UNKNOWN_VISIBILITY_SCOPE)),
        };
        self.advance();
        self.expect(Token::RParen)?;
        Ok(narrowed)
    }
}

#[cfg(test)]
mod visibility_tests {
    use axle_ast::declaration::{ClassMember, DeclarationKind, Visibility};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse_one(src: &str) -> Result<axle_ast::declaration::Declaration, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_declaration().map_err(|_| ())
    }

    /// Every rung, from the source spelling to the value. Written as one
    /// table so a rung that stops parsing is a row, not a missing test.
    #[test]
    fn test_each_marker_parses_to_its_rung() {
        for (marker, expected) in [
            ("", Visibility::Private),
            ("pub(derived) ", Visibility::Derived),
            ("pub(file) ", Visibility::File),
            ("pub(crate) ", Visibility::Crate),
            ("pub ", Visibility::Public),
        ] {
            let src = format!("{marker}fn f() : i32 {{ return 1; }}");
            let decl = parse_one(&src).unwrap_or_else(|_| panic!("`{marker}` must parse"));
            assert_eq!(decl.visibility, expected, "marker `{marker}`");
        }
    }

    /// A field takes the same ladder from the same parser, so the two
    /// positions cannot drift into accepting different spellings.
    #[test]
    fn test_a_field_takes_every_rung_too() {
        let decl = parse_one(
            "class C {
                 a : i64;
                 pub(derived) b : i64;
                 pub(file) c : i64;
                 pub(crate) d : i64;
                 pub e : i64;
             }",
        )
        .expect("parse");
        let DeclarationKind::Class(class) = &decl.kind else {
            panic!("expected a class");
        };
        let seen: Vec<Visibility> = class
            .members
            .iter()
            .filter_map(|m| match m {
                ClassMember::Field(f) => Some(f.visibility),
                _ => None,
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                Visibility::Private,
                Visibility::Derived,
                Visibility::File,
                Visibility::Crate,
                Visibility::Public,
            ]
        );
    }

    /// `pub(…)` narrows to a **place**, and there are two. Anything else
    /// is refused where it was written rather than read as a `pub` with
    /// a stray parenthesis after it.
    #[test]
    fn test_pub_with_an_unknown_scope_is_refused() {
        assert!(parse_one("pub(module) fn f() : i32 { return 1; }").is_err());
        assert!(parse_one("pub(super) fn f() : i32 { return 1; }").is_err());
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
    fn test_top_level_statement_gets_actionable_diagnostic() {
        // A well-formed call at file scope is recognizable, just misplaced:
        // it must report the body-placement rule, not "expected declaration".
        let tokens = tokenize("test(5);").expect("lex");
        let mut parser = crate::Parser::new(tokens);
        let err = parser
            .parse_declaration()
            .expect_err("statement at top level");
        assert!(
            err.message.contains("inside a function body"),
            "unexpected message: {}",
            err.message
        );
        assert!(err.hint.is_some(), "diagnostic must carry a fix hint");
    }

    #[test]
    fn test_java_public_spelling_is_not_a_visibility_marker() {
        // `public` is a plain identifier, not a visibility marker, so
        // `public fn …` does not parse as an item.
        assert!(parse_one("public fn legacy() : i32 { return 0; }").is_err());
    }

    #[test]
    fn test_parse_pub_struct_marks_public() {
        let decl = parse_one("pub struct Point { x : i32 }").expect("parse");
        assert_eq!(decl.visibility, Visibility::Public);
    }

    /// `pub use` is a re-export: the importing crate hands the name on to its
    /// own dependents. The visibility is parsed before the declaration kind is
    /// dispatched, so a `use` carries it like any other item.
    #[test]
    fn test_parse_pub_use_marks_public() {
        let decl = parse_one("pub use crate::math::add;").expect("parse");
        assert_eq!(decl.visibility, Visibility::Public);
        assert!(matches!(decl.kind, DeclarationKind::Use(_)));
    }

    /// A bare `use` stays crate-private — the default, and the thing a
    /// re-export has to be distinguishable from.
    #[test]
    fn test_parse_bare_use_stays_private() {
        let decl = parse_one("use crate::math::add;").expect("parse");
        assert_eq!(decl.visibility, Visibility::Private);
    }
}
