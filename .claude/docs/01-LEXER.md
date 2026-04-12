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

### Règles de priorité logos

1. Les tokens `#[token("...")]` (chaînes exactes) ont priorité sur `#[regex(...)]`
2. En cas d'ambiguïté entre deux regex de même longueur, logos signale une erreur de compilation
3. `#[token("true")]`, `#[token("false")]` ont toujours priorité sur `Identifier`
4. **CRITIQUE** : Les mots-clés doivent être définis AVANT le pattern `Identifier` dans l'enum

### Contrat architectural

Ce crate est **L2 — Analysis**. Il ne doit :
- Faire aucun I/O disque
- N'avoir aucun état global mutable
- Dépendre uniquement de `logos` et `axle_common` (pour `Span`)

---

## 2. Liste Complète des Tokens

### 2.1 Mots-clés de déclaration

```rust
// Déclarations de variables locales
#[token("const")]       Const,          // Binding immuable local
#[token("let")]         Let,            // Binding mutable local

// Déclarations de types
#[token("class")]       Class,
#[token("interface")]   Interface,
#[token("enum")]        Enum,
#[token("type")]        TypeAlias,      // type Alias = ExistingType;

// Qualificateurs
#[token("final")]       Final,          // Reference immuable (field)
#[token("static")]      Static,         // Méthode/champ statique de classe
#[token("inline")]      Inline,         // Hint d'inlining au compilateur
#[token("abstract")]    Abstract,       // Classe/méthode abstraite
#[token("volatile")]    Volatile,       // Pas d'optimisation CPU
#[token("atomic")]      Atomic,         // Opérations atomiques sans lock

// Ownership qualifiers (part of type syntax: mut<T>, own<T>, shared<T>)
#[token("mut")]         Mut,            // Mutable borrow in function params
#[token("own")]         Own,            // Owned/consumed in function params
#[token("shared")]      Shared,         // Shared/refcount (auto in collections)

// Visibilité
#[token("public")]      Public,
#[token("private")]     Private,
#[token("protected")]   Protected,
```

**Note critique** : En Axle avec syntaxe TypeScript-like, il n'y a pas de keyword `function`. Les fonctions sont déclarées directement par leur type de retour. Le token `Function` n'existe pas — `function` peut exister comme identifiant stdlib si nécessaire.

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
#[token("null")]        Null,           // Valeur null — type à part entière
#[token("void")]        Void,           // Type de retour sans valeur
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
#[token("malloc")]      Malloc,         // Allocation heap (FFI, rare)
#[token("free")]        Free,           // Libération heap (FFI, rare)
#[token("defer")]       Defer,          // Exécuter à la fin du scope
#[token("unset")]       Unset,          // Marquer un pointeur comme invalide
#[token("ptr")]         Ptr,            // Type pointeur : ptr<T>
```

### 2.6 Mots-clés de concurrence

```rust
// Thread natif (CPU-bound) — thread pool OS, retourne Future<T>
#[token("spawn")]        Spawn,

// Async/await (I/O-bound) — state machine, zéro thread OS
#[token("async")]        Async,         // Modificateur de fonction : async string fetchData()
#[token("await")]        Await,         // Expression : await http.get(url)

