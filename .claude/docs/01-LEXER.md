# 01 — LEXER (`axle_lexer`)

> **Layer** : L2 — Analysis.
> **Crate** : `crates/axle_lexer/`.
> **Dépendances** : `axle_diagnostics` (pour `Span` / `SourceId`), `logos`.
> **Pas de dépendance** : `axle_ast`, `axle_common`. Le lexer ne sait rien de l'AST.

Le lexer transforme une `&str` (source Axle) en `Vec<SpannedToken>` terminé par `Token::Eof`. Toutes les erreurs lexicales sont collectées avant retour ; pas de fail-fast.

---

## 1. Surface publique

`crates/axle_lexer/src/lib.rs` réexporte exactement :

```rust
pub use lexer::{offset_to_line_col, tokenize, tokenize_with_source, LexError, SpannedToken};
pub use token::Token;
```

Tout le reste (`literals`, internals de `lexer`) est privé / `pub(crate)`.

### Entrées principales

```rust
fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>>;
fn tokenize_with_source(source: &str, source_id: SourceId)
    -> Result<Vec<SpannedToken>, Vec<LexError>>;
```

`tokenize` est un wrapper qui appelle `tokenize_with_source` avec `SourceId::ANONYMOUS`. **Préférer `tokenize_with_source` côté CLI/LSP** : sans `SourceId` valide, les diagnostics ne se résolvent pas dans le `SourceMap`.

### Types

```rust
struct SpannedToken { token: Token, span: Span }
struct LexError     { message: String, span: Span }      // implémente Error + Display
```

`offset_to_line_col(source: &str, offset: usize) -> (usize, usize)` traduit un offset byte en `(line, column)` 1-indexé. Réservé aux contextes hors-`SourceMap` (tests, prototypes) — en production, passer par `SourceMap`.

---

## 2. Modules internes

| Fichier | Rôle |
|---------|------|
| `token.rs` | `enum Token` (variants logos-derived) + `impl Display`. Tous les keywords / opérateurs / littéraux / délimiteurs y sont déclarés via les attributs `#[token(...)]` / `#[regex(...)]` de `logos`. |
| `lexer.rs` | `tokenize`, `tokenize_with_source`, `SpannedToken`, `LexError`, post-processing `!is`. |
| `literals.rs` | Callbacks `logos` privés : parse int dec/hex/bin/oct, float, string (escapes), char, doc-comment. |

---

## 3. Modèle `Token`

L'enum `Token` est dérivée `Logos` et organisée en blocs (cf. `token.rs`) :

- **Keywords — Declarations** : `fn`, `const`, `let`, `class`, `struct`, `interface`, `enum`, `type`.
- **Keywords — Control flow** : `if`, `else`, `for`, `while`, `do`, `switch`, `case`, `default`, `match`, `break`, `continue`, `return`.
- **Literals & types-keywords** : `true`, `false`, `null`, `void`.
- **Qualifiers** : `static`, `inline`, `abstract`, `mut`, `own`, `native`.
- **Visibility** : `public`, `private`, `protected`.
- **OOP** : `new`, `this`, `super`, `extends`, `implements`, `impl`, `constructor`.
- **Memory** : `malloc`, `free`, `defer`, `unset`, `ptr`.
- **Concurrency** : `spawn`, `async`, `await`, `shared`, `volatile`, `final`, `synchronized`.
- **Exceptions** : `try`, `catch`, `throw`, `throws`, `finally`.
- **Modules** : `use` (path-style Rust : `use a::b::{X, Y as Z};`).
- **Misc** : `as`, `is`, `auto`, `of`, `in`.
- **Primitive types** : `i8`, `i16`, `i32`, `i64`, `f32`, `f64`, `boolean`, `char`, `string` (typés en `TypeI8` … `TypeString`).
- **Delimiters** : `( ) { } [ ]`.
- **Punctuation** : `; : , . ?. => -> @ ::`.
- **Operators multi-char** : `== != <= >= && || << >> ++ -- += -= *= /= %= ..= .. !is`.
- **Operators single-char** : `+ - * / % = < > ! & | ^ ~ ? ??`.

> **Longest-match rule** — `logos` matches the longest token first, so multi-char operators (`==`, `!=`, `<=`, `>=`, `?.`, `..=`) must be declared *before* their shorter prefixes (`=`, `!`, `<`, `>`, `?`, `..`) in `token.rs`. Same discipline for `++`/`+`, `--`/`-`, `&&`/`&`, `||`/`|`.

#### Escape sequences (string and char literals)

Handled by `literals.rs`:

