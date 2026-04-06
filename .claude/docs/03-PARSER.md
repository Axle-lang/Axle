# 03 — PARSER (axle_parser)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le parser recursive descent complet pour Axle.
> **Prérequis** : Lexer (01) + AST (02) complétés
> **Crate** : `crates/axle_parser/`
> **Layer** : L2 — Analysis
> **Dépendances** : `axle_lexer` (tokens uniquement), `axle_ast`, `axle_common`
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

- **Recursive Descent** pour les déclarations et statements (structure hiérarchique)
- **Pratt Parser** (Top-Down Operator Precedence) pour les expressions (précédence élégante)

### Entrée / Sortie

```
Entrée : Vec<SpannedToken> (depuis axle_lexer::tokenize)
Sortie : Result<ast::Program, Vec<ParseError>>
```

### Contrat architectural

Ce crate est **L2 — Analysis**. Il reçoit les tokens, il ne les produit pas. Il ne doit **jamais** appeler `axle_lexer::tokenize()` lui-même.

### Structure du parser

```rust
pub struct Parser {
    tokens: Vec<SpannedToken>,
    pos: usize,                    // Index du token courant
    errors: Vec<ParseError>,       // Erreurs accumulées (pas fail-fast)
    next_node_id: u32,             // Compteur pour NodeId
    source: String,                // Source original (pour messages d'erreur)
}

impl Parser {
    pub fn new(tokens: Vec<SpannedToken>, source: String) -> Self {
        Self { tokens, pos: 0, errors: Vec::new(), next_node_id: 0, source }
    }
}
```

### Méthodes utilitaires (TOUTES requises)

```rust
impl Parser {
    // ─── Navigation ───
    /// Token courant (sans avancer)
    fn peek(&self) -> &Token;
    /// Token à offset N depuis la position courante (lookahead)
    fn peek_ahead(&self, offset: usize) -> &Token;
    /// Consomme et retourne le token courant
    fn advance(&mut self) -> SpannedToken;

    // ─── Matching ───
    /// Vrai si le token courant == expected
    fn check(&self, expected: &Token) -> bool;
    /// Consomme le token si == expected, retourne true/false
    fn match_token(&mut self, expected: &Token) -> bool;
    /// Consomme le token si == expected, erreur sinon
    fn expect(&mut self, expected: Token) -> Result<SpannedToken, ParseError>;
    /// Consomme un Identifier, erreur sinon
    fn expect_identifier(&mut self) -> Result<String, ParseError>;
    /// Consomme un Identifier avec une valeur spécifique (ex: "destructor")
    fn expect_identifier_value(&mut self, value: &str) -> Result<(), ParseError>;

    // ─── Gestion des noeuds ───
    fn next_node_id(&mut self) -> NodeId;
    fn current_span(&self) -> Span;
    fn is_at_end(&self) -> bool;

    // ─── Erreurs ───
    fn error(&self, message: &str) -> ParseError;
    fn error_at(&self, span: Span, message: &str) -> ParseError;
}
```

---

## 2. Précédence des Opérateurs

Du plus faible au plus fort. Le Pratt parser utilise des **binding powers** (bp).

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

### Implémentation des binding powers

```rust
fn infix_binding_power(op: &Token) -> Option<(u8, u8)> {
    match op {
        // Assignations (droite-associatif)
        Token::Assign | Token::PlusAssign | Token::MinusAssign
        | Token::StarAssign | Token::SlashAssign | Token::PercentAssign
            => Some((2, 1)),

        Token::Question          => Some((4, 3)),   // ternaire — suite parsée spécialement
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
│   ├── lib.rs              # pub fn parse() + re-exports
│   ├── parser.rs           # Struct Parser + méthodes utilitaires
│   ├── declarations.rs     # parse_function_decl, parse_class_decl, parse_struct_decl, etc.
│   ├── statements.rs       # parse_if, parse_for, parse_while, parse_try, etc.
│   ├── expressions.rs      # Pratt parser : parse_expression_bp, parse_prefix, parse_postfix
│   ├── types.rs            # parse_type, parse_base_type
│   └── error.rs            # ParseError, synchronize
└── tests/
    ├── declarations.rs
    ├── statements.rs
    ├── expressions.rs
    ├── types.rs
    ├── precedence.rs
    └── programs.rs         # Tests end-to-end
```

### lib.rs

```rust
//! Layer: L2 — Analysis
//! Crate axle_parser — Parser du langage Axle.
//!
//! Transforme Vec<SpannedToken> → ast::Program.
//! Fonction pure, aucun I/O, aucun état global.
//!
//! Depends on: axle_lexer (SpannedToken, Token), axle_ast, axle_common

pub mod parser;
mod declarations;
mod statements;
mod expressions;
mod types;
mod error;

pub use error::ParseError;
use parser::Parser;
use axle_lexer::SpannedToken;
use axle_ast::Program;

/// Point d'entrée principal du parser.
///
/// # Arguments
/// * `tokens` - Tokens produits par `axle_lexer::tokenize`
/// * `source` - Code source original (pour les messages d'erreur)
///
/// # Returns
/// `Ok(Program)` si la syntaxe est valide, ou `Err(Vec<ParseError>)` avec
/// toutes les erreurs détectées (le parser continue après chaque erreur).
pub fn parse(tokens: Vec<SpannedToken>, source: String) -> Result<Program, Vec<ParseError>> {
    let mut parser = Parser::new(tokens, source);
    parser.parse_program()
}
```

---

## 4. Parsing des Déclarations

### Point d'entrée

```rust
fn parse_program(&mut self) -> Result<Program, Vec<ParseError>> {
    let start = self.current_span();
    let mut declarations = Vec::new();

    while !self.is_at_end() {
        match self.parse_declaration() {
            Ok(decl) => declarations.push(decl),
            Err(e) => {
                self.errors.push(e);
                self.synchronize(); // Skip vers le prochain point de synchronisation
            }
        }
    }

    let span = start.merge(self.current_span());

    if self.errors.is_empty() {
        Ok(Program { declarations, span })
    } else {
        Err(self.errors.clone())
    }
}
```

### Dispatch des déclarations

```rust
fn parse_declaration(&mut self) -> Result<Declaration, ParseError> {
    let start = self.current_span();
    let annotations = self.parse_annotations()?;

    // Modificateurs de visibilité (Java-style)
    let visibility = self.parse_visibility();

    // async modifie la déclaration de fonction
    let is_async = self.match_token(&Token::Async);

    let is_export = self.match_token(&Token::Export);

    let kind = match self.peek() {
        Token::Function  => DeclarationKind::Function(self.parse_function_decl(is_async, visibility)?),
        Token::Struct    => DeclarationKind::Struct(self.parse_struct_decl()?),
        Token::Class     => DeclarationKind::Class(self.parse_class_decl()?),
        Token::Interface => DeclarationKind::Interface(self.parse_interface_decl()?),
        Token::Enum      => DeclarationKind::Enum(self.parse_enum_decl()?),
        Token::TypeAlias => DeclarationKind::TypeAlias(self.parse_type_alias()?),
        Token::Import    => DeclarationKind::Import(self.parse_import()?),
        // Variable top-level : commence par un type primitif ou un Identifier
        Token::TypeInt | Token::TypeLong | Token::TypeShort
        | Token::TypeFloat | Token::TypeDouble | Token::TypeBoolean
        | Token::TypeChar | Token::TypeString | Token::Ptr
        | Token::Identifier(_) | Token::Const | Token::Final
        | Token::Shared | Token::Atomic | Token::Volatile
            => {
                if is_async {
                    return Err(self.error("'async' cannot modify a variable declaration"));
                }
                DeclarationKind::Variable(self.parse_variable_decl_full(visibility)?)
            }
        _ => return Err(self.error("Expected declaration (function, class, struct, interface, enum, import, or variable)")),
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
```