// Synchronisation
#[token("synchronized")] Synchronized,  // Bloc synchronisé : synchronized (lock) { }
```

**Distinction critique** :
- `spawn expr` → thread pool OS, retourne `Future<T>`
- `async ReturnType name()` + `await expr` → state machine, zéro thread

### 2.7 Mots-clés d'exceptions

```rust
#[token("try")]         Try,
#[token("catch")]       Catch,
#[token("throw")]       Throw,
#[token("throws")]      Throws,         // Signature : string readFile() throws IOException
#[token("finally")]     Finally,
```

### 2.8 Mots-clés de modules

```rust
#[token("import")]      Import,
#[token("export")]      Export,
#[token("from")]        From,
#[token("as")]          As,             // import { X as Y } from "..."
```

### 2.9 Opérateurs de type et boucle

```rust
#[token("is")]          Is,             // expr is Type → vérification de type runtime
#[token("of")]          Of,             // for (Task t of collection) — for-each
#[token("in")]          In,             // for (int i in 0..10) — range-based
```

### 2.10 Types primitifs — Style bas-niveau

**⚠️ CRITIQUE** : Ces types sont des mots-clés, utilisés en notation type Axle (ex. `i32`, `i64`, `f32`, `f64`).

```rust
// Entiers signés
#[token("i8")]          TypeI8,         // 8 bits signé → i8 LLVM
#[token("i16")]         TypeI16,        // 16 bits signé → i16 LLVM
#[token("i32")]         TypeI32,        // 32 bits signé → i32 LLVM (par défaut pour int)
#[token("i64")]         TypeI64,        // 64 bits signé → i64 LLVM

// Flottants
#[token("f32")]         TypeF32,        // 32 bits flottant → f32 LLVM
#[token("f64")]         TypeF64,        // 64 bits flottant → f64 LLVM (par défaut)

// Booléen et caractère
#[token("boolean")]     TypeBoolean,    // true/false → i1 LLVM
#[token("char")]        TypeChar,       // codepoint Unicode → i32 LLVM

// Chaîne
#[token("string")]      TypeString,     // objet String (struct { ptr<i8>, i64 length })
```

**Note** : `int`, `long`, `short`, `float`, `double` ne sont PAS des keywords — ce sont des identifiants alias stdlib (pour compatibilité Java si nécessaire).

**Note** : `boolean` est le keyword Axle. `bool` n'est pas un keyword.

**Note** : `string` est un objet (surcouche de `char[]`), pas un primitif, mais c'est un token dédié du lexer pour simplifier le parsing.

### 2.11 Symboles et opérateurs

```rust
// Délimiteurs
#[token("(")]   LParen,
#[token(")")]   RParen,
#[token("{")]   LBrace,
#[token("}")]   RBrace,
#[token("[")]   LBracket,
#[token("]")]   RBracket,

// Ponctuation — ordre CRITIQUE : les plus longs en premier
#[token(";")]   Semicolon,
#[token("::")]  ColonColon,     // Résolution de namespace (usage futur)
#[token(":")]   Colon,
#[token(",")]   Comma,
#[token("..")]  DotDot,         // Range : 0..10
#[token("?.")]  SafeNav,        // Safe navigation : obj?.field
#[token("=>")]  FatArrow,       // Lambda / match arms : x => x + 1
#[token("->")]  Arrow,          // Pointeur de fonction (usage futur)
#[token(".")]   Dot,
#[token("@")]   At,             // Annotations : @override, @NodeExport

// Assignation composée — AVANT les opérateurs simples
#[token("+=")]  PlusAssign,
#[token("-=")]  MinusAssign,
#[token("*=")]  StarAssign,
#[token("/=")]  SlashAssign,
#[token("%=")]  PercentAssign,

// Incrémentation / décrémentation — AVANT + et -
#[token("++")]  PlusPlus,
#[token("--")]  MinusMinus,

// Opérateurs arithmétiques
#[token("+")]   Plus,
#[token("-")]   Minus,
#[token("*")]   Star,
#[token("/")]   Slash,
#[token("%")]   Percent,

// Comparaison — composés AVANT simples
#[token("==")]  EqEq,
#[token("!=")]  NotEq,
#[token("<=")]  LessEq,
#[token(">=")]  GreaterEq,
#[token("<<")]  ShiftLeft,
#[token(">>")]  ShiftRight,
#[token("<")]   Less,
#[token(">")]   Greater,

// Logique — composés AVANT simples
#[token("&&")]  And,
#[token("||")]  Or,
#[token("!")]   Not,

// Bit-à-bit
#[token("&")]   Ampersand,      // Aussi : adresse de (&x)
#[token("|")]   Pipe,
#[token("^")]   Caret,
#[token("~")]   Tilde,          // Aussi : destructeur ~()