| Escape | Meaning |
|--------|---------|
| `\n`   | newline (0x0A) |
| `\t`   | tab (0x09) |
| `\r`   | carriage return (0x0D) |
| `\\`   | backslash |
| `\'`   | single quote |
| `\"`   | double quote |
| `\0`   | NUL |
| `\xNN` | byte (two hex digits) |
| `\uNNNN` | Unicode code point (four hex digits) |
- **Literals**, parsés par callbacks dans `literals.rs` :
  - `IntLiteral(i64)` — décimal, `0x`, `0b`, `0o`, séparateurs `_` autorisés.
  - `FloatLiteral(f64)` — `12.34` / `1.5e-3`.
  - `StringLiteral(String)` — `"..."`, échappements C-like.
  - `CharLiteral(char)`.
  - `DocComment(String)` — `///`, **conservé** (les autres commentaires sont skippés).
- **`Identifier(String)`** — `[a-zA-Z_][a-zA-Z0-9_]*`, priorité 1 (cède aux keywords).
- **`Eof`** — token terminal injecté par `tokenize`.

### Skips automatiques

`logos` skippe d'office :

- Whitespace : `[ \t\r\n]+`
- Commentaires de ligne : `//[^\n]*`
- Commentaires de bloc : `/\*([^*]|\*[^/])*\*/`

**Les doc-comments `///` ne sont pas skippés** ; ils émettent `Token::DocComment(String)` consommé par le parser pour attacher la docstring à la déclaration suivante.

---

## 4. Spans & `SourceId`

Chaque `SpannedToken` porte un `Span` complet (`SourceId`, `start: u32`, `end: u32`). Conversion `usize → u32` via `saturate_usize_to_u32` : saturation à `u32::MAX` (>4 GB de source — non-supporté de toute façon).

Le span EOF est de longueur 0 et pointe sur la fin de la source.

---

## 5. Cas particuliers

### `!is` glué à un identifier

`logos` applique le longest-match, donc `!is_prime` produit naïvement `[NotIs, Identifier("_prime")]`. `lexer.rs::fixup_notis_glued_to_identifier` post-traite la séquence :

- `!is` suivi immédiatement de `[A-Za-z0-9_]` → réécrit en `Not` + `Identifier` qui ré-inclut les caractères `is` (span ajusté pour que la source round-trip).
- `!is` suivi d'un séparateur (whitespace, opérateur, type) → laissé tel quel : c'est l'opérateur de type-check négatif (`x !is i32`).

Cette correction est nécessaire car `logos` n'a pas d'assertion de bord. Voir tests `notis_*` dans `lexer.rs`.

### Identifiers qui commencent par un keyword

L'attribut `priority = 1` sur la regex d'identifier laisse les keywords gagner pour un match exact (`const`), mais `shared_data` reste un identifier (cf. test `test_shared_data_identifier`).

---

## 6. Erreurs

`LexError { message, span }`. Une erreur unique : caractère inattendu (`"Unexpected character: '$'"`). `tokenize` collecte **toutes** les erreurs et continue. Il retourne un `Err(Vec<LexError>)` non-vide dès qu'un caractère a échoué.

Les littéraux malformés (entier hors `i64`, escape inconnu, …) sont gérés par les callbacks `literals.rs` qui retournent `Result` ; `logos` les transforme automatiquement en erreur de lexing.

---

## 7. Intégration avec le pipeline

```
&str  ── axle_lexer::tokenize_with_source ──▶  Vec<SpannedToken>
                                                    │
                                                    ▼
                                          axle_parser::parse(...)
```

Le parser consomme via un `TokenCursor` (cf. 03-PARSER.md) qui requiert un EOF terminal — d'où l'injection systématique. Le parser ne re-lex jamais ; un round-trip `source → tokens → source` n'est pas un objectif.

`axle_lsp` utilise le même point d'entrée (`tokenize_with_source` + `SourceId` issu de son `SourceMap` interne) pour le surlignage et la navigation.

---

## 8. Tests

`crates/axle_lexer/src/lexer.rs` contient les tests unitaires. Couverture :

- Tokenization vide / single keyword.
- Skip de commentaires ligne et bloc.
- Erreur sur caractère invalide.
- Identifiers commençant par un keyword (`shared_data`).
- Comportement `!is` (3 cas : préservé, splitté, spans corrects).

Tests d'intégration sur les littéraux (formats numériques, escapes, doc-comments) sont à étendre dans `crates/axle_lexer/tests/` si besoin.

---

## 9. Critères de validation

- [ ] `cargo build -p axle_lexer` sans erreur.
- [ ] `cargo test -p axle_lexer` passe.
- [ ] Tous les keywords listés en §3 sont déclarés dans `token.rs`.
- [ ] Tous les `LexError` portent un `Span` non-vide.
- [ ] Aucune dépendance Cargo en dehors de `axle_diagnostics` + `logos`.
- [ ] R-02 respectée : aucune I/O, aucun état global mutable, aucun `process::exit`.

---

**Suite** → [02-AST.md](02-AST.md).