### Fonction

```
// Syntaxe :
public int add(int a, int b) { return a + b; }
public void main() throws IOException { }
async void fetchData(String url) { }
public static int MAX_SIZE() { return 100; }
```

**Règle** : Le type de retour vient AVANT le nom, les paramètres sont `Type nom`, jamais `nom: Type`.

```rust
fn parse_function_decl(&mut self, is_async: bool, visibility: Visibility) -> Result<FunctionDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Function)?; // Consomme "function" si présent, sinon le type vient en premier

    // En Axle, les fonctions top-level commencent par "function" keyword
    // Les méthodes de classe n'ont PAS de keyword "function" (shorthand)
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;

    self.expect(Token::LParen)?;
    let params = self.parse_param_list()?;
    self.expect(Token::RParen)?;

    // Syntaxe : function name(...) : ReturnType
    self.expect(Token::Colon)?;
    let return_type = self.parse_type()?;

    let throws = if self.match_token(&Token::Throws) {
        self.parse_identifier_list()?
            .into_iter()
            .collect()
    } else {
        vec![]
    };

    let is_synchronized = false; // Pas de synchronized sur function top-level

    let body = self.parse_block()?;
    let span = start.merge(self.current_span());

    Ok(FunctionDecl {
        name, visibility, params, return_type, body, throws,
        is_async, is_synchronized, is_static: false,
        generic_params, span,
    })
}

/// Parse une liste de paramètres : Type name, Type name, ...
/// Les paramètres nullable : Type? name
fn parse_param_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
    let mut params = Vec::new();

    if self.check(&Token::RParen) {
        return Ok(params); // Zéro paramètre
    }

    loop {
        let start = self.current_span();
        let param_type = self.parse_type()?; // Inclut le nullable (Type?)
        let name = self.expect_identifier()?;
        let span = start.merge(self.current_span());
        params.push(Parameter { name, param_type, span });

        if !self.match_token(&Token::Comma) { break; }
    }

    Ok(params)
}
```

### Variable

```
// Syntaxe Axle (déclaration C++/Java-style) :
int x = 42;
final double PI = 3.14;
const int MAX = 100;
shared long counter = 0;
atomic boolean running = true;
volatile int sensor = 0;
String? name = null;        // nullable
ArrayList<User> users = ArrayList<User>();
```

**Règle fondamentale** : Toujours `Type nom = valeur;`. Jamais `nom: Type`, jamais `var nom`. Le type est TOUJOURS explicite.

```rust
fn parse_variable_decl(&mut self) -> Result<VariableDecl, ParseError> {
    let start = self.current_span();

    // Modificateurs (dans n'importe quel ordre avant le type)
    let mut mutability = Mutability::Mutable;
    let mut is_shared  = false;
    let mut is_atomic  = false;
    let mut is_volatile = false;

    loop {
        match self.peek() {
            Token::Const    => { self.advance(); mutability = Mutability::Const; }
            Token::Final    => { self.advance(); mutability = Mutability::Final; }
            Token::Shared   => { self.advance(); is_shared = true; }
            Token::Atomic   => { self.advance(); is_atomic = true; }
            Token::Volatile => { self.advance(); is_volatile = true; }
            _               => break,
        }
    }

    // Type (obligatoire, jamais inféré)
    let var_type = self.parse_type()?;

    // Nom
    let name = self.expect_identifier()?;

    // Initialiseur (obligatoire si const ou final, optionnel sinon)
    let initializer = if self.match_token(&Token::Assign) {
        Some(self.parse_expression(0)?)
    } else {
        if mutability == Mutability::Const || mutability == Mutability::Final {
            return Err(self.error("'const' and 'final' variables must have an initializer"));
        }
        None
    };

    self.expect(Token::Semicolon)?;

    let span = start.merge(self.current_span());
    Ok(VariableDecl { name, var_type, initializer, mutability, is_shared, is_atomic, is_volatile, span })
}
```

### Struct

```
// Syntaxe Axle :
struct User {
    id: long,
    name: string,
    email: string?,
}
```

**Note** : Les champs de struct utilisent la syntaxe `nom: Type` (différent des variables locales `Type nom`). C'est intentionnel pour la lisibilité des structs littéraux.

```rust
fn parse_struct_decl(&mut self) -> Result<StructDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Struct)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;
    self.expect(Token::LBrace)?;

    let mut fields = Vec::new();
    let mut methods = Vec::new();

    while !self.check(&Token::RBrace) && !self.is_at_end() {
        let annotations = self.parse_annotations()?;
        let is_shared = self.match_token(&Token::Shared);

        // Lookahead : méthode ou champ ?
        if self.check(&Token::Function) {
            methods.push(self.parse_function_decl(false, Visibility::Package)?);
        } else {
            // Champ : nom: Type,
            let field_start = self.current_span();
            let field_name = self.expect_identifier()?;
            self.expect(Token::Colon)?;
            let field_type = self.parse_type()?;
            let field_span = field_start.merge(self.current_span());
            fields.push(StructField { name: field_name, field_type, annotations, is_shared, span: field_span });
            if !self.match_token(&Token::Comma) { break; }
        }
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(StructDecl { name, fields, methods, implements: vec![], generic_params, span })
}
```

### Class

```
// Syntaxe Axle :
class Dog extends Animal implements Serializable {
    String breed;

    constructor(String name, String breed) {
        super(name);
        this.breed = breed;
    }

    void speak() { print("Woof!"); }

    ~destructor() { cleanup(); }
}
```