// Assignation simple — APRÈS tous les composés
#[token("=")]   Assign,

// Ternaire / Nullable
#[token("?")]   Question,       // cond ? a : b | User? (nullable)
```

### 2.12 Littéraux

```rust
// Flottants — DOIT être défini AVANT IntLiteral (longest match)
#[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_number_float)]
FloatLiteral(f64),

// Entiers — décimal, hex, binaire, octal avec underscores
#[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
#[regex(r"0[bB][01][01_]*",               parse_int_bin)]
#[regex(r"0[oO][0-7][0-7_]*",            parse_int_oct)]
#[regex(r"[0-9][0-9_]*",                 parse_int_dec)]
IntLiteral(i64),

// Strings — retournées brutes (avec ${} intact, parser gère l'interpolation)
#[regex(r#""([^"\\]|\\.)*""#, parse_string)]
StringLiteral(String),

// Chars — codepoint Unicode
#[regex(r"'([^'\\]|\\.)'", parse_char)]
CharLiteral(char),
```

### 2.13 Identifiants

```rust
// Doit être APRÈS tous les keywords — logos donne priorité aux #[token("...")] 
#[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string())]
Identifier(String),
```

### 2.14 Ownership Type Syntax (Parser-Level)

**Important** : These are NOT separate tokens—they combine existing tokens into type annotations during parsing.

```
Ownership qualifiers appear in type expressions using angle bracket syntax:

mut<Type>     = Mut LAngle Type RAngle     → Mutable borrow
own<Type>     = Own LAngle Type RAngle     → Owned/moved parameter
shared<Type>  = Shared LAngle Type RAngle  → Reference-counted (implicit in collections)
ptr<Type>     = Ptr LAngle Type RAngle     → Raw pointer (FFI)

Examples tokenized:
  fn process(user: User)           → ... Colon Identifier ...
  fn process(user: mut<User>)      → ... Colon Mut LAngle Identifier RAngle ...
  fn delete(user: own<User>)       → ... Colon Own LAngle Identifier RAngle ...
  cache: HashMap<string, User>     → ... Identifier LAngle TypeString Comma Identifier RAngle ...
    ↳ Parser auto-wraps to HashMap<string, shared<User>>
```

**Parser Responsibility** : The lexer produces tokens; the parser combines `Mut LAngle Type RAngle` into a `MutableBorrow<Type>` AST node.

### 2.15 Commentaires et whitespace

```rust
// Ignorés globalement (logos::skip)
#[logos(skip r"[ \t\r\n]+")]        // Whitespace

// Doc comments → gardés (futurs outils de doc)
#[regex(r"///[^\n]*", parse_doc_comment)]
DocComment(String),

