# 01 — LEXER (axle_lexer)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter le tokenizer complet du langage Axle.
> **Prérequis** : Phase 00 complétée (workspace Rust, LLVM vérifié)
> **Crate** : `crates/axle_lexer/`
> **Layer** : L2 — Analysis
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
Entrée : &str (code source Axle, extension .axle)
Sortie : Result<Vec<SpannedToken>, Vec<LexError>>
         → Vec terminé par SpannedToken { token: Token::Eof, ... }
```

### Technologie : `logos`

`logos` génère un automate fini (DFA) via des macros procédurales sur un enum. Performances typiques : 1 GB/s de source code.

```rust
use logos::Logos;

#[derive(Logos, Debug, Clone, PartialEq)]
pub enum Token {
    #[token("int")]
    TypeInt,
    // ...
}
```

### Règles de priorité logos

1. Les tokens `#[token("...")]` (chaînes exactes) ont priorité sur `#[regex(...)]`
2. En cas d'ambiguïté entre deux regex de même longueur, logos signale une erreur de compilation
3. Les tokens `#[token("true")]`, `#[token("false")]` auront toujours priorité sur `Identifier`
4. **CRITIQUE** : Les mots-clés doivent être définis AVANT le pattern `Identifier` dans l'enum pour éviter tout conflit

### Contrat architectural

Ce crate est **L2 — Analysis**. Il ne doit :
- Faire aucun I/O disque
- N'avoir aucun état global mutable
- Dépendre uniquement de `logos` et de `axle_common` pour `Span`

---

## 2. Liste Complète des Tokens

### 2.1 Mots-clés de déclaration

```rust
// Déclarations de types
#[token("function")]    Function,
#[token("class")]       Class,
#[token("struct")]      Struct,
#[token("interface")]   Interface,
#[token("enum")]        Enum,
#[token("type")]        TypeAlias,       // type Alias = ExistingType;

// Qualificateurs de variable
#[token("final")]       Final,           // immutable binding (Java-style)
#[token("const")]       Const,           // constante compile-time
#[token("shared")]      Shared,          // variable partagée entre threads
#[token("atomic")]      Atomic,          // opération atomique
#[token("volatile")]    Volatile,        // pas d'optimisation CPU
#[token("static")]      Static,          // méthode/champ statique de classe

// Visibilité
#[token("public")]      Public,
#[token("private")]     Private,
#[token("protected")]   Protected,
```

### 2.2 Mots-clés de contrôle de flux

```rust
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
```

### 2.3 Mots-clés de valeurs et types

```rust
#[token("true")]        True,
#[token("false")]       False,
#[token("null")]        Null,            // Valeur null — type à part entière
#[token("void")]        Void,            // Type de retour sans valeur
```

### 2.4 Mots-clés OOP

```rust
#[token("new")]         New,
#[token("this")]        This,
#[token("super")]       Super,
#[token("extends")]     Extends,
#[token("implements")]  Implements,
#[token("constructor")] Constructor,
```

### 2.5 Mots-clés mémoire

```rust
#[token("malloc")]      Malloc,          // Allocation heap
#[token("free")]        Free,            // Libération heap
#[token("defer")]       Defer,           // Exécuter à la fin du scope
#[token("unset")]       Unset,           // Marquer un pointeur comme invalide
#[token("ptr")]         Ptr,             // Type pointeur : ptr<T>
```

### 2.6 Mots-clés de concurrence

```rust
// Thread natif (CPU-bound) — crée un OS thread via le thread pool
#[token("spawn")]       Spawn,

// Async/await (I/O-bound) — state machine, pas de thread
#[token("async")]       Async,           // Marque une fonction async
#[token("await")]       Await,           // Attend une valeur async (UNIQUEMENT dans une fn async)

// Synchronisation
#[token("synchronized")] Synchronized,   // Bloc synchronisé (lock implicite)
```

**Note critique** : `spawn` et `async`/`await` ont des sémantiques complètement différentes :
- `spawn expr` → crée un thread OS via le thread pool, retourne `Future<T>`
- `async fn` + `await expr` → compile en state machine, zero thread

### 2.7 Mots-clés d'exceptions

```rust
#[token("try")]         Try,
#[token("catch")]       Catch,
#[token("throw")]       Throw,
#[token("throws")]      Throws,          // Déclaration sur la signature : fn foo() throws IOException
#[token("finally")]     Finally,
```

### 2.8 Mots-clés de modules

```rust
#[token("import")]      Import,
#[token("export")]      Export,
#[token("from")]        From,
#[token("as")]          As,              // import { X as Y } from "..."
```

### 2.9 Opérateurs de type

