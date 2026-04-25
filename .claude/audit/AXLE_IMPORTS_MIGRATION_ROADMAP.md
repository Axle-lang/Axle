# Roadmap — migration du système d'imports TS-like vers Rust-like

> **STATUS: COMPLETED.** All 6 phases landed. The `import { X } from "…";`
> syntax is retired; `use a::b::{X, Y};` is the only supported shape.
> Infrastructure verified: `Use` token in `axle_lexer`, `UseDecl` /
> `UseTree` in `axle_ast::declaration::use_decl`, `parse_use` in
> `axle_parser::declarations::use_decl`, `on_use` handler in
> `axle_sema::hir_builder::passes`, `ERR_IMPORT_RETIRED` diagnostic with
> rewrite hint for bare `import` tokens, all `.axle` samples migrated,
> stdlib modules use the new syntax. Document kept for the grammar
> reference below — the migration plan itself is historical.

**Objectif** : remplacer `import { X } from "std/io";` par `use std::io::{X};` (syntaxe Rust-like avec `use` + paths `::`), aligner l'implémentation sur la syntaxe, éliminer trois dettes techniques connexes.

---

## Sommaire

1. [Motivation — rappel](#1-motivation--rappel)
2. [État actuel — ce qui existe](#2-état-actuel--ce-qui-existe)
3. [État cible — à quoi ça ressemblera](#3-état-cible--à-quoi-ça-ressemblera)
4. [Grammaire cible détaillée](#4-grammaire-cible-détaillée)
5. [Phases de migration](#5-phases-de-migration)
6. [Impact sur les autres couches](#6-impact-sur-les-autres-couches)
7. [Critères d'acceptation](#7-critères-dacceptation)
8. [Risques et mitigations](#8-risques-et-mitigations)
9. [Ce qui est hors scope](#9-ce-qui-est-hors-scope)
10. [Budget et calendrier indicatif](#10-budget-et-calendrier-indicatif)

---

## 1. Motivation — rappel

La syntaxe actuelle `import { X } from "std/io";` suggère un système de modules namespacé. L'implémentation est en réalité un **flat namespace avec alias** :

- `imp.source` (`"std/io"`) n'est **jamais consulté** par sema — seulement `item.name` est utilisé (cf. `hir_builder/mod.rs:197`, `passes.rs:373-379`).
- `stdlib_class::synthesize` cherche le symbole via `find_class_any_module(&item.name)` qui scanne **tous** les modules stdlib confondus.
- Écrire `import { AtomicInteger } from "std/garbage/path";` fonctionne identiquement à `from "std/concurrent"`. Aucune validation.

La syntaxe ment sur le comportement. Trois conséquences DX directes :

1. **LSP dégradé** — la complétion (`completion.rs:38-63`) propose tous les symboles stdlib de tous les modules, même non importés. Pas de navigation par module (`io::` ne déclenche rien puisqu'il n'existe pas syntaxiquement).
2. **Collisions mal gérées** — deux modules exportant `flush` obligent à inventer manuellement des alias (`io_flush`, `net_flush`). Pas de convention canonique.
3. **Incohérence interne** — Axle utilise déjà `::` pour `Color::Red` (enum), `Class::__ctor` (ctor interne), `naming::QUALIFIED_SEP = "::"`. L'import TS-like est l'unique endroit qui introduit le style `"string/path"`.

Le passage à Rust-like :
- **Rend la syntaxe honnête** vis-à-vis du backend (qui est déjà flat + alias).
- **Débloque le LSP** : la complétion devient naturellement path-aware.
- **Aligne avec le reste du langage** : un seul séparateur `::` partout.
- **Résout gratuitement §3.13 de l'audit** (lookup O(M×F) → lookup ciblé par path).

Pour l'argumentation complète, voir la conversation précédente §DX axe par axe.

---

## 2. État actuel — ce qui existe

### 2.1 Syntaxe parsée aujourd'hui

```axle
import { println, exit } from "std/io";
import { println as log } from "std/io";
export { foo, bar as baz };
```

### 2.2 Infrastructure déjà en place qu'on réutilise

| Composant | Emplacement | État | Réutilisation |
|---|---|---|---|
| Token `::` (`ColonColon`) | `axle_lexer/src/token.rs:251` | ✅ Existe | Telle quelle |
| Token `As` | `axle_lexer/src/token.rs:152` | ✅ Existe | Telle quelle |
| `naming::QUALIFIED_SEP = "::"` | `axle_hir/src/naming.rs:13` | ✅ Existe | Telle quelle |
| `stdlib_symbol::mangle(module, name)` | `axle_common/src/abi.rs:38` | ✅ Existe | Telle quelle |
| `StdlibMetadata::lookup_function/type/class` | `axle_hir/src/stdlib_metadata.rs:132-147` | ✅ Existe mais O(M×F) | Optimisé par la migration |
| Table `imports_by_name: HashMap<alias, String>` | `SemaCtx.naming` | ✅ Existe (flat) | Remplacée par `imports_by_name: HashMap<alias, QualifiedName>` |
| `HirCallTarget::Import(ImportId)` | `axle_hir/src/expr.rs` | ✅ Existe, peu utilisé | Peut disparaître |
| Prélude (symboles auto-importés) | `axle_stdlib/axle/prelude.toml` | ✅ Existe | Telle quelle |

### 2.3 Ce qu'il faut construire

| Composant | Emplacement | État |
|---|---|---|
| Token `Use` | `axle_lexer/src/token.rs` | À ajouter |
| AST `UseDecl { path: Vec<String>, tree: UseTree }` | `axle_ast/src/declaration/use_decl.rs` | À créer |
| `parse_use` dans le parser | `axle_parser/src/declarations/use_decl.rs` | À créer |
| Sema : résolution de path | `axle_sema/src/hir_builder/passes.rs` on_use | À créer (remplace on_import) |
| LSP : complétion après `::` | `axle_lsp/src/completion.rs` | À créer (path-aware branch) |
| Messages d'erreur `E0021` / `E0022` | `axle_sema/src/error.rs` | À ajouter |

### 2.4 Samples `.axle` à migrer

- 7 fichiers avec `import` actif dans `tests/samples/` (+ 2 dans `pending_features/local_imports/` qui ne compilent pas aujourd'hui)
- 3 fichiers avec `export` actif dans `tests/samples/`
- 5 modules stdlib `.axle` dans `axle_stdlib/axle/` (pas d'import entre modules stdlib — chacun est auto-suffisant)

Total migration : **~10 fichiers `.axle`**, régex pour 90% du travail.

---

## 3. État cible — à quoi ça ressemblera

### 3.1 Import simple

```axle
// Avant
import { println } from "std/io";
println("hello");

// Après
use std::io::println;
println("hello");
```

### 3.2 Import de plusieurs symboles

```axle
// Avant
import { println, eprintln, exit } from "std/io";

// Après
use std::io::{println, eprintln, exit};
```

### 3.3 Alias

```axle
// Avant
import { println as log } from "std/io";

// Après
use std::io::println as log;
```

### 3.4 Import de module (path au call site)

**Nouvelle capacité non disponible en TS-like** :

```axle
use std::io;
use std::system;

fn main() : void {
    io::println("start");       // path qualifié au call site
    system::sleep(100);
    io::exit(0);
}
```

### 3.5 Import mixte (une seule directive pour plusieurs modules)

```axle
// Avant — impossible en une ligne
import { println } from "std/io";
import { sleep } from "std/system";

// Après
use std::{io::println, system::sleep};
```

### 3.6 Exports — inchangés

```axle
fn internalFoo() : void { }
fn internalBar() : void { }
export { internalFoo as publicFoo, internalBar };
```

L'export garde sa syntaxe actuelle pour cette itération. Le redesign des exports (pub/private, visibilité inter-module) est une initiative séparée non couverte par cette roadmap.

---

## 4. Grammaire cible détaillée

Spec BNF minimale de la nouvelle directive `use` :

```
use_decl      ::= "use" use_path ";"

use_path      ::= path_segment ("::" path_segment)* use_tail?

path_segment  ::= IDENT                              // "std", "io", "Vec"

use_tail      ::= "::" use_tree
                | "as" IDENT                         // alias au niveau feuille
                | (nothing)                          // import du module entier

use_tree      ::= "{" use_item ("," use_item)* ","? "}"   // groupe
                | IDENT ("as" IDENT)?                     // simple item
                | "*"                                     // glob (Phase 4, optionnel)

use_item      ::= IDENT ("as" IDENT)?
                | IDENT "::" use_tree                    // nested group
```

### Exemples parsables valides

```axle
use std::io;                                              // module seul
use std::io::println;                                     // leaf
use std::io::println as log;                              // leaf + alias
use std::io::{println, eprintln};                         // groupe
use std::io::{println, eprintln as err};                  // groupe + alias sur un item
use std::{io, system};                                    // modules multiples
use std::{io::println, system::sleep};                    // leafs multiples nested
use std::{io::{println, eprintln}, system::{sleep, now}}; // imbrication profonde
```

### Exemples parsables invalides (diagnostics attendus)

```axle
use std.io::println;           // erreur syntaxe : "." au lieu de "::"
use "std/io"::println;         // erreur syntaxe : string literal interdit
use std::io::{};               // erreur syntaxe : groupe vide
use std::io::println::foo;     // erreur sema : println n'est pas un module
use std::garbage::something;   // erreur sema E0021 : module inexistant
```

### Décisions conservatrices pour la Phase 1

- **Pas de `super::`**, pas de `self::`, pas de `crate::` — Axle n'a pas encore de hiérarchie de modules utilisateur. À introduire avec les imports locaux.
- **Pas de glob `*`** à la Phase 1. Ajoutable en Phase 4 si demandé. Rust lui-même décourage les globs sauf dans `tests` et `prelude`.
- **Pas de visibilité `pub use`** — tous les `use` sont privés au fichier. Le redesign `export/pub` sera une initiative séparée.

---

## 5. Phases de migration

6 phases, séquentielles. Chaque phase est testable indépendamment.

### Phase 1 — Infrastructure lexer + AST (0.5 jour)

**Objectif** : poser les primitives sans toucher au parser ni au sema.

| Étape | Fichier | Action |
|---|---|---|
| 1.1 | `axle_lexer/src/token.rs` | Ajouter `#[token("use")] Use,` à côté des autres KEYWORDS MODULES |
| 1.2 | `axle_lexer/tests/programs.rs` | Ajouter un test tokenisant `use std::io::{println};` |
| 1.3 | `axle_ast/src/declaration/use_decl.rs` (nouveau) | Créer `UseDecl`, `UsePath`, `UseTree`, `UseItem` avec `derive(Debug, Clone)` |
| 1.4 | `axle_ast/src/declaration/mod.rs` | Ajouter `Use(UseDecl)` à `DeclarationKind`, re-exporter les types |
| 1.5 | `axle_ast/src/visitor/mod.rs` | Ajouter `fn visit_use(&mut self, _: &UseDecl) {}` |
| 1.6 | `axle_ast/src/visitor/walk_declarations.rs` | Ajouter l'arm `DeclarationKind::Use(u) => visitor.visit_use(u)` |

**Forme concrète de `UseDecl`** :

```rust
// axle_ast/src/declaration/use_decl.rs
use axle_common::Span;

#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<PathSegment>,   // [“std”, “io”] pour `use std::io::...`
    pub tree: UseTree,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct PathSegment {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum UseTree {
    /// `use std::io;` — le dernier segment EST la cible (import du module).
    Module,
    /// `use std::io::println;` ou `use std::io::println as log;`
    Leaf { name: String, alias: Option<String>, span: Span },
    /// `use std::io::{a, b::c, d as e};`
    Group(Vec<UseItem>),
}

#[derive(Debug, Clone)]
pub enum UseItem {
    /// `println` ou `println as log` dans un groupe
    Leaf { name: String, alias: Option<String>, span: Span },
    /// Sub-path : `io::{println, eprintln}` dans `use std::{io::{...}};`
    Nested { segment: PathSegment, tree: UseTree },
}
```

**Critère de fin** : `cargo build -p axle_ast` passe, tests de tokenisation verts.

---

### Phase 2 — Parser (1 jour)

**Objectif** : transformer un token stream en `UseDecl`. L'ancien `parse_import` reste actif en parallèle (coexistence temporaire).

| Étape | Fichier | Action |
|---|---|---|
| 2.1 | `axle_parser/src/declarations/use_decl.rs` (nouveau) | Implémenter `parse_use` |
| 2.2 | `axle_parser/src/declarations/mod.rs:148-151` | Ajouter arm `Token::Use => self.parse_use()?` |
| 2.3 | `axle_parser/src/messages.rs` | Ajouter les constantes d'erreur (cf. ci-dessous) |
| 2.4 | `axle_parser/tests/` | Ajouter `use_decl_tests.rs` avec 12-15 cas (simple, groupe, alias, nested, erreurs) |

**Messages d'erreur à ajouter** :

```rust
// axle_parser/src/messages.rs
pub const ERR_USE_EXPECTED_IDENT: &str = "Expected identifier after `::` in use path";
pub const ERR_USE_EMPTY_GROUP: &str = "Empty `{}` in use group";
pub const ERR_USE_EXPECTED_COLONS: &str = "Expected `::` between path segments";
pub const ERR_USE_TRAILING_COLONS: &str = "Trailing `::` without identifier";
```

**Algorithme `parse_use` (pseudo-code)** :

```
expect(Use)
segments = []
loop:
    ident = expect_identifier()
    segments.push(PathSegment { ident, span })
    if match(ColonColon):
        if peek() == LBrace:
            tree = Group(parse_group())
            break
        // sinon continuer le path
    elif match(As):
        alias = expect_identifier()
        tree = Leaf { name: segments.pop().name, alias: Some(alias), span }
        break
    else:
        // fin — le dernier segment est soit un leaf soit un module
        last = segments.pop()
        tree = if is_likely_module(last) { Module } else { Leaf { name: last.name, alias: None, span } }
        break
expect(Semicolon)
return UseDecl { path: segments, tree, span }
```

Note : la distinction `Module` vs `Leaf { alias: None }` au dernier segment ne peut pas se faire au parse time — sema le résoudra. **Décision** : toujours créer `Leaf { alias: None }` au parser, laisser sema décider si c'est un module ou un symbole. Simplifie le parser, complexifie à peine le sema.

**Critère de fin** : `cargo test -p axle_parser` passe, nouveaux tests `use_decl_tests.rs` verts, anciens tests `import_tests.rs` toujours verts (coexistence).

---

### Phase 3 — Sema (2 jours, cœur de la migration)

**Objectif** : résoudre les `use` contre `StdlibMetadata`, remplir `imports_by_name` avec des paths qualifiés.

| Étape | Fichier | Action |
|---|---|---|
| 3.1 | `axle_sema/src/hir_builder/ctx.rs` | Changer `imports_by_name: HashMap<String, String>` → `HashMap<String, QualifiedName>` |
| 3.2 | `axle_sema/src/hir_builder/mod.rs:191-200` | Renommer `synthesize_imports` → `synthesize_use_decls`, itérer sur `DeclarationKind::Use` |
| 3.3 | `axle_sema/src/hir_builder/use_resolution.rs` (nouveau) | Walker qui flatten un `UseDecl` en liste de `(alias, QualifiedName)` |
| 3.4 | `axle_sema/src/hir_builder/passes.rs` | Renommer `on_import` → `on_use`, consommer la liste flatten |
| 3.5 | `axle_sema/src/hir_builder/stdlib_class.rs` | Remplacer `find_class_any_module` par `lookup_class(path, name)` direct |
| 3.6 | `axle_sema/src/hir_builder/expr/calls.rs:39-50` | Résolution de call : consulter `imports_by_name[alias].module` et `.name` |
| 3.7 | `axle_sema/src/error.rs` | Ajouter `E0021` (unknown module path) et `E0022` (symbol not found in module) |
| 3.8 | `axle_sema/src/hir_builder/expr/scoped_path.rs` | Gérer `io::println(...)` — résolution d'un scoped call |

**Algorithme flatten `UseDecl`** (dans `use_resolution.rs`) :

```rust
/// Walk a UseDecl and produce a list of (alias_in_scope, qualified_target)
/// pairs. Reports errors on malformed paths or empty groups.
pub fn flatten_use(
    ctx: &mut SemaCtx,
    decl: &UseDecl,
) -> Vec<(String, QualifiedName)> {
    let base_path: Vec<String> = decl.path.iter().map(|s| s.name.clone()).collect();
    let mut out = Vec::new();
    walk_tree(ctx, &base_path, &decl.tree, &mut out, decl.span);
    out
}

fn walk_tree(
    ctx: &mut SemaCtx,
    current_path: &[String],
    tree: &UseTree,
    out: &mut Vec<(String, QualifiedName)>,
    span: Span,
) {
    match tree {
        UseTree::Module => {
            // `use std::io;` — alias = dernier segment, target = module entier
            let alias = current_path.last().cloned().unwrap_or_default();
            let module_path = current_path[..current_path.len()-1].join("/");
            out.push((alias, QualifiedName::module(module_path)));
        }
        UseTree::Leaf { name, alias, .. } => {
            let bind_as = alias.clone().unwrap_or_else(|| name.clone());
            let module_path = current_path.join("/");
            out.push((bind_as, QualifiedName::new(module_path, name.clone())));
        }
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        // même traitement que Leaf ci-dessus
                    }
                    UseItem::Nested { segment, tree } => {
                        let mut nested_path = current_path.to_vec();
                        nested_path.push(segment.name.clone());
                        walk_tree(ctx, &nested_path, tree, out, span);
                    }
                }
            }
        }
    }
}
```

Note : `QualifiedName::module(path)` est un nouveau constructeur — représente "import d'un module entier" pour que le call site `io::println(...)` résolve via `io` → `std/io` puis `::println` → lookup dans le module.

**Nouveau shape pour `imports_by_name`** :

```rust
pub struct ImportBinding {
    /// The fully-qualified target. If `name` is empty, this binding
    /// refers to the module itself (use std::io ⇒ { module: "std/io", name: "" }).
    pub target: QualifiedName,
    pub span: Span,
}

// Dans SemaCtx.naming:
pub imports_by_name: HashMap<String, ImportBinding>,
```

**Résolution d'un call `io::println(...)`** (dans `expr/scoped_path.rs` ou `calls.rs`) :

```rust
// expr.kind == ScopedPath { segments: ["io", "println"] }
match segments.split_first() {
    Some((head, rest)) => {
        // Is `head` an imported alias?
        let Some(binding) = ctx.naming.imports_by_name.get(head) else {
            return ctx.err(E0021, "unknown module alias {head}");
        };
        if binding.target.name.is_empty() {
            // head is an imported module ⇒ rest is the symbol
            let full_path = &binding.target.module;
            let symbol = rest.join("::"); // rest should be length 1 at Phase 1
            // resolve in stdlib_meta
        } else {
            // head is an imported symbol, not a module
            return ctx.err(E0022, "{head} is a symbol, not a module");
        }
    }
    None => unreachable!(),
}
```

**Critère de fin** :
- `cargo test -p axle_sema` passe
- Un sample `use_simple.axle` (contenant `use std::io::println;`) compile et a le même HIR que son équivalent `import { println } from "std/io";`
- Un sample `use_unknown_module.axle` (contenant `use std::garbage::x;`) émet bien `E0021`.

---

### Phase 4 — Migration des samples + docs (0.5 jour)

**Objectif** : migrer tous les `.axle` du projet, éliminer les `import` orphelins.

| Étape | Action |
|---|---|
| 4.1 | Script `sed`/`rg` pour convertir les 7 samples `import { X } from "std/Y";` → `use std::Y::X;` |
| 4.2 | Vérifier à la main les cas edge (aliases, imports multi-lignes) |
| 4.3 | Retirer ou migrer les 2 fichiers `pending_features/local_imports/*.axle` (hors scope de cette roadmap — voir §9) |
| 4.4 | Mettre à jour les samples `compile_fail/import_errors/` → `compile_fail/use_errors/` |
| 4.5 | Ajouter 5 nouveaux samples : `use_module_path_call.axle`, `use_group.axle`, `use_nested.axle`, `use_alias.axle`, `use_unknown_module.axle` |
| 4.6 | Mettre à jour `.claude/docs/` — la doc qui mentionne `import { ... }` |
| 4.7 | Mettre à jour `prelude.toml` si nécessaire (probablement pas — la sémantique du prélude ne change pas) |

**Script de migration (à dérouler manuellement ou via `rg --replace`)** :

```bash
# Patterns à capturer :
#   import { X } from "std/io";             → use std::io::X;
#   import { X, Y } from "std/io";          → use std::io::{X, Y};
#   import { X as Y } from "std/io";        → use std::io::X as Y;
#   import { X, Y as Z } from "std/io";     → use std::io::{X, Y as Z};

# Heuristique : regex multi-passe.
# Pass 1 : single-import sans alias
sed -iE 's|import \{ ([a-zA-Z_]+) \} from "std/([a-zA-Z]+)";|use std::\2::\1;|g' tests/samples/**/*.axle

# Pass 2 : single-import avec alias
sed -iE 's|import \{ ([a-zA-Z_]+) as ([a-zA-Z_]+) \} from "std/([a-zA-Z]+)";|use std::\3::\1 as \2;|g' tests/samples/**/*.axle

# Pass 3 : multi-imports — plus complexe, faire à la main
```

**Critère de fin** : `cargo test` à la racine passe, incluant la suite de samples.

---

### Phase 5 — LSP path-aware (1 jour)

**Objectif** : rendre la complétion et goto-definition compréhensifs des paths.

| Étape | Fichier | Action |
|---|---|---|
| 5.1 | `axle_lsp/src/completion.rs` | Ajouter une branche "après `::`" qui liste uniquement les symboles du module précédent |
| 5.2 | `axle_lsp/src/completion.rs:38-63` | Filtrer : ne proposer un symbole stdlib que si son module est importé via `use` **ou** s'il est dans le prélude |
| 5.3 | `axle_lsp/src/goto.rs:70` | Ajouter le support `HirCallTarget::Import` (aujourd'hui `None`) en résolvant via `imports_by_name` |
| 5.4 | `axle_lsp/src/hover.rs` | Sur un symbole importé, afficher son path complet dans le tooltip |
| 5.5 | Nouveau test `axle_lsp/tests/use_completion.rs` | Cas : après `use std::io::`, la complétion propose `println`, `eprintln`, `exit` uniquement. Après `println(`, montre la signature. |

**Détail complétion contextuelle après `::`** :

```rust
// axle_lsp/src/completion.rs — nouveau chemin
pub fn items_context_aware(doc: &Document, position: Position) -> Vec<CompletionItem> {
    // Récupérer le token à gauche du cursor.
    let context = analyze_context_at(doc, position);

    match context {
        // `std::io::` → proposer println, eprintln, exit, …
        Context::AfterPath { segments } => {
            let module_path = segments.join("/");
            stdlib()
                .lookup_module(&module_path)
                .map(|m| symbols_of_module(m))
                .unwrap_or_default()
        }
        // `use std::` → proposer les sous-modules (io, system, net, …)
        Context::AfterUseRoot => list_stdlib_modules(),
        // rien de spécial → fallback classique
        _ => items(doc),
    }
}
```

**Critère de fin** : le nouveau test `use_completion.rs` passe. L'utilisateur final voit la complétion filtrée dans VS Code.

---

### Phase 6 — Retrait de l'ancienne syntaxe `import` (0.5 jour)

**Objectif** : nettoyage. Tout le monde utilise `use`, l'ancien chemin disparaît.

| Étape | Fichier | Action |
|---|---|---|
| 6.1 | `axle_parser/src/declarations/imports.rs` | Supprimer `parse_import` |
| 6.2 | `axle_parser/src/declarations/mod.rs:148-151` | Supprimer l'arm `Token::Import` ou le rediriger vers une erreur `"\"import\" is deprecated, use \"use\" instead"` pendant 1 version |
| 6.3 | `axle_ast/src/declaration/import.rs` | Supprimer `ImportDecl`, `ImportItem` |
| 6.4 | `axle_ast/src/declaration/mod.rs` | Supprimer `DeclarationKind::Import(...)` |
| 6.5 | `axle_lexer/src/token.rs:143-148` | Optionnel : retirer `Import`, `From`. Garder en réservé si on veut une erreur sympa pour l'utilisateur qui a un vieux code. **Recommandation : garder en réservé avec message d'erreur dédié.** |
| 6.6 | `axle_sema/src/hir_builder/mod.rs` | Supprimer les call sites résiduels de `synthesize_imports` |
| 6.7 | Supprimer `HirCallTarget::Import` si plus aucun use site reste |

**Option stratégique** : au lieu de supprimer brutalement, marquer `import` comme erreur parseur avec message :

```
error[E0023]: `import` was removed in favor of `use`
  --> main.axle:1:1
   |
 1 | import { println } from "std/io";
   | ^^^^^^
   |
help: rewrite as:
      use std::io::println;
```

Ce message persiste 1 release, puis le token est retiré. Coût : 10 lignes supplémentaires, gain : onboarding doux pour quiconque a un ancien code.

**Critère de fin** : `cargo build --all` sans warnings de dead code, `cargo test` passe, aucun `import` résiduel dans `tests/samples/`.

---

## 6. Impact sur les autres couches

Pour chaque sous-système du compilateur, voici ce qui bouge.

### `axle_lexer`
- **+1 token** : `Use`.
- Optionnel : conserver `Import`, `From` comme tokens "deprecated" avec erreur parseur dédiée.

### `axle_parser`
- **+1 fichier** : `declarations/use_decl.rs` (~150 lignes).
- **+4 messages d'erreur** dans `messages.rs`.
- **+15 tests** dans `tests/use_decl_tests.rs`.
- **–1 fichier** : `declarations/imports.rs` disparaît en Phase 6.

### `axle_ast`
- **+1 fichier** : `declaration/use_decl.rs` (~50 lignes).
- **+1 variante** dans `DeclarationKind`.
- **+1 hook visitor** : `visit_use`.
- **–1 fichier** : `declaration/import.rs` disparaît en Phase 6.

### `axle_hir`
- **Aucun changement requis**. `QualifiedName` existe déjà dans `stdlib_metadata.rs`. `HirCallTarget::Import` peut rester (rare) ou disparaître.

### `axle_sema`
- **+1 fichier** : `hir_builder/use_resolution.rs` (~100 lignes).
- **Modification** de `ctx.rs` : `imports_by_name: HashMap<String, ImportBinding>`.
- **Modification** de `passes.rs` : `on_import` → `on_use`.
- **Modification** de `mod.rs` : `synthesize_imports` → `synthesize_use_decls`.
- **+2 codes erreur** : `E0021`, `E0022`.
- **Simplification** de `stdlib_class.rs` : `find_class_any_module` disparaît, remplacé par lookup path-ciblé. **Bénéfice collatéral** : résout §3.13 de l'audit (O(M×F) → O(1) avec hash cache).

### `axle_codegen`
- **Aucun changement requis**. Le codegen consomme un `HirProgram` qui n'a pas de notion d'import — les fonctions sont déjà résolues par sema.

### `axle_lsp`
- **Modifications** dans `completion.rs`, `goto.rs`, `hover.rs`.
- **+1 test** `use_completion.rs`.
- Améliorations : complétion filtrée, goto stdlib fonctionnel (aujourd'hui cassé).

### `axle_stdlib`
- **Aucun changement de source**. Les `.axle` des modules stdlib ne contiennent pas d'imports entre eux (vérifié).
- `prelude.toml` reste intact.

### `axle_runtime`
- **Aucun changement**. La migration est purement syntaxique — les symboles FFI continuent d'avoir les mêmes noms mangled.

### Docs utilisateur
- **+1 page** : "Migration guide: `import` → `use`".
- **Modifications** de la page "Imports" dans les docs.
- **Release notes** pour la version qui introduit le changement.

---

## 7. Critères d'acceptation

Pour considérer la migration terminée :

### Fonctionnel
- [ ] Toutes les formes du §4 parsent sans erreur.
- [ ] Toutes les formes de §4 "invalides" émettent le bon diagnostic.
- [ ] `use std::io::println;` produit un HIR strictement équivalent à l'ancien `import { println } from "std/io";`.
- [ ] `io::println(...)` (call path-qualifié après `use std::io;`) compile et émet le bon `HirCallTarget::Function(fid)`.
- [ ] `use std::garbage::x;` émet `E0021` (path inconnu).
- [ ] `use std::io::nonexistent;` émet `E0022` (symbole inconnu dans module).

### LSP
- [ ] Après `use std::`, la complétion propose uniquement les modules stdlib.
- [ ] Après `io::` (avec `use std::io;` actif), la complétion propose uniquement les symboles de `io`.
- [ ] Après `println(` dans un fichier qui a importé `println`, la signature apparaît.
- [ ] F12 (goto-definition) sur `println` importé navigue vers la décla stdlib (aujourd'hui inopérant, cf. `goto.rs:70`).
- [ ] F12 sur `println` **non** importé émet un message "unresolved" avec suggestion `use std::io::println;`.

### Tests et samples
- [ ] Les 10 samples migrés passent `cargo test`.
- [ ] Les 5 nouveaux samples (§4.5) passent.
- [ ] Le dossier `compile_fail/use_errors/` couvre les cas E0021, E0022, paths malformés.
- [ ] Aucun `import` résiduel dans le repo (sauf le message d'erreur dédié de §6.2 option).

### Performance
- [ ] `cargo build` sur un programme avec 50 directives `use` ne régresse pas par rapport à l'ancien `import`.
- [ ] `lookup_function/type/class` passent de O(M×F) à O(1) amorti.

### Documentation
- [ ] Page de migration publiée.
- [ ] Release notes rédigées.
- [ ] `AXLE_AUDIT.md` §3.13 marqué comme résolu.

---

## 8. Risques et mitigations

| Risque | Probabilité | Impact | Mitigation |
|---|---|---|---|
| Ambiguïté parseur `use std::io` (module) vs `use std::io` (leaf nommé `io`) | Moyenne | Moyen | Trancher au sema (Phase 3 §3), pas au parser. `io` est résolu comme module si `"std/io"` existe dans `StdlibMetadata.modules`, sinon comme leaf. |
| Casse de code tiers (projets externes avec `import`) | Faible (projet peu diffusé) | Élevé si existe | Option Phase 6 §6.2 : garder le token `Import` avec message d'erreur guidé pendant 1 version |
| LSP complétion ralentie par la résolution contextuelle | Faible | Moyen | Le cache `LookupCache` de §3.13 de l'audit rend chaque lookup O(1). Acceptable. |
| Diff git énorme touchant 10 samples en même temps | Certaine | Faible | Faire la Phase 4 (migration samples) en un seul commit atomique |
| Pattern `use std::{a, b::c, d}` mal géré par le parser récursif | Moyenne | Moyen | Tests exhaustifs en Phase 2 (12-15 cas incluant imbrications profondes 4 niveaux) |
| Régression subtile dans `imports_by_name` (ex. ordre des imports affecte la résolution) | Faible | Élevé | Tests sema qui comparent le HIR avant/après sur les 10 samples migrés |
| Divergence entre prélude (qui reste "implicite") et `use` (explicite) | Moyenne | Faible | Documenter clairement : le prélude = auto-import, pas besoin de `use`. Tests : `println("x")` fonctionne sans `use`. |
| Utilisateur écrit `use std::io::println;` ET `println` est dans le prélude → conflit ? | Faible | Faible | Spec : un `use` explicite shadow le prélude. Tolérer le redondant (pas d'erreur). |

---

## 9. Ce qui est hors scope

Ces chantiers sont liés aux imports mais **ne** sont **pas** traités par cette roadmap :

1. **Imports locaux** (`use crate::utils::helper;` ou équivalent). Les samples `pending_features/local_imports/*.axle` resteront pending. Une initiative séparée devra décider entre :
   - Modèle Rust (`mod` explicite + `use crate::...`)
   - Modèle path-based (`use "./utils"::helper;`)
   - Modèle filesystem-implicit (chaque `.axle` est un module nommé par son fichier, `use utils::helper;`)

2. **Visibilité inter-module** : `pub`, `pub(crate)`, `private`. Aujourd'hui Axle a des mots-clés reconnus par le lexer mais sans effet sémantique. Un redesign complet du système `export` ira avec.

3. **Glob `use std::io::*;`** — optionnel, peut être ajouté post-migration si demande utilisateur. Rust lui-même recommande d'éviter sauf dans `tests` et `prelude`.

4. **`super::`, `self::`, `crate::`** — pertinents seulement avec les imports locaux (hors scope §1).

5. **Renommage interne à un `use` module** : `use std::io as stdio; stdio::println(...);`. Peut être ajouté trivialement en Phase 2, mais pas prioritaire. Alternative : l'utilisateur écrit `use std::io::{println as _};` si vraiment il veut un alias.

6. **Résolution de `export` après migration** : les exports actuels (`export { X as Y };`) restent en place. Leur redesign (visibilité pub/private, inter-fichier) est une roadmap indépendante.

7. **Intégration avec un futur système de packages** (type `Cargo.toml` / `package.json`). Non abordé ici.

---

## 10. Budget et calendrier indicatif

Pour un développeur familier avec le codebase Axle :

| Phase | Jours | Cumul |
|---|---|---|
| 1. Lexer + AST | 0.5 | 0.5 |
| 2. Parser | 1 | 1.5 |
| 3. Sema (cœur) | 2 | 3.5 |
| 4. Samples + docs | 0.5 | 4 |
| 5. LSP path-aware | 1 | 5 |
| 6. Retrait ancien `import` | 0.5 | 5.5 |

**Estimation totale : 5 à 6 jours de travail concentré.** Avec les aléas normaux (revue de code, petits bugs, allers-retours sur les décisions fines), compter **7 à 8 jours** pour une migration propre et documentée.

**Découplage possible** : les Phases 1 à 4 peuvent shipper en une PR unique (sans changer le LSP, l'utilisateur garde la complétion actuelle mais la syntaxe fonctionne). La Phase 5 peut être une PR suivante qui améliore le LSP. La Phase 6 peut attendre une release majeure pour casser la compat.

**Ordre recommandé pour un premier shipping utilisable** :

1. **Jour 1** : Phase 1 (infrastructure)
2. **Jour 2-3** : Phase 2 (parser) + Phase 3 sema basique (sans les call sites qualifiés `io::println`)
3. **Jour 4** : Finir Phase 3 (call sites qualifiés) + Phase 4 (migration samples)
4. **→ Release intermédiaire** : la syntaxe `use` est disponible, coexiste avec `import`. Alpha pour early adopters.
5. **Jour 5-6** : Phase 5 (LSP) — l'expérience quotidienne s'améliore nettement.
6. **Jour 7+** (après feedback utilisateur) : Phase 6 (retrait de `import`).

---

## Conclusion

La migration TS-like → Rust-like pour les imports est un chantier **bien délimité, à coût connu, à bénéfices tangibles** :

- **Coût** : 5-8 jours de développement concentré, 2 nouveaux fichiers, ~500 lignes de Rust au total, 10 samples `.axle` à réécrire (90% scriptable).
- **Bénéfices immédiats** : LSP fonctionnel pour la complétion contextuelle et goto-definition, diagnostics qui suggèrent `use std::io::println;` quand le symbole manque, disambiguation de collisions sans invention d'alias.
- **Bénéfices collatéraux** : résout §3.13 de l'audit général (`StdlibMetadata::lookup_*` O(M×F) → O(1)), élimine la façade actuelle (`imp.source` ignoré), aligne la syntaxe avec les conventions `::` déjà utilisées pour les enums et les ctors internes.
- **Coûts transitoires** : onboarding pour les développeurs qui viennent de TypeScript (10-20 minutes une seule fois).

La migration peut être menée en **parallèle** de l'audit général (Phases B à H). Aucune dépendance forte. Seule intersection : §3.13 de l'audit est résolu par cette migration, donc ne pas commencer le fix §3.13 indépendamment si la migration est planifiée à court terme.

**Recommandation finale** : planifier cette migration **après** la Phase B de l'audit (les 7 bugs critiques) et **avant** la Phase F (performance sema). Intercaler proprement pour capitaliser sur les bénéfices LSP tôt, et éviter de faire deux fois le fix `stdlib_metadata::lookup_*`.