// Commentaires normaux → filtrés dans tokenize()
#[regex(r"//[^\n]*")]
#[regex(r"/\*([^*]|\*[^/])*\*/")]
Comment,
```

### 2.15 Tokens spéciaux

```rust
Eof,    // Toujours dernier dans Vec<SpannedToken>
Error,  // Jamais dans un Vec correct — signale une erreur de lexing
```

---

## 3. Règles de Lexing

### 3.1 Priorité — longest match automatique

logos applique une règle de **longest match**. Les patterns plus longs ont priorité :

| Court | Long |
|-------|------|
| `=` | `==`, `+=`, `-=`, `*=`, `/=`, `%=`, `=>` |
| `!` | `!=` |
| `<` | `<=`, `<<` |
| `>` | `>=`, `>>` |
| `&` | `&&` |
| `\|` | `\|\|` |
| `+` | `++`, `+=` |
| `-` | `--`, `-=` |
| `:` | `::` |
| `.` | `..` |
| `?` | `?.` |

**TEST OBLIGATOIRE** : Vérifier chaque paire pour éviter toute ambiguïté.

### 3.2 Nullable — syntaxe `Type?`

`User?` ou `int?` n'est **pas un token unique**. Le lexer produit deux tokens :
- `Token::Identifier("User")` (ou `Token::TypeInt`)
- `Token::Question`

Le **parser** combine les deux en `AxleType::Nullable(...)`.

### 3.3 String interpolation

Les strings `"Hello ${name}!"` sont retournées **entières** comme `StringLiteral`. Le lexer ne découpe pas les `${...}`. Le parser (§8) gère la décomposition.

### 3.4 Nombres avec underscores

```
1_000_000  → IntLiteral(1000000)
0xFF_FF    → IntLiteral(65535)
3.14_15    → FloatLiteral(3.1415)
```

### 3.5 Séquences d'échappement

```
\n   → newline   (0x0A)
\t   → tab       (0x09)
\r   → CR        (0x0D)
\\   → backslash
\"   → guillemet
\0   → null byte
\xNN → byte hex  (2 chiffres)
\uNNNN → Unicode (4 chiffres hex)
```

### 3.6 Commentaires blocs non imbriqués

```axle
/* commentaire /* imbriqué */ encore */
```
Le premier `*/` ferme le commentaire. Comportement conforme à C/Java.

---

## 4. Structure des Fichiers

```
crates/axle_lexer/
├── Cargo.toml
├── src/
│   ├── lib.rs       # Layer declaration + re-exports
│   ├── token.rs     # enum Token avec logos macros
│   ├── lexer.rs     # fn tokenize() + SpannedToken + LexError
│   └── literals.rs  # parse_int_*, parse_number_float, parse_string, parse_char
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
use crate::literals::{
    parse_int_hex, parse_int_bin, parse_int_oct, parse_int_dec,
    parse_number_float, parse_string, parse_char, parse_doc_comment,
};

#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+")]
pub enum Token {
    // ─── Doc comments (gardés) ───
    #[regex(r"///[^\n]*", parse_doc_comment)]
    DocComment(String),

    // ─── Commentaires (filtrés dans tokenize()) ───
    #[regex(r"//[^\n]*")]
    #[regex(r"/\*([^*]|\*[^/])*\*/")]
    Comment,

    // ─── Mots-clés de déclaration ───
    #[token("class")]       Class,
    #[token("struct")]      Struct,
    #[token("interface")]   Interface,
    #[token("enum")]        Enum,
    #[token("type")]        TypeAlias,
    #[token("declare")]     Declare,
    #[token("final")]       Final,
    #[token("const")]       Const,
    #[token("shared")]      Shared,
    #[token("atomic")]      Atomic,
    #[token("volatile")]    Volatile,
    #[token("static")]      Static,
    #[token("inline")]      Inline,
    #[token("abstract")]    Abstract,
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

    // ─── Valeurs primitives ───
    #[token("true")]        True,
    #[token("false")]       False,
    #[token("null")]        Null,
    #[token("void")]        Void,

    // ─── Types primitifs Java-style ───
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
    #[token("spawn")]        Spawn,
    #[token("async")]        Async,
    #[token("await")]        Await,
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

    // ─── Opérateurs de type / boucle ───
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

    // ─── Ponctuation (composés AVANT simples) ───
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

    // ─── Assignation composée (AVANT opérateurs simples) ───
    #[token("+=")]  PlusAssign,
    #[token("-=")]  MinusAssign,
    #[token("*=")]  StarAssign,
    #[token("/=")]  SlashAssign,
    #[token("%=")]  PercentAssign,
    #[token("++")]  PlusPlus,
    #[token("--")]  MinusMinus,

    // ─── Arithmétique ───
    #[token("+")]   Plus,
    #[token("-")]   Minus,
    #[token("*")]   Star,
    #[token("/")]   Slash,
    #[token("%")]   Percent,

    // ─── Comparaison (composés AVANT simples) ───
    #[token("==")]  EqEq,
    #[token("!=")]  NotEq,
    #[token("<=")]  LessEq,
    #[token(">=")]  GreaterEq,
    #[token("<<")]  ShiftLeft,
    #[token(">>")]  ShiftRight,
    #[token("<")]   Less,
    #[token(">")]   Greater,

