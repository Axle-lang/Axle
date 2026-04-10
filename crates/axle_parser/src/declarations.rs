use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{Token, Visibility, Mutability, OwnershipKind};
use axle_ast::{
    Annotation, AnnotationArg, AxleType, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, ExportItem, FunctionDecl, ImportDecl, ImportItem,
    InterfaceDecl, InterfaceMethod, ImplBlockDecl, Parameter, StructDecl, StructField, TypeAliasDecl,
};

impl Parser {
    fn deny_async(&self, is_async: bool, decl_type: &str) -> Result<(), ParseError> {
        if is_async {
            Err(self.error(&format!("async cannot be applied to {}", decl_type)))
        } else {
            Ok(())
        }
    }

    /// Check if token is a type keyword (for C++ style function declarations)
    fn is_type_keyword(&self, token: &Token) -> bool {
        matches!(
            token,
            Token::Void
                | Token::TypeI8
                | Token::TypeI16
                | Token::TypeI32
                | Token::TypeI64
                | Token::TypeF32
                | Token::TypeF64
                | Token::TypeBoolean
                | Token::TypeChar
                | Token::TypeString
                | Token::Ptr
        )
    }

    /// Check if this looks like a function declaration (type name(...))
    /// by peeking ahead through type + identifier + checking for LParen
    fn is_function_declaration(&self) -> bool {
        // Save current position by checking lookahead pattern
        // If we see: [type] [identifier] [LParen] -> function
        // If we see: [type] [identifier] [=|;|,] -> variable

        // The current token should be a type keyword
        let peek_token = self.peek();
        if !self.is_type_keyword(&peek_token) && !matches!(&peek_token, Token::Identifier(_)) {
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

    fn parse_field_separator(&mut self, _context: &str) -> Result<(), ParseError> {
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

    fn parse_implements_list(&mut self) -> Result<Vec<String>, ParseError> {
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
            token if self.is_type_keyword(&token) || is_async => {
                if !is_async && !self.is_type_keyword(&token) {
                    return Err(self.error(&format!("Expected declaration, got {:?}", self.peek())));
                }

                if is_async && !self.is_type_keyword(&token) {
                    // Just async with no type after? This is an error
                    return Err(self.error("Expected type after 'async'"));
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
                self.deny_async(is_async, "import")?;
                self.parse_import()?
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

    /// Parse fn-style function declaration: fn name(params) : type throws { body }
    /// Example: fn add(a: i32, b: i32) : i32 { return a + b; }
    fn parse_fn_function_decl(&mut self, is_async: bool) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Fn)?;
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        // Return type is optional; if no colon or arrow, default to void
        let return_type = if self.match_token(&Token::Colon) || self.match_token(&Token::Arrow) {
            self.parse_type()?
        } else {
            AxleType::Void
        };

        let throws = if self.match_token(&Token::Throws) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        let body = self.parse_block()?;

        Ok(DeclarationKind::Function(FunctionDecl {
            name,
            params,
            return_type,
            body,
            throws,
            is_synchronized: false,
            is_async,
            generic_params,
        }))
    }

    fn parse_function_decl(&mut self, is_async: bool) -> Result<DeclarationKind, ParseError> {
        // Type-first syntax: returnType name(params) [used for variables, class methods]
        let return_type = self.parse_type()?;
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        let throws = if self.match_token(&Token::Throws) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        // Skip optional where clause: `where T : Bound, U : Bound2`
        if let Token::Identifier(w) = self.peek() {
            if w == "where" {
                while !self.check(&Token::LBrace) && !self.is_at_end() {
                    self.advance();
                }
            }
        }

        let body = self.parse_block()?;

        Ok(DeclarationKind::Function(FunctionDecl {
            name,
            params,
            return_type,
            body,
            throws,
            is_synchronized: false,
            is_async,
            generic_params,
        }))
    }

    /// Parse class declaration
    fn parse_class_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Class)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        let base_class = if self.match_token(&Token::Extends) {
            Some(self.expect_identifier()?)
        } else {
            None
        };

        let interfaces = self.parse_implements_list()?;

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
                if self.is_function_declaration() {
                    match self.parse_function_decl(is_async)? {
                        DeclarationKind::Function(method) => {
                            members.push(ClassMember::Method(method));
                        }
                        _ => {
                            return Err(self.error("Expected function in class method"));
                        }
                    }
                } else {
                    self.deny_async(is_async, "field")?;
                    let field = self.parse_class_field()?;
                    members.push(ClassMember::Field(field));
                }
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Class(ClassDecl {
            name,
            base_class,
            interfaces,
            members,
            generic_params,
        }))
    }

    /// Parse a class field declaration: [visibility] [const] [volatile] name : type
    fn parse_class_field(&mut self) -> Result<StructField, ParseError> {
        let field_start = self.current_span();

        // Parse visibility and modifiers
        let (visibility, mutability, is_volatile) = self.parse_field_modifiers();

        // Official syntax: "name : type"
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let mut field_type = self.parse_type()?;

        field_type = self.parse_array_suffix(field_type)?;

        if self.check(&Token::Assign) {
            return Err(
                self.error("Field initializers are not yet supported. Use constructor instead.")
            );
        }

        self.parse_field_separator("class")?;

        Ok(StructField {
            name: field_name,
            field_type,
            annotations: vec![],
            visibility,
            is_shared: false,
            mutability,
            is_volatile,
            span: field_start,
        })
    }

    /// Parse constructor
    fn parse_constructor(&mut self) -> Result<ConstructorDecl, ParseError> {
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

    /// Parse struct declaration: struct Name { field: type, ... }
    fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each field
            self.skip_doc_comments();
            let _field_annotations = self.parse_annotations()?;

            let field_start = self.current_span();

            // Parse visibility and modifiers
            let (visibility, mutability, is_volatile) = self.parse_field_modifiers();

            // Parse field: name : type
            let field_name = self.expect_identifier()?;
            self.expect(Token::Colon)?;
            let mut field_type = self.parse_type()?;
            field_type = self.parse_array_suffix(field_type)?;

            self.parse_field_separator("struct")?;

            fields.push(StructField {
                name: field_name,
                field_type,
                annotations: vec![],
                visibility,
                is_shared: false,
                mutability,
                is_volatile,
                span: field_start,
            });
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::Struct(StructDecl {
            name,
            fields,
            methods: vec![],
            generic_params,
            implements: vec![],
        }))
    }