```rust
#[token("is")]          Is,              // expr is Type → vérification de type
#[token("of")]          Of,              // for (Type x of collection)
#[token("in")]          In,              // for (int i in 0..10) — basé sur indice
```

### 2.10 Types primitifs — Java-style (KEYWORDS, pas des identifiants)

**⚠️ CRITIQUE** : Ces types sont des tokens dédiés, PAS des identifiants.

```rust
#[token("int")]         TypeInt,         // 32 bits signé
#[token("long")]        TypeLong,        // 64 bits signé
#[token("short")]       TypeShort,       // 16 bits signé
#[token("float")]       TypeFloat,       // 32 bits flottant
#[token("double")]      TypeDouble,      // 64 bits flottant
#[token("boolean")]     TypeBoolean,     // true/false
#[token("char")]        TypeChar,        // caractère Unicode (32 bits)
#[token("string")]      TypeString,      // string (type valeur, pas objet)
```

**Note** : Il n'y a PAS de `byte`, `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64` comme keywords. Ces noms peuvent exister comme alias dans la stdlib mais ne sont PAS des tokens du lexer.

**Note** : `boolean` est le keyword Axle (Java-style). `bool` n'est PAS un keyword (on pourrait l'ajouter comme alias stdlib). Pour être cohérent, le lexer reconnaît `boolean` uniquement.

### 2.11 Symboles et opérateurs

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
#[token("::")]  ColonColon,     // Résolution de namespace (usage futur)
#[token(",")]   Comma,
#[token(".")]   Dot,
#[token("..")]  DotDot,         // Range : 0..10
#[token("?.")]  SafeNav,        // Safe navigation : obj?.field
#[token("=>")]  FatArrow,       // Lambda / match arms : x => x + 1
#[token("->")]  Arrow,          // Type de fonction (usage futur)
#[token("@")]   At,             // Annotations : @Override, @NodeExport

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
#[token("&")]   Ampersand,      // Aussi : adresse de (&x)
#[token("|")]   Pipe,           // Aussi : union de types nullable (T | null)
#[token("^")]   Caret,
#[token("~")]   Tilde,          // Aussi : destructeur (~destructor)
#[token("<<")]  ShiftLeft,
#[token(">>")]  ShiftRight,

// Incrémentation / décrémentation
#[token("++")]  PlusPlus,
#[token("--")]  MinusMinus,

// Ternaire et nullable
#[token("?")]   Question,       // Ternaire : cond ? a : b
                                // ⚠️ Le "?" dans "User?" est parsé par le parser, pas le lexer
```

### 2.12 Littéraux

```rust
// Entiers — supporte décimal, hex, binaire, octal, underscores
#[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
#[regex(r"0[bB][01][01_]*",               parse_int_bin)]
#[regex(r"0[oO][0-7][0-7_]*",            parse_int_oct)]
#[regex(r"[0-9][0-9_]*",                 parse_int_dec)]
IntLiteral(i64),

// Flottants — supporte notation scientifique
// ⚠️ Ce regex DOIT être testé avant le regex entier pour éviter "3" de matcher "3.14"
#[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_float)]
FloatLiteral(f64),

// Strings — supporte les séquences d'échappement et l'interpolation ${...}
// Le lexer retourne la string brute complète (avec les ${}).
// Le PARSER se charge de décomposer l'interpolation.
#[regex(r#""([^"\\]|\\.)*""#, parse_string)]
StringLiteral(String),

// Chars — supporte les séquences d'échappement et Unicode
#[regex(r"'([^'\\]|\\.)'", parse_char)]
CharLiteral(char),
```

### 2.13 Identifiants

```rust
// Commence par lettre ou _, suivi de lettres, chiffres, _
#[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string())]
Identifier(String),
```

**ATTENTION** : Ce regex matche aussi les mots-clés. `logos` donne automatiquement priorité aux `#[token("...")]` sur `#[regex(...)]`. Ainsi `int` → `Token::TypeInt`, jamais `Token::Identifier("int")`.

### 2.14 Commentaires et whitespace

```rust
// Ignorés (logos::skip → pas inclus dans Vec<SpannedToken>)
#[regex(r"[ \t\r\n]+",           logos::skip)]  // Whitespace
#[regex(r"//[^\n]*",             logos::skip)]   // Commentaire ligne
#[regex(r"/\*([^*]|\*[^/])*\*/", logos::skip)]  // Commentaire bloc (non-imbriqué)

// Doc comments → gardés comme token (utilisés par la doc generation future)
#[regex(r"///[^\n]*", parse_doc_comment)]
DocComment(String),
```

### 2.15 Tokens spéciaux

```rust
// Fin de fichier — toujours le dernier token du Vec
Eof,

// Erreur de lexing — jamais dans un Vec<SpannedToken> correct
// (les erreurs sont dans Vec<LexError>)
Error,
```