    // ─── Logique (composés AVANT simples) ───
    #[token("&&")]  And,
    #[token("||")]  Or,
    #[token("!")]   Not,

    // ─── Bit-à-bit ───
    #[token("&")]   Ampersand,
    #[token("|")]   Pipe,
    #[token("^")]   Caret,
    #[token("~")]   Tilde,

    // ─── Assignation simple (APRÈS tous les composés) ───
    #[token("=")]   Assign,

    // ─── Ternaire / Nullable ───
    #[token("?")]   Question,

    // ─── Littéraux (FloatLiteral AVANT IntLiteral — longest match) ───
    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9]+)?", parse_number_float)]
    FloatLiteral(f64),

    #[regex(r"0[xX][0-9a-fA-F][0-9a-fA-F_]*", parse_int_hex)]
    #[regex(r"0[bB][01][01_]*",               parse_int_bin)]
    #[regex(r"0[oO][0-7][0-7_]*",            parse_int_oct)]
    #[regex(r"[0-9][0-9_]*",                 parse_int_dec)]
    IntLiteral(i64),

    #[regex(r#""([^"\\]|\\.)*""#, parse_string)]
    StringLiteral(String),

    #[regex(r"'([^'\\]|\\.)'", parse_char)]
    CharLiteral(char),

    // ─── Identifiants (APRÈS tous les keywords) ───
    #[regex(r"[a-zA-Z_][a-zA-Z0-9_]*", |lex| lex.slice().to_string())]
    Identifier(String),

    // ─── Spéciaux ───
    Eof,

    #[error]
    Error,
}
```

### 5.3 literals.rs

```rust
//! Fonctions de parsing des littéraux appelées par logos.

use logos::Lexer;
use crate::token::Token;

pub fn parse_int_dec(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice().replace('_', "");
    i64::from_str_radix(&s, 10).ok()
}

pub fn parse_int_hex(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice()[2..].replace('_', "");
    i64::from_str_radix(&s, 16).ok()
}

pub fn parse_int_bin(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice()[2..].replace('_', "");
    i64::from_str_radix(&s, 2).ok()
}

pub fn parse_int_oct(lex: &mut Lexer<Token>) -> Option<i64> {
    let s = lex.slice()[2..].replace('_', "");
    i64::from_str_radix(&s, 8).ok()
}

pub fn parse_number_float(lex: &mut Lexer<Token>) -> Option<f64> {
    let s = lex.slice().replace('_', "");
    s.parse::<f64>().ok()
}

/// Parse une string avec séquences d'échappement.
/// Reçoit la string brute avec guillemets inclus.
/// Les ${...} d'interpolation sont laissés intacts — le parser les traite.
pub fn parse_string(lex: &mut Lexer<Token>) -> Option<String> {
    let raw = lex.slice();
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
                    let h1 = chars.next()?.to_digit(16)?;
                    let h2 = chars.next()?.to_digit(16)?;
                    result.push(char::from_u32(h1 * 16 + h2)?);
                }
                'u'  => {
                    let code: u32 = (0..4).try_fold(0u32, |acc, _| {
                        chars.next()?.to_digit(16).map(|d| acc * 16 + d)
                    })?;
                    result.push(char::from_u32(code)?);
                }
                _ => return None,
            }
        } else {
            result.push(c);
        }
    }
    Some(result)
}

