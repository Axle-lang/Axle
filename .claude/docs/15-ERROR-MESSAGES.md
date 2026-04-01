# 15 — MESSAGES D'ERREUR & UX DÉVELOPPEUR

> **Destinataire** : Agent Claude Code
> **Objectif** : Garantir que CHAQUE erreur du compilateur Nexus est claire, utile et propose un fix. L'UX développeur est un différenciateur clé.
> **Prérequis** : Tous les modules d'analyse (04, 05)
> **Dépendance** : `ariadne = "0.4"` pour le rendu
> **Estimation** : En continu (à faire pour chaque module)

---

## SOMMAIRE

1. [Philosophie](#1-philosophie)
2. [Format standard](#2-format)
3. [Catalogue complet des erreurs](#3-catalogue)
4. [Implémentation avec ariadne](#4-implémentation)
5. [Hints et suggestions](#5-hints)
6. [Messages d'erreur multispan](#6-multispan)
7. [Exemples de rendu](#7-exemples)
8. [Critères de validation](#8-validation)

---

## 1. Philosophie

### Les 5 règles des erreurs Nexus

1. **Jamais de message technique brut** — pas de "expected Token::Semicolon, found Token::RBrace"
2. **Toujours un hint** — chaque erreur DOIT proposer une solution ou une direction
3. **Montrer le code** — toujours afficher la ligne problématique avec une flèche
4. **Un message = un problème** — pas de messages qui décrivent 3 choses à la fois
5. **Langage humain** — "Expected a semicolon after this statement" pas "Expected ;"

### Inspiration

- **Rust** : meilleur au monde pour les messages d'erreur
- **Elm** : langage naturel, suggestions concrètes
- **Swift** : fix-it avec le code exact à écrire

---

## 2. Format Standard

```
Error[E0203]: Type mismatch
  ┌─ src/main.nx:12:18
  │
12│     var x: i32 = "hello";
  │            ---   ^^^^^^^ found `string`
  │            │
  │            expected `i32`
  │
  = help: You can convert between types using `as`:
          var x: i32 = "hello".parseInt();
```

### Anatomie

```
Error[E0203]: {titre court}          ← Sévérité + code + résumé
  ┌─ {fichier}:{ligne}:{colonne}     ← Localisation
  │
{n}│     {ligne de code}              ← Contexte source
  │      {^^^^^^^^^^} {message}       ← Indication de la zone et message
  │
  = help: {suggestion concrète}       ← Hint actionnable
```

### Sévérités

```rust
pub enum Severity {
    Error,      // ❌ Bloque la compilation. Rouge.
    Warning,    // ⚠️ Compile mais suspect. Jaune.
    Info,       // ℹ️ Suggestion d'amélioration. Bleu.
}
```

---

## 3. Catalogue Complet des Erreurs

### Erreurs de syntaxe (E00xx)

| Code | Message | Hint |
|------|---------|------|
| E0001 | `Unexpected character '{c}'` | Did you mean...? |
| E0002 | `Unterminated string literal` | Add a closing `"` |
| E0003 | `Invalid number literal '{s}'` | Valid formats: 42, 0xFF, 0b1010, 3.14 |
| E0010 | `Expected ';' after statement` | Add `;` here |
| E0011 | `Expected closing '}'` | This `{` on line {n} is never closed |
| E0012 | `Expected closing ')'` | This `(` on line {n} is never closed |
| E0013 | `Expected type annotation after ':'` | Add a type: `var x: i32 = ...;` |
| E0014 | `Expected function body '{'` | Add `{ }` after the function signature |
| E0015 | `Unexpected token '{t}' in expression` | — |

### Erreurs sémantiques (E02xx)

| Code | Message | Hint |
|------|---------|------|
| E0200 | `Undefined variable '{name}'` | Did you mean '{suggestion}'? / Declare it with `var {name} = ...;` |
| E0201 | `Undefined function '{name}'` | Did you mean '{suggestion}'? / Available: {closest matches} |
| E0202 | `Undefined type '{name}'` | Did you mean '{suggestion}'? / Import it: `import { {name} } from "...";` |
| E0203 | `Type mismatch: expected '{exp}', found '{found}'` | Use `as` to cast / Change the type annotation |
| E0204 | `Function '{name}' expects {n} arguments, got {m}` | Signature: `{name}({params})` |
| E0205 | `'{name}' is already defined` | Previous definition at {location} |
| E0206 | `Unhandled exception '{type}'` | Either wrap in `try/catch` or add `throws {type}` to the function |
| E0207 | `Cannot assign to immutable variable '{name}'` | Declare with `var` instead of `immut` |
| E0208 | `Return type mismatch: expected '{exp}', found '{found}'` | Change the return type or the expression |
| E0209 | `Missing return statement in function '{name}'` | All paths must return a value of type '{type}' |
| E0210 | `Cannot use 'this' outside of a class` | `this` is only available in class methods |
| E0211 | `No field '{field}' on type '{type}'` | Available fields: {list} |
| E0212 | `No method '{method}' on type '{type}'` | Available methods: {list} |
| E0213 | `Generic type '{name}' expects {n} type arguments, got {m}` | Usage: `{name}<{params}>` |
| E0214 | `Type '{type}' does not implement '{interface}'` | Add `implements {interface}` or implement the required methods |
| E0215 | `Cannot infer type for '{name}'` | Add explicit type: `var {name}: TYPE = ...;` |
| E0216 | `break/continue outside of a loop` | These can only be used inside for/while/do-while |

### Erreurs de memory safety (E03xx)

| Code | Message | Hint |
|------|---------|------|
| E0300 | `Use after free: '{var}' was freed on line {n}` | Remove the `free()` call or don't use `{var}` after it |
| E0301 | `Double free: '{var}' is freed twice` | Remove one of the `free()` calls |
| E0302 | `Possible null pointer dereference` | Check for null first: `if ({var} != null) { ... }` |
| E0303 | `Data race: shared variable '{var}' accessed without lock` | Wrap in `synchronized(lock) { ... }` or use `atomic` |
| E0304 | `Index out of bounds: index {i} on array of size {n}` | Ensure index is within 0..{n-1} |
| E0305 | `Dangling pointer: local variable '{var}' returned as pointer` | Allocate on heap with `malloc` or return by value |

### Warnings (W0xxx)

| Code | Message | Hint |
|------|---------|------|
| W0001 | `Unused variable '{name}'` | Prefix with `_` to suppress: `var _{name}` |
| W0002 | `Unused import '{name}'` | Remove this import |
| W0003 | `Variable '{name}' shadows outer variable` | Use a different name to avoid confusion |
| W0004 | `Empty catch block for '{exception}'` | Handle or log the error, or add a comment |
| W0005 | `Unreachable code after return/throw` | Remove the unreachable code |
| W0006 | `malloc without matching free or defer` | Add `defer free({var});` after malloc |
| W0007 | `Variable '{name}' could be immut` | Change `var` to `immut` since it's never modified |

---

## 4. Implémentation avec ariadne

```rust
use ariadne::{Report, ReportKind, Label, Source, Color, Fmt};

pub fn render_error(error: &CompileError, source_map: &HashMap<String, String>) {
    let source = &source_map[&error.file];
    let start = error.span.start as usize;
    let end = error.span.end as usize;

    let mut report = Report::build(
        severity_to_report_kind(error.severity),
        &error.file,
        start,
    )
    .with_code(error.code.to_string())
    .with_message(&error.message);

    // Label principal
    report = report.with_label(
        Label::new((&error.file, start..end))
            .with_message(&error.label_message)
            .with_color(severity_to_color(error.severity)),
    );

    // Labels secondaires (pour les erreurs multispan)
    for secondary in &error.secondary_labels {
        report = report.with_label(
            Label::new((&secondary.file, secondary.start..secondary.end))
                .with_message(&secondary.message)
                .with_color(Color::Blue),
        );
    }

    // Hint
    if let Some(hint) = &error.hint {
        report = report.with_help(hint);
    }

    // Note additionnelle
    if let Some(note) = &error.note {
        report = report.with_note(note);
    }

    report
        .finish()
        .print((&error.file, Source::from(source)))
        .unwrap();
}

fn severity_to_report_kind(severity: Severity) -> ReportKind<'static> {
    match severity {
        Severity::Error => ReportKind::Error,
        Severity::Warning => ReportKind::Warning,
        Severity::Info => ReportKind::Advice,
    }
}

fn severity_to_color(severity: Severity) -> Color {
    match severity {
        Severity::Error => Color::Red,
        Severity::Warning => Color::Yellow,
        Severity::Info => Color::Blue,
    }
}
```

---

## 5. Hints et Suggestions

### Did-you-mean (Levenshtein distance)

```rust
/// Trouve le nom le plus proche dans une liste de candidats.
pub fn suggest_similar(name: &str, candidates: &[&str], max_distance: usize) -> Option<String> {
    candidates.iter()
        .map(|c| (c, levenshtein_distance(name, c)))
        .filter(|(_, d)| *d <= max_distance)
        .min_by_key(|(_, d)| *d)
        .map(|(c, _)| c.to_string())
}

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut dp = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() { dp[i][0] = i; }
    for j in 0..=b.len() { dp[0][j] = j; }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = if a[i-1] == b[j-1] { 0 } else { 1 };
            dp[i][j] = (dp[i-1][j] + 1)
                .min(dp[i][j-1] + 1)
                .min(dp[i-1][j-1] + cost);
        }
    }
    dp[a.len()][b.len()]
}
```

### Usage

```rust
// Dans le type checker
Err(CompileError {
    code: ErrorCode::E0200,
    message: format!("Undefined variable '{}'", name),
    hint: suggest_similar(name, &scope.all_variable_names(), 3)
        .map(|s| format!("Did you mean '{}'?", s)),
    ..
})
```

---

## 6. Messages Multispan

Pour les erreurs qui impliquent plusieurs emplacements :

```
Error[E0203]: Type mismatch in assignment
  ┌─ src/main.nx:5:18
  │
3 │ function add(a: i32, b: i32) : i32 {
  │                                 --- function returns `i32`
  ·
5 │     return "hello";
  │            ^^^^^^^ found `string`
  │
  = help: Change the return expression or the function return type
```

```rust
CompileError {
    code: ErrorCode::E0208,
    message: "Type mismatch in return".into(),
    span: return_expr_span,
    label_message: format!("found `{}`", found_type),
    secondary_labels: vec![
        SecondaryLabel {
            file: func_file.clone(),
            start: return_type_span.start,
            end: return_type_span.end,
            message: format!("function returns `{}`", expected_type),
        }
    ],
    hint: Some("Change the return expression or the function return type".into()),
    ..
}
```

---

## 7. Exemples de Rendu

### Unhandled exception

```
Error[E0206]: Unhandled exception `IOException`
  ┌─ src/main.nx:8:5
  │
6 │ function readData() : string throws IOException { ... }
  │                                      ----------- declared here
  ·
8 │     var data = readData();
  │                ^^^^^^^^^^ this can throw `IOException`
  │
  = help: Either handle it:
          try {
              var data = readData();
          } catch (IOException e) {
              // handle error
          }
          
          Or propagate it by adding `throws IOException` to this function.
```

### Data race

```
Warning[E0303]: Potential data race on `counter`
   ┌─ src/main.nx:3:1
   │
 3 │ shared var counter: i64 = 0;
   │ ^^^^^^^^^^^^^^^^^^^^^^^^ declared as `shared`
   ·
10 │     counter++;
   │     ^^^^^^^^^ accessed without lock
   │
   = help: Wrap the access in a synchronized block:
           synchronized (counterLock) {
               counter++;
           }
           
           Or use `atomic var counter` for simple increments.
```

### Use after free

```
Error[E0300]: Use after free
  ┌─ src/main.nx:12:5
  │
 8 │     var buf = malloc<u8>(1024);
  │         --- allocated here
  ·
10 │     free(buf);
  │     ^^^^^^^^^ freed here
  ·
12 │     buf[0] = 42;
  │     ^^^^^^^^^^^ used after free
  │
  = help: Remove the free() or don't use `buf` after freeing it.
          Consider using `defer free(buf);` instead of explicit free.
```

---

## 8. Critères de Validation

- [ ] CHAQUE code d'erreur (E0xxx, W0xxx) a un message clair en anglais
- [ ] CHAQUE erreur affiche le contexte source avec la ligne et la flèche
- [ ] CHAQUE erreur a un hint ou une suggestion
- [ ] Les "did you mean" utilisent la distance de Levenshtein
- [ ] Les erreurs multispan affichent correctement les deux emplacements
- [ ] Les erreurs sont colorées (rouge/jaune/bleu) en terminal
- [ ] Les erreurs sont désactivables par code (`--lint W0003=off`)
- [ ] Le mode `--no-color` produit un output lisible sans couleurs
- [ ] 0 message d'erreur contient du jargon interne du compilateur
- [ ] Les erreurs de type affichent les types de manière lisible (`i32` pas `NexusType::I32`)