---

## 3. Règles de Lexing

### 3.1 Priorité des opérateurs multi-caractères

logos applique une règle de **"longest match"** automatiquement. Les patterns plus longs ont priorité :
- `==` sur `=`
- `!=` sur `!`
- `<=` on `<`
- `>=` sur `>`
- `&&` sur `&`
- `||` sur `|`
- `++` sur `+`
- `--` sur `-`
- `::` sur `:`
- `..` sur `.`
- `?.` sur `?`
- `=>` sur `=`
- `+=`, `-=`, `*=`, `/=`, `%=` sur leurs opérateurs simples

**TEST OBLIGATOIRE** : Vérifier chaque paire pour éviter les ambiguïtés.

### 3.2 Nullable — syntaxe `Type?`

La syntaxe `int?` ou `User?` n'est **pas tokenisée comme un seul token**. Elle est tokenisée comme :
- `Token::TypeInt` (ou `Token::Identifier("User")`)
- `Token::Question`

C'est le **parser** qui combine les deux en `AxleType::Nullable(Box::new(AxleType::Int))`.

**Conséquence** : Le lexer ne doit PAS tenter de créer un token spécial pour les types nullables.

### 3.3 String interpolation

Les strings `"Hello ${name}!"` sont retournées **entières** comme `StringLiteral`. Le lexer ne découpe PAS en segments. Le parser décompose les `${...}` (voir 03-PARSER.md §8).

### 3.4 Nombres avec underscores

Les underscores dans les littéraux numériques sont des séparateurs visuels, ignorés dans la valeur :

```
1_000_000  → IntLiteral(1000000)
0xFF_FF    → IntLiteral(65535)
3.14_15    → FloatLiteral(3.1415)
```

### 3.5 Séquences d'échappement dans les strings

Les strings reconnaissent ces séquences (converties par `parse_string`) :

```
\n   → newline (0x0A)
\t   → tab (0x09)
\r   → carriage return (0x0D)
\\   → backslash
\"   → double quote
\0   → null byte
\xNN → byte hexadécimal (NN = 2 chiffres hex)
\uNNNN → Unicode code point (NNNN = 4 chiffres hex)
```

### 3.6 Commentaires blocs non imbriqués

```
/* commentaire /* imbriqué */ encore */
```
Le regex `/\*([^*]|\*[^/])*\*/` ne supporte PAS les commentaires imbriqués. Le premier `*/` ferme le commentaire. Comportement conforme à C/Java.

---

## 4. Structure des Fichiers

```
crates/axle_lexer/
├── Cargo.toml
├── src/
│   ├── lib.rs          # Layer declaration + re-exports
│   ├── token.rs        # enum Token avec logos
│   ├── lexer.rs        # fn tokenize() + SpannedToken + Span + LexError
│   └── literals.rs     # Fonctions parse_int_*, parse_float, parse_string, parse_char
└── tests/
    ├── keywords.rs
    ├── literals.rs
    ├── operators.rs
    ├── comments.rs
    └── programs.rs
```

---

## 5. Implémentation Détaillée

### 5.1 Cargo.toml

```toml
[package]
name    = "axle_lexer"
version = "0.1.0"
edition = "2021"

[dependencies]
logos       = "0.14"
axle_common = { path = "../axle_common" }
```

### 5.2 token.rs

