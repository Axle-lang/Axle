use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{
    Annotation, AnnotationArg, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, FunctionDecl, ImportDecl, ImportItem, InterfaceDecl,
    InterfaceMethod, Parameter, StructDecl, StructField, TypeAliasDecl,
};
use axle_lexer::Token;

impl Parser {
    /// Parse top-level declaration
    pub fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
        let start = self.current_span();
        let id = self.next_id();

        // Parse annotations
        let annotations = self.parse_annotations()?;

        // Parse export modifier
        let is_export = self.match_token(&Token::Export);

        // Check for async keyword (only before function)
        let is_async = self.match_token(&Token::Async);

        let kind = match self.peek() {
            Token::Function => self.parse_function_decl(is_async)?,
            Token::Struct => {
                if is_async {
                    return Err(self.error("async cannot be applied to struct"));
                }
                self.parse_struct_decl()?
            }
            Token::Class => {
                if is_async {
                    return Err(self.error("async cannot be applied to class"));
                }
                self.parse_class_decl()?
            }
            Token::Interface => {
                if is_async {
                    return Err(self.error("async cannot be applied to interface"));
                }
                self.parse_interface_decl()?
            }
            Token::Enum => {
                if is_async {
                    return Err(self.error("async cannot be applied to enum"));
                }
                self.parse_enum_decl()?
            }
            Token::TypeAlias => {
                if is_async {
                    return Err(self.error("async cannot be applied to type alias"));
                }
                self.parse_type_alias()?
            }
            Token::Import => {
                if is_async {
                    return Err(self.error("async cannot be applied to import"));
                }
                self.parse_import()?
            }
            _ if self.is_variable_decl_start() => {
                if is_async {
                    return Err(self.error("async cannot be applied to variable declaration"));
                }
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

    /// Parse function declaration (with optional async flag)
    fn parse_function_decl(&mut self, is_async: bool) -> Result<DeclarationKind, ParseError> {
        self.expect(Token::Function)?;
        let name = self.expect_identifier()?;

        // Generic parameters
        let generic_params = self.maybe_parse_generic_params()?;

        // Parameters
        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        // Return type
        self.expect(Token::Colon)?;
        let return_type = self.parse_type()?;

        // Exception list
        let throws = if self.match_token(&Token::Throws) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        // Body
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

        // Interfaces
        let mut implements = vec![];
        if self.match_token(&Token::Implements) {
            loop {
                implements.push(self.expect_identifier()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }

        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut methods = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Check if this is a method declaration
            if self.check(&Token::Function) {
                // Parse method as a FunctionDecl
                match self.parse_function_decl(false)? {
                    DeclarationKind::Function(method) => {
                        methods.push(method);
                    }
                    _ => {
                        return Err(self.error("Expected function in struct method"));
                    }
                }
            } else {
                // Parse as a struct field
                let field_start = self.current_span();

                // Parse type first (C++ style: type field_name)
                let mut field_type = self.parse_type()?;
                let field_name = self.expect_identifier()?;

                // Handle C-style array declaration: type name[] or type name[size]
                while self.check(&Token::LBracket) {
                    self.advance();
                    let size = if !self.check(&Token::RBracket) {
                        let size_expr = self.parse_expression()?;
                        // Convert Expression to u64 size if it's an integer literal
                        match &size_expr.kind {
                            axle_ast::ExpressionKind::IntLiteral(n) => u64::try_from(*n)
                                .map_err(|_| self.error("Array size must be non-negative"))?,
                            _ => {
                                return Err(self.error("Array size must be an integer literal, not a computed expression"));
                            }
                        }
                    } else {
                        0 // Unsized array [] has size 0 as marker
                    };
                    self.expect(Token::RBracket)?;
                    field_type = axle_ast::AxleType::Array {
                        element_type: Box::new(field_type),
                        size: if size > 0 { Some(size) } else { None },
                    };
                }

                // Expect comma or semicolon as separator (optional before closing brace)
                if !self.check(&Token::RBrace)
                    && !self.match_token(&Token::Comma)
                    && !self.match_token(&Token::Semicolon)
                {
                    return Err(self.error("Expected ',' or ';' after struct field"));
                }

                fields.push(StructField {
                    name: field_name,
                    field_type,
                    annotations: vec![],
                    is_shared: false,
                    span: field_start,
                });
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

        // Base class
        let base_class = if self.match_token(&Token::Extends) {
            Some(self.expect_identifier()?)
        } else {
            None
        };

        // Interfaces
        let mut interfaces = vec![];
        if self.match_token(&Token::Implements) {
            loop {
                interfaces.push(self.expect_identifier()?);
                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }

        self.expect(Token::LBrace)?;
        let mut members = vec![];

        while !self.check(&Token::RBrace) && !self.is_at_end() {
            if self.check(&Token::Constructor) {
                let ctor = self.parse_constructor()?;
                members.push(ClassMember::Constructor(ctor));
            } else if self.check(&Token::Function) {
                // Parse method as a FunctionDecl (reuses the same logic as struct methods)
                match self.parse_function_decl(false)? {
                    DeclarationKind::Function(method) => {
                        members.push(ClassMember::Method(method));
                    }
                    _ => {
                        return Err(self.error("Expected function in class method"));
                    }
                }
            } else {
                // Field: support both "Type name" and "name Type" orders
                let field_start = self.current_span();

                // Support both declaration orders:
                // 1. "Type name = value"  (standard C++ style)
                // 2. "name Type = value"  (alternative, for cases like "cache FibCache")
                let (field_name, mut field_type) =
                    if matches!(self.peek(), Token::Identifier(_)) && self.is_type_token_at(1) {
                        // "name Type" order: variable name comes before type
                        let var_name = self.expect_identifier()?;
                        let ty = self.parse_type()?;
                        (var_name, ty)
                    } else {
                        // "Type name" order: type comes before variable name
                        let ty = self.parse_type()?;
                        let var_name = self.expect_identifier()?;
                        (var_name, ty)
                    };

                // Handle C-style array declaration: type name[] or type name[size]
                while self.check(&Token::LBracket) {
                    self.advance();
                    let size = if !self.check(&Token::RBracket) {
                        let size_expr = self.parse_expression()?;
                        // Convert Expression to u64 size if it's an integer literal
                        match &size_expr.kind {
                            axle_ast::ExpressionKind::IntLiteral(n) => u64::try_from(*n)
                                .map_err(|_| self.error("Array size must be non-negative"))?,
                            _ => {
                                return Err(self.error("Array size must be an integer literal, not a computed expression"));
                            }
                        }
                    } else {
                        0 // Unsized array [] has size 0 as marker
                    };
                    self.expect(Token::RBracket)?;
                    field_type = axle_ast::AxleType::Array {
                        element_type: Box::new(field_type),
                        size: if size > 0 { Some(size) } else { None },
                    };
                }

                // Initializers not yet supported for class fields
                if self.check(&Token::Assign) {
                    return Err(self.error(
                        "Field initializers are not yet supported. Use constructor instead.",
                    ));
                }

                // Expect comma or semicolon as separator (optional before closing brace)
                if !self.check(&Token::RBrace)
                    && !self.match_token(&Token::Comma)
                    && !self.match_token(&Token::Semicolon)
                {
                    return Err(self.error("Expected ',' or ';' after class field"));
                }

                members.push(ClassMember::Field(StructField {
                    name: field_name,
                    field_type,
                    annotations: vec![],
                    is_shared: false,
                    span: field_start,
                }));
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
            let method_start = self.current_span();

            // Optional 'function' keyword
            let _ = self.match_token(&Token::Function);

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

            // Optional comma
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
                let name = self.expect_identifier()?;
                let alias = if self.match_token(&Token::As) {
                    Some(self.expect_identifier()?)
                } else {
                    None
                };
                import_items.push(ImportItem { name, alias });

                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
            self.expect(Token::RBrace)?;
            import_items
        } else {
            // import "module"
            if let Token::StringLiteral(module) = self.peek() {
                let module = module.clone();
                self.advance();
                vec![ImportItem {
                    name: module,
                    alias: None,
                }]
            } else {
                return Err(self.error("Expected module name or import list"));
            }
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
                        // Try named argument first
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
                // C++-style: Type name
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
    fn parse_exception_list(&mut self) -> Result<Vec<axle_ast::AxleType>, ParseError> {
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
        let source = "function add(int a, int b) : long { return a + b; }";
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
        let source = "struct Point { i32 x, i32 y }";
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
        let source = "class Counter { i32 value, }";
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
        let source = "interface Drawable { draw(): void; }";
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
        let source = "i32 x = 42;";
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
        let source = "async function fetchUrl(string url) : string { return url; }";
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
        let source = "function compute(i32 x) : i32 { return x * x; }";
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