pub fn parse_char(lex: &mut Lexer<Token>) -> Option<char> {
    let raw = lex.slice();
    let inner = &raw[1..raw.len() - 1];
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

pub fn parse_doc_comment(lex: &mut Lexer<Token>) -> Option<String> {
    Some(lex.slice()[3..].trim().to_string())
}
```

### 5.4 lexer.rs

```rust
//! Layer: L2 — Analysis
//! Fonction principale de tokenisation.

use logos::Logos;
use crate::token::Token;
use axle_common::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct SpannedToken {
    pub token: Token,
    pub span:  Span,
}

#[derive(Debug, Clone)]
pub struct LexError {
    pub message: String,
    pub span:    Span,
}

impl LexError {
    pub fn with_file(self, file: &str) -> Self {
        LexError {
            message: format!("[{}] {}", file, self.message),
            ..self
        }
    }
}

/// Tokenise un code source Axle complet.
///
/// Collecte TOUTES les erreurs avant de retourner (pas de fail-fast).
/// Le Vec est toujours terminé par Token::Eof.
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    let mut lexer  = Token::lexer(source);
    let mut tokens = Vec::new();
    let mut errors = Vec::new();

    while let Some(result) = lexer.next() {
        let range = lexer.span();
        let span  = Span { start: range.start as u32, end: range.end as u32 };

        match result {
            Ok(Token::Comment) => { /* ignorer silencieusement */ }
            Ok(token) => tokens.push(SpannedToken { token, span }),
            Err(_) => {
                let text = &source[range.start..range.end];
                errors.push(LexError {
                    message: format!("Unexpected character: '{}'", text),
                    span,
                });
            }
        }
    }

    let eof_pos = source.len() as u32;
    tokens.push(SpannedToken {
        token: Token::Eof,
        span:  Span { start: eof_pos, end: eof_pos },
    });

    if errors.is_empty() { Ok(tokens) } else { Err(errors) }
}

/// Convertit un byte offset en (ligne, colonne), les deux commençant à 1.
pub fn offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col  = 1;
    for (i, c) in source.char_indices() {
        if i == offset { break; }
        if c == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    (line, col)
}
```

### 5.5 lib.rs

```rust
//! Layer: L2 — Analysis
//! Crate axle_lexer — Tokenizer du langage Axle.
//!
//! Transforme &str → Vec<SpannedToken>.
//! Fonction pure — aucun I/O, aucun état global.
//!
//! Depends on: axle_common (Span)

pub mod token;
pub mod lexer;
mod literals;

pub use token::Token;
pub use lexer::{tokenize, SpannedToken, LexError, offset_to_line_col};
pub use axle_common::Span;
```

---

## 6. Gestion des Erreurs

Le lexer ne s'arrête jamais à la première erreur — il collecte tout.

```
error[E0001]: Unexpected character
  ┌─ src/main.axle:12:8
  │
12│     int x = 42§;
  │               ^ Unexpected character: '§'
```

Cas couverts :
- Caractère invalide → `LexError`
- String non fermée → le regex ne matche pas → `LexError`
- Nombre invalide (ex: `0xGGG`) → le regex hex ne matche pas → `LexError`

---

## 7. Tests Requis

### 7.1 Keywords

```rust
#[test]
fn test_all_primitive_types() {
    let tokens = tokenize("i8 i16 i32 i64 f32 f64 boolean char string").unwrap();
    assert_eq!(tokens[0].token, Token::TypeI8);
    assert_eq!(tokens[1].token, Token::TypeI16);
    assert_eq!(tokens[2].token, Token::TypeI32);
    assert_eq!(tokens[3].token, Token::TypeI64);
    assert_eq!(tokens[4].token, Token::TypeF32);
    assert_eq!(tokens[5].token, Token::TypeF64);
    assert_eq!(tokens[6].token, Token::TypeBoolean);
    assert_eq!(tokens[7].token, Token::TypeChar);
    assert_eq!(tokens[8].token, Token::TypeString);
}

#[test]
fn test_keyword_not_identifier() {
    let tokens = tokenize("i32").unwrap();
    assert_eq!(tokens[0].token, Token::TypeI32);
    assert_ne!(tokens[0].token, Token::Identifier("i32".into()));
}

#[test]
fn test_identifier_not_keyword() {
    let tokens = tokenize("integer").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("integer".into()));
}

#[test]
fn test_const_let_keywords() {
    let tokens = tokenize("const name: string = \"Alice\"").unwrap();
    assert_eq!(tokens[0].token, Token::Const);
    assert_eq!(tokens[1].token, Token::Identifier("name".into()));
    assert_eq!(tokens[2].token, Token::Colon);
    assert_eq!(tokens[3].token, Token::TypeString);
}