```rust
//! Layer: L2 — Analysis
//! Définition complète de tous les tokens Axle.

use logos::Logos;
use crate::literals::{parse_int_hex, parse_int_bin, parse_int_oct, parse_int_dec,
                      parse_float, parse_string, parse_char, parse_doc_comment};

#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+")] // Skip whitespace globalement
pub enum Token {
    // ─── Whitespace / Commentaires ───
    #[regex(r"///[^\n]*", parse_doc_comment)]
    DocComment(String),

    #[regex(r"//[^\n]*")]
    #[regex(r"/\*([^*]|\*[^/])*\*/")]
    Comment, // Sera filtré dans tokenize()

    // ─── Mots-clés de déclaration ───
    #[token("function")]    Function,
    #[token("class")]       Class,
    #[token("struct")]      Struct,
    #[token("interface")]   Interface,
    #[token("enum")]        Enum,
    #[token("type")]        TypeAlias,
    #[token("final")]       Final,
    #[token("const")]       Const,
    #[token("shared")]      Shared,
    #[token("atomic")]      Atomic,
    #[token("volatile")]    Volatile,
    #[token("static")]      Static,
    #[token("public")]      Public,
    #[token("private")]     Private,
    #[token("protected")]   Protected,

    // ─── Contrôle de flux ───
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

    // ─── Valeurs / types primitifs ───
    #[token("true")]        True,
    #[token("false")]       False,
    #[token("null")]        Null,
    #[token("void")]        Void,

    // ─── Types primitifs (Java-style) ───
    #[token("int")]         TypeInt,
    #[token("long")]        TypeLong,
    #[token("short")]       TypeShort,
    #[token("float")]       TypeFloat,
    #[token("double")]      TypeDouble,
    #[token("boolean")]     TypeBoolean,
    #[token("char")]        TypeChar,
    #[token("string")]      TypeString,

    // ─── OOP ───
    #[token("new")]         New,
    #[token("this")]        This,
    #[token("super")]       Super,
    #[token("extends")]     Extends,
    #[token("implements")]  Implements,
    #[token("constructor")] Constructor,

    // ─── Mémoire ───
    #[token("malloc")]      Malloc,
    #[token("free")]        Free,
    #[token("defer")]       Defer,
    #[token("unset")]       Unset,
    #[token("ptr")]         Ptr,

    // ─── Concurrence ───
    #[token("spawn")]       Spawn,
    #[token("async")]       Async,
    #[token("await")]       Await,
    #[token("synchronized")] Synchronized,

    // ─── Exceptions ───
    #[token("try")]         Try,
    #[token("catch")]       Catch,
    #[token("throw")]       Throw,
    #[token("throws")]      Throws,
    #[token("finally")]     Finally,

    // ─── Modules ───
    #[token("import")]      Import,
    #[token("export")]      Export,
    #[token("from")]        From,
    #[token("as")]          As,

    // ─── Opérateurs de type ───
    #[token("is")]          Is,
    #[token("of")]          Of,
    #[token("in")]          In,

    // ─── Délimiteurs ───
    #[token("(")]   LParen,
    #[token(")")]   RParen,
    #[token("{")]   LBrace,
    #[token("}")]   RBrace,
    #[token("[")]   LBracket,
    #[token("]")]   RBracket,

    // ─── Ponctuation ───
    #[token(";")]   Semicolon,
    #[token("::")]  ColonColon,
    #[token(":")]   Colon,
    #[token(",")]   Comma,
    #[token("..")]  DotDot,
    #[token("?.")]  SafeNav,
    #[token("=>")]  FatArrow,
    #[token("->")]  Arrow,
    #[token(".")]   Dot,
    #[token("@")]   At,

    // ─── Opérateurs arithmétiques ───
    #[token("+=")]  PlusAssign,
    #[token("-=")]  MinusAssign,
    #[token("*=")]  StarAssign,
    #[token("/=")]  SlashAssign,
    #[token("%=")]  PercentAssign,
    #[token("++")]  PlusPlus,
    #[token("--")]  MinusMinus,
    #[token("+")]   Plus,
    #[token("-")]   Minus,
    #[token("*")]   Star,
    #[token("/")]   Slash,
    #[token("%")]   Percent,

    // ─── Comparaison ───
    #[token("==")]  EqEq,
    #[token("!=")]  NotEq,
    #[token("<=")]  LessEq,
    #[token(">=")]  GreaterEq,
    #[token("<<")]  ShiftLeft,
    #[token(">>")]  ShiftRight,
    #[token("<")]   Less,
    #[token(">")]   Greater,

    // ─── Logique ───
    #[token("&&")]  And,
    #[token("||")]  Or,
    #[token("!")]   Not,

    // ─── Bit ───
    #[token("&")]   Ampersand,
    #[token("|")]   Pipe,
    #[token("^")]   Caret,
    #[token("~")]   Tilde,

    // ─── Assignation ───
    #[token("=")]   Assign,

    // ─── Ternaire / Nullable ───
    #[token("?")]   Question,

    // ─── Littéraux ───
    #[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
    #[regex(r"0[bB][01][01_]*",               parse_int_bin)]
    #[regex(r"0[oO][0-7][0-7_]*",            parse_int_oct)]
    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_float)]
    #[regex(r"[0-9][0-9_]*",                 parse_int_dec)]
    IntLiteral(i64),

    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_float)]
    FloatLiteral(f64),

    #[regex(r#""([^"\\]|\\.)*""#, parse_string)]
    StringLiteral(String),

    #[regex(r"'([^'\\]|\\.)'", parse_char)]
    CharLiteral(char),

    // ─── Identifiants (doit être APRÈS tous les keywords) ───
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string())]
    Identifier(String),

    // ─── Token spécial EOF (ajouté manuellement) ───
    Eof,

    // ─── Erreur (logos default) ───
    #[error]
    Error,
}

// Note d'implémentation : IntLiteral et FloatLiteral partagent un préfixe.
// logos applique le match PLUS LONG en premier. "3.14" → FloatLiteral.
// "3" → IntLiteral. Mais les deux regex sont sur DEUX variants différents.
// Solution : FloatLiteral doit être placé AVANT IntLiteral dans l'enum
// pour que logos puisse arbitrer correctement.
// IMPLEMENTATION NOTE : En pratique avec logos 0.14, les deux variants
// peuvent avoir le même regex et logos les distingue par longueur.
// Si ambiguïté, utiliser un callback qui regarde si "." est présent.
```

