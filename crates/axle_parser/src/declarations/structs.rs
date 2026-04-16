//! Struct, class, enum, interface, impl block, and type alias parsing.

use crate::error::ParseError;
use crate::messages::{
    ERR_EXPECTED_FUNCTION_IN_CLASS, ERR_EXPECTED_FUNCTION_IN_IMPL,
    ERR_FIELD_INITIALIZERS_NOT_SUPPORTED,
};
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{
    Annotation, ClassDecl, ClassMember, ConstructorDecl, DeclarationKind, EnumDecl, EnumVariant,
    ImplBlockDecl, InterfaceDecl, InterfaceMethod, Mutability, StructDecl, StructField,
    TypeAliasDecl, Visibility,
};

impl Parser {
    /// Parse class declaration
    pub(crate) fn parse_class_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        let is_abstract = self.match_token(&Token::Abstract);
        self.expect(Token::Class)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        let base_class = if self.match_token(&Token::Extends) {
            Some(self.parse_type()?)
        } else {
            None
        };

        let interfaces = self.parse_implements_list_as_types()?;

        self.expect(Token::LBrace)?;
        let mut members = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each member
            self.skip_doc_comments();
            let _member_annotations = self.parse_annotations()?;

            if self.check(&Token::Constructor) {
                let ctor = self.parse_constructor()?;
                members.push(ClassMember::Constructor(ctor));
            } else {
                // Check for async before function
                let is_async = self.match_token(&Token::Async);

                // Use fn syntax if we see 'native' or 'fn', otherwise try type-first syntax
                let decl = if self.check(&Token::Native) || self.check(&Token::Fn) {
                    self.parse_fn_function_decl(is_async)?
                } else if self.is_function_declaration() {
                    self.parse_function_decl(is_async)?
                } else {
                    self.deny_async(is_async, "field")?;
                    let field = self.parse_class_field()?;
                    members.push(ClassMember::Field(field));
                    continue;
                };

                match decl {
                    DeclarationKind::Function(method) => {
                        members.push(ClassMember::Method(method));
                    }
                    _ => {
                        return Err(self.error(ERR_EXPECTED_FUNCTION_IN_CLASS));
                    }
                }
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Class(ClassDecl {
            name,
            is_abstract,
            base_class,
            interfaces,
            members,
            generic_params,
        }))
    }

    /// Parse a struct/class field: [visibility] [const] [volatile] name : type
    /// Shared by struct fields (with annotations) and class fields (without).
    pub(crate) fn parse_struct_field(
        &mut self,
        annotations: Vec<Annotation>,
    ) -> Result<StructField, ParseError> {
        let field_start = self.current_span();

        // Parse visibility and modifiers
        let (visibility, mutability, is_volatile) = self.parse_field_modifiers();

        // Official syntax: "name : type"
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let mut field_type = self.parse_type()?;

        field_type = self.parse_array_suffix(field_type)?;

        if self.check(&Token::Assign) {
            return Err(self.error(ERR_FIELD_INITIALIZERS_NOT_SUPPORTED));
        }

        self.parse_field_separator()?;

        Ok(StructField {
            name: field_name,
            field_type,
            annotations,
            visibility,
            is_shared: false,
            mutability,
            is_volatile,
            span: field_start,
        })
    }

    /// Parse a class field declaration: [visibility] [const] [volatile] name : type
    /// Wrapper around parse_struct_field with empty annotations.
    pub(crate) fn parse_class_field(&mut self) -> Result<StructField, ParseError> {
        self.parse_struct_field(vec![])
    }

    /// Parse constructor
    pub(crate) fn parse_constructor(&mut self) -> Result<ConstructorDecl, ParseError> {
        self.expect(Token::Constructor)?;
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        // Optional super() call
        let super_args = if self.match_token(&Token::Colon) {
            self.expect_identifier_value("super")?;
            self.expect(Token::LParen)?;
            let mut args = vec![];
            if !self.check(&Token::RParen) {
                loop {
                    args.push(self.parse_expression()?);
                    if !self.match_token(&Token::Comma) {
                        break;
                    }
                }
            }
            self.expect(Token::RParen)?;
            Some(args)
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(ConstructorDecl {
            params,
            body,
            super_args,
        })
    }

    /// Parse struct declaration: struct Name [implements Interface, ...] { field: type, ... }
    /// Also supports method declarations inside the struct body.
    pub(crate) fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        // Parse optional implements list
        let implements = self.parse_implements_list()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each member
            self.skip_doc_comments();
            let member_annotations = self.parse_annotations()?;

            // Check for method declaration: native, fn, or async keyword
            if self.check(&Token::Native) || self.check(&Token::Fn) {
                let is_async = false;
                let decl = self.parse_fn_function_decl(is_async)?;
                if let DeclarationKind::Function(method) = decl {
                    methods.push(method);
                }
            } else if self.check(&Token::Async) {
                let _ = self.match_token(&Token::Async);
                let decl = self.parse_fn_function_decl(true)?;
                if let DeclarationKind::Function(method) = decl {
                    methods.push(method);
                }
            } else if self.is_function_declaration() {
                let decl = self.parse_function_decl(false)?;
                if let DeclarationKind::Function(method) = decl {
                    methods.push(method);
                }
            } else {
                fields.push(self.parse_struct_field(member_annotations)?);
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Struct(StructDecl {
            name,
            fields,
            methods,
            generic_params,
            implements,
        }))
    }

    /// Parse interface declaration: interface Name { method(params) : type; ... }
    pub(crate) fn parse_interface_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Interface)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LBrace)?;
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each method
            self.skip_doc_comments();
            let _member_annotations = self.parse_annotations()?;

            let method_start = self.current_span();

            // Parse method: name(params) : type
            let method_name = self.expect_identifier()?;

            self.expect(Token::LParen)?;
            let params = self.parse_parameter_list()?;
            self.expect(Token::RParen)?;

            self.expect(Token::Colon)?;
            let return_type = self.parse_type()?;

            let throws = if self.match_token(&Token::Throws) {
                self.parse_exception_list()?
            } else {
                vec![]
            };

            self.expect(Token::Semicolon)?;

            methods.push(InterfaceMethod {
                name: method_name,
                params,
                return_type,
                throws,
                span: method_start,
            });
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Interface(InterfaceDecl {
            name,
            methods,
            generic_params,
        }))
    }

    /// Parse enum declaration
    pub(crate) fn parse_enum_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Enum)?;
        let name = self.expect_identifier()?;

        self.expect(Token::LBrace)?;
        let mut variants = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let variant_start = self.current_span();
            let variant_name = self.expect_identifier()?;

            let fields = if self.check(&Token::LParen) {
                self.advance();
                let mut field_types = vec![];
                if !self.check(&Token::RParen) {
                    loop {
                        field_types.push(self.parse_type()?);
                        if !self.match_token(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.expect(Token::RParen)?;
                field_types
            } else {
                vec![]
            };

            self.match_token(&Token::Comma);

            variants.push(EnumVariant {
                name: variant_name,
                fields,
                span: variant_start,
            });
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Enum(EnumDecl { name, variants }))
    }

    /// Parse type alias declaration
    pub(crate) fn parse_type_alias(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::TypeAlias)?;
        let name = self.expect_identifier()?;
        self.expect(Token::Assign)?;
        let target = self.parse_type()?;
        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::TypeAlias(TypeAliasDecl { name, target }))
    }

    /// Parse impl block: impl TypeName { methods }
    pub(crate) fn parse_impl_block(&mut self) -> Result<DeclarationKind, ParseError> {
        let start = self.current_span();
        self.expect(Token::Impl)?;
        let type_name = self.expect_identifier()?;
        self.expect(Token::LBrace)?;

        let mut methods = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Parse method declarations
            // Support both fn-style and type-first style methods
            let method = if self.check(&Token::Fn) {
                self.parse_fn_function_decl(false)?
            } else if Self::is_type_token(&self.peek())
                || matches!(self.peek(), Token::Identifier(_))
            {
                self.parse_function_decl(false)?
            } else {
                return Err(self.error(ERR_EXPECTED_FUNCTION_IN_IMPL));
            };

            if let DeclarationKind::Function(func_decl) = method {
                methods.push(func_decl);
            } else {
                return Err(self.error(ERR_EXPECTED_FUNCTION_IN_IMPL));
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::ImplBlock(ImplBlockDecl {
            type_name,
            methods,
            span: start.merge(self.previous_span()),
        }))
    }

    /// Parse field visibility and modifiers: [public|private|protected] [const] [volatile]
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
        // Consume `final` modifier (immutability semantics handled in Phase 05+)
        let _is_final = self.match_token(&Token::Final);
        // `volatile` may also appear after `final`
        let is_volatile = is_volatile || self.match_token(&Token::Volatile);

        (visibility, mutability, is_volatile)
    }

    /// Parse field separator (optional comma or semicolon between fields)
    pub(crate) fn parse_field_separator(&mut self) -> Result<(), ParseError> {
        // Field separators are optional — fields can be followed by:
        // - closing brace (end of struct)
        // - comma (explicit separator)
        // - semicolon (explicit separator)
        // - EOF or next field (implicit, no separator needed)
        // So we just try to match comma or semicolon if present, but don't error if missing
        self.match_token(&Token::Comma);
        self.match_token(&Token::Semicolon);
        Ok(())
    }

    /// Parse implements list (interfaces implemented by a class) — returns strings (legacy)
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

    /// Parse implements list as AxleType (for ClassDecl)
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
