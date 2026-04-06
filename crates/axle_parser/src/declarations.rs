use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{
    Annotation, AnnotationArg, AxleType, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, ExportItem, FunctionDecl, ImportDecl, ImportItem,
    InterfaceDecl, InterfaceMethod, Parameter, StructDecl, StructField, TypeAliasDecl,
};
use axle_lexer::Token;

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
                | Token::TypeByte
                | Token::TypeShort
                | Token::TypeInt
                | Token::TypeLong
                | Token::TypeFloat
                | Token::TypeDouble
                | Token::TypeBool
                | Token::TypeChar
                | Token::TypeString
                | Token::Ptr
        )
    }

    /// Check if this looks like a function declaration (type name(...))
    /// by peeking ahead through type + identifier + checking for LParen
    fn is_function_declaration(&self) -> bool {
        // Pattern matching for function declarations:
        // - primitive type + identifier + LParen
        // - primitive type + identifier + Less (generics) ... eventually LParen
        // - identifier (custom type) + identifier + LParen
        // - identifier + Less (generics) + ... + identifier + LParen
        // - LParen (tuple type) + ... + identifier + LParen

        let peek0 = self.peek();

        // Check for tuple return type: (T, T) identifier(...)
        if matches!(&peek0, Token::LParen) {
            // For tuple types, we assume it's a function if we see LParen at the start
            return true;
        }

        // For regular types (primitives or custom), check pattern: type identifier ...
        if !self.is_type_keyword(&peek0) && !matches!(&peek0, Token::Identifier(_)) {
            return false;
        }

        // Handle generic types: identifier<T, U> or primitive_type<T>
        // If we see identifier followed by Less, skip to find the matching >
        // Then check for identifier followed by LParen
        if matches!(&peek0, Token::Identifier(_)) && matches!(self.peek_ahead(1), Token::Less) {
            // This looks like a generic type: ClassName<T, ...>
            // For generic types, we need to scan ahead further
            // Simple heuristic: if we see identifier < ... > identifier (, it's a function
            // Check positions: if we see something like identifier<...>identifier
            let mut depth = 0;
            let mut i = 1;
            let max_lookahead = 20; // reasonable limit

            loop {
                if i >= max_lookahead {
                    return false; // too many tokens, probably not a simple pattern
                }

                let token = self.peek_ahead(i);
                match &token {
                    Token::Less => depth += 1,
                    Token::Greater => {
                        depth -= 1;
                        if depth == 0 {
                            // Found closing > of generics
                            // Next should be identifier
                            let next = self.peek_ahead(i + 1);
                            if matches!(&next, Token::Identifier(_)) {
                                let after_name = self.peek_ahead(i + 2);
                                return matches!(&after_name, Token::LParen);
                            }
                            return false;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }

        // For non-generic types, check simpler pattern
        let peek1 = self.peek_ahead(1);
        if !matches!(&peek1, Token::Identifier(_)) {
            return false;
        }

        // Look at token after identifier
        let peek2 = self.peek_ahead(2);
        match &peek2 {
            // identifier followed by LParen -> function
            Token::LParen => true,
            // identifier followed by Less -> generic function
            Token::Less => true,
            // identifier followed by anything else -> variable
            _ => false,
        }
    }

    fn parse_field_separator(&mut self, context: &str) -> Result<(), ParseError> {
        if !self.check(&Token::RBrace)
            && !self.match_token(&Token::Comma)
            && !self.match_token(&Token::Semicolon)
        {
            return Err(self.error(&format!("Expected ',' or ';' after {} field", context)));
        }
        Ok(())
    }

    fn parse_struct_field(&mut self) -> Result<StructField, ParseError> {
        let field_start = self.current_span();

        let mut field_type = self.parse_type()?;
        let field_name = self.expect_identifier()?;

        field_type = self.parse_array_suffix(field_type)?;

        self.parse_field_separator("struct")?;

        Ok(StructField {
            name: field_name,
            field_type,
            annotations: vec![],
            is_shared: false,
            span: field_start,
        })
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
            Token::Function => self.parse_function_decl(is_async)?,
            // C++ style: type name(params) { body } or variable declaration
            // Allow type keywords, identifiers (for custom types), or other type tokens
            token if self.is_type_keyword(&token) || matches!(&token, Token::Identifier(_) | Token::LParen) || is_async => {
                if !is_async && !self.is_type_keyword(&token) && !matches!(&self.peek(), Token::Identifier(_) | Token::LParen) {
                    return Err(self.error(&format!("Expected declaration, got {:?}", self.peek())));
                }

                // At this point: either (async + type) or (just type)
                // Check if the next token after async is a valid type indicator
                if is_async && !self.is_type_keyword(&self.peek()) && !matches!(&self.peek(), Token::Identifier(_) | Token::LParen) {
                    // Just async with no type after? This is an error
                    return Err(self.error("Expected type after 'async'"));
                }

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
            Token::Struct => {
                self.deny_async(is_async, "struct")?;
                self.parse_struct_decl()?
            }
            Token::Class => {
                self.deny_async(is_async, "class")?;
                self.parse_class_decl()?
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

    /// Parse function declaration (C++ style: type name(params) { body })
    fn parse_function_decl(&mut self, is_async: bool) -> Result<DeclarationKind, ParseError> {
        // C++ style: type name(params) { body }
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

    /// Parse struct declaration (C++ style: type name, type name)
    fn parse_struct_decl(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Struct)?;
        let name = self.expect_identifier()?;

        let generic_params = self.maybe_parse_generic_params()?;
        let implements = self.parse_implements_list()?;

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Skip doc comments and parse annotations before each member
            self.skip_doc_comments();
            let _member_annotations = self.parse_annotations()?;

            // Check if this is a method (type identifier LParen) or a field
            if self.is_type_keyword(&self.peek()) && self.is_function_declaration() {
                match self.parse_function_decl(false)? {
                    DeclarationKind::Function(method) => methods.push(method),
                    _ => return Err(self.error("Expected function in struct method")),
                }
            } else {
                fields.push(self.parse_struct_field()?);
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
                // Check for async before method/field
                let is_async = self.match_token(&Token::Async);
                // Check if this is a method (type identifier LParen) or a field
                if (self.is_type_keyword(&self.peek()) || is_async) && self.is_function_declaration() {
                    match self.parse_function_decl(is_async)? {
                        DeclarationKind::Function(method) => {
                            members.push(ClassMember::Method(method));
                        }
                        _ => {
                            return Err(self.error("Expected function in class method"));
                        }
                    }
                } else {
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

    /// Parse a class field declaration
    /// Supports both "Type name" and "name Type" orders
    fn parse_class_field(&mut self) -> Result<StructField, ParseError> {
        let field_start = self.current_span();

        let (field_name, mut field_type) =
            if matches!(self.peek(), Token::Identifier(_)) && self.is_type_token_at(1) {
                let var_name = self.expect_identifier()?;
                let ty = self.parse_type()?;
                (var_name, ty)
            } else {
                let ty = self.parse_type()?;
                let var_name = self.expect_identifier()?;
                (var_name, ty)
            };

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
            is_shared: false,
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

    /// Parse interface declaration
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

            // Handle async before return type (C++ style: type name(...);)
            let _is_async = self.match_token(&Token::Async);

            let return_type = self.parse_type()?;
            let method_name = self.expect_identifier()?;

            self.expect(Token::LParen)?;
            let params = self.parse_parameter_list()?;
            self.expect(Token::RParen)?;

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

    /// Parse import declaration
    fn parse_import(&mut self) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Import)?;

        let items = if self.match_token(&Token::LBrace) {
            let mut import_items = vec![];
            loop {
                let item_start = self.current_span();
                // Allow keywords as import names (e.g., "spawn", "async", etc.)
                let name = match self.peek() {
                    Token::Identifier(n) => {
                        let n = n.clone();
                        self.advance();
                        n
                    }
                    Token::Spawn => {
                        self.advance();
                        "spawn".to_string()
                    }
                    Token::Async => {
                        self.advance();
                        "async".to_string()
                    }
                    Token::Await => {
                        self.advance();
                        "await".to_string()
                    }
                    _ => return Err(self.error("Expected identifier or keyword in import list")),
                };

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

    /// Parse parameter list
    fn parse_parameter_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
        let mut params = vec![];

        if !self.check(&Token::RParen) {
            loop {
                let param_start = self.current_span();
                let param_type = self.parse_type()?;
                let name = self.expect_identifier()?;

                params.push(Parameter {
                    name,
                    param_type,
                    span: param_start,
                });

                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }

        Ok(params)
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
    use axle_lexer::tokenize;

    #[test]
    fn test_parse_function_decl() {
        let source = "long add(int a, int b) { return a + b; }";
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
        let source = "struct Point { int x, int y }";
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
        let source = "class Counter { int value, }";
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
        let source = "interface Drawable { void draw(); }";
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
        let source = "int x = 42;";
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
        let source = "async string fetchUrl(string url) { return url; }";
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
        let source = "int compute(int x) { return x * x; }";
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
}