**⚠️ CORRECTION IMPORTANTE** : L'enum ci-dessus a `IntLiteral` et `FloatLiteral` avec des regex potentiellement en conflit. L'implémentation réelle doit utiliser un seul callback qui distingue :

```rust
// ─── Littéraux numériques (correction) ───
#[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_number_float)]
FloatLiteral(f64),

#[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
#[regex(r"0[bB][01][01_]*",               parse_int_bin)]
#[regex(r"0[oO][0-7][0-7_]*",            parse_int_oct)]
#[regex(r"[0-9][0-9_]*",                 parse_int_dec)]
IntLiteral(i64),
// logos applique longest match : "3.14" → FloatLiteral (plus long), "3" → IntLiteral
```

### 5.3 literals.rs

```rust
//! Fonctions de parsing des littéraux appelées par logos.

use logos::Lexer;
use crate::token::Token;

/// Parse un entier décimal avec underscores optionnels.
pub fn parse_int_dec(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice().replace('_', "");
    i64::from_str_radix(&s, 10).ok()
}

/// Parse un entier hexadécimal (0x...).
pub fn parse_int_hex(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice()[2..].replace('_', ""); // Supprimer "0x"
    i64::from_str_radix(&s, 16).ok()
}

/// Parse un entier binaire (0b...).
pub fn parse_int_bin(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice()[2..].replace('_', ""); // Supprimer "0b"
    i64::from_str_radix(&s, 2).ok()
}

/// Parse un entier octal (0o...).
pub fn parse_int_oct(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice()[2..].replace('_', ""); // Supprimer "0o"
    i64::from_str_radix(&s, 8).ok()
}

/// Parse un flottant avec underscores et notation scientifique optionnels.
pub fn parse_number_float(lex: &mut Lexer<Token>) -> Option<f64> {
    let s = lex.slice().replace('_', "");
    s.parse::<f64>().ok()
}

/// Parse une string avec séquences d'échappement.
/// Reçoit la string brute avec les guillemets inclus.
pub fn parse_string(lex: &mut Lexer<Token>) -> Option<String> {
    let raw = lex.slice();
    // Supprimer les guillemets entourants
    let inner = &raw[1..raw.len() - 1];
    let mut result = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n'  => result.push('\n'),
                't'  => result.push('\t'),
                'r'  => result.push('\r'),
                '\\' => result.push('\\'),
                '"'  => result.push('"'),
                '0'  => result.push('\0'),
                'x'  => {
                    // \xNN
                    let h1 = chars.next()?.to_digit(16)?;
                    let h2 = chars.next()?.to_digit(16)?;
                    result.push(char::from_u32(h1 * 16 + h2)?);
                }
                'u'  => {
                    // \uNNNN
                    let code: u32 = (0..4).try_fold(0u32, |acc, _| {
                        chars.next()?.to_digit(16).map(|d| acc * 16 + d)
                    })?;
                    result.push(char::from_u32(code)?);
                }
                _ => return None, // Séquence d'échappement invalide
            }
        } else {
            result.push(c);
        }
    }

    Some(result)
}

/// Parse un char avec séquences d'échappement.
/// Reçoit le char brut avec les quotes inclus : 'a', '\n', '\u0041'
pub fn parse_char(lex: &mut Lexer<Token>) -> Option<char> {
    let raw = lex.slice();
    let inner = &raw[1..raw.len() - 1]; // Supprimer les quotes
    let mut chars = inner.chars();

    match chars.next()? {
        '\\' => match chars.next()? {
            'n'  => Some('\n'),
            't'  => Some('\t'),
            'r'  => Some('\r'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '0'  => Some('\0'),
            _    => None,
        },
        c => Some(c),
    }
}

/// Parse un doc comment, supprime le préfixe "///".
pub fn parse_doc_comment(lex: &mut Lexer<Token>) -> Option<String> {
    let slice = lex.slice();
    // Supprimer "///" et le whitespace optionnel
    Some(slice[3..].trim().to_string())
}
```

### 5.4 lexer.rs