```rust
fn parse_class_decl(&mut self) -> Result<ClassDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Class)?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;

    let base_class = if self.match_token(&Token::Extends) {
        Some(self.expect_identifier()?)
    } else {
        None
    };

    let interfaces = if self.match_token(&Token::Implements) {
        self.parse_identifier_list()?
    } else {
        vec![]
    };

    self.expect(Token::LBrace)?;
    let mut members = Vec::new();

    while !self.check(&Token::RBrace) && !self.is_at_end() {
        let annotations = self.parse_annotations()?;
        members.push(self.parse_class_member(annotations)?);
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(ClassDecl { name, base_class, interfaces, members, generic_params, span })
}

fn parse_class_member(&mut self, annotations: Vec<Annotation>) -> Result<ClassMember, ParseError> {
    match self.peek() {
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
        Token::Tilde => {
            // ~destructor() { }
            self.advance();
            self.expect_identifier_value("destructor")?;
            self.expect(Token::LParen)?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(ClassMember::Destructor(body))
        }
        Token::Async => {
            // async void methodName(...) { }
            self.advance();
            let visibility = self.parse_visibility();
            let func = self.parse_method_shorthand(true, visibility)?;
            Ok(ClassMember::Method(func))
        }
        _ => {
            let visibility = self.parse_visibility();
            let is_static  = self.match_token(&Token::Static);
            let is_sync    = self.match_token(&Token::Synchronized);

            // Lookahead pour distinguer champ vs méthode :
            // Méthode : "ReturnType name(" ou "ReturnType name<"
            // Champ : "Type name;" ou "Type name ="
            //
            // Heuristique : si après le type on a un Identifier suivi de "(" ou "<", c'est une méthode
            if self.is_method_ahead() {
                let mut func = self.parse_method_shorthand(false, visibility)?;
                func.is_synchronized = is_sync;
                func.is_static = is_static;
                Ok(ClassMember::Method(func))
            } else {
                // Champ : Type name;
                let field_start = self.current_span();
                let field_type = self.parse_type()?;
                let field_name = self.expect_identifier()?;
                self.expect(Token::Semicolon)?;
                let field_span = field_start.merge(self.current_span());
                Ok(ClassMember::Field(StructField {
                    name: field_name, field_type, annotations,
                    is_shared: false, span: field_span,
                }))
            }
        }
    }
}

/// Détermine si la position courante commence une méthode (pas un champ).
/// Lookahead : Type Identifier ( → méthode
///             Type Identifier ; → champ
fn is_method_ahead(&self) -> bool {
    // On doit parser un type (peut être long : ArrayList<User>?, ptr<int>, ...)
    // Heuristique simplifiée : chercher le pattern "... Identifier (" ou "... Identifier <"
    let mut i = self.pos;
    // Avancer en skippant le type (grossièrement)
    let mut depth = 0i32;
    while i < self.tokens.len() {
        match &self.tokens[i].token {
            Token::Less     => depth += 1,
            Token::Greater  => depth -= 1,
            Token::Identifier(_) if depth == 0 => {
                // C'est probablement le nom de la méthode/champ
                if i + 1 < self.tokens.len() {
                    return matches!(self.tokens[i + 1].token, Token::LParen | Token::Less);
                }
                return false;
            }
            Token::LParen | Token::LBrace | Token::Semicolon
            | Token::Eof => return false,
            _ => {}
        }
        i += 1;
    }
    false
}

/// Méthode shorthand (sans keyword "function") :
/// ReturnType name(params) : ReturnType throws Ex { body }
///
/// Note : Dans une classe, les méthodes n'ont PAS de keyword "function".
/// La syntaxe est : `void speak() { ... }` ou `int compute(int x) { ... }`
fn parse_method_shorthand(&mut self, is_async: bool, visibility: Visibility) -> Result<FunctionDecl, ParseError> {
    let start = self.current_span();

    // Le type de retour vient EN PREMIER
    let return_type = self.parse_type()?;
    let name = self.expect_identifier()?;
    let generic_params = self.maybe_parse_generic_params()?;

    self.expect(Token::LParen)?;
    let params = self.parse_param_list()?;
    self.expect(Token::RParen)?;

    let throws = if self.match_token(&Token::Throws) {
        self.parse_identifier_list()?
    } else {
        vec![]
    };

    let body = self.parse_block()?;
    let span = start.merge(self.current_span());

    Ok(FunctionDecl {
        name, visibility, params, return_type, body, throws,
        is_async, is_synchronized: false, is_static: false,
        generic_params, span,
    })
}
```

### Interface

```
// Syntaxe Axle :
interface Closable {
    void close();
    boolean isOpen();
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
        let is_async = self.match_token(&Token::Async);
        let method_start = self.current_span();
        let return_type = self.parse_type()?;
        let method_name = self.expect_identifier()?;
        self.expect(Token::LParen)?;
        let params = self.parse_param_list()?;
        self.expect(Token::RParen)?;
        let throws = if self.match_token(&Token::Throws) { self.parse_identifier_list()? } else { vec![] };
        self.expect(Token::Semicolon)?;
        let method_span = method_start.merge(self.current_span());
        methods.push(InterfaceMethod {
            name: method_name, params, return_type, throws, is_async, span: method_span,
        });
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(InterfaceDecl { name, methods, generic_params, span })
}
```

### Import

```
// Syntaxe Axle (JavaScript-style) :
import { ArrayList, HashMap } from "std/collections";
import { Thread as T, Channel } from "std/thread";
```

```rust
fn parse_import(&mut self) -> Result<ImportDecl, ParseError> {
    let start = self.current_span();
    self.expect(Token::Import)?;
    self.expect(Token::LBrace)?;

    let mut items = Vec::new();
    loop {
        let item_start = self.current_span();
        let name = self.expect_identifier()?;
        let alias = if self.match_token(&Token::As) {
            Some(self.expect_identifier()?)
        } else {
            None
        };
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

### Helpers génériques

```rust
fn maybe_parse_generic_params(&mut self) -> Result<Vec<GenericParam>, ParseError> {
    if !self.match_token(&Token::Less) { return Ok(vec![]); }
    let mut params = Vec::new();
    loop {
        let start = self.current_span();
        let name = self.expect_identifier()?;
        let constraints = if self.match_token(&Token::Colon) {
            self.parse_identifier_list()?
        } else {
            vec![]
        };
        params.push(GenericParam { name, constraints, span: start.merge(self.current_span()) });
        if !self.match_token(&Token::Comma) { break; }
    }
    self.expect(Token::Greater)?;
    Ok(params)
}

fn parse_identifier_list(&mut self) -> Result<Vec<String>, ParseError> {
    let mut names = Vec::new();
    names.push(self.expect_identifier()?);
    while self.match_token(&Token::Comma) {
        names.push(self.expect_identifier()?);
    }
    Ok(names)
}

