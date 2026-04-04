# 01 — LEXER (axle_lexer)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le tokenizer complet du langage Axle.
> **Prérequis** : Phase 00 complétée (workspace Rust, LLVM vérifié)
> **Crate** : `crates/axle_lexer/`
> **Dépendance** : `logos = "0.14"`
> **Estimation** : 1-2 semaines

---

## SOMMAIRE

1. [Vue d'ensemble](#1-vue-densemble)
2. [Liste complète des tokens](#2-liste-complète-des-tokens)
3. [Règles de lexing](#3-règles-de-lexing)
4. [Structure des fichiers](#4-structure-des-fichiers)
5. [Implémentation détaillée](#5-implémentation-détaillée)
6. [Gestion des erreurs](#6-gestion-des-erreurs)
7. [Tests requis](#7-tests-requis)
8. [Critères de validation](#8-critères-de-validation)

---

## 1. Vue d'Ensemble

### Entrée / Sortie

```
Entrée : &str (code source Axle)
Sortie : Vec<SpannedToken>

SpannedToken = (Token, Span)
```

### Technologie : `logos`

On utilise `logos` pour générer le lexer. C'est un dériveur procédural qui génère un automate fini à partir d'annotations sur un enum.

```rust
use logos::Logos;

#[derive(Logos, Debug, Clone, PartialEq)]
pub enum Token {
    #[token("function")]
    Function,
    // ...
}
```

---

## 2. Liste Complète des Tokens

### 2.1 Mots-clés (Keywords)

```rust
// Déclarations
#[token("const")]       Const,      // Immutable constant
#[token("auto")]        Auto,       // Type inference
#[token("function")]    Function,
#[token("class")]       Class,
#[token("struct")]      Struct,
#[token("interface")]   Interface,
#[token("enum")]        Enum,
#[token("type")]        TypeAlias,

// Contrôle de flux
#[token("if")]          If,
#[token("else")]        Else,
#[token("for")]         For,
#[token("while")]       While,
#[token("do")]          Do,
#[token("switch")]      Switch,
#[token("case")]        Case,
#[token("default")]     Default,
#[token("match")]       Match,
#[token("break")]       Break,
#[token("continue")]    Continue,
#[token("return")]      Return,

// Types et valeurs
#[token("true")]        True,
#[token("false")]       False,
#[token("null")]        Null,
#[token("void")]        Void,

// OOP
#[token("new")]         New,
#[token("this")]        This,
#[token("super")]       Super,
#[token("extends")]     Extends,
#[token("implements")]  Implements,
#[token("constructor")] Constructor,

// Mémoire
#[token("malloc")]      Malloc,
#[token("free")]        Free,
#[token("defer")]       Defer,
#[token("unset")]       Unset,
#[token("ptr")]         Ptr,

// Concurrence
#[token("spawn")]       Spawn,
#[token("async")]       Async,         // Fonction ou bloc asynchrone
#[token("await")]       Await,         // Attendre une Future
#[token("shared")]      Shared,
#[token("atomic")]      Atomic,
#[token("volatile")]    Volatile,
#[token("synchronized")]Synchronized,

// Exceptions
#[token("try")]         Try,
#[token("catch")]       Catch,
#[token("throw")]       Throw,
#[token("throws")]      Throws,

// Modules
#[token("import")]      Import,
#[token("export")]      Export,
#[token("from")]        From,

// Divers
#[token("as")]          As,
#[token("is")]          Is,
#[token("of")]          Of,
#[token("in")]          In,
#[token("auto")]        Auto,       // Type inference (already in declarations)
```

### 2.2 Types primitifs (aussi mots-clés)

**Types Rust-style (exacts):**
```rust
#[token("i8")]          TypeI8,
#[token("i16")]         TypeI16,
#[token("i32")]         TypeI32,
#[token("i64")]         TypeI64,
#[token("u8")]          TypeU8,
#[token("u16")]         TypeU16,
#[token("u32")]         TypeU32,
#[token("u64")]         TypeU64,
#[token("f32")]         TypeF32,
#[token("f64")]         TypeF64,
#[token("bool")]        TypeBool,
#[token("char")]        TypeChar,
#[token("string")]      TypeString,
```

**Types Java-style (aliases pour compatibilité):**
```rust
#[token("int")]         TypeInt,    // alias pour i32
#[token("short")]       TypeShort,  // alias pour i16
#[token("long")]        TypeLong,   // alias pour i64
#[token("float")]       TypeFloat,  // alias pour f32
#[token("double")]      TypeDouble, // alias pour f64
```

### 2.3 Symboles et opérateurs

```rust
// Délimiteurs
#[token("(")]   LParen,
#[token(")")]   RParen,
#[token("{")]   LBrace,
#[token("}")]   RBrace,
#[token("[")]   LBracket,
#[token("]")]   RBracket,

// Ponctuation
#[token(";")]   Semicolon,
#[token(":")]   Colon,
#[token(",")]   Comma,
#[token(".")]   Dot,
#[token("..")]  DotDot,        // Range operator (ex: 1..10)
#[token("?.")]  SafeNav,       // Safe navigation
#[token("=>")]  FatArrow,      // Lambda / match arms
#[token("->")]  Arrow,         // Éventuel usage futur

// Opérateurs arithmétiques
#[token("+")]   Plus,
#[token("-")]   Minus,
#[token("*")]   Star,
#[token("/")]   Slash,
#[token("%")]   Percent,

// Opérateurs d'assignation
#[token("=")]   Assign,
#[token("+=")]  PlusAssign,
#[token("-=")]  MinusAssign,
#[token("*=")]  StarAssign,
#[token("/=")]  SlashAssign,
#[token("%=")]  PercentAssign,

// Opérateurs de comparaison
#[token("==")]  EqEq,
#[token("!=")]  NotEq,
#[token("<")]   Less,
#[token("<=")]  LessEq,
#[token(">")]   Greater,
#[token(">=")]  GreaterEq,

// Opérateurs logiques
#[token("&&")]  And,
#[token("||")]  Or,
#[token("!")]   Not,

// Opérateurs bit-à-bit
#[token("&")]   Ampersand,     // Aussi : adresse de (&x)
#[token("|")]   Pipe,          // Aussi : union de types (T | null)
#[token("^")]   Caret,
#[token("~")]   Tilde,         // Aussi : destructeur (~destructor)
#[token("<<")]  ShiftLeft,
#[token(">>")]  ShiftRight,

// Incrémentation
#[token("++")]  PlusPlus,
#[token("--")]  MinusMinus,

// Ternaire
#[token("?")]   Question,

// Annotation
#[token("@")]   At,
```

### 2.4 Littéraux

```rust
// Entiers
// Supporte : 42, 0xFF, 0b1010, 0o77, 1_000_000
#[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
#[regex(r"0[bB][01][01_]*", parse_int_bin)]
#[regex(r"0[oO][0-7][0-7_]*", parse_int_oct)]
#[regex(r"[0-9][0-9_]*", parse_int_dec)]
IntLiteral(i64),

// Flottants
// Supporte : 3.14, 1.0e10, 2.5E-3
#[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_float)]
FloatLiteral(f64),

// Strings
// Supporte : "hello", "hello ${name}", "escaped \"quote\""
#[regex(r#""([^"\\]|\\.)*""#, parse_string)]
StringLiteral(String),

// Chars
// Supporte : 'a', '\n', '\u{1F600}'
#[regex(r"'([^'\\]|\\.)'", parse_char)]
CharLiteral(char),
```

### 2.5 Identifiants

```rust
// Identifiants : commence par lettre ou _, suivi de lettres, chiffres, _
#[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string())]
Identifier(String),
```

**ATTENTION** : L'identifiant regex matche AUSSI les mots-clés. `logos` donne la priorité aux tokens `#[token(...)]` sur les `#[regex(...)]`. Donc `function` sera tokenisé comme `Token::Function`, pas comme `Token::Identifier("function")`.

### 2.6 Commentaires et whitespace

```rust
// Ignorés (skip)
#[regex(r"[ \t\r\n]+", logos::skip)]     // Whitespace
#[regex(r"//[^\n]*", logos::skip)]        // Commentaire ligne
#[regex(r"/\*([^*]|\*[^/])*\*/", logos::skip)]  // Commentaire bloc

// Doc comments → gardés comme token
#[regex(r"///[^\n]*", parse_doc_comment)]
DocComment(String),
```

### 2.7 Token spécial

```rust
// Fin de fichier
Eof,

// Erreur de lexing
Error,
```

---

## 3. Règles de Lexing

### 3.1 String interpolation

Les strings avec `${...}` doivent être découpées en segments :

```
"Hello ${name}, age ${age}!"
→ StringStart("Hello ")
→ Identifier("name")
→ StringMiddle(", age ")
→ Identifier("age")
→ StringEnd("!")
```

**Implémentation** : le lexer ne gère PAS l'interpolation directement. Il retourne la string complète comme `StringLiteral`. Le **parser** se charge de décomposer les `${...}` en expressions de concaténation.

### 3.2 Nombres avec underscores

```
1_000_000  → IntLiteral(1000000)
0xFF_FF    → IntLiteral(65535)
3.14_15    → FloatLiteral(3.1415)
```

Les underscores sont simplement retirés avant le parsing du nombre.

### 3.3 Opérateurs ambigus

| Caractère | Contexte 1 | Contexte 2 |
|-----------|-----------|-----------|
| `&` | Opérateur bit AND (`a & b`) | Adresse de (`&x`) |
| `*` | Multiplication (`a * b`) | Déréférence (`*p`) |
| `|` | Opérateur bit OR (`a \| b`) | Union de type (`T \| null`) |
| `~` | Bitwise NOT (`~a`) | Destructeur (`~destructor`) |
| `<` | Less than (`a < b`) | Début generic (`ptr<i32>`) |
| `>` | Greater than (`a > b`) | Fin generic (`ptr<i32>`) |

**Le lexer ne résout PAS ces ambiguïtés.** Il produit toujours le même token (`Ampersand`, `Star`, `Pipe`, `Tilde`, `Less`, `Greater`). C'est le **parser** qui détermine le sens en fonction du contexte.

### 3.4 Deux-caractères prioritaires

`logos` matche le token le plus long possible. Donc :

- `==` est matché avant `=`
- `!=` est matché avant `!`
- `&&` est matché avant `&`
- `||` est matché avant `|`
- `>=` est matché avant `>`
- `<=` est matché avant `<`
- `<<` est matché avant `<`
- `>>` est matché avant `>`
- `++` est matché avant `+`
- `--` est matché avant `-`
- `+=` est matché avant `+`
- `?.` est matché avant `?`
- `=>` est matché avant `=`

---

## 4. Structure des Fichiers

```
crates/axle_lexer/
├── Cargo.toml
├── src/
│   ├── lib.rs          # Re-exports publics
│   ├── token.rs        # Enum Token avec derives logos
│   ├── lexer.rs        # Fonction tokenize() + SpannedToken
│   └── literals.rs     # Fonctions de parsing des littéraux (int, float, string, char)
└── tests/
    ├── keywords.rs     # Tests pour chaque mot-clé
    ├── operators.rs    # Tests pour chaque opérateur
    ├── literals.rs     # Tests pour entiers, floats, strings, chars
    ├── comments.rs     # Tests commentaires
    └── integration.rs  # Tests sur des programmes complets
```

---

## 5. Implémentation Détaillée

### 5.1 token.rs

```rust
use logos::Logos;

#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+")]           // Skip whitespace
#[logos(skip r"//[^\n]*")]              // Skip line comments
#[logos(skip r"/\*([^*]|\*[^/])*\*/")]  // Skip block comments
pub enum Token {
    // === KEYWORDS ===
    #[token("const")]       Const,      // Immutable constant
    #[token("auto")]        Auto,       // Type inference
    #[token("function")]    Function,
    #[token("class")]       Class,
    #[token("struct")]      Struct,
    #[token("interface")]   Interface,
    #[token("enum")]        Enum,
    #[token("type")]        TypeAlias,
    #[token("if")]          If,
    #[token("else")]        Else,
    #[token("for")]         For,
    #[token("while")]       While,
    #[token("do")]          Do,
    #[token("switch")]      Switch,
    #[token("case")]        Case,
    #[token("default")]     Default,
    #[token("match")]       Match,
    #[token("break")]       Break,
    #[token("continue")]    Continue,
    #[token("return")]      Return,
    #[token("true")]        True,
    #[token("false")]       False,
    #[token("null")]        Null,
    #[token("void")]        Void,
    #[token("new")]         New,
    #[token("this")]        This,
    #[token("super")]       Super,
    #[token("extends")]     Extends,
    #[token("implements")]  Implements,
    #[token("constructor")] Constructor,
    #[token("malloc")]      Malloc,
    #[token("free")]        Free,
    #[token("defer")]       Defer,
    #[token("unset")]       Unset,
    #[token("ptr")]         Ptr,
    #[token("spawn")]       Spawn,
    #[token("shared")]      Shared,
    #[token("atomic")]      Atomic,
    #[token("volatile")]    Volatile,
    #[token("synchronized")]Synchronized,
    #[token("try")]         Try,
    #[token("catch")]       Catch,
    #[token("throw")]       Throw,
    #[token("throws")]      Throws,
    #[token("import")]      Import,
    #[token("export")]      Export,
    #[token("from")]        From,
    #[token("as")]          As,
    #[token("is")]          Is,
    #[token("of")]          Of,
    #[token("in")]          In,

    // === PRIMITIVE TYPES ===
    #[token("i8")]          TypeI8,
    #[token("i16")]         TypeI16,
    #[token("i32")]         TypeI32,
    #[token("i64")]         TypeI64,
    #[token("u8")]          TypeU8,
    #[token("u16")]         TypeU16,
    #[token("u32")]         TypeU32,
    #[token("u64")]         TypeU64,
    #[token("f32")]         TypeF32,
    #[token("f64")]         TypeF64,
    #[token("bool")]        TypeBool,
    #[token("char")]        TypeChar,
    #[token("string")]      TypeString,

    // === DELIMITERS ===
    #[token("(")]   LParen,
    #[token(")")]   RParen,
    #[token("{")]   LBrace,
    #[token("}")]   RBrace,
    #[token("[")]   LBracket,
    #[token("]")]   RBracket,

    // === PUNCTUATION ===
    #[token(";")]   Semicolon,
    #[token(":")]   Colon,
    #[token(",")]   Comma,
    #[token(".")]   Dot,
    #[token("?.")]  SafeNav,
    #[token("=>")]  FatArrow,
    #[token("->")]  Arrow,
    #[token("@")]   At,

    // === OPERATORS (multi-char first for priority) ===
    #[token("==")]  EqEq,
    #[token("!=")]  NotEq,
    #[token("<=")]  LessEq,
    #[token(">=")]  GreaterEq,
    #[token("&&")]  And,
    #[token("||")]  Or,
    #[token("<<")]  ShiftLeft,
    #[token(">>")]  ShiftRight,
    #[token("++")]  PlusPlus,
    #[token("--")]  MinusMinus,
    #[token("+=")]  PlusAssign,
    #[token("-=")]  MinusAssign,
    #[token("*=")]  StarAssign,
    #[token("/=")]  SlashAssign,
    #[token("%=")]  PercentAssign,

    #[token("+")]   Plus,
    #[token("-")]   Minus,
    #[token("*")]   Star,
    #[token("/")]   Slash,
    #[token("%")]   Percent,
    #[token("=")]   Assign,
    #[token("<")]   Less,
    #[token(">")]   Greater,
    #[token("!")]   Not,
    #[token("&")]   Ampersand,
    #[token("|")]   Pipe,
    #[token("^")]   Caret,
    #[token("~")]   Tilde,
    #[token("?")]   Question,

    // === LITERALS ===
    #[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
    #[regex(r"0[bB][01][01_]*", parse_int_bin)]
    #[regex(r"0[oO][0-7][0-7_]*", parse_int_oct)]
    #[regex(r"[0-9][0-9_]*", parse_int_dec)]
    IntLiteral(i64),

    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_float)]
    FloatLiteral(f64),

    #[regex(r#""([^"\\]|\\.)*""#, parse_string)]
    StringLiteral(String),

    #[regex(r"'([^'\\]|\\.)'", parse_char)]
    CharLiteral(char),

    // === DOC COMMENTS ===
    #[regex(r"///[^\n]*", parse_doc_comment)]
    DocComment(String),

    // === IDENTIFIERS ===
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string(), priority = 1)]
    Identifier(String),

    // === EOF ===
    Eof,
}
```

### 5.2 literals.rs — Fonctions de parsing

```rust
use logos::Lexer;
use crate::token::Token;

pub fn parse_int_dec(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    slice.parse::<i64>().unwrap_or(0)
}

pub fn parse_int_hex(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    let without_prefix = &slice[2..]; // Skip 0x
    i64::from_str_radix(without_prefix, 16).unwrap_or(0)
}

pub fn parse_int_bin(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    let without_prefix = &slice[2..]; // Skip 0b
    i64::from_str_radix(without_prefix, 2).unwrap_or(0)
}

pub fn parse_int_oct(lex: &mut Lexer<Token>) -> i64 {
    let slice = lex.slice().replace('_', "");
    let without_prefix = &slice[2..]; // Skip 0o
    i64::from_str_radix(without_prefix, 8).unwrap_or(0)
}

pub fn parse_float(lex: &mut Lexer<Token>) -> f64 {
    let slice = lex.slice().replace('_', "");
    slice.parse::<f64>().unwrap_or(0.0)
}

pub fn parse_string(lex: &mut Lexer<Token>) -> String {
    let slice = lex.slice();
    // Retirer les guillemets
    let inner = &slice[1..slice.len()-1];
    // Processus d'échappement
    unescape_string(inner)
}

pub fn parse_char(lex: &mut Lexer<Token>) -> char {
    let slice = lex.slice();
    let inner = &slice[1..slice.len()-1];
    unescape_char(inner)
}

pub fn parse_doc_comment(lex: &mut Lexer<Token>) -> String {
    let slice = lex.slice();
    slice[3..].trim().to_string() // Skip "///"
}

fn unescape_string(s: &str) -> String {
    let mut result = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some('r') => result.push('\r'),
                Some('\\') => result.push('\\'),
                Some('"') => result.push('"'),
                Some('0') => result.push('\0'),
                Some('u') => {
                    // \u{1F600} — unicode escape
                    // TODO: implémenter
                    result.push('?');
                }
                Some(other) => {
                    result.push('\\');
                    result.push(other);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(c);
        }
    }
    result
}

fn unescape_char(s: &str) -> char {
    let mut chars = s.chars();
    match chars.next() {
        Some('\\') => match chars.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('\\') => '\\',
            Some('\'') => '\'',
            Some('0') => '\0',
            _ => '?',
        },
        Some(c) => c,
        None => '?',
    }
}
```

### 5.3 lexer.rs — Fonction principale

```rust
use logos::Logos;
use crate::token::Token;

/// Position dans le source
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: usize,  // byte offset début
    pub end: usize,    // byte offset fin
}

/// Token avec sa position
#[derive(Debug, Clone, PartialEq)]
pub struct SpannedToken {
    pub token: Token,
    pub span: Span,
}

/// Tokenise un code source Axle complet.
/// Retourne Vec<SpannedToken> terminé par un Token::Eof.
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    let mut lexer = Token::lexer(source);
    let mut tokens = Vec::new();
    let mut errors = Vec::new();

    while let Some(result) = lexer.next() {
        let span = Span {
            start: lexer.span().start,
            end: lexer.span().end,
        };
        match result {
            Ok(token) => {
                tokens.push(SpannedToken { token, span });
            }
            Err(_) => {
                errors.push(LexError {
                    message: format!("Unexpected character: '{}'", &source[span.start..span.end]),
                    span,
                });
            }
        }
    }

    // Ajouter EOF
    let eof_pos = source.len();
    tokens.push(SpannedToken {
        token: Token::Eof,
        span: Span { start: eof_pos, end: eof_pos },
    });

    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(errors)
    }
}

#[derive(Debug, Clone)]
pub struct LexError {
    pub message: String,
    pub span: Span,
}

/// Utilitaire : convertir un byte offset en (line, column)
pub fn offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, c) in source.char_indices() {
        if i == offset {
            break;
        }
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
```

### 5.4 lib.rs

```rust
pub mod token;
pub mod lexer;
mod literals;

pub use token::Token;
pub use lexer::{tokenize, SpannedToken, Span, LexError};
```

---

## 6. Gestion des Erreurs

### Caractères invalides

Le lexer ne panic jamais. Les caractères invalides sont collectés dans `Vec<LexError>` et reportés ensemble.

### Strings non fermées

```
"hello world     → LexError: "Unterminated string literal"
```

`logos` gère ça automatiquement : si la regex ne matche pas, c'est une erreur.

### Nombres invalides

```
0xGGG            → LexError: "Invalid hex literal"
0b2              → LexError: "Invalid binary literal"
```

---

## 7. Tests Requis

### 7.1 Tests mots-clés

```rust
#[test]
fn test_all_keywords() {
    let tokens = tokenize("const auto function class struct interface").unwrap();
    assert_eq!(tokens[0].token, Token::Const);
    assert_eq!(tokens[1].token, Token::Auto);
    assert_eq!(tokens[2].token, Token::Function);
    assert_eq!(tokens[3].token, Token::Class);
    assert_eq!(tokens[4].token, Token::Struct);
    assert_eq!(tokens[5].token, Token::Interface);
}
```

### 7.2 Tests littéraux

```rust
#[test]
fn test_integer_literals() {
    // Décimal
    assert_lex("42", Token::IntLiteral(42));
    assert_lex("1_000_000", Token::IntLiteral(1000000));
    
    // Hex
    assert_lex("0xFF", Token::IntLiteral(255));
    assert_lex("0xFF_FF", Token::IntLiteral(65535));
    
    // Binaire
    assert_lex("0b1010", Token::IntLiteral(10));
    
    // Octal
    assert_lex("0o77", Token::IntLiteral(63));
}

#[test]
fn test_float_literals() {
    assert_lex("3.14", Token::FloatLiteral(3.14));
    assert_lex("1.0e10", Token::FloatLiteral(1.0e10));
    assert_lex("2.5E-3", Token::FloatLiteral(2.5e-3));
}

#[test]
fn test_string_literals() {
    assert_lex(r#""hello""#, Token::StringLiteral("hello".into()));
    assert_lex(r#""hello\nworld""#, Token::StringLiteral("hello\nworld".into()));
    assert_lex(r#""escaped \"quote\"""#, Token::StringLiteral("escaped \"quote\"".into()));
}

#[test]
fn test_char_literals() {
    assert_lex("'a'", Token::CharLiteral('a'));
    assert_lex("'\\n'", Token::CharLiteral('\n'));
}
```

### 7.3 Tests opérateurs

```rust
#[test]
fn test_multi_char_operators() {
    assert_lex("==", Token::EqEq);
    assert_lex("!=", Token::NotEq);
    assert_lex("&&", Token::And);
    assert_lex("||", Token::Or);
    assert_lex("<=", Token::LessEq);
    assert_lex(">=", Token::GreaterEq);
    assert_lex("<<", Token::ShiftLeft);
    assert_lex(">>", Token::ShiftRight);
    assert_lex("=>", Token::FatArrow);
    assert_lex("?.", Token::SafeNav);
}

#[test]
fn test_operator_priority() {
    // == ne doit pas être lex comme = = 
    let tokens = tokenize("a == b").unwrap();
    assert_eq!(tokens[1].token, Token::EqEq);
}
```

### 7.4 Tests commentaires

```rust
#[test]
fn test_line_comment() {
    let tokens = tokenize("int x // this is a comment\nint y").unwrap();
    // Le commentaire doit être ignoré
    assert_eq!(tokens.len(), 5); // int x int y EOF
}

#[test]
fn test_block_comment() {
    let tokens = tokenize("int /* skip */ x").unwrap();
    assert_eq!(tokens.len(), 3); // int x EOF
}

#[test]
fn test_doc_comment() {
    let tokens = tokenize("/// This is a doc comment\nfunction foo() : void {}").unwrap();
    assert_eq!(tokens[0].token, Token::DocComment("This is a doc comment".into()));
}
```

### 7.5 Tests programmes complets

```rust
#[test]
fn test_hello_world() {
    let source = r#"
        function main() : void {
            print("Hello, Axle!");
        }
    "#;
    let tokens = tokenize(source).unwrap();
    assert!(tokens.len() > 5);
    assert_eq!(tokens[0].token, Token::Function);
    assert_eq!(tokens[1].token, Token::Identifier("main".into()));
}

#[test]
fn test_function_with_types() {
    let source = "function add(a: i32, b: i32) : i32 { return a + b; }";
    let tokens = tokenize(source).unwrap();
    let token_types: Vec<_> = tokens.iter().map(|t| &t.token).collect();
    assert_eq!(token_types[0], &Token::Function);
    assert_eq!(token_types[1], &Token::Identifier("add".into()));
    assert_eq!(token_types[2], &Token::LParen);
    assert_eq!(token_types[3], &Token::Identifier("a".into()));
    assert_eq!(token_types[4], &Token::Colon);
    assert_eq!(token_types[5], &Token::TypeI32);
}

#[test]
fn test_spawn_expression() {
    let source = "auto result = spawn fetchUser(123);";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Spawn));
}
```

### 7.6 Helper de test

```rust
fn assert_lex(input: &str, expected: Token) {
    let tokens = tokenize(input).unwrap();
    assert_eq!(tokens[0].token, expected, "Input: {}", input);
}
```

---

## 8. Critères de Validation

### Cette phase est terminée quand :

- [ ] `cargo test -p axle_lexer` — tous les tests passent
- [ ] Tous les mots-clés de Axle sont reconnus (80+ tokens)
- [ ] Les littéraux (int, float, string, char) sont correctement parsés
- [ ] Les opérateurs multi-caractères ont la bonne priorité
- [ ] Les commentaires (ligne, bloc, doc) sont correctement traités
- [ ] La position (Span) de chaque token est correcte
- [ ] Les caractères invalides produisent des erreurs claires
- [ ] Tokenisation d'un programme de 1000+ lignes en <10ms

### Prochaine étape → `02-AST.md`
