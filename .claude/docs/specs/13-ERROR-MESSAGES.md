# 13 — MESSAGES D'ERREUR & UX DÉVELOPPEUR

> **Destinataire** : Agent Claude Code
> **Objectif** : Garantir que CHAQUE erreur du compilateur Axle est claire, utile et propose un fix. L'UX développeur est un différenciateur clé.
> **Prérequis** : Tous les modules d'analyse (04, 05)
> **Dépendance** : `ariadne = "0.4"` pour le rendu coloré
> **Estimation** : En continu — à enrichir pour chaque nouveau module

---

## SOMMAIRE

1. [Philosophie](#1-philosophie)
2. [Format standard](#2-format-standard)
3. [Catalogue complet des erreurs](#3-catalogue)
4. [Implémentation avec ariadne](#4-implémentation)
5. [Hints et suggestions Did-you-mean](#5-did-you-mean)
6. [Messages multispan](#6-messages-multispan)
7. [Exemples de rendu](#7-exemples)
8. [Critères de validation](#8-validation)

---

## 1. Philosophie

### Les 5 règles

1. **Jamais de message technique brut** — pas de "expected Token::Semicolon, found Token::RBrace"
2. **Toujours un hint** — chaque erreur DOIT proposer une solution ou une direction
3. **Montrer le code** — toujours afficher la ligne problématique avec une flèche
4. **Un message = un problème** — pas de messages qui décrivent 3 choses à la fois
5. **Langage humain** — "Expected a `;` after this statement" pas "Expected ;"

### Inspiration

- **Rust** : meilleur au monde pour les messages d'erreur
- **Elm** : langage naturel, suggestions concrètes
- **Swift** : fix-it avec le code exact à écrire

---

## 2. Format Standard

```
error[E0210]: Type mismatch
  ┌─ src/main.axle:12:18
  │
12│     int x = "hello";
  │             ^^^^^^^ found `string`, expected `int`
  │
  = help: Use an integer literal: int x = 42;
```

### Anatomie

```
error[E0210]: {titre court}              ← Sévérité + code + résumé
  ┌─ {fichier}:{ligne}:{colonne}         ← Localisation
  │
{n}│     {ligne de code}                 ← Contexte source
  │      {^^^^^^^^^^} {message}          ← Zone + message inline
  │
  = help: {suggestion concrète}          ← Hint actionnable
```

### Sévérités

```rust
pub enum Severity {
    Error,    // Bloque la compilation. Rouge.    (error[Exxxx])
    Warning,  // Compile mais suspect. Jaune.     (warning[Wxxxx])
    Info,     // Suggestion d'amélioration. Bleu. (info[Wxxxx])
}
```

---

## 3. Catalogue Complet des Erreurs

### Erreurs lexer (E000x)

| Code | Message | Hint |
|------|---------|------|
| E0001 | `Unexpected character '{c}'` | Remove or replace it |
| E0002 | `Unterminated string literal` | Add a closing `"` |
| E0003 | `Invalid number literal '{s}'` | Valid formats: `42`, `42L`, `0xFF`, `0b1010`, `3.14` |

### Erreurs parser (E001x)

| Code | Message | Hint |
|------|---------|------|
| E0010 | `Expected ';' after statement` | Add `;` here |
| E0011 | `Expected closing '}'` | This `{` on line {n} is never closed |
| E0012 | `Expected closing ')'` | This `(` on line {n} is never closed |
| E0013 | `Expected a type` | Add a type name: `int`, `string`, `User`, etc. |
| E0014 | `Expected function body '{'` | Add `{ }` after the function signature |
| E0015 | `Unexpected token '{t}'` | — |
| E0104 | `Primitive type '{t}' cannot be nullable` | Primitives are never null. Use a wrapper class: `Integer?` instead of `int?` |

### Erreurs sémantiques (E02xx)

| Code | Message | Hint |
|------|---------|------|
| E0200 | `Undefined variable '{name}'` | Did you mean `{suggestion}`? / Declare it: `Type {name} = ...;` |
| E0201 | `Undefined function '{name}'` | Did you mean `{suggestion}`? / Check imports |
| E0202 | `Undefined type '{name}'` | Did you mean `{suggestion}`? / Import it: `import { {name} } from "...";` |
| E0203 | `'{name}' is already defined in this scope` | Previous definition at line {n} |
| E0210 | `Type mismatch: expected '{exp}', found '{found}'` | Use a cast: `{expr} as {exp}` / Change the type |
| E0211 | `Function '{name}' expects {n} arguments, got {m}` | Signature: `{name}({params})` |
| E0212 | `Function '{name}' is not callable` | It's a variable, not a function |
| E0213 | `No field '{field}' on type '{type}'` | Available fields: {list} |
| E0214 | `No method '{method}' on type '{type}'` | Available methods: {list} |
| E0215 | `Return type mismatch: expected '{exp}', found '{found}'` | Change the return expression or the function return type |
| E0216 | `Missing return statement in function '{name}'` | All code paths must return a value of type `{type}` |
| E0217 | `break/continue used outside of a loop` | Only valid inside `for`/`while`/`do-while` |
| E0218 | `'this' used outside of a class` | `this` is only available in class methods |
| E0219 | `Cannot use 'super' here` | Only valid in constructors and overriding methods |
| E0220 | `Cannot assign null to non-nullable type '{type}'` | Declare as `{type}?` to allow null |
| E0221 | `Nullable variable '{name}' accessed without null check` | Wrap in `if ({name} != null) { ... }` or use `{name}?.field` |
| E0222 | `Safe navigation (?.) used on non-nullable type '{type}'` | The type is never null, remove the `?` |
| E0230 | `Cannot reassign final variable '{name}'` | Remove `final` or use a different variable |
| E0231 | `Cannot assign to const '{name}'` | `const` values are compile-time immutable |
| E0240 | `Cannot spawn async function '{name}'` | `spawn` is for sync functions. Use `await {name}(...)` instead |
| E0241 | `'await' used outside of an async function` | Add `async` to this function: `async void {name}()` |
| E0242 | `'await' used outside of any function` | `await` must be inside an `async` function |
| E0243 | `'await' on Future<T> (not AsyncFuture<T>)` | Use `f.get()` instead — `Future<T>` is produced by `spawn`, not `async` |
| E0244 | `'.get()' on AsyncFuture<T> (not Future<T>)` | Use `await f` inside an `async` function |
| E0245 | `Async function '{name}' called from sync context` | Add `async` to this function, or wrap in `spawn` to get a Future |
| E0260 | `Unhandled checked exception '{type}'` | Wrap in `try/catch` or add `throws {type}` to this function |

### Erreurs safety (E03xx)

| Code | Message | Hint |
|------|---------|------|
| E0300 | `Use after free: '{var}' was freed on line {n}` | Remove the `free()` call or stop using `{var}` after it |
| E0301 | `Double free: '{var}' is freed twice` | Remove one of the `free()` calls. Consider `defer free({var})` |
| E0302 | `Potential null pointer dereference` | Check for null first: `if ({var} != null) { ... }` |
| E0303 | `Data race: shared variable '{var}' written without lock` | Wrap in `synchronized { ... }` or use `atomic` |
| E0304 | `Index out of bounds: index {i} on array of size {n}` | Valid indices: 0..{n-1} |

### Warnings (W0xxx)

| Code | Sévérité | Message | Hint |
|------|----------|---------|------|
| W0001 | Warning | `Unused variable '{name}'` | Prefix with `_` to suppress: `_{name}` |
| W0002 | Warning | `Unused import '{name}'` | Remove this import |
| W0003 | Warning | `Variable '{name}' shadows outer variable` | Use a different name |
| W0004 | Warning | `Empty catch block for '{exception}'` | Handle or log the error |
| W0005 | Warning | `Unreachable code after return/throw/break` | Remove the dead code |
| W0006 | Warning | `malloc without matching free or defer` | Add `defer free({var});` after malloc |
| W0007 | Info | `Variable '{name}' could be final` | Change to `final` since it's never reassigned |

---

## 4. Implémentation avec ariadne

### Structure CompileError

```rust
// Dans axle_common/src/errors.rs

#[derive(Debug, Clone)]
pub struct CompileError {
    pub code:      ErrorCode,
    pub severity:  Severity,
    pub file:      String,
    pub span:      Span,
    pub message:   String,            // Résumé (titre)
    pub label:     String,            // Message inline sous la flèche
    pub hint:      Option<String>,    // = help: ...
    pub note:      Option<String>,    // = note: ...
    pub secondary: Vec<SecondaryLabel>, // Labels supplémentaires (multispan)
}

#[derive(Debug, Clone)]
pub struct SecondaryLabel {
    pub file:    String,
    pub span:    Span,
    pub message: String,
}
```

### Rendu avec ariadne

```rust
use ariadne::{Report, ReportKind, Label, Source, Color, Fmt};

pub fn render_errors(errors: &[CompileError], sources: &HashMap<String, String>) {
    for error in errors {
        render_error(error, sources);
    }
}

pub fn render_error(error: &CompileError, sources: &HashMap<String, String>) {
    let source = match sources.get(&error.file) {
        Some(s) => s,
        None    => return,
    };

    let start = error.span.start as usize;
    let end   = error.span.end as usize;

    let mut report = Report::build(
        match error.severity {
            Severity::Error   => ReportKind::Error,
            Severity::Warning => ReportKind::Warning,
            Severity::Info    => ReportKind::Advice,
        },
        &error.file,
        start,
    )
    .with_code(format!("{:?}", error.code))
    .with_message(&error.message);

    // Label principal
    report = report.with_label(
        Label::new((&error.file, start..end))
            .with_message(&error.label)
            .with_color(match error.severity {
                Severity::Error   => Color::Red,
                Severity::Warning => Color::Yellow,
                Severity::Info    => Color::Blue,
            }),
    );

    // Labels secondaires (multispan)
    for secondary in &error.secondary {
        let sec_start = secondary.span.start as usize;
        let sec_end   = secondary.span.end as usize;
        report = report.with_label(
            Label::new((&secondary.file, sec_start..sec_end))
                .with_message(&secondary.message)
                .with_color(Color::Blue),
        );
    }

    // Hint
    if let Some(hint) = &error.hint {
        report = report.with_help(hint);
    }

    // Note
    if let Some(note) = &error.note {
        report = report.with_note(note);
    }

    report
        .finish()
        .print((&error.file, Source::from(source)))
        .unwrap();
}
```

### Constructeurs d'erreurs

Pour chaque code d'erreur, un constructeur dédié dans `axle_common` :

```rust
impl CompileError {
    pub fn type_mismatch(file: &str, span: Span, expected: &AxleType, found: &AxleType) -> Self {
        let expected_str = axle_type_display(expected);
        let found_str    = axle_type_display(found);
        Self {
            code:     ErrorCode::E0210,
            severity: Severity::Error,
            file:     file.into(),
            span,
            message:  format!("Type mismatch"),
            label:    format!("expected `{}`, found `{}`", expected_str, found_str),
            hint:     Some(format!("Change the expression to type `{}` or update the type annotation", expected_str)),
            note:     None,
            secondary: vec![],
        }
    }

    pub fn undefined_variable(file: &str, span: Span, name: &str, candidates: &[&str]) -> Self {
        let hint = suggest_similar(name, candidates, 3)
            .map(|s| format!("Did you mean `{}`?", s))
            .unwrap_or_else(|| format!("Declare it first: `Type {} = ...;`", name));
        Self {
            code:     ErrorCode::E0200,
            severity: Severity::Error,
            file:     file.into(),
            span,
            message:  format!("Undefined variable '{}'", name),
            label:    "not found in this scope".into(),
            hint:     Some(hint),
            note:     None,
            secondary: vec![],
        }
    }

    pub fn null_assigned_to_non_nullable(file: &str, span: Span, type_name: &str) -> Self {
        Self {
            code:     ErrorCode::E0220,
            severity: Severity::Error,
            file:     file.into(),
            span,
            message:  format!("Cannot assign null to non-nullable type `{}`", type_name),
            label:    "null here".into(),
            hint:     Some(format!("Declare as `{}?` to allow null, or provide a non-null value", type_name)),
            note:     Some("Primitives (int, long, boolean, etc.) can never be null in Axle".into()),
            secondary: vec![],
        }
    }

    pub fn spawn_on_async(file: &str, span: Span, func_name: &str) -> Self {
        Self {
            code:     ErrorCode::E0240,
            severity: Severity::Error,
            file:     file.into(),
            span,
            message:  format!("Cannot spawn async function '{}'", func_name),
            label:    format!("'{}' is async", func_name),
            hint:     Some(format!("Use `await {}(...)` inside an async function instead", func_name)),
            note:     Some("spawn is for CPU-bound sync functions. await is for I/O-bound async functions.".into()),
            secondary: vec![],
        }
    }

    pub fn unhandled_exception(
        file: &str, span: Span, exception: &str,
        func_decl_file: &str, func_decl_span: Span, func_name: &str
    ) -> Self {
        Self {
            code:     ErrorCode::E0260,
            severity: Severity::Error,
            file:     file.into(),
            span,
            message:  format!("Unhandled exception `{}`", exception),
            label:    format!("this call can throw `{}`", exception),
            hint:     Some(format!(
                "Either wrap in try/catch:\n    try {{\n        {func_name}(...);\n    }} catch ({exception} e) {{\n        // handle\n    }}\n\nOr add `throws {exception}` to this function."
            )),
            secondary: vec![SecondaryLabel {
                file:    func_decl_file.into(),
                span:    func_decl_span,
                message: format!("`{}` declared here", exception),
            }],
            note: None,
        }
    }
}
```

---

## 5. Did-you-mean (Levenshtein)

```rust
/// Trouve le nom le plus proche dans une liste de candidats.
/// Utilisé pour E0200 (var), E0201 (fn), E0202 (type).
pub fn suggest_similar(query: &str, candidates: &[&str], max_distance: usize) -> Option<String> {
    candidates.iter()
        .map(|c| (*c, levenshtein(query, c)))
        .filter(|(_, d)| *d <= max_distance && *d > 0)
        .min_by_key(|(_, d)| *d)
        .map(|(c, _)| c.to_string())
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (m, n) = (a.len(), b.len());
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in 0..=m { dp[i][0] = i; }
    for j in 0..=n { dp[0][j] = j; }
    for i in 1..=m {
        for j in 1..=n {
            let cost = if a[i-1] == b[j-1] { 0 } else { 1 };
            dp[i][j] = (dp[i-1][j] + 1).min(dp[i][j-1] + 1).min(dp[i-1][j-1] + cost);
        }
    }
    dp[m][n]
}
```

**Usage dans axle_sema :**

```rust
// Dans check_expression, branche Identifier
Err(CompileError::undefined_variable(
    file, span, name,
    &self.symbols.all_variable_names().iter()
        .map(|s| s.as_str()).collect::<Vec<_>>(),
))
```

---

## 6. Messages Multispan

Pour les erreurs impliquant plusieurs endroits dans le code.

### Type mismatch avec déclaration

```rust
CompileError {
    code:    ErrorCode::E0215,
    message: "Return type mismatch".into(),
    file:    file.into(),
    span:    return_expr_span,
    label:   format!("found `{}`", found_type),
    hint:    Some("Change the return expression or update the function's return type".into()),
    secondary: vec![SecondaryLabel {
        file:    file.into(),
        span:    return_type_decl_span,
        message: format!("function declared to return `{}`", expected_type),
    }],
    ..
}
```

### Exception non catchée avec déclaration

```rust
CompileError {
    secondary: vec![SecondaryLabel {
        file:    func_file.into(),
        span:    throws_span,        // Span du `throws IOException` dans la signature
        message: "declared here".into(),
    }],
    ..
}
```

---

## 7. Exemples de Rendu

### E0220 — Null assigné à un primitif

```
error[E0220]: Cannot assign null to non-nullable type `int`
  ┌─ src/main.axle:5:9
  │
5 │     int x = null;
  │         ----^^^^
  │         │   │
  │         │   null here
  │         type `int` declared here
  │
  = help: Declare as `int?` to allow null, or provide a non-null value
  = note: Primitives (int, long, boolean, etc.) can never be null in Axle
```

### E0260 — Exception non gérée

```
error[E0260]: Unhandled exception `IOException`
  ┌─ src/main.axle:8:18
  │
6 │ string readFile(string path) throws IOException { ... }
  │                               ------            declared here
 ···
8 │     string content = readFile("data.txt");
  │                      ^^^^^^^^^^^^^^^^^^^^ this call can throw `IOException`
  │
  = help: Either wrap in try/catch:
              try {
                  readFile("data.txt");
              } catch (IOException e) {
                  // handle
              }

          Or add `throws IOException` to this function.
```

### E0240 — spawn sur une fonction async

```
error[E0240]: Cannot spawn async function 'fetchData'
  ┌─ src/main.axle:12:28
  │
10│ async string fetchData(string url) { ... }
  │                                         'fetchData' is async
 ···
12│     Future<string> f = spawn fetchData(url);
  │                              ^^^^^^^^^^^^^^ 'fetchData' is async
  │
  = help: Use `await fetchData(url)` inside an async function instead
  = note: spawn is for CPU-bound sync functions. await is for I/O-bound async functions.
```

### E0300 — Use after free

```
error[E0300]: Use after free
  ┌─ src/main.axle:12:5
  │
 8│     ptr<int> buf = malloc<int>(1024);
  │              --- allocated here
 ···
10│     free(buf);
  │     ^^^^^^^^^ freed here
 ···
12│     buf[0] = 42;
  │     ^^^^^^^^^^^ used after free
  │
  = help: Remove the free() call, or stop using `buf` after freeing it.
          Consider using `defer free(buf);` right after malloc instead.
```

### W0001 — Variable non utilisée

```
warning[W0001]: Unused variable 'total'
  ┌─ src/main.axle:15:9
  │
15│     int total = computeSum(data);
  │         ^^^^^ variable is never used
  │
  = help: Prefix with `_` to suppress this warning: `int _total = ...`
          Or remove the variable if it's not needed.
```

### E0104 — Primitif nullable

```
error[E0104]: Primitive type `int` cannot be nullable
  ┌─ src/main.axle:3:5
  │
3 │     int? x = null;
  │     ^^^^ `int` is a primitive — it can never be null
  │
  = help: Use a wrapper class if you need an optional integer: `Integer? x = null;`
  = note: Nullable types are only available for objects and pointers in Axle.
```

---

## 8. Critères de Validation

- [ ] CHAQUE code d'erreur (E0xxx, W0xxx) a un message en langage humain (pas de jargon interne)
- [ ] CHAQUE erreur affiche la ligne source avec flèche et position
- [ ] CHAQUE erreur a un `hint` ou `note` actionnable
- [ ] Les "did you mean" utilisent la distance de Levenshtein (max 3)
- [ ] Les erreurs multispan (E0260, E0300) affichent correctement les deux emplacements
- [ ] Les types sont affichés lisiblement : `int`, `User?`, `Future<string>` — jamais `AxleType::Int`
- [ ] E0220 mentionne explicitement que les primitifs ne peuvent pas être null
- [ ] E0240 explique la différence spawn vs await
- [ ] E0104 (`int?`) propose `Integer?` comme alternative
- [ ] Mode `--no-color` produit un output sans séquences ANSI
- [ ] Les warnings peuvent être configurés dans `axle.config.json`
- [ ] Les erreurs sont collectées en batch (pas fail-fast brutal)
- [ ] 0 message d'erreur contient du jargon Rust ou interne du compilateur
