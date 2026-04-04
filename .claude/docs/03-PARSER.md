# 03 — PARSER (axle_parser)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le parser recursive descent complet pour Axle.
> **Prérequis** : Lexer (01) + AST (02) complétés
> **Crate** : `crates/axle_parser/`
> **Dépendances** : `axle_lexer`, `axle_ast`
> **Estimation** : 2-3 semaines

---

## SOMMAIRE

1. [Architecture du parser](#1-architecture)
2. [Précédence des opérateurs](#2-précédence)
3. [Structure du code](#3-structure)
4. [Parsing des déclarations](#4-déclarations)
5. [Parsing des statements](#5-statements)
6. [Parsing des expressions (Pratt)](#6-expressions)
7. [Parsing des types](#7-types)
8. [String interpolation](#8-interpolation)
9. [Error recovery](#9-error-recovery)
10. [Tests requis](#10-tests)
11. [Critères de validation](#11-validation)

---

## 1. Architecture

### Type : Recursive Descent + Pratt Parsing

- **Recursive Descent** pour déclarations et statements (LL(1) avec lookahead)
- **Pratt Parser** (Top-Down Operator Precedence) pour les expressions

### Entrée / Sortie

```
Entrée : Vec<SpannedToken> (depuis le lexer)
Sortie : Result<ast::Program, Vec<ParseError>>
```

### Structure du parser

```rust
pub struct Parser {
    tokens: Vec<SpannedToken>,
    pos: usize,
    errors: Vec<ParseError>,
    next_node_id: NodeId,
    source: String,
}
```

### Méthodes utilitaires (TOUTES nécessaires)

```rust
impl Parser {
    fn peek(&self) -> &Token;                        // Token courant sans consommer
    fn peek_ahead(&self, offset: usize) -> &Token;   // Lookahead
    fn advance(&mut self) -> &SpannedToken;           // Consomme et avance
    fn check(&self, expected: &Token) -> bool;        // Vérifie sans consommer
    fn match_token(&mut self, expected: &Token) -> bool; // Consomme si match
    fn expect(&mut self, expected: Token) -> Result<SpannedToken, ParseError>; // Consomme ou erreur
    fn expect_identifier(&mut self) -> Result<String, ParseError>; // Attend un Identifier
    fn next_id(&mut self) -> NodeId;                  // Nouveau NodeId
    fn current_span(&self) -> Span;                   // Span du token courant
    fn is_at_end(&self) -> bool;                      // Token::Eof ?
    fn make_expr(&self, kind: ExpressionKind, start: Span) -> Expression; // Helper
}
```

---

## 2. Précédence des Opérateurs

Du plus faible au plus fort. Le Pratt parser utilise des binding powers (bp).

| Niveau | Opérateurs | Assoc. | left_bp, right_bp |
|--------|-----------|--------|-------------------|
| 1 | `=` `+=` `-=` `*=` `/=` `%=` | Droite | (2, 1) |
| 2 | `? :` (ternaire) | Droite | (4, 3) |
| 3 | `\|\|` | Gauche | (5, 6) |
| 4 | `&&` | Gauche | (7, 8) |
| 5 | `\|` (bit OR) | Gauche | (9, 10) |
| 6 | `^` (bit XOR) | Gauche | (11, 12) |
| 7 | `&` (bit AND) | Gauche | (13, 14) |
| 8 | `==` `!=` | Gauche | (15, 16) |
| 9 | `<` `<=` `>` `>=` `is` `!is` | Gauche | (17, 18) |
| 10 | `<<` `>>` | Gauche | (19, 20) |
| 10.5 | `..` (range) | Gauche | (20.5, 21) |
| 11 | `+` `-` | Gauche | (21, 22) |
| 12 | `*` `/` `%` | Gauche | (23, 24) |
| 13 | `as` (cast) | Gauche | (25, 26) |
| 14 | `-x` `!x` `~x` `*x` `&x` `++x` `--x` | Préfixe | bp = 27 |
| 15 | `x++` `x--` | Postfixe | bp = 28 |
| 16 | `x.y` `x?.y` `x[i]` `x(args)` | Postfixe | bp = 29 |

### Implémentation des binding powers

```rust
fn infix_binding_power(op: &Token) -> Option<(u8, u8)> {
    match op {
        Token::Assign | Token::PlusAssign | Token::MinusAssign |
        Token::StarAssign | Token::SlashAssign | Token::PercentAssign => Some((2, 1)),
        Token::Question   => Some((4, 3)),
        Token::Or         => Some((5, 6)),
        Token::And        => Some((7, 8)),
        Token::Pipe       => Some((9, 10)),
        Token::Caret      => Some((11, 12)),
        Token::Ampersand  => Some((13, 14)),
        Token::EqEq | Token::NotEq => Some((15, 16)),
        Token::Less | Token::LessEq | Token::Greater | Token::GreaterEq | Token::Is => Some((17, 18)),
        Token::ShiftLeft | Token::ShiftRight => Some((19, 20)),
        Token::DotDot => Some((20, 21)),  // Range operator
        Token::Plus | Token::Minus  => Some((21, 22)),
        Token::Star | Token::Slash | Token::Percent => Some((23, 24)),
        Token::As => Some((25, 26)),
        _ => None,
    }
}

fn prefix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::Minus | Token::Not | Token::Tilde |
        Token::Star | Token::Ampersand |
        Token::PlusPlus | Token::MinusMinus => Some(27),
        _ => None,
    }
}

fn postfix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::PlusPlus | Token::MinusMinus => Some(28),
        Token::Dot | Token::SafeNav | Token::LBracket | Token::LParen => Some(29),
        _ => None,
    }
}
```

---

## 3. Structure du Code

```
crates/axle_parser/
├── Cargo.toml
├── src/
│   ├── lib.rs              # pub fn parse() + re-exports
│   ├── parser.rs           # Struct Parser + utilitaires
│   ├── declarations.rs     # parse_function, parse_class, parse_struct, etc.
│   ├── statements.rs       # parse_if, parse_for, parse_while, etc.
│   ├── expressions.rs      # Pratt parser : parse_expression_bp, parse_prefix, parse_postfix
│   ├── types.rs            # parse_type, parse_base_type
│   └── error.rs            # ParseError, error recovery
└── tests/
    ├── declarations.rs
    ├── statements.rs
    ├── expressions.rs
    ├── types.rs
    ├── precedence.rs
    └── programs.rs         # Tests end-to-end sur des programmes complets
```

---

## 4. Parsing des Déclarations

### Point d'entrée programme

```rust
fn parse_program(&mut self) -> Result<Program, Vec<ParseError>> {
    let mut declarations = Vec::new();
    while !self.is_at_end() {
        match self.parse_declaration() {
            Ok(decl) => declarations.push(decl),
            Err(e) => {
                self.errors.push(e);
                self.synchronize();
            }
        }
    }
    if self.errors.is_empty() { Ok(Program { declarations, span }) }
    else { Err(self.errors.clone()) }
}
```

### Dispatch des déclarations

```rust
fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
    let annotations = self.parse_annotations()?;
    let is_export = self.match_token(&Token::Export);

    let kind = match self.peek() {
        Token::Function  => DeclarationKind::Function(self.parse_function_decl()?),
        Token::Struct    => DeclarationKind::Struct(self.parse_struct_decl()?),
        Token::Class     => DeclarationKind::Class(self.parse_class_decl()?),
        Token::Interface => DeclarationKind::Interface(self.parse_interface_decl()?),
        Token::Enum      => DeclarationKind::Enum(self.parse_enum_decl()?),
        Token::TypeAlias => DeclarationKind::TypeAlias(self.parse_type_alias()?),
        Token::Import    => DeclarationKind::Import(self.parse_import()?),
        _ => return Err(self.error("Expected declaration")),
    };
    Ok(Declaration { kind, span, id: self.next_id(), annotations, is_export })
}
```

### Function

```
function NAME<T>(Type param, ...) : ReturnType throws Ex1, Ex2 { body }
```

**Syntaxe C++-style : type avant le paramètre.**

```rust
fn parse_function_decl(&mut self) -> Result<FunctionDecl, ParseError> {
    self.expect(Token::Function)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LParen)?;
    let params = self.parse_param_list()?;
    self.expect(Token::RParen)?;
    self.expect(Token::Colon)?;
    let return_type = self.parse_type()?;
    let throws = if self.match_token(&Token::Throws) {
        self.parse_identifier_list()?
    } else { vec![] };
    let body = self.parse_block()?;
    Ok(FunctionDecl { name, params, return_type, body, throws, is_synchronized: false, generic_params })
}
```

### Variable

**Syntaxe C++/Java-style avec types Java et type inference:**

```
int x = 42;                           // mutable
const double PI = 3.14;               // immutable constant
shared long counter = 0;              // thread-safe shared
atomic boolean flag = false;          // atomic
volatile int sensor = 0;              // volatile
auto result = computeValue();         // type inference
String name = "Alice";                // custom type
```

**Implementation:**

```rust
fn parse_variable_decl(&mut self) -> Result<VariableDecl, ParseError> {
    // Parse optional modifiers
    let is_const = self.match_token(&Token::Const);
    let is_shared = self.match_token(&Token::Shared);
    let is_atomic = self.match_token(&Token::Atomic);
    let is_volatile = self.match_token(&Token::Volatile);

    // Parse type (must come first in C++ style)
    let var_type = self.parse_type()?;

    // Parse variable name
    let name = self.expect_identifier()?;

    // Parse optional initializer
    let initializer = if self.match_token(&Token::Assign) {
        Some(self.parse_expression()?)
    } else {
        None
    };

    self.expect(Token::Semicolon)?;

    // Determine mutability: const = immutable, otherwise mutable
    let mutability = if is_const {
        Mutability::Const
    } else {
        Mutability::Mutable
    };

    Ok(VariableDecl {
        name,
        var_type: Some(var_type),
        initializer,
        mutability,
        is_shared,
        is_atomic,
        is_volatile,
    })
}
```

### Struct

```
struct User { id: i64, name: string, age: i32, }
```

```rust
fn parse_struct_decl(&mut self) -> Result<StructDecl, ParseError> {
    self.expect(Token::Struct)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LBrace)?;
    let mut fields = vec![];
    while !self.check(&Token::RBrace) {
        let annotations = self.parse_annotations()?;
        let is_shared = self.match_token(&Token::Shared);
        let field_name = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let field_type = self.parse_type()?;
        fields.push(StructField { name: field_name, field_type, annotations, is_shared, span });
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::RBrace)?;
    Ok(StructDecl { name, fields, generic_params })
}
```

### Class

```
class Dog extends Animal implements Serializable {
    String breed;
    constructor(String name, String breed) { super(name); this.breed = breed; }
    speak() : void { print("Woof!"); }
    ~destructor() { cleanup(); }
}
```

```rust
fn parse_class_decl(&mut self) -> Result<ClassDecl, ParseError> {
    self.expect(Token::Class)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    let base_class = if self.match_token(&Token::Extends) {
        Some(self.expect_identifier()?)
    } else { None };
    let interfaces = if self.match_token(&Token::Implements) {
        self.parse_identifier_list()?
    } else { vec![] };
    self.expect(Token::LBrace)?;
    let mut members = vec![];
    while !self.check(&Token::RBrace) {
        let annotations = self.parse_annotations()?;
        members.push(self.parse_class_member(annotations)?);
    }
    self.expect(Token::RBrace)?;
    Ok(ClassDecl { name, base_class, interfaces, members, generic_params })
}

fn parse_class_member(&mut self, annotations: Vec<Annotation>) -> Result<ClassMember, ParseError> {
    match self.peek() {
        Token::Constructor => {
            self.advance();
            self.expect(Token::LParen)?;
            let params = self.parse_param_list()?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(ClassMember::Constructor(ConstructorDecl { params, body, super_args: None }))
        }
        Token::Tilde => {
            // ~destructor()
            self.advance();
            self.expect_identifier_value("destructor")?;
            self.expect(Token::LParen)?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(ClassMember::Destructor(body))
        }
        Token::Synchronized => {
            self.advance();
            let mut func = self.parse_method()?;
            func.is_synchronized = true;
            Ok(ClassMember::Method(func))
        }
        Token::Function => {
            Ok(ClassMember::Method(self.parse_function_decl()?))
        }
        Token::Identifier(_) => {
            // Ambiguïté : field ou méthode sans keyword function
            // Lookahead : si après l'identifiant on a "(" → méthode, sinon ":" → field
            if self.peek_ahead(1) == &Token::LParen || self.peek_ahead(1) == &Token::Less {
                Ok(ClassMember::Method(self.parse_method_shorthand()?))
            } else {
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let field_type = self.parse_type()?;
                self.expect(Token::Semicolon)?;
                Ok(ClassMember::Field(StructField { name, field_type, annotations, is_shared: false, span }))
            }
        }
        _ => Err(self.error("Expected class member"))
    }
}

/// Méthode shorthand : name(params) : Type { body }
fn parse_method_shorthand(&mut self) -> Result<FunctionDecl, ParseError> {
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LParen)?;
    let params = self.parse_param_list()?;
    self.expect(Token::RParen)?;
    self.expect(Token::Colon)?;
    let return_type = self.parse_type()?;
    let throws = if self.match_token(&Token::Throws) { self.parse_identifier_list()? } else { vec![] };
    let body = self.parse_block()?;
    Ok(FunctionDecl { name, params, return_type, body, throws, is_synchronized: false, generic_params })
}
```

### Interface

```
interface Serializable { serialize() : string; deserialize(data: string) : void; }
```

```rust
fn parse_interface_decl(&mut self) -> Result<InterfaceDecl, ParseError> {
    self.expect(Token::Interface)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LBrace)?;
    let mut methods = vec![];
    while !self.check(&Token::RBrace) {
        let method_name = self.expect_identifier()?;
        self.expect(Token::LParen)?;
        let params = self.parse_param_list()?;
        self.expect(Token::RParen)?;
        self.expect(Token::Colon)?;
        let return_type = self.parse_type()?;
        let throws = if self.match_token(&Token::Throws) { self.parse_identifier_list()? } else { vec![] };
        self.expect(Token::Semicolon)?;
        methods.push(InterfaceMethod { name: method_name, params, return_type, throws, span });
    }
    self.expect(Token::RBrace)?;
    Ok(InterfaceDecl { name, methods, generic_params })
}
```

### Import

```
import { ArrayList, HashMap } from "std/collections";
```

```rust
fn parse_import(&mut self) -> Result<ImportDecl, ParseError> {
    self.expect(Token::Import)?;
    self.expect(Token::LBrace)?;
    let mut items = vec![];
    loop {
        let name = self.expect_identifier()?;
        let alias = if self.match_token(&Token::As) { Some(self.expect_identifier()?) } else { None };
        items.push(ImportItem { name, alias });
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::RBrace)?;
    self.expect(Token::From)?;
    let source = match self.advance().token.clone() {
        Token::StringLiteral(s) => s,
        _ => return Err(self.error("Expected string literal for import source")),
    };
    self.expect(Token::Semicolon)?;
    Ok(ImportDecl { items, source })
}
```

### Generic params helper

```rust
fn maybe_parse_generic_params(&mut self) -> Result<Vec<GenericParam>, ParseError> {
    if !self.match_token(&Token::Less) { return Ok(vec![]); }
    let mut params = vec![];
    loop {
        let name = self.expect_identifier()?;
        let constraints = if self.match_token(&Token::Colon) {
            self.parse_identifier_list()?
        } else { vec![] };
        params.push(GenericParam { name, constraints, span: self.current_span() });
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::Greater)?;
    Ok(params)
}
```

---

## 5. Parsing des Statements

### Dispatch

```rust
fn parse_statement(&mut self) -> Result<Statement, ParseError> {
    let kind = match self.peek() {
        Token::Var | Token::Immut | Token::Mut => StatementKind::VariableDecl(self.parse_variable_decl()?),
        Token::Return       => self.parse_return()?,
        Token::If           => self.parse_if()?,
        Token::For          => self.parse_for()?,
        Token::While        => self.parse_while()?,
        Token::Do           => self.parse_do_while()?,
        Token::Switch       => self.parse_switch()?,
        Token::Match        => self.parse_match_stmt()?,
        Token::Try          => self.parse_try()?,
        Token::Throw        => self.parse_throw()?,
        Token::Defer        => self.parse_defer()?,
        Token::Unset        => self.parse_unset()?,
        Token::Synchronized => self.parse_synchronized()?,
        Token::Free         => self.parse_free()?,
        Token::Break        => { self.advance(); self.expect(Token::Semicolon)?; StatementKind::Break }
        Token::Continue     => { self.advance(); self.expect(Token::Semicolon)?; StatementKind::Continue }
        _ => {
            let expr = self.parse_expression()?;
            self.expect(Token::Semicolon)?;
            StatementKind::Expression(expr)
        }
    };
    Ok(Statement { kind, span })
}
```

### If / else if / else

```rust
fn parse_if(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::If)?;
    self.expect(Token::LParen)?;
    let condition = self.parse_expression()?;
    self.expect(Token::RParen)?;
    let then_block = self.parse_block()?;

    let (else_block, else_if) = if self.match_token(&Token::Else) {
        if self.check(&Token::If) {
            (None, Some(Box::new(Statement { kind: self.parse_if()?, span })))
        } else {
            (Some(self.parse_block()?), None)
        }
    } else {
        (None, None)
    };
    Ok(StatementKind::If { condition, then_block, else_block, else_if })
}
```

### For classique vs for-each

```rust
fn parse_for(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::For)?;
    self.expect(Token::LParen)?;

    // Lookahead : for (auto x in ...) → for-each
    if self.check(&Token::Auto) {
        if let Token::Identifier(_) = self.peek_ahead(1) {
            if self.peek_ahead(2) == &Token::In {
                return self.parse_for_each();
            }
        }
    }

    // For classique : for (init; cond; update)
    let init = if !self.check(&Token::Semicolon) {
        Some(Box::new(self.parse_statement()?))
    } else { self.advance(); None };
    let condition = if !self.check(&Token::Semicolon) { Some(self.parse_expression()?) } else { None };
    self.expect(Token::Semicolon)?;
    let update = if !self.check(&Token::RParen) { Some(self.parse_expression()?) } else { None };
    self.expect(Token::RParen)?;
    let body = self.parse_block()?;
    Ok(StatementKind::ForLoop { init, condition, update, body })
}

fn parse_for_each(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Auto)?;
    let variable = self.expect_identifier()?;
    self.expect(Token::In)?;     // for-each uses "in", not "of"
    let iterable = self.parse_expression()?;
    self.expect(Token::RParen)?;
    let body = self.parse_block()?;
    Ok(StatementKind::ForEach { variable, iterable, body })
}
```

### Try / catch et try-resources

```rust
fn parse_try(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Try)?;

    // try (resource: Type = init) { } → try-resources
    if self.check(&Token::LParen) {
        return self.parse_try_resources();
    }

    // try { } catch (Type name) { } catch ...
    let try_block = self.parse_block()?;
    let mut catches = vec![];
    while self.match_token(&Token::Catch) {
        self.expect(Token::LParen)?;
        let exception_type = self.expect_identifier()?;
        let variable_name = self.expect_identifier()?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;
        catches.push(CatchClause { exception_type, variable_name, body, span });
    }
    if catches.is_empty() { return Err(self.error("Expected at least one catch clause")); }
    Ok(StatementKind::TryCatch { try_block, catches })
}

fn parse_try_resources(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::LParen)?;
    let mut resources = vec![];
    loop {
        let name = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        let resource_type = self.parse_type()?;
        self.expect(Token::Assign)?;
        let initializer = self.parse_expression()?;
        resources.push(ResourceDecl { name, resource_type, initializer, span });
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::RParen)?;
    let body = self.parse_block()?;
    Ok(StatementKind::TryResources { resources, body })
}
```

### Defer, unset, throw, synchronized, free

```rust
fn parse_defer(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Defer)?;
    let stmt = self.parse_statement()?;
    Ok(StatementKind::Defer(Box::new(stmt)))
}

fn parse_unset(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Unset)?;
    let name = self.expect_identifier()?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Unset(name))
}

fn parse_throw(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Throw)?;
    let expr = self.parse_expression()?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Throw(expr))
}

fn parse_synchronized(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Synchronized)?;
    self.expect(Token::LParen)?;
    let lock = self.parse_expression()?;
    self.expect(Token::RParen)?;
    let body = self.parse_block()?;
    Ok(StatementKind::Synchronized { lock, body })
}

fn parse_free(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Free)?;
    self.expect(Token::LParen)?;
    let expr = self.parse_expression()?;
    self.expect(Token::RParen)?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Free(expr))
}
```

### Block

```rust
fn parse_block(&mut self) -> Result<Block, ParseError> {
    self.expect(Token::LBrace)?;
    let mut statements = vec![];
    while !self.check(&Token::RBrace) && !self.is_at_end() {
        match self.parse_statement() {
            Ok(stmt) => statements.push(stmt),
            Err(e) => { self.errors.push(e); self.synchronize_to_rbrace(); }
        }
    }
    self.expect(Token::RBrace)?;
    Ok(Block { statements, span })
}
```

---

## 6. Parsing des Expressions (Pratt)

### Algorithme principal

```rust
fn parse_expression(&mut self) -> Result<Expression, ParseError> {
    self.parse_expression_bp(0)
}

fn parse_expression_bp(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
    let start = self.current_span();
    let mut left = self.parse_prefix()?;

    loop {
        let token = self.peek().clone();

        // Postfix : x.y, x[i], x(args), x++, x--
        if let Some(bp) = postfix_binding_power(&token) {
            if bp < min_bp { break; }
            left = self.parse_postfix(left)?;
            continue;
        }

        // Infix : +, -, *, ==, etc.
        if let Some((l_bp, r_bp)) = infix_binding_power(&token) {
            if l_bp < min_bp { break; }
            self.advance();

            // Cas spéciaux
            match &token {
                Token::Question => {
                    let then_expr = self.parse_expression_bp(0)?;
                    self.expect(Token::Colon)?;
                    let else_expr = self.parse_expression_bp(r_bp)?;
                    left = self.make_expr(ExpressionKind::Ternary {
                        condition: Box::new(left),
                        then_expr: Box::new(then_expr),
                        else_expr: Box::new(else_expr),
                    }, start);
                    continue;
                }
                Token::As => {
                    let target_type = self.parse_type()?;
                    left = self.make_expr(ExpressionKind::Cast {
                        expr: Box::new(left), target_type,
                    }, start);
                    continue;
                }
                Token::Is => {
                    let check_type = self.parse_type()?;
                    left = self.make_expr(ExpressionKind::TypeCheck {
                        expr: Box::new(left), check_type,
                    }, start);
                    continue;
                }
                Token::Assign => {
                    let right = self.parse_expression_bp(r_bp)?;
                    left = self.make_expr(ExpressionKind::Assignment {
                        target: Box::new(left), value: Box::new(right),
                    }, start);
                    continue;
                }
                Token::PlusAssign | Token::MinusAssign |
                Token::StarAssign | Token::SlashAssign | Token::PercentAssign => {
                    let op = compound_to_binary_op(&token);
                    let right = self.parse_expression_bp(r_bp)?;
                    left = self.make_expr(ExpressionKind::CompoundAssignment {
                        target: Box::new(left), op, value: Box::new(right),
                    }, start);
                    continue;
                }
                _ => {}
            }

            // Binaire standard
            let op = token_to_binary_op(&token)?;
            let right = self.parse_expression_bp(r_bp)?;
            left = self.make_expr(ExpressionKind::Binary {
                left: Box::new(left), op, right: Box::new(right),
            }, start);
            continue;
        }

        break;
    }
    Ok(left)
}
```

### Parse préfixe (atomes + unaire)

```rust
fn parse_prefix(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    match self.peek().clone() {
        // Littéraux
        Token::IntLiteral(v)    => { self.advance(); Ok(self.make_expr(ExpressionKind::IntLiteral(v), start)) }
        Token::FloatLiteral(v)  => { self.advance(); Ok(self.make_expr(ExpressionKind::FloatLiteral(v), start)) }
        Token::StringLiteral(s) => { self.advance(); self.parse_string_or_interpolation(s, start) }
        Token::CharLiteral(c)   => { self.advance(); Ok(self.make_expr(ExpressionKind::CharLiteral(c), start)) }
        Token::True             => { self.advance(); Ok(self.make_expr(ExpressionKind::BoolLiteral(true), start)) }
        Token::False            => { self.advance(); Ok(self.make_expr(ExpressionKind::BoolLiteral(false), start)) }
        Token::Null             => { self.advance(); Ok(self.make_expr(ExpressionKind::NullLiteral, start)) }
        Token::This             => { self.advance(); Ok(self.make_expr(ExpressionKind::This, start)) }

        // Identifiant → variable, appel, struct init
        Token::Identifier(_) => self.parse_identifier_expr(),

        // Parenthèse → groupement ou tuple
        Token::LParen => self.parse_paren_or_tuple_or_lambda(),

        // Array literal
        Token::LBracket => self.parse_array_literal(),

        // Unaire préfixe
        Token::Minus      => self.parse_unary(UnaryOp::Negate, start),
        Token::Not        => self.parse_unary(UnaryOp::LogicalNot, start),
        Token::Tilde      => self.parse_unary(UnaryOp::BitNot, start),
        Token::Star       => { self.advance(); let e = self.parse_expression_bp(27)?; Ok(self.make_expr(ExpressionKind::Dereference(Box::new(e)), start)) }
        Token::Ampersand  => { self.advance(); let e = self.parse_expression_bp(27)?; Ok(self.make_expr(ExpressionKind::AddressOf(Box::new(e)), start)) }
        Token::PlusPlus   => { self.advance(); let e = self.parse_expression_bp(27)?; Ok(self.make_expr(ExpressionKind::PreIncrement(Box::new(e)), start)) }
        Token::MinusMinus => { self.advance(); let e = self.parse_expression_bp(27)?; Ok(self.make_expr(ExpressionKind::PreDecrement(Box::new(e)), start)) }

        // spawn expr
        Token::Spawn => { self.advance(); let e = self.parse_expression()?; Ok(self.make_expr(ExpressionKind::Spawn(Box::new(e)), start)) }

        // malloc<T>(n)
        Token::Malloc => self.parse_malloc(),

        // new ClassName(args)
        Token::New => self.parse_new(),

        _ => Err(self.error(&format!("Unexpected token in expression: {:?}", self.peek()))),
    }
}
```

### Parse identifiant (variable, appel, struct init)

```rust
fn parse_identifier_expr(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    let name = self.expect_identifier()?;

    // Struct init : User { name: "Alice", age: 25 }
    // Détection : identifiant suivi de { avec un : dedans (pas un bloc)
    if self.check(&Token::LBrace) && self.is_struct_init_lookahead() {
        return self.parse_struct_init(name, start);
    }

    // Sinon c'est juste un identifiant (variable)
    Ok(self.make_expr(ExpressionKind::Identifier(name), start))
}

/// Lookahead pour distinguer struct init { x: v } d'un block { stmt }
fn is_struct_init_lookahead(&self) -> bool {
    // Cherche un ":" avant le prochain "}" ou ";"
    let mut depth = 0;
    let mut i = self.pos;
    while i < self.tokens.len() {
        match &self.tokens[i].token {
            Token::LBrace => depth += 1,
            Token::RBrace => { if depth == 0 { return false; } depth -= 1; }
            Token::Colon if depth == 1 => return true,
            Token::Semicolon if depth == 1 => return false,
            _ => {}
        }
        i += 1;
    }
    false
}
```

### Parse postfixe

```rust
fn parse_postfix(&mut self, left: Expression) -> Result<Expression, ParseError> {
    let start = left.span;
    match self.peek().clone() {
        Token::Dot => {
            self.advance();
            let field = self.expect_identifier()?;
            if self.check(&Token::LParen) {
                let args = self.parse_call_args()?;
                Ok(self.make_expr(ExpressionKind::MethodCall {
                    object: Box::new(left), method: field, args, generic_args: vec![],
                }, start))
            } else {
                Ok(self.make_expr(ExpressionKind::FieldAccess {
                    object: Box::new(left), field,
                }, start))
            }
        }
        Token::SafeNav => {
            self.advance();
            let field = self.expect_identifier()?;
            Ok(self.make_expr(ExpressionKind::SafeFieldAccess {
                object: Box::new(left), field,
            }, start))
        }
        Token::LBracket => {
            self.advance();
            let index = self.parse_expression()?;
            self.expect(Token::RBracket)?;
            Ok(self.make_expr(ExpressionKind::IndexAccess {
                object: Box::new(left), index: Box::new(index),
            }, start))
        }
        Token::LParen => {
            let args = self.parse_call_args()?;
            Ok(self.make_expr(ExpressionKind::FunctionCall {
                callee: Box::new(left), args, generic_args: vec![],
            }, start))
        }
        Token::PlusPlus  => { self.advance(); Ok(self.make_expr(ExpressionKind::PostIncrement(Box::new(left)), start)) }
        Token::MinusMinus => { self.advance(); Ok(self.make_expr(ExpressionKind::PostDecrement(Box::new(left)), start)) }
        _ => Err(self.error("Unexpected postfix")),
    }
}

fn parse_call_args(&mut self) -> Result<Vec<Expression>, ParseError> {
    self.expect(Token::LParen)?;
    let mut args = vec![];
    if !self.check(&Token::RParen) {
        loop {
            args.push(self.parse_expression()?);
            if !self.match_token(&Token::Comma) { break; }
        }
    }
    self.expect(Token::RParen)?;
    Ok(args)
}
```

### Malloc et new

```rust
fn parse_malloc(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    self.expect(Token::Malloc)?;
    self.expect(Token::Less)?;
    let target_type = self.parse_type()?;
    self.expect(Token::Greater)?;
    self.expect(Token::LParen)?;
    let count = self.parse_expression()?;
    self.expect(Token::RParen)?;
    Ok(self.make_expr(ExpressionKind::Malloc { target_type, count: Box::new(count) }, start))
}

fn parse_new(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    self.expect(Token::New)?;
    let class_name = self.expect_identifier()?;
    let generic_args = self.maybe_parse_type_args()?;
    let args = self.parse_call_args()?;
    Ok(self.make_expr(ExpressionKind::New { class_name, args, generic_args }, start))
}
```

### Lambda

```rust
/// Détection lambda : (params) => expr  ou  param => expr
fn parse_paren_or_tuple_or_lambda(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();

    // Sauvegarder la position pour backtrack si c'est pas une lambda
    let saved_pos = self.pos;

    // Essayer de parser comme lambda
    if let Ok(lambda) = self.try_parse_lambda(start) {
        return Ok(lambda);
    }

    // Backtrack et parser comme parenthèse/tuple
    self.pos = saved_pos;
    self.parse_paren_or_tuple()
}

fn parse_paren_or_tuple(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    self.expect(Token::LParen)?;
    let first = self.parse_expression()?;

    if self.match_token(&Token::Comma) {
        // Tuple
        let mut elements = vec![first];
        loop {
            elements.push(self.parse_expression()?);
            if !self.match_token(&Token::Comma) { break; }
        }
        self.expect(Token::RParen)?;
        Ok(self.make_expr(ExpressionKind::TupleInit(elements), start))
    } else {
        // Simple parenthèse de groupement
        self.expect(Token::RParen)?;
        Ok(first)
    }
}
```

---

## 7. Parsing des Types

```rust
fn parse_type(&mut self) -> Result<AxleType, ParseError> {
    let base = self.parse_base_type()?;
    let mut ty = base;

    // Suffixe array : T[10], T[]
    while self.match_token(&Token::LBracket) {
        let size = if let Token::IntLiteral(n) = self.peek() {
            let n = *n; self.advance(); Some(n as u64)
        } else { None };
        self.expect(Token::RBracket)?;
        ty = AxleType::Array { element_type: Box::new(ty), size };
    }

    // Suffixe nullable : T | null
    if self.match_token(&Token::Pipe) {
        self.expect(Token::Null)?;
        ty = AxleType::Nullable(Box::new(ty));
    }

    Ok(ty)
}

fn parse_base_type(&mut self) -> Result<AxleType, ParseError> {
    match self.peek().clone() {
        Token::TypeI8     => { self.advance(); Ok(AxleType::I8) }
        Token::TypeI16    => { self.advance(); Ok(AxleType::I16) }
        Token::TypeI32    => { self.advance(); Ok(AxleType::I32) }
        Token::TypeI64    => { self.advance(); Ok(AxleType::I64) }
        Token::TypeU8     => { self.advance(); Ok(AxleType::U8) }
        Token::TypeU16    => { self.advance(); Ok(AxleType::U16) }
        Token::TypeU32    => { self.advance(); Ok(AxleType::U32) }
        Token::TypeU64    => { self.advance(); Ok(AxleType::U64) }
        Token::TypeF32    => { self.advance(); Ok(AxleType::F32) }
        Token::TypeF64    => { self.advance(); Ok(AxleType::F64) }
        Token::TypeBool   => { self.advance(); Ok(AxleType::Bool) }
        Token::TypeChar   => { self.advance(); Ok(AxleType::Char) }
        Token::TypeString => { self.advance(); Ok(AxleType::StringType) }
        Token::Void       => { self.advance(); Ok(AxleType::Void) }
        Token::Ptr => {
            self.advance();
            self.expect(Token::Less)?;
            let inner = self.parse_type()?;
            self.expect(Token::Greater)?;
            Ok(AxleType::Pointer(Box::new(inner)))
        }
        Token::LParen => {
            // Tuple type : (i32, f64)
            self.advance();
            let mut types = vec![self.parse_type()?];
            while self.match_token(&Token::Comma) {
                types.push(self.parse_type()?);
            }
            self.expect(Token::RParen)?;
            Ok(AxleType::Tuple(types))
        }
        Token::Identifier(name) => {
            let name = name.clone();
            self.advance();
            let generic_args = self.maybe_parse_type_args()?;
            Ok(AxleType::Named { name, generic_args })
        }
        _ => Err(self.error("Expected type")),
    }
}

fn maybe_parse_type_args(&mut self) -> Result<Vec<AxleType>, ParseError> {
    if !self.match_token(&Token::Less) { return Ok(vec![]); }
    let mut args = vec![];
    loop {
        args.push(self.parse_type()?);
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::Greater)?;
    Ok(args)
}
```

---

## 8. String Interpolation

```
"Hello ${name}, age ${age}!"
```

Le lexer retourne la string entière. Le parser la décompose :

```rust
fn parse_string_or_interpolation(&mut self, s: String, start: Span) -> Result<Expression, ParseError> {
    if !s.contains("${") {
        return Ok(self.make_expr(ExpressionKind::StringLiteral(s), start));
    }

    let mut parts = vec![];
    let mut remaining = s.as_str();

    while let Some(idx) = remaining.find("${") {
        // Texte avant ${
        if idx > 0 {
            parts.push(StringPart::Literal(remaining[..idx].to_string()));
        }
        remaining = &remaining[idx + 2..]; // Skip ${

        // Trouver le } fermant
        let end = remaining.find('}').ok_or(self.error("Unterminated string interpolation"))?;
        let expr_str = &remaining[..end];
        remaining = &remaining[end + 1..]; // Skip }

        // Parser l'expression dans l'interpolation
        let expr_tokens = crate::lexer::tokenize(expr_str)?;
        let mut sub_parser = Parser::new(expr_tokens, expr_str.to_string());
        let expr = sub_parser.parse_expression()?;
        parts.push(StringPart::Expression(expr));
    }

    // Texte restant après le dernier ${}
    if !remaining.is_empty() {
        parts.push(StringPart::Literal(remaining.to_string()));
    }

    Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), start))
}
```

---

## 9. Error Recovery

### Stratégie : synchronize

Quand une erreur est détectée, on avance jusqu'à un point de synchronisation :

```rust
fn synchronize(&mut self) {
    while !self.is_at_end() {
        // Arrêter après un ;
        if matches!(self.peek(), Token::Semicolon) {
            self.advance();
            return;
        }
        // Arrêter avant un nouveau statement/déclaration
        match self.peek() {
            Token::Function | Token::Class | Token::Struct | Token::Interface |
            Token::Var | Token::Immut | Token::If | Token::For | Token::While |
            Token::Return | Token::Import | Token::Export => return,
            _ => { self.advance(); }
        }
    }
}

fn synchronize_to_rbrace(&mut self) {
    let mut depth = 1;
    while !self.is_at_end() && depth > 0 {
        match self.peek() {
            Token::LBrace => depth += 1,
            Token::RBrace => depth -= 1,
            _ => {}
        }
        if depth > 0 { self.advance(); }
    }
    if self.check(&Token::RBrace) { self.advance(); }
}
```

### Messages d'erreur

```rust
#[derive(Debug, Clone)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
    pub expected: Option<String>,
    pub found: Option<String>,
}

fn error(&self, message: &str) -> ParseError {
    ParseError {
        message: message.to_string(),
        span: self.current_span(),
        expected: None,
        found: Some(format!("{:?}", self.peek())),
    }
}
```

---

## 10. Tests Requis

### Déclarations

```rust
#[test] fn test_parse_function_no_params() { parse_ok("function foo() : void {}"); }
#[test] fn test_parse_function_with_params() { parse_ok("function add(int a, int b) : int { return a + b; }"); }
#[test] fn test_parse_function_throws() { parse_ok("function f() : void throws IOException {}"); }
#[test] fn test_parse_struct() { parse_ok("struct User { id: i64, name: string, }"); }
#[test] fn test_parse_class_full() { parse_ok("class Dog extends Animal implements Serializable { breed: string; constructor(b: string) { this.breed = b; } speak() : void { } ~destructor() { } }"); }
#[test] fn test_parse_interface() { parse_ok("interface Closable { close() : void; }"); }
#[test] fn test_parse_import() { parse_ok(r#"import { ArrayList } from "std/collections";"#); }
#[test] fn test_parse_variable() { parse_ok("int x = 42;"); }
#[test] fn test_parse_const() { parse_ok("const double PI = 3.14;"); }
#[test] fn test_parse_shared_var() { parse_ok("shared long counter = 0;"); }
```

### Expressions

```rust
#[test] fn test_arithmetic_precedence() { /* 1 + 2 * 3 → Add(1, Mul(2, 3)) */ }
#[test] fn test_comparison() { parse_ok("auto x = a > b;"); }
#[test] fn test_ternary() { parse_ok("auto x = a > b ? 1 : 2;"); }
#[test] fn test_spawn() { parse_ok("auto f = spawn fetchUser(123);"); }
#[test] fn test_malloc() { parse_ok("auto p = malloc<i32>(10);"); }
#[test] fn test_method_call() { parse_ok("list.add(42);"); }
#[test] fn test_field_access() { parse_ok("auto x = user.name;"); }
#[test] fn test_index_access() { parse_ok("auto x = arr[0];"); }
#[test] fn test_cast() { parse_ok("auto x = y as f64;"); }
#[test] fn test_type_check() { parse_ok("if (x is string) {}"); }
#[test] fn test_safe_nav() { parse_ok("auto x = user?.name;"); }
#[test] fn test_lambda() { parse_ok("list.map(x => x * 2);"); }
#[test] fn test_struct_init() { parse_ok(r#"auto u = User { id: 1, name: "Alice" };"#); }
#[test] fn test_string_interpolation() { parse_ok(r#"auto s = "Hello ${name}!";"#); }
#[test] fn test_address_of_deref() { parse_ok("auto p = &x; auto v = *p;"); }
```

### Statements

```rust
#[test] fn test_if_else() { parse_ok("if (x > 0) { } else { }"); }
#[test] fn test_if_else_if() { parse_ok("if (x > 0) { } else if (x < 0) { } else { }"); }
#[test] fn test_for_classic() { parse_ok("for (int i = 0; i < 10; i++) { }"); }
#[test] fn test_for_each() { parse_ok("for (auto item of list) { }"); }
#[test] fn test_while() { parse_ok("while (running) { }"); }
#[test] fn test_do_while() { parse_ok("do { } while (running);"); }
#[test] fn test_try_catch() { parse_ok("try { f(); } catch (IOException e) { }"); }
#[test] fn test_try_resources() { parse_ok(r#"try (f: FileHandle = openFile("x")) { }"#); }
#[test] fn test_defer() { parse_ok("defer free(p);"); }
#[test] fn test_unset() { parse_ok("unset buffer;"); }
#[test] fn test_synchronized() { parse_ok("synchronized (lock) { counter++; }"); }
#[test] fn test_throw() { parse_ok(r#"throw IOException { message: "fail" };"#); }
```

### Programmes complets

```rust
#[test]
fn test_full_program() {
    parse_ok(r#"
        import { ArrayList } from "std/collections";

        struct User {
            id: i64,
            name: string,
        }

        function fetchUser(id: i64) : User {
            return User { id: id, name: "Alice" };
        }

        function main() : void {
            var users = ArrayList<User>();
            var future = spawn fetchUser(123);
            var user = future.await();
            users.add(user);
            print("Got: ${user.name}");
        }
    "#);
}
```

### Helper

```rust
fn parse_ok(source: &str) {
    let tokens = axle_lexer::tokenize(source).expect("Lexer failed");
    let result = crate::parse(tokens, source);
    assert!(result.is_ok(), "Parse failed: {:?}", result.err());
}

fn parse_fail(source: &str) {
    let tokens = axle_lexer::tokenize(source).expect("Lexer failed");
    let result = crate::parse(tokens, source);
    assert!(result.is_err(), "Expected parse error but got success");
}
```

---

## 11. Critères de Validation

- [ ] `cargo test -p axle_parser` — tous les tests passent
- [ ] Parse toutes les déclarations : function, variables (type name = val), struct, class, interface, enum, import
- [ ] Parse tous les statements : if, for, for-each, while, do-while, try/catch, defer, unset, synchronized, throw
- [ ] Parse toutes les expressions avec la bonne précédence
- [ ] String interpolation fonctionne
- [ ] spawn, malloc, new parsés correctement
- [ ] Lambda expressions parsées
- [ ] Error recovery : le parser continue après une erreur
- [ ] Programme de 500+ lignes parsé en <50ms

### Prochaine étape → `04-SEMA.md`