    /// Parse interface declaration: interface Name { method(params) : type; ... }
    fn parse_interface_decl(&mut self) -> Result<DeclarationKind, ParseError> {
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
    fn parse_enum_decl(&mut self) -> Result<DeclarationKind, ParseError> {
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
    fn parse_type_alias(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::TypeAlias)?;
        let name = self.expect_identifier()?;
        self.expect(Token::Assign)?;
        let target = self.parse_type()?;
        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::TypeAlias(TypeAliasDecl { name, target }))
    }

    /// Parse impl block: impl TypeName { methods }
    fn parse_impl_block(&mut self) -> Result<DeclarationKind, ParseError> {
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
            } else if self.is_type_keyword(&self.peek()) || matches!(self.peek(), Token::Identifier(_)) {
                self.parse_function_decl(false)?
            } else {
                return Err(self.error("Expected function declaration in impl block"));
            };

            if let DeclarationKind::Function(func_decl) = method {
                methods.push(func_decl);
            } else {
                return Err(self.error("Expected function in impl block"));
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::ImplBlock(ImplBlockDecl {
            type_name,
            methods,
            span: start.merge(self.previous_span()),
        }))
    }

    /// Parse import declaration
    fn parse_import(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Import)?;

        let items = if self.match_token(&Token::LBrace) {
            let mut import_items = vec![];
            loop {
                let item_start = self.current_span();
                let name = self.expect_identifier()?;
                let alias = if self.match_token(&Token::As) {
                    Some(self.expect_identifier()?)
                } else {
                    None
                };
                import_items.push(ImportItem {
                    name,
                    alias,
                    span: item_start.merge(self.previous_span()),
                });

                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RBrace)?;
            import_items
        } else {
            return Err(self.error("Expected import list: import { X, Y } from \"module\""));
        };

        self.expect(Token::From)?;
        let source = if let Token::StringLiteral(s) = self.peek() {
            let s = s.clone();
            self.advance();
            s
        } else {
            return Err(self.error("Expected module source string"));
        };

        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::Import(ImportDecl { items, source }))
    }

    /// Parse export list: export { X, Y as Z };
    fn parse_export_list(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::LBrace)?;
        let mut items = vec![];
        loop {
            let item_start = self.current_span();
            let name = self.expect_identifier()?;
            let alias = if self.match_token(&Token::As) {
                Some(self.expect_identifier()?)
            } else {
                None
            };
            items.push(ExportItem {
                name,
                alias,
                span: item_start.merge(self.previous_span()),
            });

            if !self.match_token(&Token::Comma) {
                break;
            }
        }
        self.expect(Token::RBrace)?;
        self.expect(Token::Semicolon)?;

        Ok(DeclarationKind::ExportList(items))
    }

    /// Parse annotations
    fn parse_annotations(&mut self) -> Result<Vec<Annotation>, ParseError> {
        let mut annotations = vec![];

        while self.check(&Token::At) {
            self.advance();
            let start = self.current_span();
            let name = self.expect_identifier()?;

            let args = if self.match_token(&Token::LParen) {
                let mut annotation_args = vec![];
                if !self.check(&Token::RParen) {
                    loop {
                        if let Token::Identifier(key) = &self.peek() {
                            let key = key.clone();
                            let saved_pos = self.pos();
                            self.advance();
                            if self.check(&Token::Assign) {
                                self.advance();
                                let value = self.parse_expression()?;
                                annotation_args.push(AnnotationArg::Named { name: key, value });
                            } else {
                                // Not a named arg, backtrack and parse as positional
                                self.set_pos(saved_pos);
                                let value = self.parse_expression()?;
                                annotation_args.push(AnnotationArg::Positional(value));
                            }
                        } else {
                            let value = self.parse_expression()?;
                            annotation_args.push(AnnotationArg::Positional(value));
                        }

                        if !self.match_token(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.expect(Token::RParen)?;
                annotation_args
            } else {
                vec![]
            };

            annotations.push(Annotation {
                name,
                args,
                span: start,
            });
        }

        Ok(annotations)
    }

    /// Parse field visibility and modifiers: [public|private|protected] [const] [volatile]
    fn parse_field_modifiers(&mut self) -> (Visibility, Mutability, bool) {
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

        (visibility, mutability, is_volatile)
    }

    /// Parse parameter list
    fn parse_parameter_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
        let mut params = vec![];

        if !self.check(&Token::RParen) {
            loop {
                let param_start = self.current_span();

                // Official syntax: "name : type" or "name : ownership<type>"
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let (ownership, param_type) = self.parse_ownership_and_type()?;

                params.push(Parameter {
                    name,
                    param_type,
                    ownership,
                    span: param_start,
                });

                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }

        Ok(params)
    }

    /// Parse ownership qualifier and type: mut<T>, own<T>, shared<T>, or plain type
    /// Returns (OwnershipKind, InnerType)
    fn parse_ownership_and_type(&mut self) -> Result<(OwnershipKind, AxleType), ParseError> {
        // Check if the next token is an ownership qualifier (mut, own, shared) followed by <
        let is_ownership_qualifier = matches!(self.peek_ahead(1), Token::Less);

        let ownership = match self.peek() {
            Token::Mut if is_ownership_qualifier => {
                self.advance(); // consume 'mut'
                self.advance(); // consume '<'
                OwnershipKind::Mutable
            }
            Token::Own if is_ownership_qualifier => {
                self.advance(); // consume 'own'
                self.advance(); // consume '<'
                OwnershipKind::Owned
            }
            Token::Shared if is_ownership_qualifier => {
                self.advance(); // consume 'shared'
                self.advance(); // consume '<'
                OwnershipKind::Shared
            }
            _ => return Ok((OwnershipKind::Borrowed, self.parse_type()?)),
        };

        // Parse the inner type
        let inner_type = self.parse_type()?;
        self.expect(Token::Greater)?;
        Ok((ownership, inner_type))
    }

    /// Parse exception list (for throws)
    fn parse_exception_list(&mut self) -> Result<Vec<AxleType>, ParseError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::tokenize;

    #[test]
    fn test_parse_function_decl() {
        let source = "fn add(a: i32, b: i32) : i64 { return a + b; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.name, "add");
                    assert_eq!(func.params.len(), 2);
                    assert_eq!(func.params[0].name, "a");
                    assert_eq!(func.params[1].name, "b");
                    assert!(!func.body.statements.is_empty());
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_struct_decl() {
        let source = "struct Point { x: i32, y: i32 }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(s) => {
                    assert_eq!(s.name, "Point");
                    assert_eq!(s.fields.len(), 2);
                    assert_eq!(s.fields[0].name, "x");
                    assert_eq!(s.fields[1].name, "y");
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_class_decl() {
        let source = "class Counter { private value : i32, }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Class(c) => {
                    assert_eq!(c.name, "Counter");
                    assert_eq!(c.members.len(), 1);
                }
                _ => panic!("Expected class declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_enum_decl() {
        let source = "enum Color { Red, Green, Blue }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Enum(e) => {
                    assert_eq!(e.name, "Color");
                    assert_eq!(e.variants.len(), 3);
                    assert_eq!(e.variants[0].name, "Red");
                }
                _ => panic!("Expected enum declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_interface_decl() {
        let source = "interface Drawable { draw() : void; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Interface(i) => {
                    assert_eq!(i.name, "Drawable");
                    assert_eq!(i.methods.len(), 1);
                }
                _ => panic!("Expected interface declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_import_decl() {
        let source = "import { ArrayList } from \"std/collections\";";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Import(imp) => {
                    assert_eq!(imp.source, "std/collections");
                    assert_eq!(imp.items.len(), 1);
                }
                _ => panic!("Expected import declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_variable_decl() {
        let source = "const x : i32 = 42;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Variable(var) => {
                    assert_eq!(var.name, "x");
                    assert!(var.initializer.is_some());
                }
                _ => panic!("Expected variable declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_async_function_decl() {
        let source = "async fn fetchUrl(url: string) : string { return url; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.name, "fetchUrl");
                    assert!(func.is_async);
                    assert_eq!(func.params.len(), 1);
                    assert_eq!(func.params[0].name, "url");
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_sync_function_not_async() {
        let source = "fn compute(x: i32) : i32 { return x * x; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.name, "compute");
                    assert!(!func.is_async);
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    // ============================================================================
    // FIELD VISIBILITY & MODIFIERS TESTS
    // ============================================================================

    #[test]
    fn test_parse_struct_with_public_private_fields() {
        let source = "struct Point { public x : i32, private y : i32 }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.name, "Point");
                    assert_eq!(strct.fields.len(), 2);
                    assert_eq!(strct.fields[0].name, "x");
                    assert_eq!(strct.fields[0].visibility, Visibility::Public);
                    assert_eq!(strct.fields[1].name, "y");
                    assert_eq!(strct.fields[1].visibility, Visibility::Private);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_struct_with_protected_visibility() {
        let source = "struct Node { protected value : i32, protected next : Node }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.name, "Node");
                    assert_eq!(strct.fields[0].visibility, Visibility::Protected);
                    assert_eq!(strct.fields[1].visibility, Visibility::Protected);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_struct_with_const_modifier() {
        let source = "struct Config { public const threshold : i32 }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.fields[0].name, "threshold");
                    assert_eq!(strct.fields[0].mutability, Mutability::Const);
                    assert_eq!(strct.fields[0].visibility, Visibility::Public);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_struct_with_volatile_modifier() {
        let source = "struct Counter { public volatile count : i32 }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.fields[0].name, "count");
                    assert!(strct.fields[0].is_volatile);
                    assert_eq!(strct.fields[0].mutability, Mutability::Mutable);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_struct_with_all_modifiers() {
        let source = "struct Registry { public const volatile status : i32, private id : string }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.fields.len(), 2);
                    // First field: public const volatile
                    assert_eq!(strct.fields[0].visibility, Visibility::Public);
                    assert_eq!(strct.fields[0].mutability, Mutability::Const);
                    assert!(strct.fields[0].is_volatile);
                    // Second field: private (default mutable)
                    assert_eq!(strct.fields[1].visibility, Visibility::Private);
                    assert_eq!(strct.fields[1].mutability, Mutability::Mutable);
                    assert!(!strct.fields[1].is_volatile);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_class_with_mixed_visibilities() {
        let source = "class Person {
            public name : string,
            private age : i32,
            protected ssn : string,
            public const id : i64
        }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Class(cls) => {
                    assert_eq!(cls.name, "Person");
                    assert_eq!(cls.members.len(), 4);
                }
                _ => panic!("Expected class declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_type_basic() {
        let source = "let counter : atomic<i32> = 0;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Variable(var) => {
                    assert_eq!(var.name, "counter");
                    // Verify atomic<i32> parses as a type (not a keyword modifier)
                    match &var.var_type {
                        Some(AxleType::Named { name, generic_args }) => {
                            assert_eq!(name, "atomic");
                            assert_eq!(generic_args.len(), 1);
                        }
                        _ => panic!("Expected Some(Named type with generics)"),
                    }
                }
                _ => panic!("Expected variable declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_atomic_string_type() {
        let source = "let atomicStr : atomic<string>;";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Variable(var) => {
                    assert_eq!(var.name, "atomicStr");
                    // Verify atomic<string> parses correctly
                    match &var.var_type {
                        Some(AxleType::Named { name, generic_args }) => {
                            assert_eq!(name, "atomic");
                            assert_eq!(generic_args.len(), 1);
                        }
                        _ => panic!("Expected Some(Named type with generics)"),
                    }
                }
                _ => panic!("Expected variable declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_default_visibility_is_private() {
        let source = "struct Secret { data : i32 }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.fields[0].visibility, Visibility::Private);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_struct_fields_all_combinations() {
        let source = "struct Container {
            public x : i32,
            private y : i32,
            protected z : i32,
            const invariant : i64,
            volatile changing : boolean,
            public const secure : string,
            protected volatile state : i32
        }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Struct(strct) => {
                    assert_eq!(strct.fields.len(), 7);
                    // Verify each field's modifiers
                    assert_eq!(strct.fields[0].visibility, Visibility::Public);
                    assert_eq!(strct.fields[1].visibility, Visibility::Private);
                    assert_eq!(strct.fields[2].visibility, Visibility::Protected);
                    assert_eq!(strct.fields[3].mutability, Mutability::Const);
                    assert_eq!(strct.fields[4].mutability, Mutability::Mutable);
                    assert_eq!(strct.fields[5].mutability, Mutability::Const);
                    assert_eq!(strct.fields[6].mutability, Mutability::Mutable);
                    assert!(strct.fields[6].is_volatile);
                }
                _ => panic!("Expected struct declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    // ============================================================================
    // OWNERSHIP QUALIFIER TESTS
    // ============================================================================

    #[test]
    fn test_parse_param_borrowed() {
        let source = "fn f(x: i32) : i32 { return x; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.params[0].name, "x");
                    assert_eq!(func.params[0].ownership, OwnershipKind::Borrowed);
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_param_mutable() {
        let source = "fn f(x: mut<i32>) : i32 { return x; }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.params[0].name, "x");
                    assert_eq!(func.params[0].ownership, OwnershipKind::Mutable);
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_param_owned() {
        let source = "fn f(user: own<User>) : void { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.params[0].name, "user");
                    assert_eq!(func.params[0].ownership, OwnershipKind::Owned);
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_param_shared() {
        let source = "fn f(data: shared<Data>) : void { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.params[0].name, "data");
                    assert_eq!(func.params[0].ownership, OwnershipKind::Shared);
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }

    #[test]
    fn test_parse_mixed_ownership() {
        let source = "fn f(a: i32, b: mut<i32>, c: own<User>) : void { }";
        let tokens = tokenize(source).expect("Tokenize failed");
        let mut parser = Parser::new(tokens);

        match parser.parse_declaration() {
            Ok(decl) => match decl.kind {
                DeclarationKind::Function(func) => {
                    assert_eq!(func.params.len(), 3);
                    assert_eq!(func.params[0].ownership, OwnershipKind::Borrowed);
                    assert_eq!(func.params[1].ownership, OwnershipKind::Mutable);
                    assert_eq!(func.params[2].ownership, OwnershipKind::Owned);
                }
                _ => panic!("Expected function declaration"),
            },
            Err(e) => panic!("Parse error: {:?}", e),
        }
    }
}