fn parse_annotations(&mut self) -> Result<Vec<Annotation>, ParseError> {
    let mut annotations = Vec::new();
    while self.match_token(&Token::At) {
        let start = self.current_span();
        let name = self.expect_identifier()?;
        let args = if self.match_token(&Token::LParen) {
            let mut args = Vec::new();
            if !self.check(&Token::RParen) {
                // Named arg : name=value ou positional : value
                loop {
                    if let Token::Identifier(_) = self.peek() {
                        if self.peek_ahead(1) == &Token::Assign {
                            let arg_name = self.expect_identifier()?;
                            self.advance(); // =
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
        } else {
            vec![]
        };
        let span = start.merge(self.current_span());
        annotations.push(Annotation { name, args, span });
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
        // Déclaration de variable : commence par un modificateur ou un type
        Token::Const | Token::Final | Token::Shared
        | Token::Atomic | Token::Volatile
        | Token::TypeInt | Token::TypeLong | Token::TypeShort
        | Token::TypeFloat | Token::TypeDouble | Token::TypeBoolean
        | Token::TypeChar | Token::TypeString | Token::Ptr
            => StatementKind::VariableDecl(self.parse_variable_decl()?),

        // Cas ambigu : Identifier peut être un type custom ou une expression
        // Lookahead : si après l'identifier il y a un autre identifier → c'est un type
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
        Token::Break        => {
            self.advance();
            self.expect(Token::Semicolon)?;
            StatementKind::Break
        }
        Token::Continue     => {
            self.advance();
            self.expect(Token::Semicolon)?;
            StatementKind::Continue
        }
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

/// Détermine si la position courante est le début d'une déclaration de variable.
/// Lookahead : Identifier suivi d'un Identifier ou de < → c'est un type
fn is_type_decl_ahead(&self) -> bool {
    // Si pos+1 est un Identifier → c'est "TypeName varName" = déclaration
    if let Some(next) = self.tokens.get(self.pos + 1) {
        matches!(&next.token, Token::Identifier(_))
    } else {
        false
    }
}
```

### If / else if / else

```rust
fn parse_if(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::If)?;
    self.expect(Token::LParen)?;
    let condition = self.parse_expression(0)?;
    self.expect(Token::RParen)?;
    let then_block = self.parse_block()?;

    let (else_block, else_if) = if self.match_token(&Token::Else) {
        if self.check(&Token::If) {
            let else_if_start = self.current_span();
            let else_if_kind = self.parse_if()?;
            let else_if_span = else_if_start.merge(self.current_span());
            (None, Some(Box::new(Statement { kind: else_if_kind, span: else_if_span })))
        } else {
            (Some(self.parse_block()?), None)
        }
    } else {
        (None, None)
    };

    Ok(StatementKind::If { condition, then_block, else_block, else_if })
}
```

### For — 3 variantes

```
// Variante 1 : for classique (style C)
for (int i = 0; i < 10; i++) { body }

// Variante 2 : for-each avec "of" (itération sur valeurs)
for (User user of users) { body }

// Variante 3 : for-in avec "in" (itération sur indices ou ranges)
for (int i in 0..10) { body }
```

**Distinction `of` vs `in`** :
- `of` → `ForEach` — itère sur les **valeurs** d'une collection (comme `for...of` JavaScript)
- `in` → `ForIn` — itère sur les **indices** d'un range (comme `for (int i in 0..10)`)

```rust
fn parse_for(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::For)?;
    self.expect(Token::LParen)?;

    // Lookahead pour détecter le type de for :
    // Chercher "of" ou "in" après le type et le nom de variable
    // Stratégie : sauvegarder pos, tenter de parser un type + identifier, voir le token suivant

    if let Some(kind) = self.try_parse_for_each_or_in()? {
        return Ok(kind);
    }

    // For classique : for (init; cond; update) { body }
    let init = if self.check(&Token::Semicolon) {
        self.advance(); // consomme le ;
        None
    } else {
        let stmt = self.parse_statement()?;
        // parse_statement consomme le ; de la déclaration variable
        Some(Box::new(stmt))
    };

    let condition = if self.check(&Token::Semicolon) {
        None
    } else {
        Some(self.parse_expression(0)?)
    };
    self.expect(Token::Semicolon)?;

    let update = if self.check(&Token::RParen) {
        None
    } else {
        Some(self.parse_expression(0)?)
    };
    self.expect(Token::RParen)?;

    let body = self.parse_block()?;
    Ok(StatementKind::ForLoop { init, condition, update, body })
}

/// Tente de détecter et parser un for-each ou for-in.
/// Retourne None si c'est un for classique.
fn try_parse_for_each_or_in(&mut self) -> Result<Option<StatementKind>, ParseError> {
    // Sauvegarder la position
    let saved_pos = self.pos;

    // Tenter de parser : Type varName (of|in) ...
    // Si le parsing échoue ou ne finit pas sur "of"/"in", restaurer et retourner None

    // Parser le type (peut être long : ArrayList<User>?, etc.)
    let var_type = match self.parse_type() {
        Ok(t) => t,
        Err(_) => {
            self.pos = saved_pos;
            return Ok(None);
        }
    };

    // Parser le nom de variable
    let var_name = match self.expect_identifier() {
        Ok(n) => n,
        Err(_) => {
            self.pos = saved_pos;
            return Ok(None);
        }
    };

    // Détecter "of" ou "in"
    match self.peek() {
        Token::Of => {
            self.advance(); // consomme "of"
            let iterable = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(Some(StatementKind::ForEach { var_type, variable: var_name, iterable, body }))
        }
        Token::In => {
            self.advance(); // consomme "in"
            let range = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            let body = self.parse_block()?;
            Ok(Some(StatementKind::ForIn { var_type, variable: var_name, range, body }))
        }
        _ => {
            // Ce n'est pas un for-each/in → restaurer
            self.pos = saved_pos;
            Ok(None)
        }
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
    let body = self.parse_block()?;
    Ok(StatementKind::While { condition, body })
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

### Try / catch / finally + try-resources

```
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

    // try ( → try-with-resources
    if self.check(&Token::LParen) {
        return self.parse_try_resources();
    }

    // try { } catch [...] [finally { }]
    let try_block = self.parse_block()?;
    let catches = self.parse_catch_clauses()?;
    let finally = if self.match_token(&Token::Finally) {
        Some(self.parse_block()?)
    } else {
        None
    };

    Ok(StatementKind::TryCatch { try_block, catches, finally })
}

fn parse_catch_clauses(&mut self) -> Result<Vec<CatchClause>, ParseError> {
    let mut catches = Vec::new();
    while self.match_token(&Token::Catch) {
        let start = self.current_span();
        self.expect(Token::LParen)?;
        let exception_type = self.parse_type()?;
        let variable_name = self.expect_identifier()?;
        self.expect(Token::RParen)?;
        let body = self.parse_block()?;
        let span = start.merge(self.current_span());
        catches.push(CatchClause { exception_type, variable_name, body, span });
    }
    Ok(catches)
}

fn parse_try_resources(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::LParen)?;
    let mut resources = Vec::new();
    loop {
        let start = self.current_span();
        let resource_type = self.parse_type()?;
        let name = self.expect_identifier()?;
        self.expect(Token::Assign)?;
        let initializer = self.parse_expression(0)?;
        let span = start.merge(self.current_span());
        resources.push(ResourceDecl { name, resource_type, initializer, span });
        if !self.match_token(&Token::Semicolon) { break; }
    }
    self.expect(Token::RParen)?;
    let body = self.parse_block()?;
    let catches = self.parse_catch_clauses()?;
    let finally = if self.match_token(&Token::Finally) { Some(self.parse_block()?) } else { None };
    Ok(StatementKind::TryResources { resources, body, catches, finally })
}
```

### Throw / defer / unset / free / synchronized

```rust
fn parse_throw(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Throw)?;
    let expr = self.parse_expression(0)?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Throw(expr))
}

fn parse_defer(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Defer)?;
    let stmt = self.parse_statement()?; // Le statement déféré (sans ;)
    Ok(StatementKind::Defer(Box::new(stmt)))
}

fn parse_unset(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Unset)?;
    let name = self.expect_identifier()?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Unset(name))
}

fn parse_free(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Free)?;
    self.expect(Token::LParen)?;
    let expr = self.parse_expression(0)?;
    self.expect(Token::RParen)?;
    self.expect(Token::Semicolon)?;
    Ok(StatementKind::Free(expr))
}

fn parse_synchronized(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Synchronized)?;
    let lock = if self.match_token(&Token::LParen) {
        let expr = self.parse_expression(0)?;
        self.expect(Token::RParen)?;
        Some(expr)
    } else {
        None // Pas de parenthèses → lock implicite sur this
    };
    let body = self.parse_block()?;
    Ok(StatementKind::Synchronized { lock, body })
}

fn parse_return(&mut self) -> Result<StatementKind, ParseError> {
    self.expect(Token::Return)?;
    let value = if self.check(&Token::Semicolon) {
        None
    } else {
        Some(self.parse_expression(0)?)
    };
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
            Err(e) => {
                self.errors.push(e);
                self.synchronize();
            }
        }
    }

    self.expect(Token::RBrace)?;
    let span = start.merge(self.current_span());
    Ok(Block { statements, span })
}
```

---

## 6. Parsing des Expressions (Pratt)

### Point d'entrée

```rust
/// Parse une expression avec une binding power minimale.
/// Appeler avec min_bp=0 pour une expression complète.
fn parse_expression(&mut self, min_bp: u8) -> Result<Expression, ParseError> {
    let start = self.current_span();
    let mut lhs = self.parse_prefix()?;

    loop {
        // Vérifier si le token courant est un opérateur infixe avec bp > min_bp
        let op = self.peek().clone();

        // Opérateurs postfixes de la plus haute priorité
        if let Some(bp) = postfix_binding_power(&op) {
            if bp <= min_bp { break; }
            lhs = self.parse_postfix(lhs, start)?;
            continue;
        }

        // Opérateurs infixes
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

### Parsing des préfixes

```rust
fn parse_prefix(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();

    match self.peek().clone() {
        // ─── Littéraux ───
        Token::IntLiteral(v) => {
            let v = v;
            self.advance();
            Ok(self.make_expr(ExpressionKind::IntLiteral(v), start))
        }
        Token::FloatLiteral(v) => {
            let v = v;
            self.advance();
            Ok(self.make_expr(ExpressionKind::FloatLiteral(v), start))
        }
        Token::StringLiteral(s) => {
            let s = s.clone();
            self.advance();
            self.parse_string_or_interpolation(s, start)
        }
        Token::CharLiteral(c) => {
            let c = c;
            self.advance();
            Ok(self.make_expr(ExpressionKind::CharLiteral(c), start))
        }
        Token::True  => { self.advance(); Ok(self.make_expr(ExpressionKind::BoolLiteral(true),  start)) }
        Token::False => { self.advance(); Ok(self.make_expr(ExpressionKind::BoolLiteral(false), start)) }
        Token::Null  => { self.advance(); Ok(self.make_expr(ExpressionKind::NullLiteral, start)) }
        Token::This  => { self.advance(); Ok(self.make_expr(ExpressionKind::This, start)) }

        // ─── Identifiant ───
        Token::Identifier(name) => {
            let name = name.clone();
            self.advance();
            Ok(self.make_expr(ExpressionKind::Identifier(name), start))
        }

        // ─── Opérateurs unaires préfixes ───
        Token::Minus | Token::Not | Token::Tilde => {
            let op_token = self.advance().token;
            let op = match op_token {
                Token::Minus => UnaryOp::Negate,
                Token::Not   => UnaryOp::LogicalNot,
                Token::Tilde => UnaryOp::BitNot,
                _            => unreachable!(),
            };
            let operand = self.parse_expression(27)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Unary { op, operand: Box::new(operand) }, span))
        }

        // ─── Déréférence et adresse de ───
        Token::Star => {
            self.advance();
            let operand = self.parse_expression(27)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Dereference(Box::new(operand)), span))
        }
        Token::Ampersand => {
            self.advance();
            let operand = self.parse_expression(27)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::AddressOf(Box::new(operand)), span))
        }

        // ─── Pré-incrémentation ───
        Token::PlusPlus => {
            self.advance();
            let operand = self.parse_expression(27)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::PreIncrement(Box::new(operand)), span))
        }
        Token::MinusMinus => {
            self.advance();
            let operand = self.parse_expression(27)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::PreDecrement(Box::new(operand)), span))
        }

        // ─── Groupement ───
        Token::LParen => {
            self.advance();
            let expr = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            Ok(expr)
        }

        // ─── new ───
        Token::New => {
            self.advance();
            let class_name = self.expect_identifier()?;
            let generic_args = self.maybe_parse_type_args()?;
            self.expect(Token::LParen)?;
            let args = self.parse_arg_list()?;
            self.expect(Token::RParen)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::New { class_name, args, generic_args }, span))
        }

        // ─── malloc ───
        Token::Malloc => {
            self.advance();
            self.expect(Token::Less)?;
            let target_type = self.parse_type()?;
            self.expect(Token::Greater)?;
            self.expect(Token::LParen)?;
            let count = self.parse_expression(0)?;
            self.expect(Token::RParen)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Malloc { target_type, count: Box::new(count) }, span))
        }

        // ─── spawn ───
        Token::Spawn => {
            self.advance();
            // spawn peut prendre une expression complète (appel de fonction)
            // spawn fetchUser(123)  → Spawn(FunctionCall { ... })
            let expr = self.parse_expression(0)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Spawn(Box::new(expr)), span))
        }

        // ─── await ───
        Token::Await => {
            self.advance();
            let expr = self.parse_expression(0)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Await(Box::new(expr)), span))
        }

        // ─── Lambda : (params) => expr ───
        // Détection : on checke si c'est une lambda avec lookahead
        // Cas 1 : () => expr (zéro paramètre)
        // Cas 2 : (type name, ...) => expr
        // Cas 3 : name => expr (un paramètre sans type, inféré)
        Token::LParen if self.is_lambda_ahead() => {
            self.parse_lambda()
        }
        Token::Identifier(_) if self.peek_ahead(1) == &Token::FatArrow => {
            // Single param lambda sans parens : x => x + 1
            let param_name = self.expect_identifier()?;
            self.advance(); // =>
            let body_expr = self.parse_expression(0)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Lambda {
                params: vec![LambdaParam { name: param_name, param_type: None, span }],
                body: LambdaBody::Expression(Box::new(body_expr)),
                is_async: false,
            }, span))
        }

        // ─── Tableau ───
        Token::LBracket => {
            self.advance();
            let mut elems = Vec::new();
            while !self.check(&Token::RBracket) && !self.is_at_end() {
                elems.push(self.parse_expression(0)?);
                if !self.match_token(&Token::Comma) { break; }
            }
            self.expect(Token::RBracket)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::ArrayInit(elems), span))
        }

        _ => Err(self.error("Expected expression")),
    }
}
```

### Parsing des infixes

```rust
fn parse_infix(
    &mut self,
    lhs: Expression,
    op_token: Token,
    right_bp: u8,
    start: Span,
) -> Result<Expression, ParseError> {
    match op_token {
        // ─── Ternaire ───
        Token::Question => {
            let then_expr = self.parse_expression(0)?;
            self.expect(Token::Colon)?;
            let else_expr = self.parse_expression(right_bp)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Ternary {
                condition: Box::new(lhs),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }, span))
        }

        // ─── Assignation ───
        Token::Assign => {
            let rhs = self.parse_expression(right_bp)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Assignment {
                target: Box::new(lhs),
                value: Box::new(rhs),
            }, span))
        }
        Token::PlusAssign  => self.make_compound(lhs, BinaryOp::Add,    right_bp, start),
        Token::MinusAssign => self.make_compound(lhs, BinaryOp::Sub,    right_bp, start),
        Token::StarAssign  => self.make_compound(lhs, BinaryOp::Mul,    right_bp, start),
        Token::SlashAssign => self.make_compound(lhs, BinaryOp::Div,    right_bp, start),
        Token::PercentAssign => self.make_compound(lhs, BinaryOp::Mod,  right_bp, start),

        // ─── Cast ───
        Token::As => {
            let target_type = self.parse_type()?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Cast {
                expr: Box::new(lhs),
                target_type,
            }, span))
        }

        // ─── is (type check) ───
        Token::Is => {
            let check_type = self.parse_type()?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::TypeCheck {
                expr: Box::new(lhs),
                check_type,
            }, span))
        }

        // ─── Range ───
        Token::DotDot => {
            let end = self.parse_expression(right_bp)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Range {
                start: Box::new(lhs),
                end: Box::new(end),
            }, span))
        }

        // ─── Opérateurs binaires standard ───
        _ => {
            let op = token_to_binary_op(&op_token)
                .ok_or_else(|| self.error(&format!("Unknown infix operator: {:?}", op_token)))?;
            let rhs = self.parse_expression(right_bp)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::Binary {
                left: Box::new(lhs), op, right: Box::new(rhs),
            }, span))
        }
    }
}