#[test]
fn test_no_function_keyword() {
    // "function" n'existe pas — doit être lexé comme Identifier
    let tokens = tokenize("function").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("function".into()));
}
```

### 7.2 Littéraux

```rust
#[test]
fn test_integer_literals() {
    assert_lex("42",          Token::IntLiteral(42));
    assert_lex("1_000_000",   Token::IntLiteral(1_000_000));
    assert_lex("0xFF",        Token::IntLiteral(255));
    assert_lex("0xFF_FF",     Token::IntLiteral(65535));
    assert_lex("0b1010",      Token::IntLiteral(10));
    assert_lex("0b1111_0000", Token::IntLiteral(240));
    assert_lex("0o77",        Token::IntLiteral(63));
}

#[test]
fn test_float_literals() {
    assert_lex("3.14",      Token::FloatLiteral(3.14));
    assert_lex("1.0e10",    Token::FloatLiteral(1.0e10));
    assert_lex("2.5E-3",    Token::FloatLiteral(2.5e-3));
    assert_lex("1_000.5_0", Token::FloatLiteral(1000.50));
}

#[test]
fn test_float_vs_int_disambiguation() {
    let tokens = tokenize("3.14").unwrap();
    assert_eq!(tokens.len(), 2); // FloatLiteral + Eof
    assert_eq!(tokens[0].token, Token::FloatLiteral(3.14));

    let tokens = tokenize("3").unwrap();
    assert_eq!(tokens[0].token, Token::IntLiteral(3));
}

#[test]
fn test_string_with_interpolation_kept_raw() {
    let tokens = tokenize(r#""Hello ${name}!""#).unwrap();
    assert_eq!(tokens[0].token, Token::StringLiteral("Hello ${name}!".into()));
}

#[test]
fn test_char_literals() {
    assert_lex("'a'",    Token::CharLiteral('a'));
    assert_lex("'\\n'",  Token::CharLiteral('\n'));
    assert_lex("'\\t'",  Token::CharLiteral('\t'));
    assert_lex("'\\''",  Token::CharLiteral('\''));
}
```

### 7.3 Opérateurs

```rust
#[test]
fn test_operator_longest_match() {
    assert_token("a == b", 1, Token::EqEq);
    assert_token("x += 1", 1, Token::PlusAssign);
    assert_token("i++",    1, Token::PlusPlus);
    assert_token("0..10",  1, Token::DotDot);
    assert_token("obj?.f", 1, Token::SafeNav);
}

#[test]
fn test_nullable_two_tokens() {
    let tokens = tokenize("int? x").unwrap();
    assert_eq!(tokens[0].token, Token::TypeInt);
    assert_eq!(tokens[1].token, Token::Question);
    assert_eq!(tokens[2].token, Token::Identifier("x".into()));
}
```

### 7.4 Commentaires

```rust
#[test]
fn test_line_comment_ignored() {
    let tokens = tokenize("int x // commentaire\nint y").unwrap();
    assert_eq!(tokens.len(), 5); // TypeInt Identifier(x) TypeInt Identifier(y) Eof
}

#[test]
fn test_block_comment_ignored() {
    let tokens = tokenize("int /* skip */ x").unwrap();
    assert_eq!(tokens.len(), 3); // TypeInt Identifier(x) Eof
}

#[test]
fn test_doc_comment_kept() {
    let tokens = tokenize("/// Documentation\nvoid foo() {}").unwrap();
    assert_eq!(tokens[0].token, Token::DocComment("Documentation".into()));
    assert_eq!(tokens[1].token, Token::Void);
}
```

### 7.5 Positions

```rust
#[test]
fn test_span_accuracy() {
    let source = "const x: i32 = 42";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].span.start, 0);
    assert_eq!(tokens[0].span.end,   5);  // "const"
    assert_eq!(tokens[1].span.start, 6);
    assert_eq!(tokens[1].span.end,   7);  // "x"
    assert_eq!(tokens[2].span.start, 7);
    assert_eq!(tokens[2].span.end,   8);  // ":"
    assert_eq!(tokens[3].span.start, 9);
    assert_eq!(tokens[3].span.end,  12);  // "i32"
}
```

### 7.6 Programmes complets

```rust
#[test]
fn test_function_declaration() {
    // Syntaxe TypeScript-like — pas de keyword "function"
    let source = "public void main(): void { console.log(\"Hello, Axle!\") }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Public);
    assert_eq!(tokens[1].token, Token::Void);
    assert_eq!(tokens[2].token, Token::Identifier("main".into()));
}