```rust
//! Layer: L2 — Analysis
//! Fonction principale de tokenisation.

use logos::Logos;
use crate::token::Token;
use axle_common::Span;

/// Token avec sa position dans le source.
#[derive(Debug, Clone, PartialEq)]
pub struct SpannedToken {
    pub token: Token,
    pub span: Span,
}

/// Erreur de lexing.
#[derive(Debug, Clone)]
pub struct LexError {
    pub message: String,
    pub span: Span,
}

impl LexError {
    /// Ajoute un contexte de fichier à l'erreur (utilisé par axle_cli).
    pub fn with_file(self, file: &str) -> Self {
        LexError {
            message: format!("[{}] {}", file, self.message),
            ..self
        }
    }
}

/// Tokenise un code source Axle complet.
///
/// # Returns
/// `Ok(Vec<SpannedToken>)` terminé par `Token::Eof`, ou
/// `Err(Vec<LexError>)` avec TOUTES les erreurs détectées (pas de fail-fast).
///
/// # Rules
/// - Les commentaires (`//`, `/* */`) sont silencieusement ignorés
/// - Les doc comments (`///`) sont gardés comme `Token::DocComment`
/// - Les espaces et sauts de ligne sont ignorés
/// - EOF est toujours ajouté en dernier token
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    let mut lexer = Token::lexer(source);
    let mut tokens = Vec::new();
    let mut errors = Vec::new();

    while let Some(result) = lexer.next() {
        let range = lexer.span();
        let span = Span {
            start: range.start as u32,
            end: range.end as u32,
        };

        match result {
            Ok(Token::Comment) => {
                // Commentaires non-doc : ignorer silencieusement
            }
            Ok(token) => {
                tokens.push(SpannedToken { token, span });
            }
            Err(_) => {
                let text = &source[range.start..range.end];
                errors.push(LexError {
                    message: format!("Unexpected character: '{}'", text),
                    span,
                });
            }
        }
    }

    // EOF est toujours ajouté
    let eof_pos = source.len() as u32;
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

/// Convertit un byte offset en (numéro de ligne, numéro de colonne).
/// Les deux commencent à 1.
///
/// Utilisé pour afficher des messages d'erreur lisibles.
pub fn offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col  = 1;
    for (i, c) in source.char_indices() {
        if i == offset { break; }
        if c == '\n' {
            line += 1;
            col   = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
```

### 5.5 lib.rs

```rust
//! Layer: L2 — Analysis
//! Crate axle_lexer — Tokenizer du langage Axle.
//!
//! Transforme un source Axle (.axle) en Vec<SpannedToken>.
//! Ne fait aucun I/O, aucun état global. Fonction pure.
//!
//! Depends on: axle_common (pour Span)

pub mod token;
pub mod lexer;
mod literals;

pub use token::Token;
pub use lexer::{tokenize, SpannedToken, LexError};
pub use axle_common::Span; // Re-exporté pour commodité
```

---

## 6. Gestion des Erreurs

### Principe : collecter TOUTES les erreurs

Le lexer ne s'arrête jamais à la première erreur. Il continue et collecte tous les caractères invalides. Cela permet à l'utilisateur de corriger toutes ses fautes en une compilation.

### Caractères invalides

```
Code : int x = 42§;
       → LexError { message: "Unexpected character: '§'", span: Span { start: 10, end: 11 } }
```

### Strings non fermées

```
Code : "hello world
       → LexError { message: "Unexpected character: '\"'", span: ... }
```
Le regex `"([^"\\]|\\.)*"` ne matche pas une string non fermée → logos génère une erreur.

### Nombres invalides

```
Code : 0xGGG
       → LexError (le regex hex ne matche pas 'G')
```

### Format des erreurs (affiché par axle_cli via ariadne)

```
error[E0001]: Unexpected character
  ┌─ src/main.axle:12:8
  │
12│     int x = 42§;
  │               ^ Unexpected character: '§'
```

---

## 7. Tests Requis

### 7.1 Tests mots-clés

```rust
#[test]
fn test_all_primitive_types() {
    let source = "int long short float double boolean char string";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::TypeInt);
    assert_eq!(tokens[1].token, Token::TypeLong);
    assert_eq!(tokens[2].token, Token::TypeShort);
    assert_eq!(tokens[3].token, Token::TypeFloat);
    assert_eq!(tokens[4].token, Token::TypeDouble);
    assert_eq!(tokens[5].token, Token::TypeBoolean);
    assert_eq!(tokens[6].token, Token::TypeChar);
    assert_eq!(tokens[7].token, Token::TypeString);
}

#[test]
fn test_all_keywords() {
    // Vérifier que chaque keyword est reconnu (pas comme Identifier)
    for (kw, expected) in [
        ("function", Token::Function),
        ("class",    Token::Class),
        ("final",    Token::Final),
        ("const",    Token::Const),
        ("spawn",    Token::Spawn),
        ("async",    Token::Async),
        ("await",    Token::Await),
        ("null",     Token::Null),
        ("void",     Token::Void),
        ("boolean",  Token::TypeBoolean),
    ] {
        let tokens = tokenize(kw).unwrap();
        assert_eq!(tokens[0].token, expected, "Failed for keyword: {}", kw);
    }
}

#[test]
fn test_keyword_not_identifier() {
    // "int" doit être TypeInt, jamais Identifier("int")
    let tokens = tokenize("int").unwrap();
    assert_eq!(tokens[0].token, Token::TypeInt);
    assert_ne!(tokens[0].token, Token::Identifier("int".into()));
}

#[test]
fn test_identifier_not_keyword() {
    // "integer" est un identifiant, pas un keyword
    let tokens = tokenize("integer").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("integer".into()));
}
```