fn token_to_binary_op(token: &Token) -> Option<BinaryOp> {
    match token {
        Token::Plus      => Some(BinaryOp::Add),
        Token::Minus     => Some(BinaryOp::Sub),
        Token::Star      => Some(BinaryOp::Mul),
        Token::Slash     => Some(BinaryOp::Div),
        Token::Percent   => Some(BinaryOp::Mod),
        Token::EqEq      => Some(BinaryOp::Eq),
        Token::NotEq     => Some(BinaryOp::NotEq),
        Token::Less      => Some(BinaryOp::Less),
        Token::LessEq    => Some(BinaryOp::LessEq),
        Token::Greater   => Some(BinaryOp::Greater),
        Token::GreaterEq => Some(BinaryOp::GreaterEq),
        Token::And       => Some(BinaryOp::And),
        Token::Or        => Some(BinaryOp::Or),
        Token::Ampersand => Some(BinaryOp::BitAnd),
        Token::Pipe      => Some(BinaryOp::BitOr),
        Token::Caret     => Some(BinaryOp::BitXor),
        Token::ShiftLeft => Some(BinaryOp::ShiftLeft),
        Token::ShiftRight => Some(BinaryOp::ShiftRight),
        _ => None,
    }
}
```

### Parsing des postfixes

```rust
fn parse_postfix(&mut self, lhs: Expression, start: Span) -> Result<Expression, ParseError> {
    match self.peek().clone() {
        // ─── x++ / x-- ───
        Token::PlusPlus => {
            self.advance();
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::PostIncrement(Box::new(lhs)), span))
        }
        Token::MinusMinus => {
            self.advance();
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::PostDecrement(Box::new(lhs)), span))
        }

        // ─── x.field ou x.method(args) ───
        Token::Dot => {
            self.advance();
            let name = self.expect_identifier()?;

            if self.check(&Token::LParen) || self.check(&Token::Less) {
                // Appel de méthode : x.method(args) ou x.method<T>(args)
                let generic_args = self.maybe_parse_type_args()?;
                self.expect(Token::LParen)?;
                let args = self.parse_arg_list()?;
                self.expect(Token::RParen)?;

                // Cas spécial : future.get() et future.get(timeout)
                if name == "get" {
                    // Heuristique : si lhs est de type Future<T> → FutureGet
                    // Le type checking confirme dans sema. Au parsing, on génère MethodCall
                    // et sema le convertit en FutureGet.
                }

                let span = start.merge(self.current_span());
                Ok(self.make_expr_span(ExpressionKind::MethodCall {
                    object: Box::new(lhs), method: name, args, generic_args,
                }, span))
            } else {
                // Accès de champ : x.field
                let span = start.merge(self.current_span());
                Ok(self.make_expr_span(ExpressionKind::FieldAccess {
                    object: Box::new(lhs), field: name,
                }, span))
            }
        }

        // ─── x?.field (safe navigation) ───
        Token::SafeNav => {
            self.advance();
            let name = self.expect_identifier()?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::SafeFieldAccess {
                object: Box::new(lhs), field: name,
            }, span))
        }

        // ─── x[index] ───
        Token::LBracket => {
            self.advance();
            let index = self.parse_expression(0)?;
            self.expect(Token::RBracket)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::IndexAccess {
                object: Box::new(lhs), index: Box::new(index),
            }, span))
        }

        // ─── x(args) — appel de fonction ───
        Token::LParen => {
            self.advance();
            let args = self.parse_arg_list()?;
            self.expect(Token::RParen)?;
            let span = start.merge(self.current_span());
            Ok(self.make_expr_span(ExpressionKind::FunctionCall {
                callee: Box::new(lhs), args, generic_args: vec![],
            }, span))
        }

        _ => unreachable!("parse_postfix called with non-postfix token"),
    }
}
```

### Helpers d'expressions

```rust
fn parse_arg_list(&mut self) -> Result<Vec<Expression>, ParseError> {
    let mut args = Vec::new();
    if self.check(&Token::RParen) { return Ok(args); }
    loop {
        args.push(self.parse_expression(0)?);
        if !self.match_token(&Token::Comma) { break; }
    }
    Ok(args)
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

fn make_expr(&self, kind: ExpressionKind, span: Span) -> Expression {
    Expression { kind, span, resolved_type: None }
}

fn make_expr_span(&self, kind: ExpressionKind, span: Span) -> Expression {
    Expression { kind, span, resolved_type: None }
}

fn make_compound(&mut self, lhs: Expression, op: BinaryOp, right_bp: u8, start: Span)
    -> Result<Expression, ParseError>
{
    let rhs = self.parse_expression(right_bp)?;
    let span = start.merge(self.current_span());
    Ok(self.make_expr_span(ExpressionKind::CompoundAssignment {
        target: Box::new(lhs), op, value: Box::new(rhs),
    }, span))
}

fn is_lambda_ahead(&self) -> bool {
    // Lookahead pour distinguer (expr) d'un groupe vs (params) => lambda
    // Heuristique : chercher "=>" après le ")"
    let mut i = self.pos + 1; // +1 pour passer le "("
    let mut depth = 1i32;
    while i < self.tokens.len() && depth > 0 {
        match &self.tokens[i].token {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    // i pointe maintenant sur le token après ")"
    i < self.tokens.len() && self.tokens[i].token == Token::FatArrow
}

fn parse_lambda(&mut self) -> Result<Expression, ParseError> {
    let start = self.current_span();
    self.expect(Token::LParen)?;
    let mut params = Vec::new();
    if !self.check(&Token::RParen) {
        loop {
            let param_start = self.current_span();
            // Essayer de parser Type name, ou juste name (inférence depuis contexte)
            let (param_type, param_name) = if self.peek_ahead(1) == &Token::Comma
                || self.peek_ahead(1) == &Token::RParen
                || self.peek_ahead(1) == &Token::FatArrow
            {
                // Juste le nom, pas de type
                (None, self.expect_identifier()?)
            } else {
                // Type puis nom
                let ty = self.parse_type()?;
                let name = self.expect_identifier()?;
                (Some(ty), name)
            };
            let param_span = param_start.merge(self.current_span());
            params.push(LambdaParam { name: param_name, param_type, span: param_span });
            if !self.match_token(&Token::Comma) { break; }
        }
    }
    self.expect(Token::RParen)?;
    self.expect(Token::FatArrow)?;

    let body = if self.check(&Token::LBrace) {
        LambdaBody::Block(self.parse_block()?)
    } else {
        LambdaBody::Expression(Box::new(self.parse_expression(0)?))
    };

    let span = start.merge(self.current_span());
    Ok(self.make_expr_span(ExpressionKind::Lambda { params, body, is_async: false }, span))
}
```

---

## 7. Parsing des Types

```rust
/// Parse un type Axle complet, incluant le nullable optionnel (Type?).
fn parse_type(&mut self) -> Result<AxleType, ParseError> {
    let base = self.parse_base_type()?;

    // Nullable : Type?
    if self.match_token(&Token::Question) {
        // Vérifier que le type de base peut être nullable (pas un primitif)
        if base.is_primitive() {
            return Err(self.error("Primitive types cannot be nullable. Use a wrapper class if needed."));
        }
        return Ok(AxleType::Nullable(Box::new(base)));
    }

    Ok(base)
}

/// Parse le type de base (sans nullable).
fn parse_base_type(&mut self) -> Result<AxleType, ParseError> {
    match self.peek().clone() {
        // ─── Types primitifs Java-style ───
        Token::TypeInt     => { self.advance(); Ok(AxleType::Int) }
        Token::TypeLong    => { self.advance(); Ok(AxleType::Long) }
        Token::TypeShort   => { self.advance(); Ok(AxleType::Short) }
        Token::TypeFloat   => { self.advance(); Ok(AxleType::Float) }
        Token::TypeDouble  => { self.advance(); Ok(AxleType::Double) }
        Token::TypeBoolean => { self.advance(); Ok(AxleType::Boolean) }
        Token::TypeChar    => { self.advance(); Ok(AxleType::Char) }
        Token::TypeString  => { self.advance(); Ok(AxleType::StringType) }
        Token::Void        => { self.advance(); Ok(AxleType::Void) }

        // ─── ptr<T> ───
        Token::Ptr => {
            self.advance();
            self.expect(Token::Less)?;
            let inner = self.parse_type()?;
            self.expect(Token::Greater)?;
            Ok(AxleType::Pointer(Box::new(inner)))
        }

        // ─── Future<T> — retourné par spawn ───
        Token::Identifier(name) if name == "Future" => {
            self.advance();
            if self.match_token(&Token::Less) {
                let inner = self.parse_type()?;
                self.expect(Token::Greater)?;
                Ok(AxleType::Future(Box::new(inner)))
            } else {
                // "Future" sans générique = erreur ou type nommé
                Ok(AxleType::Named { name: "Future".into(), generic_args: vec![] })
            }
        }

        // ─── Type nommé : ClassName ou ClassName<T1, T2> ───
        Token::Identifier(name) => {
            let name = name.clone();
            self.advance();
            let generic_args = self.maybe_parse_type_args()?;
            Ok(AxleType::Named { name, generic_args })
        }

        // ─── Tuple : (T1, T2, ...) ───
        Token::LParen => {
            self.advance();
            let mut types = Vec::new();
            if !self.check(&Token::RParen) {
                loop {
                    types.push(self.parse_type()?);
                    if !self.match_token(&Token::Comma) { break; }
                }
            }
            self.expect(Token::RParen)?;
            Ok(AxleType::Tuple(types))
        }

        _ => Err(self.error("Expected type (int, long, double, ClassName, ptr<T>, etc.)")),
    }
}
```

---

## 8. String Interpolation

Le lexer retourne la string entière comme `StringLiteral`. Si elle contient `${...}`, le parser la décompose.

```rust
fn parse_string_or_interpolation(&mut self, s: String, start: Span) -> Result<Expression, ParseError> {
    if !s.contains("${") {
        return Ok(self.make_expr(ExpressionKind::StringLiteral(s), start));
    }

    let mut parts = Vec::new();
    let mut remaining = s.as_str();

    while let Some(idx) = remaining.find("${") {
        // Partie littérale avant ${
        if idx > 0 {
            parts.push(StringPart::Literal(remaining[..idx].to_string()));
        }
        remaining = &remaining[idx + 2..]; // Sauter "${"

        // Trouver le "}" fermant (pas imbriqué)
        let end = remaining.find('}')
            .ok_or_else(|| self.error("Unterminated string interpolation: missing closing '}'"))?;

        let expr_str = &remaining[..end];
        remaining = &remaining[end + 1..];

        // Parser l'expression de l'interpolation avec un sous-parser
        let expr_tokens = axle_lexer::tokenize(expr_str)
            .map_err(|errs| ParseError {
                message: format!("Lexer error in string interpolation: {:?}", errs),
                span: start,
                expected: None,
                found: None,
            })?;

        let mut sub_parser = Parser::new(expr_tokens, expr_str.to_string());
        let expr = sub_parser.parse_expression(0)?;
        parts.push(StringPart::Expression(expr));
    }

    // Partie restante après le dernier ${}
    if !remaining.is_empty() {
        parts.push(StringPart::Literal(remaining.to_string()));
    }

    Ok(self.make_expr(ExpressionKind::StringInterpolation(parts), start))
}
```

---

## 9. Error Recovery

### Stratégie : synchronize

Quand une erreur est détectée, le parser avance jusqu'à un point de synchronisation connu pour réduire les erreurs en cascade.

```rust
fn synchronize(&mut self) {
    loop {
        if self.is_at_end() { return; }

        // Arrêter APRÈS un ";"
        if self.match_token(&Token::Semicolon) { return; }

        // Arrêter AVANT un nouveau statement / déclaration reconnaissable
        match self.peek() {
            Token::Function | Token::Class | Token::Struct
            | Token::Interface | Token::Enum | Token::Import
            | Token::If | Token::For | Token::While | Token::Do
            | Token::Return | Token::Try | Token::Throw
            | Token::TypeInt | Token::TypeLong | Token::TypeShort
            | Token::TypeFloat | Token::TypeDouble | Token::TypeBoolean
            | Token::TypeChar | Token::TypeString
            | Token::Const | Token::Final | Token::Shared
                => return,
            _ => { self.advance(); }
        }
    }
}

fn synchronize_to_rbrace(&mut self) {
    let mut depth = 1i32;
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
    pub hint: Option<String>,
}

impl ParseError {
    pub fn with_file(self, file: &str) -> Self {
        ParseError { message: format!("[{}] {}", file, self.message), ..self }
    }
}
```

---

## 10. Tests Requis

### Déclarations

```rust
#[test] fn test_parse_function_no_params() {
    parse_ok("function foo() : void {}");
}
#[test] fn test_parse_function_with_params() {
    parse_ok("function add(int a, int b) : int { return a + b; }");
}
#[test] fn test_parse_function_throws() {
    parse_ok("function f() : void throws IOException {}");
}
#[test] fn test_parse_async_function() {
    parse_ok("async function fetchData(string url) : string {}");
}
#[test] fn test_parse_struct() {
    parse_ok("struct User { id: long, name: string, }");
}
#[test] fn test_parse_struct_nullable_field() {
    parse_ok("struct User { name: string?, }");
}
#[test] fn test_parse_class_full() {
    parse_ok(r#"
        class Dog extends Animal implements Serializable {
            string breed;
            constructor(string name, string breed) { this.breed = breed; }
            void speak() { print("Woof!"); }
            ~destructor() { cleanup(); }
        }
    "#);
}
#[test] fn test_parse_interface() {
    parse_ok("interface Closable { void close(); boolean isOpen(); }");
}
#[test] fn test_parse_import() {
    parse_ok(r#"import { ArrayList } from "std/collections";"#);
}
#[test] fn test_parse_import_alias() {
    parse_ok(r#"import { Thread as T } from "std/thread";"#);
}
#[test] fn test_parse_variable_int() {
    parse_ok("int x = 42;");
}
#[test] fn test_parse_variable_final() {
    parse_ok("final double PI = 3.14;");
}
#[test] fn test_parse_variable_const() {
    parse_ok("const int MAX = 100;");
}
#[test] fn test_parse_variable_shared() {
    parse_ok("shared long counter = 0;");
}
#[test] fn test_parse_variable_nullable() {
    parse_ok("string? name = null;");
}
```

### Statements

```rust
#[test] fn test_if_else()     { parse_ok("function f() : void { if (x > 0) { } else { } }"); }
#[test] fn test_if_else_if()  { parse_ok("function f() : void { if (x > 0) { } else if (x < 0) { } else { } }"); }
#[test] fn test_for_classic() { parse_ok("function f() : void { for (int i = 0; i < 10; i++) { } }"); }
#[test] fn test_for_each_of() { parse_ok("function f() : void { for (User item of users) { } }"); }
#[test] fn test_for_in_range(){ parse_ok("function f() : void { for (int i in 0..10) { } }"); }
#[test] fn test_while()       { parse_ok("function f() : void { while (running) { } }"); }
#[test] fn test_do_while()    { parse_ok("function f() : void { do { } while (running); }"); }
#[test] fn test_try_catch()   { parse_ok("function f() : void { try { } catch (IOException e) { } }"); }
#[test] fn test_try_finally() { parse_ok("function f() : void { try { } finally { } }"); }
#[test] fn test_try_resources(){ parse_ok(r#"function f() : void { try (FileHandle f = open("x")) { } }"#); }
#[test] fn test_defer()       { parse_ok("function f() : void { defer free(p); }"); }
#[test] fn test_unset()       { parse_ok("function f() : void { unset ptr; }"); }
#[test] fn test_free()        { parse_ok("function f() : void { free(p); }"); }
#[test] fn test_synchronized_with_lock() { parse_ok("function f() : void { synchronized (mutex) { } }"); }
#[test] fn test_throw()       { parse_ok(r#"function f() : void throws Ex { throw Ex { message: "fail" }; }"#); }
```

### Expressions

```rust
#[test] fn test_arithmetic_precedence() {
    // 1 + 2 * 3 → Add(1, Mul(2, 3))
    let ast = parse_expr("1 + 2 * 3");
    assert!(matches!(ast.kind, ExpressionKind::Binary { op: BinaryOp::Add, .. }));
}
#[test] fn test_comparison()       { parse_expr_ok("a > b"); }
#[test] fn test_ternary()          { parse_expr_ok("a > b ? 1 : 2"); }
#[test] fn test_spawn_expr()       { parse_expr_ok("spawn fetchUser(123)"); }
#[test] fn test_await_expr()       { parse_expr_ok("await http.get(url)"); }
#[test] fn test_malloc_expr()      { parse_expr_ok("malloc<int>(10)"); }
#[test] fn test_new_expr()         { parse_expr_ok("new ArrayList<User>()"); }
#[test] fn test_method_call()      { parse_expr_ok("list.add(42)"); }
#[test] fn test_field_access()     { parse_expr_ok("user.name"); }
#[test] fn test_safe_nav()         { parse_expr_ok("user?.name"); }
#[test] fn test_index_access()     { parse_expr_ok("arr[0]"); }
#[test] fn test_cast()             { parse_expr_ok("x as double"); }
#[test] fn test_type_check_is()    { parse_expr_ok("x is string"); }
#[test] fn test_lambda_simple()    { parse_expr_ok("x => x * 2"); }
#[test] fn test_lambda_typed()     { parse_expr_ok("(int x) => x * 2"); }
#[test] fn test_lambda_block()     { parse_expr_ok("(int x) => { return x * 2; }"); }
#[test] fn test_struct_init()      { parse_expr_ok(r#"User { id: 1, name: "Alice" }"#); }
#[test] fn test_string_interp()    { parse_expr_ok(r#""Hello ${name}!""#); }
#[test] fn test_address_of()       { parse_expr_ok("&x"); }
#[test] fn test_deref()            { parse_expr_ok("*p"); }
#[test] fn test_post_increment()   { parse_expr_ok("i++"); }
#[test] fn test_pre_increment()    { parse_expr_ok("++i"); }
#[test] fn test_range()            { parse_expr_ok("0..10"); }
#[test] fn test_nullable_type()    { parse_ok("function f(string? name) : void {}"); }