#[test]
fn test_concurrency_tokens() {
    let source = "const f: Future<i32> = spawn compute(42)";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Const));
    assert!(tokens.iter().any(|t| t.token == Token::Spawn));
    assert!(tokens.iter().any(|t| t.token == Token::TypeI32));
}

#[test]
fn test_async_function_tokens() {
    // Syntaxe TypeScript-like : async avant le type de retour
    let source = "public async fetchData(): string { const data: string = await http.get(url) }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[1].token, Token::Async);
    assert!(tokens.iter().any(|t| t.token == Token::Await));
}

#[test]
fn test_declare_field() {
    let source = "private volatile active: boolean";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Private);
    assert_eq!(tokens[1].token, Token::Volatile);
    assert_eq!(tokens[3].token, Token::TypeBoolean);
}
```

### 7.7 Erreurs

```rust
#[test]
fn test_invalid_character() {
    let result = tokenize("int x = 42§;");
    assert!(result.is_err());
    let errors = result.unwrap_err();
    assert!(errors[0].message.contains("Unexpected character"));
}

#[test]
fn test_collect_multiple_errors() {
    let result = tokenize("§ int x = 42 £;");
    assert!(result.is_err());
    let errors = result.unwrap_err();
    assert!(errors.len() >= 2);
}

#[test]
fn test_performance() {
    let source = "int x = 42;\n".repeat(1000);
    let start  = std::time::Instant::now();
    let tokens = tokenize(&source).unwrap();
    assert!(start.elapsed().as_millis() < 10);
    assert!(!tokens.is_empty());
}
```

### 7.8 Helper de test

```rust
fn assert_lex(input: &str, expected: Token) {
    let tokens = tokenize(input).expect(&format!("Lexer failed on: {}", input));
    assert_eq!(tokens[0].token, expected,
        "Input '{}' produced {:?}, expected {:?}", input, tokens[0].token, expected);
}

fn assert_token(source: &str, index: usize, expected: Token) {
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[index].token, expected);
}
```

---

## 8. Critères de Validation

- [ ] `cargo test -p axle_lexer` — tous les tests passent
- [ ] Tous les mots-clés Axle sont reconnus (pas comme `Identifier`)
- [ ] `function` est reconnu comme `Identifier` (pas un keyword Axle)
- [ ] `const` et `let` sont reconnus comme tokens dédiés
- [ ] Les types primitifs bas-niveau (i8, i16, i32, i64, f32, f64) sont des tokens dédiés
- [ ] `boolean` est le token booléen (PAS `bool`)
- [ ] `null` est un token keyword (PAS un `Identifier`)
- [ ] `string` est reconnu comme `Token::TypeString`
- [ ] `FloatLiteral` a priorité sur `IntLiteral` pour `3.14`
- [ ] Tous les littéraux (int, float, string, char) avec séquences d'échappement
- [ ] Opérateurs multi-caractères : longest match correct
- [ ] `i32?` → `TypeI32 + Question` (deux tokens séparés)
- [ ] Commentaires ligne et bloc ignorés, doc comments gardés
- [ ] Spans corrects (byte offsets)
- [ ] TOUTES les erreurs collectées (pas de fail-fast)
- [ ] 1000 lignes lexées en moins de 10ms
- [ ] Zéro dépendance vers `axle_parser` ou `axle_sema`

**Prochaine étape** → [02-AST.md](02-AST.md)

---

*Last Updated : 2026-04-07*