### 7.2 Tests littéraux

```rust
#[test]
fn test_integer_literals() {
    assert_lex("42",        Token::IntLiteral(42));
    assert_lex("1_000_000", Token::IntLiteral(1_000_000));
    assert_lex("0xFF",      Token::IntLiteral(255));
    assert_lex("0xFF_FF",   Token::IntLiteral(65535));
    assert_lex("0b1010",    Token::IntLiteral(10));
    assert_lex("0b1111_0000", Token::IntLiteral(240));
    assert_lex("0o77",      Token::IntLiteral(63));
}

#[test]
fn test_float_literals() {
    assert_lex("3.14",   Token::FloatLiteral(3.14));
    assert_lex("1.0e10", Token::FloatLiteral(1.0e10));
    assert_lex("2.5E-3", Token::FloatLiteral(2.5e-3));
    assert_lex("1_000.5_0", Token::FloatLiteral(1000.50));
}

#[test]
fn test_float_vs_int_ambiguity() {
    // "3.14" → FloatLiteral, pas deux tokens IntLiteral(3) + Dot + IntLiteral(14)
    let tokens = tokenize("3.14").unwrap();
    assert_eq!(tokens.len(), 2); // FloatLiteral + Eof
    assert_eq!(tokens[0].token, Token::FloatLiteral(3.14));

    // "3" → IntLiteral
    let tokens = tokenize("3").unwrap();
    assert_eq!(tokens[0].token, Token::IntLiteral(3));
}

#[test]
fn test_string_literals() {
    assert_lex(r#""hello""#,          Token::StringLiteral("hello".into()));
    assert_lex(r#""hello\nworld""#,   Token::StringLiteral("hello\nworld".into()));
    assert_lex(r#""tab\there""#,      Token::StringLiteral("tab\there".into()));
    assert_lex(r#""escaped \"quote\"""#, Token::StringLiteral(r#"escaped "quote""#.into()));
    assert_lex(r#""null\0byte""#,     Token::StringLiteral("null\0byte".into()));
}

#[test]
fn test_string_with_interpolation_is_kept_raw() {
    // L'interpolation est traitée par le parser, pas le lexer
    let tokens = tokenize(r#""Hello ${name}!""#).unwrap();
    assert_eq!(tokens[0].token, Token::StringLiteral("Hello ${name}!".into()));
}

#[test]
fn test_char_literals() {
    assert_lex("'a'",   Token::CharLiteral('a'));
    assert_lex("'\\n'", Token::CharLiteral('\n'));
    assert_lex("'\\t'", Token::CharLiteral('\t'));
    assert_lex("'\\''", Token::CharLiteral('\''));
}
```

### 7.3 Tests opérateurs

```rust
#[test]
fn test_operator_longest_match() {
    // == ne doit pas être deux = séparés
    let tokens = tokenize("a == b").unwrap();
    assert_eq!(tokens[1].token, Token::EqEq);

    // += est un seul token
    let tokens = tokenize("x += 1").unwrap();
    assert_eq!(tokens[1].token, Token::PlusAssign);

    // ++ est un seul token
    let tokens = tokenize("i++").unwrap();
    assert_eq!(tokens[1].token, Token::PlusPlus);

    // .. est un seul token
    let tokens = tokenize("0..10").unwrap();
    assert_eq!(tokens[1].token, Token::DotDot);

    // ?. est un seul token
    let tokens = tokenize("obj?.field").unwrap();
    assert_eq!(tokens[1].token, Token::SafeNav);
}

#[test]
fn test_nullable_syntax() {
    // "int?" → TypeInt + Question (deux tokens)
    let tokens = tokenize("int? x").unwrap();
    assert_eq!(tokens[0].token, Token::TypeInt);
    assert_eq!(tokens[1].token, Token::Question);
    assert_eq!(tokens[2].token, Token::Identifier("x".into()));
}
```

### 7.4 Tests commentaires

