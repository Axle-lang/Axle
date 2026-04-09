# 03 — PARSER (axle_parser)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le parser recursive descent complet pour Axle.
> **Prérequis** : Lexer (01) + AST (02) complétés
> **Crate** : `crates/axle_parser/`
> **Layer** : L2 — Analysis
> **Dépendances** : `axle_lexer` (tokens), `axle_ast`, `axle_common`
> **Estimation** : 2-3 semaines

---

## SOMMAIRE

1. [Architecture](#1-architecture)
2. [Précédence des opérateurs](#2-précédence-des-opérateurs)
3. [Structure du code](#3-structure-du-code)
4. [Parsing des déclarations](#4-parsing-des-déclarations)
5. [Parsing des statements](#5-parsing-des-statements)
6. [Parsing des expressions (Pratt)](#6-parsing-des-expressions-pratt)
7. [Parsing des types](#7-parsing-des-types)
8. [String interpolation](#8-string-interpolation)
9. [Error recovery](#9-error-recovery)
10. [Tests requis](#10-tests-requis)
11. [Critères de validation](#11-critères-de-validation)

---

## 1. Architecture

### Type : Recursive Descent + Pratt Parsing

- **Recursive Descent** pour les déclarations et statements
- **Pratt Parser** (Top-Down Operator Precedence) pour les expressions

### Entrée / Sortie

```
Entrée : Vec<SpannedToken> (depuis axle_lexer::tokenize)
Sortie : Result<ast::Program, Vec<ParseError>>
```

### Contrat architectural

Ce crate est **L2 — Analysis**. Il ne doit jamais appeler `axle_lexer::tokenize()` lui-même.

### Structure du parser

```rust
pub struct Parser {
    tokens:       Vec<SpannedToken>,
    pos:          usize,
    errors:       Vec<ParseError>,
    next_node_id: u32,
    source:       String,
}
```

### Méthodes utilitaires

```rust
impl Parser {
    fn peek(&self) -> &Token;
    fn peek_ahead(&self, offset: usize) -> &Token;
    fn advance(&mut self) -> SpannedToken;
    fn check(&self, expected: &Token) -> bool;
    fn match_token(&mut self, expected: &Token) -> bool;
    fn expect(&mut self, expected: Token) -> Result<SpannedToken, ParseError>;
    fn expect_identifier(&mut self) -> Result<String, ParseError>;
    fn next_node_id(&mut self) -> NodeId;
    fn current_span(&self) -> Span;
    fn is_at_end(&self) -> bool;
    fn error(&self, message: &str) -> ParseError;
}
```

---

## 2. Précédence des Opérateurs

Du plus faible au plus fort :

| Niveau | Opérateurs | Associativité | left_bp | right_bp |
|--------|-----------|---------------|---------|----------|
| 1 | `=` `+=` `-=` `*=` `/=` `%=` | Droite | 2 | 1 |
| 2 | `? :` (ternaire) | Droite | 4 | 3 |
| 3 | `\|\|` | Gauche | 5 | 6 |
| 4 | `&&` | Gauche | 7 | 8 |
| 5 | `\|` (bit OR) | Gauche | 9 | 10 |
| 6 | `^` (bit XOR) | Gauche | 11 | 12 |
| 7 | `&` (bit AND) | Gauche | 13 | 14 |
| 8 | `==` `!=` | Gauche | 15 | 16 |
| 9 | `<` `<=` `>` `>=` `is` | Gauche | 17 | 18 |
| 10 | `<<` `>>` | Gauche | 19 | 20 |
| 10.5 | `..` (range) | Gauche | 20 | 21 |
| 11 | `+` `-` | Gauche | 21 | 22 |
| 12 | `*` `/` `%` | Gauche | 23 | 24 |
| 13 | `as` (cast) | Gauche | 25 | 26 |
| 14 | Préfixes `-x` `!x` `~x` `*x` `&x` `++x` `--x` | Préfixe | — | 27 |
| 15 | Postfixes `x++` `x--` | Postfixe | 28 | — |
| 16 | `x.y` `x?.y` `x[i]` `x(args)` | Postfixe | 29 | — |

```rust
fn infix_binding_power(op: &Token) -> Option<(u8, u8)> {
    match op {
        Token::Assign | Token::PlusAssign | Token::MinusAssign
        | Token::StarAssign | Token::SlashAssign | Token::PercentAssign
            => Some((2, 1)),
        Token::Question          => Some((4, 3)),
        Token::Or                => Some((5, 6)),
        Token::And               => Some((7, 8)),
        Token::Pipe              => Some((9, 10)),
        Token::Caret             => Some((11, 12)),
        Token::Ampersand         => Some((13, 14)),
        Token::EqEq | Token::NotEq => Some((15, 16)),
        Token::Less | Token::LessEq | Token::Greater | Token::GreaterEq | Token::Is
            => Some((17, 18)),
        Token::ShiftLeft | Token::ShiftRight => Some((19, 20)),
        Token::DotDot            => Some((20, 21)),
        Token::Plus | Token::Minus => Some((21, 22)),
        Token::Star | Token::Slash | Token::Percent => Some((23, 24)),
        Token::As                => Some((25, 26)),
        _ => None,
    }
}

fn prefix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::Minus | Token::Not | Token::Tilde
        | Token::Star | Token::Ampersand
        | Token::PlusPlus | Token::MinusMinus => Some(27),
        _ => None,
    }
}

fn postfix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::PlusPlus | Token::MinusMinus  => Some(28),
        Token::Dot | Token::SafeNav
        | Token::LBracket | Token::LParen    => Some(29),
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
│   ├── lib.rs           # pub fn parse() + re-exports
│   ├── parser.rs        # Struct Parser + méthodes utilitaires
│   ├── declarations.rs  # parse_function_decl, parse_class_decl, parse_struct_decl, etc.
│   ├── statements.rs    # parse_if, parse_for, parse_while, parse_try, etc.
│   ├── expressions.rs   # Pratt parser : parse_expression, parse_prefix, parse_postfix
│   ├── types.rs         # parse_type, parse_base_type
│   └── error.rs         # ParseError, synchronize()
└── tests/
    ├── declarations.rs
    ├── statements.rs
    ├── expressions.rs
    ├── types.rs
    └── programs.rs
```

### lib.rs

```rust
//! Layer: L2 — Analysis
//! Crate axle_parser — Parser du langage Axle.
//!
//! Transforme Vec<SpannedToken> → ast::Program.
//! Fonction pure — aucun I/O, aucun état global.
//!
//! Depends on: axle_lexer (SpannedToken, Token), axle_ast, axle_common

pub use error::ParseError;
use parser::Parser;
use axle_lexer::SpannedToken;
use axle_ast::Program;

pub fn parse(tokens: Vec<SpannedToken>, source: String) -> Result<Program, Vec<ParseError>> {
    let mut parser = Parser::new(tokens, source);
    parser.parse_program()
}
```

---

## 4. Parsing des Déclarations

### Syntaxe canonique TypeScript-like — règles absolues

```
name(param: Type, ...): ReturnType [throws X] { }          // fonction
const|let name: Type [= value]                              // variable
public class Name [extends Base] [implements I1, I2] { }    // classe
public struct Name { field: Type ... }                      // struct
public interface Name { method(params): ReturnType }        // interface
```

**Il n'y a PAS de keyword `function` en Axle.**
Le parser distingue déclaration de fonction vs variable par lookahead :
- Si après le nom il y a `(` → c'est une fonction
- Si après le nom il y a `:` ou `=` → c'est une variable

### Dispatch top-level

```rust
fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
    let start       = self.current_span();
    let annotations = self.parse_annotations()?;
    let is_export   = self.match_token(&Token::Export);

    // Modificateurs avant le type/nom
    let visibility      = self.parse_visibility();
    let is_static       = self.match_token(&Token::Static);
    let is_async        = self.match_token(&Token::Async);
    let is_inline       = self.match_token(&Token::Inline);
    let is_synchronized = self.match_token(&Token::Synchronized);

    let kind = match self.peek() {
        Token::Class     => DeclarationKind::Class(self.parse_class_decl()?),
        Token::Struct    => DeclarationKind::Struct(self.parse_struct_decl()?),
        Token::Interface => DeclarationKind::Interface(self.parse_interface_decl()?),
        Token::Enum      => DeclarationKind::Enum(self.parse_enum_decl()?),
        Token::TypeAlias => DeclarationKind::TypeAlias(self.parse_type_alias()?),
        Token::Import    => DeclarationKind::Import(self.parse_import()?),
        // Tout ce qui commence par un type (primitif ou identifiant) → variable ou fonction
        Token::TypeI8 | Token::TypeI16 | Token::TypeI32 | Token::TypeI64
        | Token::TypeF32 | Token::TypeF64 | Token::TypeBoolean
        | Token::TypeChar | Token::TypeString | Token::Void
        | Token::Ptr | Token::Identifier(_) => {
            // Lookahead pour distinguer fonction vs variable
            if self.is_function_decl_ahead() {
                DeclarationKind::Function(
                    self.parse_function_decl(visibility, is_static, is_async, is_inline, is_synchronized)?
                )
            } else {
                if is_async {
                    return Err(self.error("'async' cannot modify a variable declaration"));
                }
                DeclarationKind::Variable(
                    self.parse_variable_decl_with_mods(visibility, is_static)?
                )
            }
        }
        _ => return Err(self.error(
            "Expected declaration (class, struct, interface, enum, import, or ReturnType name(...))"
        )),
    };

    let span = start.merge(self.current_span());
    Ok(Declaration { kind, span, id: self.next_node_id(), annotations, is_export })
}

fn parse_visibility(&mut self) -> Visibility {
    match self.peek() {
        Token::Public    => { self.advance(); Visibility::Public }
        Token::Private   => { self.advance(); Visibility::Private }
        Token::Protected => { self.advance(); Visibility::Protected }
        _                => Visibility::Package,
    }
}

/// Lookahead pour détecter "ReturnType name(" → c'est une fonction.
/// Stratégie : parse le type, puis le nom, puis vérifie "(" ou "<".
fn is_function_decl_ahead(&self) -> bool {
    let mut i = self.pos;
    let mut depth = 0i32;

    // Avancer en skippant le type (gérer les génériques imbriqués)
    while i < self.tokens.len() {
        match &self.tokens[i].token {
            Token::Less     => { depth += 1; i += 1; }
            Token::Greater  => { depth -= 1; i += 1; }
            Token::Question => { i += 1; }  // nullable
            Token::Identifier(_) | Token::TypeI8 | Token::TypeI16 | Token::TypeI32 | Token::TypeI64
            | Token::TypeF32 | Token::TypeF64 | Token::TypeBoolean
            | Token::TypeChar | Token::TypeString | Token::Void | Token::Ptr
                if depth == 0 => {
                i += 1;
                // Le prochain token est le nom de la déclaration
                if i < self.tokens.len() {
                    if let Token::Identifier(_) = &self.tokens[i].token {
                        i += 1;
                        // Après le nom : ( ou < = fonction, sinon = variable
                        return i < self.tokens.len()
                            && matches!(&self.tokens[i].token, Token::LParen | Token::Less);
                    }
                }
                return false;
            }
            _ if depth == 0 => break,
            _ => { i += 1; }
        }
    }
    false
}
```

### FunctionDecl

```rust
fn parse_function_decl(
    &mut self,
    visibility:      Visibility,
    is_static:       bool,
    is_async:        bool,
    is_inline:       bool,
    is_synchronized: bool,
) -> Result<FunctionDecl, ParseError> {
    let start = self.current_span();

    // ReturnType (obligatoire)
    let return_type = self.parse_type()?;

    // Nom
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;

    // Paramètres
    self.expect(Token::LParen)?;
    let params = self.parse_param_list()?;
    self.expect(Token::RParen)?;

    // throws (optionnel)
    let throws = if self.match_token(&Token::Throws) {
        self.parse_identifier_list()?
    } else {
        vec![]
    };

    let body = self.parse_block()?;
    let span = start.merge(self.current_span());

    Ok(FunctionDecl {
        name, visibility, params, return_type, body, throws,
        is_async, is_synchronized, is_static, is_inline,
        generic_params, span,
    })
}

/// Parse une liste de paramètres : name: Type, name: Type, ...
/// Syntaxe TypeScript-like : le nom vient AVANT le type.
/// NEW: Supporte ownership qualifiers : name: mut<Type>, name: own<Type>, name: shared<Type>
fn parse_param_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
    let mut params = Vec::new();
    if self.check(&Token::RParen) { return Ok(params); }

    loop {
        let start      = self.current_span();
        let name       = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        
        // NEW: Parse ownership qualifier if present (mut<T>, own<T>, shared<T>)
        let ownership = self.parse_ownership_qualifier()?;
        
        // Parse the actual type
        let param_type = self.parse_type()?;
        let span       = start.merge(self.current_span());
        
        params.push(Parameter { 
            name, 
            param_type, 
            ownership,  // NEW: Store ownership kind
            span 
        });
        if !self.match_token(&Token::Comma) { break; }
    }
    Ok(params)
}

/// NEW: Parse ownership qualifiers in type expressions
/// Syntax: mut<Type>, own<Type>, shared<Type>, ptr<Type>
/// Default (no qualifier) is Borrowed
fn parse_ownership_qualifier(&mut self) -> Result<OwnershipKind, ParseError> {
    match self.peek() {
        Token::Mut => {
            self.advance();
            self.expect(Token::Less)?;
            // Type will be parsed after this function returns
            // Caller is responsible for closing the >
            Ok(OwnershipKind::Mutable)
        }
        Token::Own => {
            self.advance();
            self.expect(Token::Less)?;
            Ok(OwnershipKind::Owned)
        }
        Token::Shared => {
            self.advance();
            self.expect(Token::Less)?;
            Ok(OwnershipKind::Shared)
        }
        _ => Ok(OwnershipKind::Borrowed)  // Default
    }
}

/// Helper: After parsing ownership qualifier, must parse type and closing >
/// parse_type() will handle the actual type, but we need to track closing >
/// NEW: Modified to handle closing > after ownership qualifier
fn parse_type(&mut self) -> Result<AxleType, ParseError> {
    let ty = self.parse_base_type()?;
    
    // Check if we just parsed an ownership qualifier
    // If so, expect the closing >
    // This is handled by tracking: if we entered with ownership, we must exit with >
    // The parsing context determines this - ownership qualifiers are transparent
    // to the type parser itself.
    
    Ok(ty)
}
```

### VariableDecl

```rust
fn parse_variable_decl(&mut self) -> Result<VariableDecl, ParseError> {
    let start = self.current_span();

    // Modificateurs
    let mut mutability  = Mutability::Mutable;
    let mut is_shared   = false;
    let mut is_atomic   = false;
    let mut is_volatile = false;
    let mut is_static   = false;
    let mut visibility  = Visibility::Package;

    loop {
        match self.peek() {
            Token::Final    => { self.advance(); mutability = Mutability::Final; }
            Token::Const    => { self.advance(); mutability = Mutability::Const; }
            Token::Shared   => { self.advance(); is_shared = true; }
            Token::Atomic   => { self.advance(); is_atomic = true; }
            Token::Volatile => { self.advance(); is_volatile = true; }
            Token::Static   => { self.advance(); is_static = true; }
            Token::Public   => { self.advance(); visibility = Visibility::Public; }
            Token::Private  => { self.advance(); visibility = Visibility::Private; }
            Token::Protected => { self.advance(); visibility = Visibility::Protected; }
            _               => break,
        }
    }

    // Type (obligatoire — jamais inféré)
    let var_type = self.parse_type()?;

    // Nom
    let name = self.expect_identifier()?;

    // Initialiseur
    let initializer = if self.match_token(&Token::Assign) {
        Some(self.parse_expression(0)?)
    } else {
        if matches!(mutability, Mutability::Const | Mutability::Final) {
            return Err(self.error("'const' and 'final' variables must have an initializer"));
        }
        None
    };

    self.expect(Token::Semicolon)?;
    let span = start.merge(self.current_span());

    Ok(VariableDecl {
        name, var_type, initializer, mutability,
        is_shared, is_atomic, is_volatile, is_static, visibility, span,
    })
}
```

### StructDecl

```axle
// Syntaxe TypeScript-like : champs sans modificateurs (struct = valeur)
public struct TaskStats {
    totalRun: i64
    totalFailed: i64
    avgDurationMs: f64
}
```

```rust
fn parse_struct_decl(&mut self) -> Result<StructDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Struct)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LBrace)?;

    let mut fields  = Vec::new();
    let mut methods = Vec::new();

    while !self.check(&Token::RBrace) && !self.is_at_end() {
        let annotations = self.parse_annotations()?;
        if self.is_function_decl_ahead() {
            methods.push(self.parse_function_decl(
                Visibility::Package, false, false, false, false
            )?);
        } else {
            let field_start = self.current_span();
            let field_type  = self.parse_type()?;
            let field_name  = self.expect_identifier()?;
            self.expect(Token::Semicolon)?;
            let field_span  = field_start.merge(self.current_span());
            fields.push(StructField { name: field_name, field_type, annotations, span: field_span });
        }
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(StructDecl { name, fields, methods, implements: vec![], generic_params, span })
}
```

### ClassDecl

```axle
// Syntaxe TypeScript-like avec fields immuables (final)
public class Task implements Executable, Serializable {
    private final id: string
    private name: string
    private volatile running: boolean
    private static atomic nextId: i64 = 0

    public constructor(name: string) {
        this.id = Task.nextId.incrementAndGet().toString()
        this.name = name
    }

    public execute(): boolean throws TaskException { ... }

    destructor { /* cleanup */ }
}
```

```rust
fn parse_class_decl(&mut self) -> Result<ClassDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Class)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    let is_abstract = false; // déjà consommé avant parse_class_decl si présent

    let base_class = if self.match_token(&Token::Extends) {
        Some(self.expect_identifier()?)
    } else { None };

    let interfaces = if self.match_token(&Token::Implements) {
        self.parse_identifier_list()?
    } else { vec![] };

    self.expect(Token::LBrace)?;
    let mut members = Vec::new();

    while !self.check(&Token::RBrace) && !self.is_at_end() {
        let annotations = self.parse_annotations()?;
        members.push(self.parse_class_member(annotations)?);
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(ClassDecl { name, base_class, interfaces, members, generic_params, is_abstract, span })
}

fn parse_class_member(&mut self, annotations: Vec<Annotation>) -> Result<ClassMember, ParseError> {
    match self.peek() {
        // constructor(...) { }
        Token::Constructor => {
            let start = self.current_span();
            self.advance();
            self.expect(Token::LParen)?;
            let params = self.parse_param_list()?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            let span = start.merge(self.current_span());
            Ok(ClassMember::Constructor(ConstructorDecl { params, body, super_args: None, span }))
        }

        // destructor { } — destructeur (pas le keyword Tilde, juste destructor)
        Token::Destructor => {
            self.advance();
            let body = self.parse_block()?;
            Ok(ClassMember::Destructor(body))
        }

        // Field ou Méthode : [visibilité] [static] [final] [volatile/atomic/shared] name: Type | ReturnType name(...)
        // Lookahead : si on voit "name:" c'est un field, sinon "name(" c'est une méthode
        _ => {
            let visibility      = self.parse_visibility();
            let is_static       = self.match_token(&Token::Static);
            let is_async        = self.match_token(&Token::Async);
            let is_inline       = self.match_token(&Token::Inline);
            let is_synchronized = self.match_token(&Token::Synchronized);
            
            let mut is_final   = false;
            let mut is_volatile = false;
            let mut is_atomic  = false;
            let mut is_shared  = false;

            // Lookahead pour les modificateurs bas-niveau
            loop {
                match self.peek() {
                    Token::Final    => { self.advance(); is_final = true; }
                    Token::Volatile => { self.advance(); is_volatile = true; }
                    Token::Atomic   => { self.advance(); is_atomic = true; }
                    Token::Shared   => { self.advance(); is_shared = true; }
                    _               => break,
                }
            }

            let name_or_type = self.expect_identifier()?;
            
            // Lookahead : si le prochain token est ":", c'est un field
            if self.check(&Token::Colon) {
                self.advance(); // consume ":"
                let field_type = self.parse_type()?;
                
                let initializer = if self.match_token(&Token::Assign) {
                    Some(self.parse_expression(0)?)
                } else { None };

                let span = self.current_span();
                Ok(ClassMember::Field(ClassField {
                    name: name_or_type,
                    field_type,
                    visibility,
                    is_static,
                    is_final,
                    is_volatile,
                    is_atomic,
                    is_shared,
                    initializer,
                    annotations,
                    span,
                }))
            } else if self.check(&Token::LParen) {
                // C'est une méthode : name(params): ReturnType
                self.expect(Token::LParen)?;
                let params = self.parse_param_list()?;
                self.expect(Token::RParen)?;
                self.expect(Token::Colon)?;
                let return_type = self.parse_type()?;
                
                let throws = if self.match_token(&Token::Throws) {
                    self.parse_identifier_list()?
                } else { vec![] };
                
                let body = self.parse_block()?;
                let span = self.current_span();
                
                let func = FunctionDecl {
                    name: name_or_type,
                    visibility,
                    is_static,
                    is_async,
                    is_inline,
                    is_synchronized,
                    params,
                    return_type,
                    throws,
                    body,
                    generic_params: vec![],
                    span,
                };
                Ok(ClassMember::Method(func))
            } else {
                Err(self.error("Expected ':' for field or '(' for method"))
            }
        }
    }
}
```

### InterfaceDecl

```axle
public interface Executable {
    execute(): boolean throws TaskException
    getName(): string
}

public interface Comparable<T> {
    compareTo(other: T): i32
}
```

```rust
fn parse_interface_decl(&mut self) -> Result<InterfaceDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Interface)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LBrace)?;

    let mut methods = Vec::new();
    while !self.check(&Token::RBrace) && !self.is_at_end() {
        let is_async     = self.match_token(&Token::Async);
        let method_start = self.current_span();
        let method_name  = self.expect_identifier()?;
        self.expect(Token::LParen)?;
        let params  = self.parse_param_list()?;
        self.expect(Token::RParen)?;
        self.expect(Token::Colon)?;
        let return_type  = self.parse_type()?;
        let throws  = if self.match_token(&Token::Throws) { self.parse_identifier_list()? } else { vec![] };
        let method_span = method_start.merge(self.current_span());
        methods.push(InterfaceMethod { name: method_name, params, return_type, throws, is_async, span: method_span });
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(InterfaceDecl { name, methods, generic_params, span })
}
```

### EnumDecl

```axle
public enum Priority { Low, Medium, High, Critical }

public enum TaskStatus {
    Pending,
    Running,
    Done,
    Failed(message: string)
}
```

```rust
fn parse_enum_decl(&mut self) -> Result<EnumDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Enum)?;
    let name           = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LBrace)?;

    let mut variants = Vec::new();
    while !self.check(&Token::RBrace) && !self.is_at_end() {
        let variant_start = self.current_span();
        let variant_name  = self.expect_identifier()?;
        let fields = if self.match_token(&Token::LParen) {
            let mut fields = Vec::new();
            while !self.check(&Token::RParen) {
                let fname = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let ftype = self.parse_type()?;
                fields.push(EnumVariantField { name: fname, field_type: ftype, span: self.current_span() });
                if !self.match_token(&Token::Comma) { break; }
            }
            self.expect(Token::RParen)?;
            fields
        } else { vec![] };
        let variant_span = variant_start.merge(self.current_span());
        variants.push(EnumVariant { name: variant_name, fields, span: variant_span });
        if !self.match_token(&Token::Comma) { break; }
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(EnumDecl { name, variants, generic_params, span })
}
```

### ImportDecl

```axle
import { ArrayList, HashMap }      from "std/collections";
import { Thread as T, Channel }    from "std/thread";
```

```rust
fn parse_import(&mut self) -> Result<ImportDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Import)?;
    self.expect(Token::LBrace)?;

    let mut items = Vec::new();
    loop {
        let item_start = self.current_span();
        let name  = self.expect_identifier()?;
        let alias = if self.match_token(&Token::As) { Some(self.expect_identifier()?) } else { None };
        let item_span = item_start.merge(self.current_span());
        items.push(ImportItem { name, alias, span: item_span });
        if !self.match_token(&Token::Comma) { break; }
    }

    self.expect(Token::RBrace)?;
    self.expect(Token::From)?;
    let source = match self.advance().token.clone() {
        Token::StringLiteral(s) => s,
        _ => return Err(self.error("Expected string literal for import source")),
    };
    self.expect(Token::Semicolon)?;
    let span = start.merge(self.current_span());
    Ok(ImportDecl { items, source, span })
}
```

### Helpers

```rust
fn maybe_parse_generic_params(&mut self) -> Result<Vec<GenericParam>, ParseError> {
    if !self.match_token(&Token::Less) { return Ok(vec![]); }
    let mut params = Vec::new();
    loop {
        let start       = self.current_span();
        let name        = self.expect_identifier()?;
        let constraints = if self.match_token(&Token::Colon) { self.parse_identifier_list()? } else { vec![] };
        params.push(GenericParam { name, constraints, span: start.merge(self.current_span()) });
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::Greater)?;
    Ok(params)
}

fn parse_identifier_list(&mut self) -> Result<Vec<String>, ParseError> {
    let mut names = vec![self.expect_identifier()?];
    while self.match_token(&Token::Comma) { names.push(self.expect_identifier()?); }
    Ok(names)
}

fn parse_annotations(&mut self) -> Result<Vec<Annotation>, ParseError> {
    let mut annotations = Vec::new();
    while self.match_token(&Token::At) {
        let start = self.current_span();
        let name  = self.expect_identifier()?;
        let args  = if self.match_token(&Token::LParen) {
            let mut args = Vec::new();
            if !self.check(&Token::RParen) {
                loop {
                    if let Token::Identifier(_) = self.peek() {
                        if self.peek_ahead(1) == &Token::Assign {
                            let arg_name = self.expect_identifier()?;
                            self.advance();
                            let value = self.parse_expression(0)?;
                            args.push(AnnotationArg::Named { name: arg_name, value });
                        } else {
                            args.push(AnnotationArg::Positional(self.parse_expression(0)?));
                        }
                    } else {
                        args.push(AnnotationArg::Positional(self.parse_expression(0)?));
                    }
                    if !self.match_token(&Token::Comma) { break; }
                }
            }
            self.expect(Token::RParen)?;
            args
        } else { vec![] };
        annotations.push(Annotation { name, args, span: start.merge(self.current_span()) });
    }
    Ok(annotations)
}
```

---

## 5. Parsing des Statements

### Dispatch

```rust
fn parse_statement(&mut self) -> Result<Statement, ParseError> {
    let start = self.current_span();

    let kind = match self.peek().clone() {
        // Déclaration de variable : modificateur ou type primitif connu
        Token::Final | Token::Const | Token::Shared | Token::Atomic | Token::Volatile
        | Token::TypeInt | Token::TypeLong | Token::TypeShort | Token::TypeFloat
        | Token::TypeDouble | Token::TypeBoolean | Token::TypeChar | Token::TypeString | Token::Ptr
            => StatementKind::VariableDecl(self.parse_variable_decl()?),

        // Ambigu : Identifier peut être type custom ou expression
        Token::Identifier(_) if self.is_type_decl_ahead()
            => StatementKind::VariableDecl(self.parse_variable_decl()?),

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
        Token::LBrace       => StatementKind::Block(Box::new(self.parse_block()?)),
        _ => {
            let expr = self.parse_expression(0)?;
            self.expect(Token::Semicolon)?;
            StatementKind::Expression(expr)
        }
    };

    let span = start.merge(self.current_span());
    Ok(Statement { kind, span })
}

fn is_type_decl_ahead(&self) -> bool {
    // "Identifier Identifier" → c'est "TypeName varName" = déclaration
    matches!(self.tokens.get(self.pos + 1).map(|t| &t.token), Some(Token::Identifier(_)))
}
```

### If

```rust
fn parse_if(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::If)?;
    self.expect(Token::LParen)?;
    let condition = self.parse_expression(0)?;
    self.expect(Token::RParen)?;
    let then_block = self.parse_block()?;

    let (else_block, else_if) = if self.match_token(&Token::Else) {
        if self.check(&Token::If) {
            let s_start = self.current_span();
            let kind    = self.parse_if()?;
            let s_span  = s_start.merge(self.current_span());
            (None, Some(Box::new(Statement { kind, span: s_span })))
        } else {
            (Some(self.parse_block()?), None)
        }
    } else { (None, None) };

    Ok(StatementKind::If { condition, then_block, else_block, else_if })
}
```

### For — 3 variantes

```axle
// Variante 1 : C-style classique
for (int i = 0; i < 10; i++) { body }

// Variante 2 : for-each — "of" — itération sur les valeurs d'une collection
for (Task t of tasks) { body }
for (string s of names) { body }

// Variante 3 : for-in — "in" — itération sur un range ou des indices
for (int i in 0..10) { body }
```

```rust
fn parse_for(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::For)?;
    self.expect(Token::LParen)?;

    // Tenter for-each ou for-in d'abord (lookahead)
    if let Some(kind) = self.try_parse_for_each_or_in()? {
        return Ok(kind);
    }

    // For classique
    let init = if self.check(&Token::Semicolon) {
        self.advance(); None
    } else {
        let stmt = self.parse_statement()?;
        Some(Box::new(stmt))
    };

    let condition = if !self.check(&Token::Semicolon) { Some(self.parse_expression(0)?) } else { None };
    self.expect(Token::Semicolon)?;

    let update = if !self.check(&Token::RParen) { Some(self.parse_expression(0)?) } else { None };
    self.expect(Token::RParen)?;

    let body = self.parse_block()?;
    Ok(StatementKind::ForLoop { init, condition, update, body })
}

fn try_parse_for_each_or_in(&mut self) -> Result<Option<StatementKind>, ParseError> {
    let saved_pos = self.pos;

    let var_type = match self.parse_type() {
        Ok(t)  => t,
        Err(_) => { self.pos = saved_pos; return Ok(None); }
    };

    let var_name = match self.expect_identifier() {
        Ok(n)  => n,
        Err(_) => { self.pos = saved_pos; return Ok(None); }
    };

    match self.peek() {
        Token::Of => {
            self.advance();
            let iterable = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(Some(StatementKind::ForEach { var_type, variable: var_name, iterable, body }))
        }
        Token::In => {
            self.advance();
            let range = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(Some(StatementKind::ForIn { var_type, variable: var_name, range, body }))
        }
        _ => { self.pos = saved_pos; Ok(None) }
    }
}
```

### While / Do-While

```rust
fn parse_while(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::While)?;
    self.expect(Token::LParen)?;
    let condition = self.parse_expression(0)?;
    self.expect(Token::RParen)?;
    Ok(StatementKind::While { condition, body: self.parse_block()? })
}

fn parse_do_while(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Do)?;
    let body = self.parse_block()?;
    self.expect(Token::While)?;
    self.expect(Token::LParen)?;
    let condition = self.parse_expression(0)?;
    self.expect(Token::RParen)?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::DoWhile { body, condition })
}
```

### Try / catch / finally

```axle
// try-catch-finally
try {
    doSomething();
} catch (IOException e) {
    handleError(e);
} finally {
    cleanup();
}

// try-with-resources (Java-style)
try (FileHandle f = openFile("data.txt")) {
    process(f);
} catch (IOException e) { ... }
```

```rust
fn parse_try(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Try)?;

    if self.check(&Token::LParen) {
        return self.parse_try_resources();
    }

    let try_block = self.parse_block()?;
    let catches   = self.parse_catch_clauses()?;
    let finally   = if self.match_token(&Token::Finally) { Some(self.parse_block()?) } else { None };
    Ok(StatementKind::TryCatch { try_block, catches, finally })
}

fn parse_catch_clauses(&mut self) -> Result<Vec<CatchClause>, ParseError> {
    let mut catches = Vec::new();
    while self.match_token(&Token::Catch) {
        let start          = self.current_span();
        self.expect(Token::LParen)?;
        let exception_type = self.parse_type()?;
        let variable_name  = self.expect_identifier()?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;
        catches.push(CatchClause { exception_type, variable_name, body, span: start.merge(self.current_span()) });
    }
    Ok(catches)
}
```

### Autres statements

```rust
fn parse_throw(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Throw)?;
    let expr = self.parse_expression(0)?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Throw(expr))
}

fn parse_defer(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Defer)?;
    Ok(StatementKind::Defer(Box::new(self.parse_statement()?)))
}

fn parse_synchronized(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Synchronized)?;
    let lock = if self.match_token(&Token::LParen) {
        let expr = self.parse_expression(0)?;
        self.expect(Token::RParen)?;
        Some(expr)
    } else { None };
    Ok(StatementKind::Synchronized { lock, body: self.parse_block()? })
}

fn parse_return(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Return)?;
    let value = if !self.check(&Token::Semicolon) { Some(self.parse_expression(0)?) } else { None };
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Return(value))
}
```

### Block

```rust
fn parse_block(&mut self) -> Result<Block, ParseError> {
    let start = self.current_span();
    self.expect(Token::LBrace)?;
    let mut statements = Vec::new();

    while !self.check(&Token::RBrace) && !self.is_at_end() {
        match self.parse_statement() {
            Ok(stmt) => statements.push(stmt),
            Err(e)   => { self.errors.push(e); self.synchronize(); }
        }
    }

    self.expect(Token::RBrace)?;
    Ok(Block { statements, span: start.merge(self.current_span()) })
}
```

---

## 6. Parsing des Expressions (Pratt)

### Point d'entrée

```rust
fn parse_expression(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
    let start = self.current_span();
    let mut lhs = self.parse_prefix()?;

    loop {
        let op = self.peek().clone();
        if let Some(bp) = postfix_binding_power(&op) {
            if bp <= min_bp { break; }
            lhs = self.parse_postfix(lhs, start)?;
            continue;
        }
        if let Some((left_bp, right_bp)) = infix_binding_power(&op) {
            if left_bp <= min_bp { break; }
            self.advance();
            lhs = self.parse_infix(lhs, op, right_bp, start)?;
            continue;
        }
        break;
    }
    Ok(lhs)
}
```

### Préfixes

```rust
fn parse_prefix(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    match self.peek().clone() {
        Token::IntLiteral(v)    => { let v=v; self.advance(); Ok(self.make_expr(ExpressionKind::IntLiteral(v), start)) }
        Token::FloatLiteral(v)  => { let v=v; self.advance(); Ok(self.make_expr(ExpressionKind::FloatLiteral(v), start)) }
        Token::StringLiteral(s) => { let s=s.clone(); self.advance(); self.parse_string_or_interpolation(s, start) }
        Token::CharLiteral(c)   => { let c=c; self.advance(); Ok(self.make_expr(ExpressionKind::CharLiteral(c), start)) }
        Token::True   => { self.advance(); Ok(self.make_expr(ExpressionKind::BoolLiteral(true), start)) }
        Token::False  => { self.advance(); Ok(self.make_expr(ExpressionKind::BoolLiteral(false), start)) }
        Token::Null   => { self.advance(); Ok(self.make_expr(ExpressionKind::NullLiteral, start)) }
        Token::This   => { self.advance(); Ok(self.make_expr(ExpressionKind::This, start)) }
        Token::Identifier(name) => { let n=name.clone(); self.advance(); Ok(self.make_expr(ExpressionKind::Identifier(n), start)) }

        // Opérateurs unaires préfixes
        Token::Minus => { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::Unary { op: UnaryOp::Neg, operand: Box::new(o) }, start)) }
        Token::Not   => { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::Unary { op: UnaryOp::Not, operand: Box::new(o) }, start)) }
        Token::Tilde => { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::Unary { op: UnaryOp::BitNot, operand: Box::new(o) }, start)) }
        Token::Star      => { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::Dereference(Box::new(o)), start)) }
        Token::Ampersand => { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::AddressOf(Box::new(o)), start)) }
        Token::PlusPlus  => { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::PreIncrement(Box::new(o)), start)) }
        Token::MinusMinus=> { self.advance(); let o=self.parse_expression(27)?; Ok(self.make_expr(ExpressionKind::PreDecrement(Box::new(o)), start)) }

        // spawn expr
        Token::Spawn => {
            self.advance();
            let expr = self.parse_expression(0)?;
            Ok(self.make_expr(ExpressionKind::Spawn(Box::new(expr)), start))
        }

        // await expr
        Token::Await => {
            self.advance();
            let expr = self.parse_expression(0)?;
            Ok(self.make_expr(ExpressionKind::Await(Box::new(expr)), start))
        }

        // new ClassName<T>(args)
        Token::New => {
            self.advance();
            let class_name   = self.expect_identifier()?;
            let generic_args = self.maybe_parse_type_args()?;
            self.expect(Token::LParen)?;
            let args = self.parse_arg_list()?;
            self.expect(Token::RParen)?;
            Ok(self.make_expr(ExpressionKind::New { class_name, args, generic_args }, start))
        }

        // malloc<T>(count)
        Token::Malloc => {
            self.advance();
            self.expect(Token::Less)?;
            let element_type = self.parse_type()?;
            self.expect(Token::Greater)?;
            self.expect(Token::LParen)?;
            let count = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            Ok(self.make_expr(ExpressionKind::Malloc { element_type, count: Box::new(count) }, start))
        }

        // Lambda : (params) => body
        Token::LParen if self.is_lambda_ahead() => self.parse_lambda(),

        // Groupement : (expr)
        Token::LParen => {
            self.advance();
            let expr = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            Ok(expr)
        }

        // Tableau : [a, b, c]
        Token::LBracket => {
            self.advance();
            let mut elems = Vec::new();
            while !self.check(&Token::RBracket) && !self.is_at_end() {
                elems.push(self.parse_expression(0)?);
                if !self.match_token(&Token::Comma) { break; }
            }
            self.expect(Token::RBracket)?;
            Ok(self.make_expr(ExpressionKind::ArrayInit(elems), start))
        }

        _ => Err(self.error("Expected expression")),
    }
}
```

### Infixes

```rust
fn parse_infix(&mut self, lhs: Expression, op_token: Token, right_bp: u8, start: Span)
    -> Result<Expression, ParseError>
{
    match op_token {
        Token::Question => {
            let then_expr = self.parse_expression(0)?;
            self.expect(Token::Colon)?;
            let else_expr = self.parse_expression(right_bp)?;
            Ok(self.make_expr(ExpressionKind::Ternary {
                condition: Box::new(lhs),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }, start))
        }
        Token::Assign => {
            let rhs = self.parse_expression(right_bp)?;
            Ok(self.make_expr(ExpressionKind::Assignment { target: Box::new(lhs), value: Box::new(rhs) }, start))
        }
        Token::PlusAssign   => self.make_compound(lhs, BinaryOp::Add, right_bp, start),
        Token::MinusAssign  => self.make_compound(lhs, BinaryOp::Sub, right_bp, start),
        Token::StarAssign   => self.make_compound(lhs, BinaryOp::Mul, right_bp, start),
        Token::SlashAssign  => self.make_compound(lhs, BinaryOp::Div, right_bp, start),
        Token::PercentAssign=> self.make_compound(lhs, BinaryOp::Mod, right_bp, start),
        Token::As => {
            let target_type = self.parse_type()?;
            Ok(self.make_expr(ExpressionKind::Cast { expr: Box::new(lhs), target_type }, start))
        }
        Token::Is => {
            let check_type = self.parse_type()?;
            Ok(self.make_expr(ExpressionKind::TypeCheck { expr: Box::new(lhs), check_type }, start))
        }
        Token::DotDot => {
            let end = self.parse_expression(right_bp)?;
            Ok(self.make_expr(ExpressionKind::Range { start: Box::new(lhs), end: Box::new(end) }, start))
        }
        _ => {
            let op  = token_to_binary_op(&op_token)
                .ok_or_else(|| self.error(&format!("Unknown infix op: {:?}", op_token)))?;
            let rhs = self.parse_expression(right_bp)?;
            Ok(self.make_expr(ExpressionKind::Binary { left: Box::new(lhs), op, right: Box::new(rhs) }, start))
        }
    }
}
```

### Postfixes

```rust
fn parse_postfix(&mut self, lhs: Expression, start: Span) -> Result<Expression, ParseError> {
    match self.peek().clone() {
        Token::PlusPlus  => { self.advance(); Ok(self.make_expr(ExpressionKind::PostIncrement(Box::new(lhs)), start)) }
        Token::MinusMinus=> { self.advance(); Ok(self.make_expr(ExpressionKind::PostDecrement(Box::new(lhs)), start)) }

        Token::Dot => {
            self.advance();
            let name = self.expect_identifier()?;
            if self.check(&Token::LParen) || self.check(&Token::Less) {
                let generic_args = self.maybe_parse_type_args()?;
                self.expect(Token::LParen)?;
                let args = self.parse_arg_list()?;
                self.expect(Token::RParen)?;
                Ok(self.make_expr(ExpressionKind::MethodCall {
                    object: Box::new(lhs), method: name, args, generic_args, is_safe: false,
                }, start))
            } else {
                Ok(self.make_expr(ExpressionKind::FieldAccess { object: Box::new(lhs), field: name }, start))
            }
        }

        Token::SafeNav => {
            self.advance();
            let name = self.expect_identifier()?;
            if self.check(&Token::LParen) {
                self.expect(Token::LParen)?;
                let args = self.parse_arg_list()?;
                self.expect(Token::RParen)?;
                Ok(self.make_expr(ExpressionKind::MethodCall {
                    object: Box::new(lhs), method: name, args, generic_args: vec![], is_safe: true,
                }, start))
            } else {
                Ok(self.make_expr(ExpressionKind::SafeFieldAccess { object: Box::new(lhs), field: name }, start))
            }
        }

        Token::LBracket => {
            self.advance();
            let index = self.parse_expression(0)?;
            self.expect(Token::RBracket)?;
            Ok(self.make_expr(ExpressionKind::IndexAccess { object: Box::new(lhs), index: Box::new(index) }, start))
        }

        Token::LParen => {
            self.advance();
            let args = self.parse_arg_list()?;
            self.expect(Token::RParen)?;
            Ok(self.make_expr(ExpressionKind::FunctionCall { callee: Box::new(lhs), args, generic_args: vec![] }, start))
        }

        _ => unreachable!("parse_postfix called with non-postfix token"),
    }
}
```

---

## 7. Parsing des Types (avec Ownership)

### Ownership Qualifiers in Parameter Types (NEW)

**Parameter types support ownership qualifiers:**

```axle
// Syntax at parameter level (inside function signature)
fn process(user: User)               // Borrowed (default)
fn process(user: mut<User>)          // Mutable borrow
fn process(user: own<User>)          // Owned/moved
fn process(user: shared<User>)       // Shared/refcount
```

**Implementation:**

```rust
fn parse_param_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
    let mut params = Vec::new();
    if self.check(&Token::RParen) { return Ok(params); }

    loop {
        let start      = self.current_span();
        let name       = self.expect_identifier()?;
        self.expect(Token::Colon)?;
        
        // NEW: Parse ownership qualifier if present
        let ownership = self.parse_ownership_qualifier()?;
        let param_type = self.parse_type()?;
        let span       = start.merge(self.current_span());
        
        params.push(Parameter { 
            name, 
            param_type, 
            ownership,  // NEW
            span 
        });
        if !self.match_token(&Token::Comma) { break; }
    }
    Ok(params)
}

/// NEW: Parse ownership qualifiers (mut<T>, own<T>, shared<T>)
fn parse_ownership_qualifier(&mut self) -> Result<OwnershipKind, ParseError> {
    match self.peek() {
        Token::Mut    => { self.advance(); self.expect(Token::Less)?; Ok(OwnershipKind::Mutable) }
        Token::Own    => { self.advance(); self.expect(Token::Less)?; Ok(OwnershipKind::Owned) }
        Token::Shared => { self.advance(); self.expect(Token::Less)?; Ok(OwnershipKind::Shared) }
        _             => Ok(OwnershipKind::Borrowed)  // Default
    }
}
```

### Core Type Parsing

```rust
fn parse_type(&mut self) -> Result<AxleType, ParseError> {
    let base = self.parse_base_type()?;

    // Nullable : Type | null
    if self.match_token(&Token::Pipe) {
        if self.match_token(&Token::Null) {
            if base.is_primitive() {
                // Les primitifs scalaires ne peuvent pas être nullable
                // StringType peut être nullable
                return Err(self.error(
                    "Primitive types (i8, i16, i32, i64, f32, f64, boolean, char) cannot be nullable. \
                     Use wrapper class or optional pattern if needed."
                ));
            }
            return Ok(AxleType::Nullable(Box::new(base)));
        } else {
            return Err(self.error("Expected 'null' after '|' in union type"));
        }
    }

    Ok(base)
}

fn parse_base_type(&mut self) -> Result<AxleType, ParseError> {
    match self.peek().clone() {
        Token::TypeI8      => { self.advance(); Ok(AxleType::I8) }
        Token::TypeI16     => { self.advance(); Ok(AxleType::I16) }
        Token::TypeI32     => { self.advance(); Ok(AxleType::I32) }
        Token::TypeI64     => { self.advance(); Ok(AxleType::I64) }
        Token::TypeF32     => { self.advance(); Ok(AxleType::F32) }
        Token::TypeF64     => { self.advance(); Ok(AxleType::F64) }
        Token::TypeBoolean => { self.advance(); Ok(AxleType::Boolean) }
        Token::TypeChar    => { self.advance(); Ok(AxleType::Char) }
        Token::TypeString  => { self.advance(); Ok(AxleType::StringType) }
        Token::Void        => { self.advance(); Ok(AxleType::Void) }

        Token::Ptr => {
            self.advance();
            self.expect(Token::Less)?;
            let inner = self.parse_type()?;
            self.expect(Token::Greater)?;
            Ok(AxleType::Pointer(Box::new(inner)))
        }

        // Future<T> — retourné par spawn
        Token::Identifier(name) if name == "Future" => {
            self.advance();
            if self.match_token(&Token::Less) {
                let inner = self.parse_type()?;
                self.expect(Token::Greater)?;
                Ok(AxleType::Future(Box::new(inner)))
            } else {
                Ok(AxleType::Named { name: "Future".into(), generic_args: vec![] })
            }
        }

        // AsyncFuture<T> — retourné par async fn
        Token::Identifier(name) if name == "AsyncFuture" => {
            self.advance();
            if self.match_token(&Token::Less) {
                let inner = self.parse_type()?;
                self.expect(Token::Greater)?;
                Ok(AxleType::AsyncFuture(Box::new(inner)))
            } else {
                Ok(AxleType::Named { name: "AsyncFuture".into(), generic_args: vec![] })
            }
        }

        // Type nommé : ClassName<T1, T2>
        Token::Identifier(name) => {
            let name = name.clone();
            self.advance();
            let generic_args = self.maybe_parse_type_args()?;
            Ok(AxleType::Named { name, generic_args })
        }

        _ => Err(self.error("Expected type (i8, i16, i32, i64, f32, f64, boolean, string, ClassName, ptr<T>, Future<T>, etc.)")),
    }
}

fn maybe_parse_type_args(&mut self) -> Result<Vec<AxleType>, ParseError> {
    if !self.match_token(&Token::Less) { return Ok(vec![]); }
    let mut args = Vec::new();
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

Le lexer retourne `"Hello ${name}!"` comme `StringLiteral` entier. Si elle contient `${`, le parser la décompose.

```rust
fn parse_string_or_interpolation(&mut self, s: String, start: Span) -> Result<Expression, ParseError> {
    if !s.contains("${") {
        return Ok(self.make_expr(ExpressionKind::StringLiteral(s), start));
    }

    let mut parts     = Vec::new();
    let mut remaining = s.as_str();

    while let Some(idx) = remaining.find("${") {
        if idx > 0 {
            parts.push(StringPart::Literal(remaining[..idx].to_string()));
        }
        remaining = &remaining[idx + 2..];

        if let Some(end) = remaining.find('}') {
            let expr_src = &remaining[..end];
            // Re-lexer et re-parser l'expression interpolée
            match axle_lexer::tokenize(expr_src) {
                Ok(inner_tokens) => {
                    let mut inner_parser = Parser::new(inner_tokens, expr_src.to_string());
                    match inner_parser.parse_expression(0) {
                        Ok(expr) => parts.push(StringPart::Expression(expr)),
                        Err(e)   => self.errors.push(e),
                    }
                }
                Err(errs) => {
                    for e in errs {
                        self.errors.push(ParseError { message: e.message, span: start });
                    }
                }
            }
            remaining = &remaining[end + 1..];
        } else {
            self.errors.push(self.error("Unclosed '${' in string interpolation"));
            break;
        }
    }

    if !remaining.is_empty() {
        parts.push(StringPart::Literal(remaining.to_string()));
    }

    Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), start))
}
```

---

## 9. Error Recovery

```rust
/// Synchronise le parser après une erreur en avançant jusqu'au prochain
/// point de synchronisation sûr (`;`, `}`, déclaration top-level).
fn synchronize(&mut self) {
    while !self.is_at_end() {
        // Si on vient de consommer un `;`, on est synchronisé
        if matches!(self.tokens.get(self.pos.saturating_sub(1)).map(|t| &t.token),
            Some(Token::Semicolon))
        {
            return;
        }

        // Tokens qui indiquent le début d'une nouvelle déclaration
        match self.peek() {
            Token::Class | Token::Struct | Token::Interface | Token::Enum
            | Token::Import | Token::TypeInt | Token::TypeLong | Token::TypeShort
            | Token::TypeFloat | Token::TypeDouble | Token::TypeBoolean
            | Token::TypeChar | Token::TypeString | Token::Void
            | Token::Public | Token::Private | Token::Protected
            | Token::Final | Token::Const | Token::Static | Token::Async
                => return,
            _ => { self.advance(); }
        }
    }
}
```

---

## 10. Tests Requis

### Déclarations

```rust
// ✅ Syntaxe TypeScript-like — PAS de keyword function
#[test] fn test_parse_function_no_params()   { parse_ok("public void main(): void { }"); }
#[test] fn test_parse_function_with_params() { parse_ok("public add(a: i32, b: i32): i32 { return a + b }"); }
#[test] fn test_parse_function_throws()      { parse_ok("public readFile(path: string): string throws IOException { }"); }
#[test] fn test_parse_async_function()       { parse_ok("public async fetchData(url: string): string { }"); }
#[test] fn test_parse_public_static()        { parse_ok("public static getValue(): i32 { return 42 }"); }
#[test] fn test_parse_inline_function()      { parse_ok("public inline square(x: i32): i32 { return x * x }"); }

// Variables
#[test] fn test_parse_variable_const()      { parse_ok("const x: i32 = 42"); }
#[test] fn test_parse_variable_let()        { parse_ok("let quantity: i32 = 5"); }
#[test] fn test_parse_variable_let_null()   { parse_ok("let product: Product | null = null"); }
#[test] fn test_parse_variable_volatile()   { parse_ok("let volatile active: boolean = true"); }
#[test] fn test_parse_variable_atomic()     { parse_ok("let atomic counter: i64 = 0"); }

// Ownership (NEW)
#[test] fn test_parse_param_borrowed()      { parse_ok("public process(user: User): void { }"); }
#[test] fn test_parse_param_mutable()       { parse_ok("public modify(user: mut<User>): void { }"); }
#[test] fn test_parse_param_owned()         { parse_ok("public delete(user: own<User>): void { }"); }
#[test] fn test_parse_param_shared()        { parse_ok("public cache(user: shared<User>): void { }"); }
#[test] fn test_parse_mixed_ownership()     { parse_ok("public fn(a: User, b: mut<User>, c: own<User>): void { }"); }

// Class
#[test] fn test_parse_class_simple() {
    parse_ok(r#"
        public class Task {
            private final id: string
            private name: string
            
            public constructor(id: string, name: string) {
                this.id = id
                this.name = name
            }
            
            public getName(): string { return this.name }
        }
    "#);
}

// Interface
#[test] fn test_parse_interface_with_generics() {
    parse_ok("public interface Comparable<T> { public compareTo(other: T): i32 }");
}

// Enum avec payload
#[test] fn test_parse_enum_with_payload() {
    parse_ok("enum TaskStatus { Pending, Running, Done, Failed(message: string) }");
}

// Import
#[test] fn test_parse_import()       { parse_ok(r#"import { ArrayList, HashMap } from "std/collections";"#); }
#[test] fn test_parse_import_alias() { parse_ok(r#"import { Thread as T } from "std/thread";"#); }

// Erreurs attendues
#[test] fn test_error_nullable_primitive() { parse_fail("public void f(x: i32 | null): void { }"); }
#[test] fn test_error_no_function_keyword() {
    // "function" est un Identifier en Axle TS-like, pas un keyword de déclaration
    // Ce code est invalide (function n'est pas un type)
    parse_fail("function foo() {}");
}
```

### Statements

```rust
#[test] fn test_if_else()       { parse_ok("public void f(): void { if (x > 0) { } else { } }"); }
#[test] fn test_for_classic()   { parse_ok("public void f(): void { for (let i: i32 = 0; i < 10; i++) { } }"); }
#[test] fn test_for_each_of()   { parse_ok("public void f(): void { for (const task of tasks) { } }"); }
#[test] fn test_for_in_range()  { parse_ok("public void f(): void { for (const i of [0..10]) { } }"); }
#[test] fn test_while()         { parse_ok("public void f(): void { while (running) { } }"); }
#[test] fn test_try_catch()     { parse_ok("public void f(): void { try { } catch (e: IOException) { } }"); }
#[test] fn test_synchronized()  { parse_ok("public void f(): void { synchronized (lock) { } }"); }
#[test] fn test_defer()         { parse_ok("public void f(): void { defer free(p) }"); }
#[test] fn test_spawn_stmt()    { parse_ok("public void f(): void { const fut: Future<i32> = spawn compute(42) }"); }
```

### Expressions

```rust
#[test] fn test_arithmetic_precedence() {
    let ast = parse_expr("1 + 2 * 3");
    assert!(matches!(ast.kind, ExpressionKind::Binary { op: BinaryOp::Add, .. }));
}
#[test] fn test_ternary()       { parse_expr_ok("a > b ? 1 : 2"); }
#[test] fn test_spawn_expr()    { parse_expr_ok("spawn fetchUser(123)"); }
#[test] fn test_await_expr()    { parse_expr_ok("await http.get(url)"); }
#[test] fn test_new_expr()      { parse_expr_ok("new ArrayList<User>()"); }
#[test] fn test_lambda_typed()  { parse_expr_ok("(a: i32, b: i32) => a + b"); }
#[test] fn test_lambda_block()  { parse_expr_ok("(t: Task) => { return t.getId() }"); }
#[test] fn test_cast()          { parse_expr_ok("x as f64"); }
#[test] fn test_type_check()    { parse_expr_ok("x is Dog"); }
#[test] fn test_safe_nav()      { parse_expr_ok("user?.getName()"); }
#[test] fn test_string_interp() { parse_expr_ok(r#""Hello ${name}!""#); }
#[test] fn test_match_expr()    { parse_expr_ok("match (r) { case Ok v => v.value, case Err e => 0 }"); }
```

### Programme complet

```rust
#[test]
fn test_full_task_manager_parses() {
    // Utiliser le fichier de référence syntaxique
    let source = include_str!("../../samples/task_manager.axle");
    parse_ok(source);
}
```

### Helpers

```rust
fn parse_ok(source: &str) {
    let tokens = axle_lexer::tokenize(source).expect("Lexer failed");
    let result = axle_parser::parse(tokens, source.to_string());
    assert!(result.is_ok(), "Parse failed: {:?}", result.err());
}

fn parse_fail(source: &str) {
    let tokens = axle_lexer::tokenize(source).expect("Lexer failed");
    let result = axle_parser::parse(tokens, source.to_string());
    assert!(result.is_err(), "Expected parse error but got success");
}
```

---

## 11. Critères de Validation

- [ ] `cargo test -p axle_parser` — tous les tests passent
- [ ] **Aucun keyword `function`** — les fonctions sont parsées par `ReturnType name(...)`
- [ ] `declare` obligatoire pour les fields de classe → `ClassMember::Field(ClassField)`
- [ ] Modificateurs dans le bon ordre : `[visibilité] [static] [async] [inline] ReturnType name`
- [ ] Paramètres C++ : `Type name` (pas `name: Type`)
- [ ] `int?` → erreur parser (primitif non-nullable)
- [ ] `string?` → OK (string est un objet nullable)
- [ ] `for (Task t of tasks)` → `ForEach`
- [ ] `for (int i in 0..10)` → `ForIn`
- [ ] `spawn expr` → `Spawn(expr)`
- [ ] `await expr` → `Await(expr)`
- [ ] `synchronized (lock) {}` avec ou sans argument
- [ ] `~()` → `ClassMember::Destructor` (plus `~destructor()`)
- [ ] String interpolation `${...}` décomposée en `StringInterpolation`
- [ ] Lambda : `(int a, int b) => a + b` et `(Task t) => { return t.getId(); }`
- [ ] Error recovery : parse continue après erreur, toutes les erreurs collectées
- [ ] `samples/task_manager.axle` parse sans erreur
- [ ] Programme de 500+ lignes parsé en <50ms

**Prochaine étape** → [04-SEMA.md](04-SEMA.md)

---

*Last Updated : 2026-04-07*