#[test] fn test_null_not_assignable_to_int() {
    // null ne peut pas être assigné à int (le type checker rejette, pas le parser)
    // Le parser l'accepte, le sema le rejette
    parse_ok("function f() : void { int x = null; }"); // Parser OK
}
```

### Types

```rust
#[test] fn test_primitive_types() {
    parse_ok("function f(int a, long b, short c, float d, double e, boolean f, char g) : void {}");
}
#[test] fn test_nullable_type_param() {
    parse_ok("function f(string? name) : void {}");
}
#[test] fn test_error_nullable_primitive() {
    parse_fail("function f(int? x) : void {}"); // int? → erreur : primitif non-nullable
}
#[test] fn test_future_type() {
    parse_ok("Future<int> f = spawn compute();");
}
#[test] fn test_generic_type() {
    parse_ok("ArrayList<User> list;");
}
#[test] fn test_ptr_type() {
    parse_ok("ptr<int> p = malloc<int>(10);");
}
```

### Programme complet

```rust
#[test]
fn test_full_program() {
    parse_ok(r#"
        import { ArrayList } from "std/collections";

        struct User {
            id: long,
            name: string,
        }

        function fetchUser(long id) : User {
            return User { id: id, name: "Alice" };
        }

        function main() : void {
            ArrayList<User> users = new ArrayList<User>();
            Future<User> future = spawn fetchUser(123);
            User user = future.get();
            users.add(user);
            print("Got: ${user.name}");
        }
    "#);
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

fn parse_expr(source: &str) -> Expression {
    let wrapped = format!("function f() : void {{ {}; }}", source);
    let tokens = axle_lexer::tokenize(&wrapped).expect("Lexer failed");
    let program = axle_parser::parse(tokens, wrapped).expect("Parse failed");
    // Extraire l'expression du premier statement
    // ... (navigation AST)
    todo!()
}
```

---

## 11. Critères de Validation

- [ ] `cargo test -p axle_parser` — tous les tests passent
- [ ] Toutes les déclarations parsées : function (avec/sans `async`), variable (`Type nom = val`), struct, class, interface, enum, import
- [ ] Modificateurs de variable : `final`, `const`, `shared`, `atomic`, `volatile`
- [ ] Paramètres nullable : `Type? nom` parsé comme `Nullable(Type)`
- [ ] **Erreur** : `int?` → parser rejette (primitif non-nullable)
- [ ] Tous les statements : if, for (3 variantes : classique, `of`, `in`), while, do-while, try/catch/finally, try-resources, defer, unset, free, synchronized, throw, break, continue, return
- [ ] `for...of` → `ForEach`, `for...in` → `ForIn`, distinction claire
- [ ] Toutes les expressions avec la bonne précédence (test de `1 + 2 * 3`)
- [ ] String interpolation `${...}` décomposée
- [ ] `spawn` → `Spawn(expr)`, `await` → `Await(expr)`, distinction claire
- [ ] `future.get()` → `MethodCall` (sema le reclassifie en `FutureGet`)
- [ ] Lambda : `x => expr`, `(type x) => expr`, `(x, y) => { block }`
- [ ] Error recovery : parse continue après une erreur, collecte toutes les erreurs
- [ ] Programme de 500+ lignes parsé en <50ms
- [ ] Zéro appel à `axle_lexer::tokenize()` en dehors de `lib.rs` et des tests

**Prochaine étape** → [04-SEMA.md](04-SEMA.md)