```rust
#[test]
fn test_line_comment_ignored() {
    let tokens = tokenize("int x // commentaire\nint y").unwrap();
    // Seulement : TypeInt Identifier(x) TypeInt Identifier(y) Eof
    assert_eq!(tokens.len(), 5);
    assert_eq!(tokens[0].token, Token::TypeInt);
    assert_eq!(tokens[2].token, Token::TypeInt);
}

#[test]
fn test_block_comment_ignored() {
    let tokens = tokenize("int /* skip me */ x").unwrap();
    assert_eq!(tokens.len(), 3); // TypeInt Identifier(x) Eof
}

#[test]
fn test_doc_comment_kept() {
    let tokens = tokenize("/// Documentation\nfunction foo() {}").unwrap();
    assert_eq!(tokens[0].token, Token::DocComment("Documentation".into()));
    assert_eq!(tokens[1].token, Token::Function);
}
```

### 7.5 Tests positions (Span)

```rust
#[test]
fn test_span_accuracy() {
    let source = "int x = 42;";
    let tokens = tokenize(source).unwrap();

    // "int" → span 0..3
    assert_eq!(tokens[0].span.start, 0);
    assert_eq!(tokens[0].span.end, 3);

    // "x" → span 4..5
    assert_eq!(tokens[1].span.start, 4);
    assert_eq!(tokens[1].span.end, 5);

    // "42" → span 8..10
    assert_eq!(tokens[3].span.start, 8);
    assert_eq!(tokens[3].span.end, 10);
}
```

### 7.6 Tests programmes complets

```rust
#[test]
fn test_hello_world() {
    let source = r#"
        public void main() {
            print("Hello, Axle!");
        }
    "#;
    let tokens = tokenize(source).unwrap();
    assert!(tokens.len() > 5);
    // Premier token non-whitespace : Public
    assert_eq!(tokens[0].token, Token::Public);
}

#[test]
fn test_concurrency_tokens() {
    let source = "Future<int> f = spawn compute(42);";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Spawn));
    assert!(tokens.iter().any(|t| t.token == Token::TypeInt));
}

#[test]
fn test_async_function() {
    let source = "async void fetchData() { String data = await http.get(url); }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Async);
    // "await" doit être reconnu dans le body
    assert!(tokens.iter().any(|t| t.token == Token::Await));
}
```

### 7.7 Tests d'erreurs

```rust
#[test]
fn test_invalid_character() {
    let result = tokenize("int x = 42§;");
    assert!(result.is_err());
    let errors = result.unwrap_err();
    assert!(!errors.is_empty());
    assert!(errors[0].message.contains("Unexpected character"));
}

#[test]
fn test_collect_multiple_errors() {
    // Le lexer doit reporter TOUTES les erreurs, pas s'arrêter au premier
    let result = tokenize("§ int x = 42 £;");
    assert!(result.is_err());
    let errors = result.unwrap_err();
    assert!(errors.len() >= 2, "Should collect both § and £ errors");
}

#[test]
fn test_performance() {
    // 1000 lignes en moins de 10ms
    let source = "int x = 42;\n".repeat(1000);
    let start = std::time::Instant::now();
    let tokens = tokenize(&source).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed.as_millis() < 10, "Lexing too slow: {:?}", elapsed);
    assert!(!tokens.is_empty());
}
```

### 7.8 Helper de test

```rust
fn assert_lex(input: &str, expected: Token) {
    let tokens = tokenize(input).expect(&format!("Lexer failed on: {}", input));
    assert_eq!(
        tokens[0].token, expected,
        "Input '{}' produced {:?}, expected {:?}",
        input, tokens[0].token, expected
    );
}
```

---

## 8. Critères de Validation

### Cette phase est terminée quand :

- [ ] `cargo test -p axle_lexer` — tous les tests passent
- [ ] Tous les mots-clés Axle sont reconnus (pas comme Identifier)
- [ ] Les types primitifs Java-style (`int`, `long`, etc.) sont des tokens dédiés
- [ ] `boolean` est le token booléen (PAS `bool`)
- [ ] `null` est un token keyword (PAS un Identifier)
- [ ] Les littéraux (int, float, string, char) sont correctement parsés avec toutes les séquences d'échappement
- [ ] Les opérateurs multi-caractères ont la bonne priorité (longest match)
- [ ] La syntaxe nullable `int?` produit `TypeInt + Question` (deux tokens)
- [ ] Les commentaires ligne et bloc sont ignorés, les doc comments gardés
- [ ] La position (Span) de chaque token est correcte (byte offsets)
- [ ] Les caractères invalides produisent des erreurs claires (TOUS collectés, pas fail-fast)
- [ ] Tokenisation d'un programme de 1000+ lignes en <10ms
- [ ] Zéro dépendance vers axle_parser ou axle_sema

**Prochaine étape** → [02-AST.md](02-AST.md)
