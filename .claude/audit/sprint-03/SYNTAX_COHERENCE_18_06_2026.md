# Audit de cohérence du langage Axle

> Livrable d'audit pré-stabilisation. **Aucune implémentation ici** — uniquement
> détection d'incohérences et propositions actionnables que Claude Code
> exécutera dans des tickets ultérieurs. Chaque proposition porte un
> identifiant stable `PROP-XXX` réutilisable.

---

## §0 Préambule

### 0.1 Méthodologie

L'audit a été conduit en lecture systématique top-down :

1. **Surface utilisateur d'abord** (lexer → parser → AST), puis pipeline
   interne (HIR → sema → codegen), enfin stdlib `.axle`.
2. **Tests samples comme vérité terrain** :
   `tests/samples/{compile_pass,compile_fail,pending_features}` qui
   prouvent ce qui *réellement* compile aujourd'hui — l'écart entre cet
   ensemble et la documentation est la source principale des
   incohérences relevées.
3. **Croisement doc / code / tests** : tout point où les trois ne
   convergent pas est étiqueté drift.
4. **Pas de présupposé de réimplémentation** : chaque incohérence est
   isolée et reçoit une recommandation (preserve / harmonize / complete
   / remove / document) **indépendante** des autres sauf marquage
   explicite « dépend de PROP-xxx ».

### 0.2 Sources lues

| Crate / dossier | Couverture |
|---|---|
| `axle_lexer/src/{token,lexer,literals}.rs` | intégral |
| `axle_parser/src/**/*.rs` | intégral (39 fichiers, 4 745 LoC) |
| `axle_ast/src/{types,expression,declaration,statement,pattern}.rs` | intégral |
| `axle_hir/src/{ty,expr,stmt,pattern,builtins,stdlib_metadata,naming}.rs` | intégral |
| `axle_sema/src/error/{code,msg/*}.rs` | catalogue complet |
| `axle_sema/src/hir_builder/checks/unsupported_features.rs` | intégral |
| `axle_sema/src/hir_builder/stmt/{loops,exceptions}.rs` | ciblé |
| `axle_codegen/src/hir_codegen/{expr,stmt}/dispatcher.rs` | intégral |
| `axle_codegen/src/hir_codegen/expr/stubs.rs` | intégral |
| `axle_stdlib/axle/prelude.toml` | intégral |
| `axle_stdlib/axle/{io,lang,…}/*.axle` | échantillonnage représentatif |
| `axle_runtime/axle/console.axle` | intégral |
| `.claude/docs/language.md` | intégral |
| `.claude/docs/errors/catalogue.md` | intégral |
| `.claude/roadmap/remaining.md` | intégral (759 lignes, tripwires §14 lus) |
| `tests/samples/compile_pass/{operators,oop,control_flow,match_expr,stdlib,...}` | échantillonnage représentatif |
| `tests/samples/compile_fail/{loops,...}` | échantillonnage |
| `tests/samples/pending_features/codegen_incomplete/*.axle` | intégral |

### 0.3 Étendue / hors-scope

- **Dans le scope** : syntaxe (lexer + parser), surface utilisateur HIR,
  noms publics stdlib, sucre syntaxique, opérateurs, contrôle de flux,
  OO, types, async, mémoire, exceptions, modules.
- **Hors scope** : performance, internals codegen (`!nonnull`, TBAA,
  LSP, perf O0/O2), refactor architectural Rust-side, build system,
  packaging.
- **Tripwires §14 du roadmap respectés** sauf une proposition qui les
  lève explicitement (cf PROP-068, motivée).

### 0.4 Conventions de sévérité

| Sévérité | Critère |
|---|---|
| **P0** | Casse l'expérience utilisateur ou la promesse du langage (e.g. doc qui ment, feature à moitié implémentée qui semble disponible) |
| **P1** | Incohérence visible mais contournable, ou source future de bugs sema (e.g. deux syntaxes équivalentes) |
| **P2** | Confort d'écriture, complétude attendue (e.g. opérateur manquant standard) |
| **P3** | Cosmétique, futur, ouvrir un débat (e.g. renommage opinion) |

---

## §1 Tableau exécutif

> Légende statut : **PRES** = preserve, **REM** = remove, **HARM** = harmonize, **COMP** = complete, **DOC** = document.

| ID | P | Catégorie | Statut | Titre court |
|---|---|---|---|---|
| PROP-001 | P0 | Syntaxe | HARM | `boolean` → `bool` keyword pour aligner doc + erreurs + cohérence avec `i32` / `f32` |
| PROP-002 | P0 | Syntaxe | HARM | Nullable : trois syntaxes (`T \| null`, `T?`, `Nullable<T>`) — choisir `T?` source unique |
| PROP-003 | P0 | Syntaxe | REM | Supprimer la deuxième syntaxe de fonction C-style (`R name(...) { }`) — garder uniquement `fn name(...) : R { }` |
| PROP-004 | P0 | Syntaxe | REM | `for-in` redondant avec `for-of` — supprimer `for-in` (drift TS, doc) |
| PROP-005 | P0 | Syntaxe | HARM | Match wildcard : `_` (de facto) vs `~` (lexer) — supprimer la branche `Tilde => Wildcard` |
| PROP-006 | P0 | Documentation | DOC | Doc dit guards `when`, code utilise `if` — corriger language.md |
| PROP-007 | P0 | Documentation | DOC | Doc dit `_` wildcard, code accepte mais via Binding("_") — soit reconnaître `_` explicitement au parser, soit documenter |
| PROP-008 | P0 | Documentation | DOC | Doc liste `extern "C" fn` syntax — keyword n'existe pas, vraie syntaxe est `native fn` |
| PROP-009 | P0 | Syntaxe | REM | Token `Inline` orphelin (parsé jamais) — retirer du lexer |
| PROP-010 | P0 | Sémantique | DOC | `final` keyword parsé, valeur jetée (`_is_final`) — soit implémenter, soit retirer du lexer |
| PROP-011 | P0 | Sémantique | DOC | `abstract` keyword stocké, jamais enforcé (`new AbstractClass()` passe) — implémenter rejection ou retirer |
| PROP-012 | P0 | Sémantique | DOC | `volatile` keyword silencieusement ignoré (déjà documenté roadmap) — soit gater par E07xx avec span, soit warning |
| PROP-013 | P0 | Syntaxe | REM | `Token::Auto` produit `AxleType::Inferred` — contredit la doctrine "no inference at decl site" |
| PROP-014 | P0 | Syntaxe | HARM | Fn return type accepte `:` et `->` — n'en garder qu'un (préférer `:`, déjà standard) |
| PROP-015 | P0 | Documentation | DOC | E0xxx codes du catalogue divergent COMPLÈTEMENT du `error/code.rs` — réécrire `.claude/docs/errors/catalogue.md` depuis le code |
| PROP-016 | P0 | Ghost | DOC | Lambdas parsées → E0700 — soit refuser au parser, soit gater par feature-flag |
| PROP-017 | P0 | Ghost | DOC | Async block `async { ... }` parsé → E0701 — idem PROP-016 |
| PROP-018 | P0 | Ghost | DOC | Try-with-resources `try (r = init) { }` parsée → E0703 — idem |
| PROP-019 | P0 | Ghost | DOC | `unset name` parsé → E0704 — idem |
| PROP-020 | P0 | Ghost | DOC | Nested type decl parsée → E0705 — idem |
| PROP-021 | P0 | Ghost | COMP | Top-level globals (`let x = 0;` au top-level) sema accepte / codegen rejette — ajouter un E0706 sema-side avec span |
| PROP-022 | P0 | Sémantique | DOC | `for-of` sur Array rejeté (E0517) — c'est inattendu vu la doc; documenter ou compléter |
| PROP-023 | P0 | Sémantique | DOC | `catch (Exception e)` ne catch PAS les subclasses — limitation critique non documentée dans language.md |
| PROP-024 | P0 | Sémantique | DOC | `string + null` accepté silencieusement, `string + i32` rejeté — choisir et documenter |
| PROP-025 | P0 | Sémantique | DOC | Constructor implicite synthétisé si pas de `constructor` déclaré — non documenté |
| PROP-026 | P0 | Sémantique | DOC | Erreurs affichent `String` (boxed class) au lieu de `string` (primitive) — renderer surface-spell |
| PROP-027 | P1 | Syntaxe | REM | `let mut x` accepté mais `mut` redondant — refuser au parser pour éviter confusion Rust-like |
| PROP-028 | P1 | Syntaxe | REM | `switch / case / default` parallèle à `match` — supprimer `switch` (constructions équivalentes) |
| PROP-029 | P1 | Syntaxe | HARM | Class field separator: `,`, `;`, ou rien — fixer convention (probablement `;` à la Java pour cohérence avec interface methods) |
| PROP-030 | P1 | Syntaxe | HARM | Interface methods sans `fn`, class methods avec `fn` — uniformiser (toujours `fn`) |
| PROP-031 | P1 | Syntaxe | HARM | `super(args)` en head ctor clause AND body statement — n'en garder qu'un |
| PROP-032 | P1 | Syntaxe | REM | `Token::Finally` réservé mais jamais parsé — soit parser `finally`, soit retirer le token |
| PROP-033 | P1 | Syntaxe | HARM | If / while / do-while / match acceptent parens optionnelles — choisir : toujours ou jamais |
| PROP-034 | P1 | Syntaxe | HARM | For-of/for-in : 10 sous-syntaxes (avec/sans parens × avec/sans type × destructure) — réduire à 2 |
| PROP-035 | P1 | Syntaxe | HARM | Sept variantes de var declaration (`let`, `let mut`, `const`, `name : T = v`, `shared`, `volatile`, `inferred`) — réduire à 2 (`let` mutable, `const` immutable) |
| PROP-036 | P1 | Syntaxe | HARM | Trois manières d'attacher des méthodes (class body, struct body, impl block) — choisir |
| PROP-037 | P1 | Syntaxe | HARM | Semicolons silencieusement optionnels (sauf `return`, `free(...)`, `do-while`) — choisir une convention |
| PROP-038 | P1 | Sémantique | HARM | `@vectorize` / `@unroll` annotations parsées en statement-only — généraliser ou documenter le narrow |
| PROP-039 | P1 | Sémantique | DOC | `is_shared` hard-coded false sur struct fields — pas de field `shared` modifier — documenter ou ajouter |
| PROP-040 | P1 | OO | COMP | Visibility (public/private/protected) non parsée au top-level ni sur méthodes — étendre |
| PROP-041 | P1 | OO | COMP | `static fn` parsé, `static field` non — parser et stocker |
| PROP-042 | P1 | OO | DOC | `extends` sur interface parsé mais ne propage pas signatures — documenter ou compléter |
| PROP-043 | P1 | OO | DOC | Field inheritance non câblé (parent fields invisibles) — déjà connu roadmap, documenter dans language.md |
| PROP-044 | P1 | OO | DOC | Ctor-throw avec `extends Exception` skip user ctor body — déjà connu roadmap, documenter dans language.md |
| PROP-045 | P1 | Enum | HARM | Parser supporte `enum X { V(T1, T2) }` (data) mais PAS `enum X : i32 { V = 5 }` (discriminant doc) — choisir le scope d'enum supporté |
| PROP-046 | P1 | Match | COMP | Pattern variant `Color::Red` sans `(...)` → Binding("Color::Red") — détecter scoped path au parser |
| PROP-047 | P1 | Match | COMP | Variant bindings n'acceptent que des identifiers (`Some(0)` rejeté) — autoriser sous-patterns récursifs |
| PROP-048 | P1 | Opérateur | COMP | Compound assigns manquants : `<<=`, `>>=`, `&=`, `\|=`, `^=`, `??=`, `&&=`, `\|\|=` |
| PROP-049 | P1 | Opérateur | COMP | `?.` uniquement pour fields — ajouter `?.()` (méthode) et `?.[]` (index) |
| PROP-050 | P1 | Opérateur | DOC | Précédence `..` / `..=` égale à `<<` / `>>` — surprenant ; documenter explicitement |
| PROP-051 | P1 | Opérateur | DOC | Précédence `?` = `??` (même bp) — surprenant ; documenter ou réordonner |
| PROP-052 | P1 | Type | COMP | `fn(T) -> R` documenté + présent en HIR mais non parsé — ajouter parse_type pour function types |
| PROP-053 | P1 | Type | DOC | Tuple `()` (empty) et `(x,)` (one-element) non supportés — documenter limitation ou ajouter |
| PROP-054 | P1 | Type | COMP | `T[K]` array size doit être IntLiteral — supporter constants identifiers compile-time |
| PROP-055 | P1 | FFI | DOC | `ptr<u8>` documenté mais `u8` n'existe pas — corriger doc ou ajouter unsigned types |
| PROP-056 | P1 | Type | DOC | `Auto` produit `Inferred` mais doc dit no-inference — soit retirer `auto`, soit retirer la phrase |
| PROP-057 | P1 | Module | COMP | `use std::math; math::sqrt(2.0)` rejeté (item-by-item only) — déjà connu roadmap §5.1 |
| PROP-058 | P1 | Sémantique | DOC | Implicit `this.` qualifier dans method body — sucre non documenté |
| PROP-059 | P1 | Concurrence | DOC | `spawn builtin(...)` intentionnellement rejeté (tripwire §14.9) — surfacer un message clair |
| PROP-060 | P2 | Syntaxe | REM | `Token::Native` ET `native` modifier de méthode — confirmer pas de dupplication |
| PROP-061 | P2 | Syntaxe | REM | `Token::Shared`, `Token::Volatile`, `Token::Ptr` re-accepté comme identifier en expression — supprimer ou documenter |
| PROP-062 | P2 | Mémoire | DOC | `&` et `*` opérateurs prefix HIR-supportés mais "no surface" selon roadmap — clarifier |
| PROP-063 | P2 | OO | COMP | Destructor `~ClassName()` documenté mais jamais parsé — implémenter ou retirer doc |
| PROP-064 | P2 | OO | COMP | `final class`, `final method` — parser ne lit pas `final` au top-level ni avant `class` |
| PROP-065 | P2 | OO | COMP | Properties (get/set) — absentes ; documenter direction (jamais ou plus tard) |
| PROP-066 | P2 | Lambda | COMP | Lambda typed params (`(x : i32) => …`) doc-mentionnés, parser drop (None) — compléter (gated derrière E0700) |
| PROP-067 | P2 | Lambda | COMP | Lambda block body (`{ … }`) — `LambdaBody::Block` existe HIR mais parser n'émet que `Expression` |
| PROP-068 | P2 | Concurrence | COMP | Async lambda `async (x) => …` — `is_async: false` hard-coded au parser. **Lève le tripwire §14 indirect** car E0701 couvre déjà async-blocks ; cohérence avec lambda |
| PROP-069 | P2 | Match | COMP | Or-pattern accepte `1 \| 2`. Doc ne mentionne pas — documenter |
| PROP-070 | P2 | Match | DOC | Struct pattern `Point { x: 0, y: _ }` supporté parser, doc dit "Not yet" — clarifier |
| PROP-071 | P2 | Sucre | COMP | Spread `...args` — pas de support, FFI variadic prévu HIR |
| PROP-072 | P2 | Sucre | COMP | Implicit return d'expression finale d'un block — pending_features `nested_class.axle` l'utilise mais cas non isolé en test |
| PROP-073 | P2 | Module | COMP | Empty group `use a::{};` rejeté — OK ; documenter |
| PROP-074 | P2 | Module | COMP | Deep groups `use a::{b::{c, d}};` rejetés — documenter ou autoriser |
| PROP-075 | P2 | Sémantique | DOC | Checked vs unchecked enforcement partiel (roadmap §5.4) — documenter état actuel |
| PROP-076 | P2 | Erreurs | HARM | E0001 fourre-tout couvre 25+ helpers — découper graduellement |
| PROP-077 | P2 | Erreurs | DOC | E0502/E0503/E0507 réservés mais doc catalogue les définit — code à aligner |
| PROP-078 | P3 | Syntaxe | DOC | `match` arms supportent body block et expr — documenter séparateur (`,`/`;`/`}`) |
| PROP-079 | P3 | Naming | HARM | `String` (boxed class du prelude) vs `string` (primitive) — clarifier "boxed wrappers gated" dans doc |
| PROP-080 | P3 | Concurrence | DOC | `ThreadPoolExecutor` unusable (stale meta) — connu roadmap §2; documenter dans STDLIB_API.md |
| PROP-081 | P3 | Stdlib | DOC | Stdlib exception types ne propagent pas via subtype dispatch — documenter ou rendre dispatch RTTI |
| PROP-082 | P3 | Mémoire | COMP | `arena { … }` block syntax — non vu au parser ; documenter ou implémenter |
| PROP-083 | P3 | Naming | HARM | `synchronized` block sans `(lock)` parens — sémantique ambiguë ; soit lock implicite `this`, soit rendre obligatoire |
| PROP-084 | P3 | Naming | DOC | `inferred` printer pour `AxleType::Inferred` mais surface dit `auto` — sortir `auto` du Display |
| PROP-085 | P3 | Stdlib | DOC | `Math.sqrt`/`Random.nextI32` autorisés en prelude, `sqrt(x)` direct refusé — documenter clairement |


---

## §2 Syntaxe — incohérences détectées

Cette section couvre uniquement les incohérences **syntaxiques** au sens
strict. Les incohérences sémantiques sont §3. Les ghost-features sont §4.
Les lowered-but-hidden sont §5.

---

### 2.1 Deux syntaxes pour les déclarations de fonction

**PROP-003** · P0 · scope: parser

**Description.** Le parser accepte deux formes complètes :

```
fn add(a : i32, b : i32) : i32 { return a + b; }    // Rust-style
i32  add(a : i32, b : i32)     { return a + b; }    // C++-style
```

**Comportement actuel.** `axle_parser/src/declarations/mod.rs` route :

```text
if next == Fn         → parse_fn_function_decl
elif next == Native   → parse_fn_function_decl  (consomme `native fn`)
elif is_type_token    → if is_function_declaration ? parse_function_decl
                       : parse_variable_decl
```

`is_function_declaration` heurise « type + ident + ( ou < ». Donc :

- `i32 add(...)` est traité comme fonction C-style.
- `i32 counter = 0;` est traité comme variable.

**Problème.** Deux orthographes pour le même concept. Aucun sample
compile_pass n'utilise la forme C-style ; toute la stdlib `.axle`
utilise `fn`. La forme C-style n'apparaît que dans le code mort du
parser et dans `impl_block.rs` qui l'accepte aussi.

**Proposition.** Supprimer la branche C-style. Garder uniquement :

```text
[annotations] [async] [native] fn name<TypeParams>(params) : ReturnType throws Exc { body }
```

**Impact tests.** Aucun sample compile_pass n'utilise la C-style.
Les tests parser qui l'exercent (`parser/tests.rs`,
`statements/tests.rs`) doivent être retirés ou bornés à
`#[cfg(test)]` legacy.

**Complexité.** Faible. ~120 LoC à retirer.

---

### 2.2 Deux séparateurs pour le return type

**PROP-014** · P0 · scope: parser

**Description.** Dans la forme `fn`-style :

```axle
fn f(x : i32) : i32 { ... }     // OK, doc-canonical
fn f(x : i32) -> i32 { ... }    // OK, accepté silencieusement
fn f(x : i32) { ... }           // OK, return type = void
```

`declarations/functions.rs` ligne 94 :

```rust
let return_type = if self.match_token(&Token::Colon) || self.match_token(&Token::Arrow) {
    self.parse_type()?
} else {
    AxleType::Void
};
```

**Problème.** Deux orthographes pour la même chose. Le sample
`pending_features/codegen_incomplete/nested_class.axle` utilise `->` —
donc des humains écrivent les deux.

**Proposition.** Choisir `:` (déjà standard). Retirer la branche
`Token::Arrow`. Le `->` restera lexable (utile à terme pour
`fn(T) -> R` type, voir PROP-052).

**Impact tests.** `nested_class.axle` à corriger.

**Complexité.** Triviale. 2 lignes.

---

### 2.3 Sept syntaxes de déclaration de variable

**PROP-035** · P1 · scope: parser

**Description.** `statements/variables.rs` et le dispatch top-level
acceptent :

```axle
let x = 5;                   // 1. let mutable (TS-shorthand)
let mut x = 5;               // 2. let mut — `mut` redondant
const x = 5;                 // 3. const immutable
i32 x = 5;                   // 4. type-first official
shared x : i32 = 5;          // 5. shared modifier
volatile x : i32 = 5;        // 6. volatile modifier
const shared volatile x = 5; // 7. tous empilés
auto x = 5;                  // 8. auto = inférence
```

**Problème.** Trop de chemins. Les samples utilisent quasi-exclusivement
`let x : T = v;` et `let x = v`.

**Proposition.** Réduire à **deux formes** :

```text
let  name [: Type] [= value];     // mutable, type optionnel inférable
const name : Type = value;         // immutable, type ET initializer obligatoires
```

```
ACTUEL                                PROPOSÉ
──────────────────────────            ──────────────────
let x = 5             OK              let x = 5            OK
let mut x = 5         OK              let mut x = 5        REJECT
const x = 5           OK              const x = 5          REJECT (manque Type+Init)
i32 x = 5             OK              i32 x = 5            REJECT (fold ↓)
shared x : i32 = 5    OK              shared x : i32 = 5   REJECT (P1)
volatile x : i32 = 5  OK (no-op)      volatile x           REJECT (P0)
auto x = 5            OK              auto x = 5           REJECT
```

**Impact tests.** Très large mais sed-able.

**Complexité.** Moyenne.

---

### 2.4 `let mut x` accepté mais redondant

**PROP-027** · P1 · scope: parser

`statements/variables.rs` :

```rust
// `let x` and `let mut x` both declare a mutable variable;
// the `mut` keyword is accepted as a redundant but legal form.
let _is_mut = self.match_token(&Token::Mut);
```

**Problème.** Confusion Rust-like. `let mut x` n'apporte rien.

**Proposition.** Rejeter avec hint :
"`let` already declares a mutable binding ; use `const` for immutable".

**Complexité.** Triviale.

---

### 2.5 `for-of` ≡ `for-in` (redondance)

**PROP-004** · P0 · scope: parser + sema + codegen

**Description.** Le parser distingue `for x of arr` et `for x in arr` ;
le sema lower ces deux shapes en `HirForOfStmt` / `HirForInStmt` ;
le codegen factorise : la même fonction `for_of_range` traite les deux
arms identiquement.

```rust
HirStmtKind::ForOf(axle_hir::HirForOfStmt { pattern, iterable, body, ... })
| HirStmtKind::ForIn(axle_hir::HirForInStmt { pattern, iterable, body, ... }) => {
    // identique pour les deux
}
```

**Problème.** Drift sémantique avec TypeScript : en TS, `for-in`
itère sur les **clés** et `for-of` sur les **valeurs**. Axle les rend
identiques, ce qui piège tout dev TS qui arrive.

**Proposition.** Garder uniquement `for-of` :

1. Parser `statements/loops.rs:108-112` : remplacer le check par `expect(Of)`.
2. Sema `hir_builder/stmt/loops.rs::for_in` → retirer.
3. Codegen : retirer le bras `ForIn` du dispatcher.

**Impact tests.** Sample `range.axle` à réécrire (`in` → `of`).

**Complexité.** Faible.

---

### 2.6 Wildcard `~` vs `_`

**PROP-005** · P0 · scope: parser

**Description.** Deux orthographes acceptées dans match :

```axle
match x {
    0 => "z",
    _ => "default",      // accepté (via Binding("_"), sema spécialise)
    ~ => "default",      // accepté (via Token::Tilde => Pattern::Wildcard)
}
```

**Problème.**

1. `~` est *aussi* le **bitwise NOT prefix** et *aussi* le marqueur
   de **destructor** dans la doc. Triple overload.
2. Aucun sample n'utilise `~`. La voie usuelle est `_`.
3. Doc dit `_`.

**Proposition.**

- Retirer la branche `Token::Tilde => Pattern::Wildcard`.
- Reconnaître explicitement `_` comme `Pattern::Wildcard` au parser.
- `Token::Tilde` reste pour le bitwise NOT.

**Complexité.** Triviale.

---

### 2.7 Match guards : `if` au lieu de `when`

**PROP-006** · P0 · scope: documentation

`language.md` exemple :

```axle
match x {
    n when n > 100 => "huge",
}
```

Code parser `patterns.rs:190` utilise `if`. Sample
`match_guard_basic.axle` confirme `if`.

**Proposition.** Corriger `.claude/docs/language.md`.

---

### 2.8 Nullable : trois orthographes

**PROP-002** · P0 · scope: parser + AST Display

**Description.**

| Source | Forme |
|---|---|
| Source code | `T \| null` |
| AST Display | `T?` |
| Doc langage.md | `T?` |
| HIR | `Nullable(T)` |

```axle
let q : Box | null = null;        // accepté
let q : Box? = null;              // REJETÉ — `?` n'est pas un suffix type
```

**Proposition.** Adopter `T?` (forme doc) au parser :

1. Dans `parse_type`, après `parse_base_type` + `parse_array_suffix`,
   si `Token::Question` suit, wrapper en `Nullable`.
2. Retirer la branche `Token::Pipe + Token::Null`.

**Impact tests.** Sed samples utilisant `T | null` → `T?`.

**Complexité.** Faible.

---

### 2.9 `boolean` vs `bool` keyword

**PROP-001** · P0 · scope: lexer + parser + AST + HIR

**Description.**

| Étage | Nom |
|---|---|
| Lexer token | `TypeBoolean` → matched par `"boolean"` |
| AST | `AxleType::Boolean` |
| HIR | `HirType::Bool` |
| Doc | `bool` |

**Problème.** Le langage se positionne bas-niveau (`i32`, `f64`, `i8`).
Avoir `boolean` au milieu casse la régularité.

**Proposition.** Renommer en `bool` :

1. Lexer : `#[token("bool")]`.
2. Token : `TypeBool`.
3. AST `AxleType::Bool`.
4. HIR : déjà `Bool` ✓.
5. Display : `bool`.
6. Sample sweep + stdlib `.axle` sweep.

**Complexité.** Moyenne mécaniquement.

---

### 2.10 `auto` keyword vs no-inference doctrine

**PROP-013** · P0 · scope: lexer + parser

`language.md` :

> Strict static typing. All types explicit on signatures and fields.
> **No inference at the declaration site.**

Mais `types.rs:65` accepte `auto`. Et `let x = 5;` sans annotation
fonctionne aussi.

**Proposition.** **Garder l'inférence sur `let`** (cohérent
TS/Kotlin/Swift) MAIS retirer `auto` keyword (redondant), retirer la
phrase « no inference » de la doc.

**Complexité.** Faible.

---

### 2.11 Trois façons d'attacher des méthodes

**PROP-036** · P1 · scope: parser

```axle
class Foo { fn method(...) : T { ... } }      // (1) Inline class body
struct Foo { fn method(...) : T { ... } }     // (2) Inline struct body
impl Foo { fn method(...) : T { ... } }       // (3) Separate impl block
```

**Proposition.** **Option A (recommandée)** — OOP classique pure :
retirer `impl` block. Aucun sample n'utilise (1) impl, et la stdlib
est sur (1) inline class.

**Complexité.** Faible (~50 LoC retirés).

---

### 2.12 Class field separator : `,` / `;` / rien

**PROP-029** · P1 · scope: parser

`structs/mod.rs::parse_field_separator` :

```rust
self.match_token(&Token::Comma);     // optional
self.match_token(&Token::Semicolon); // optional
Ok(())
```

```axle
class A {
    x : i32,
    y : i32;
    z : i32
}
```

… parse sans erreur.

**Proposition.** Exiger **`;` obligatoire** entre fields (cohérent
Java/C++/TS class fields, et avec interface methods). Trailing `;`
avant `}` accepté.

**Impact tests.** Large mais sed-able.

---

### 2.13 Interface vs class : `fn` keyword asymétrie

**PROP-030** · P1 · scope: parser

```axle
interface I {
    method(p : T) : R;          // PAS de `fn`
}

class C implements I {
    fn method(p : T) : R { ... }      // `fn` obligatoire
}
```

**Proposition.** Exiger `fn` partout.

**Impact tests.** Sed stdlib.

---

### 2.14 Doc mentionne `extern "C"` — keyword n'existe pas

**PROP-008** · P0 · scope: documentation

`language.md` :

```axle
extern "C" fn libc_strlen(s : ptr<u8>) : i64;
```

`Token::Extern` n'existe pas. La VRAIE syntaxe est `native fn`. Et
`u8` n'existe pas non plus.

**Proposition.** Corriger `language.md` :

```axle
native fn libc_strlen(s : ptr<i8>) : i64;
```

---

### 2.15 `switch` doublon de `match`

**PROP-028** · P1 · scope: lexer + parser + sema + codegen

```axle
switch (x) {                 // SwitchCase (stmt-only)
    case 0: f();
    default: h();
}

match x {                    // Match (stmt OR expr)
    0 => f(),
    _ => h(),
}
```

`switch` parse, lower, codegen. **Match couvre tout ce que switch
fait.**

**Proposition.** Retirer `switch` (Token::Switch/Case/Default,
parser, HirStmtKind::Switch, codegen).

**Complexité.** Moyenne. ~500 LoC répartis sur 4 crates.

---

### 2.16 `super` : deux orthographes

**PROP-031** · P1 · scope: parser

```axle
constructor(x : i32) : super(x) { ... }   // forme 1 — head clause
constructor(x : i32) { super(x); ... }    // forme 2 — body statement
```

**Proposition.** Garder **forme 2** (body) — Java/TS-shaped, permet
logique entre `super` et le reste.

---

### 2.17 `finally` keyword réservé mais jamais parsé

**PROP-032** · P1 · scope: lexer ou parser

`Token::Finally` défini. Aucun parser ne le consume.

```axle
try { } catch (X e) { } finally { ... }   // PARSE ERROR
```

**Proposition.** **Option B** — retirer `Token::Finally` du lexer.
`defer` couvre le besoin.

---

### 2.18 Parens optionnelles asymétriques

**PROP-033** · P1 · scope: parser

```axle
if cond { }     // OK
if (cond) { }   // OK
while cond { }
while (cond) { }
match x { }
match (x) { }
for x of arr { }
for (x of arr) { }
```

**Proposition.** **Option C (recommandée)** — laisser libres et
documenter un style guide neutre. Les parens autour de conditions
longues sont parfois utiles.

---

### 2.19 For-of : 10 sous-syntaxes

**PROP-034** · P1 · scope: parser

`parse_for_or_foreach` essaie en cascade ~10 formes (avec/sans parens,
typed/untyped, of/in, destructure brackets/parens, classic with/without
parens).

**Proposition.** Réduire à **deux formes canoniques** :

```axle
for x of expr { body }                       // foreach
for i = init; cond; update { body }          // classic (Go-style)
```

Suppressions cumulées : PROP-004 (drop in), retirer parens autour,
retirer typed-in-parens, retirer destructure-with-parens.

---

### 2.20 Semicolons : tantôt obligatoires, tantôt optionnels

**PROP-037** · P1 · scope: parser

| Statement | `;` obligatoire |
|---|---|
| `return expr;` | OUI |
| `free(expr);` | OUI |
| `do { } while cond;` | OUI |
| `let x = v` | optionnel |
| `expr` | optionnel |
| `throw e` | optionnel |
| `unset x` | optionnel |

**Proposition.** **Option A (Rust/Go strict)** — `;` obligatoire après
tout statement simple, optionnel après `{ }`.

**Impact tests.** Très large mais sed-able.

---

### 2.21 Pattern variant : sous-patterns non supportés

**PROP-047** · P1 · scope: parser + sema

```axle
match opt {
    Some(x) => f(x),         // OK
    Some(0) => g(),          // PARSE ERROR — expected identifier
}
```

`patterns.rs` :

```rust
loop {
    bindings.push(self.expect_identifier()?);   // identifier seulement
    ...
}
```

**Proposition.** Remplacer par `parse_pattern` récursif. Rename
`bindings : Vec<String>` → `subs : Vec<Pattern>`.

---

### 2.22 Pattern : `Color::Red` sans `(...)` traité comme Binding

**PROP-046** · P1 · scope: parser

```axle
match c {
    Color::Red    => f(),     // Binding("Color::Red") — anomalie
    Color::Green  => g(),
}
```

**Proposition.** Si `name` contient `::`, émettre `Pattern::Variant`
au lieu de `Pattern::Binding`.

---

### 2.23 `?.` SafeNav : asymétrie field/call/index

**PROP-049** · P1 · scope: parser

```axle
obj.method()        // MethodCall
obj?.method()       // (SafeFieldAccess) puis FunctionCall — DEUX étapes !
obj?[idx]           // PARSE ERROR
```

**Problème.** `obj?.method()` ne propage pas null comme attendu.

**Proposition.** Étendre `parse_postfix` sur `SafeNav` :

```text
obj?.method(args)  → SafeMethodCall { receiver, method, args }
obj?[idx]          → SafeIndexAccess { receiver, idx }
```

Ajouter variants HIR/sema/codegen.

**Complexité.** Moyenne (4 étages).

---

### 2.24 Compound assigns incomplets

**PROP-048** · P2 · scope: lexer + parser + sema + codegen

Parser accepte `+= -= *= /= %=`. Manquent :

```
<<=  >>=  &=  |=  ^=     (bitwise)
??=                       (null-coalesce)
&&=  ||=                  (logical court-circuit)
```

**Proposition.** Ajouter les 8 tokens + mapping
`compound_to_binary_op`. Pour `??=` / `&&=` / `||=` : émettre
`x = x ?? v` etc.

---

### 2.25 `Token::Inline` orphelin

**PROP-009** · P0 · scope: lexer

`Token::Inline` défini. Aucun parser ne le consume. Seulement
référencé dans le test du tokeniser.

**Proposition.** Retirer du lexer. `inline` redevient un identifier
valide.

---

### 2.26 `Token::Async` mixé entre keyword decl, prefix expr, et lambda flag

**PROP-066/067/068** · P2 · scope: parser

```axle
async fn f() { ... }              // async function — partial lowering
async { block }                   // async block — E0701
async (x) => expr                 // async lambda — PAS PARSÉ
```

**Proposition.** Si lambdas sont gardées (PROP-016), supporter
`async (x) => ...`.

---

### 2.27 Lambda body : pas de `{ block }`

**PROP-067** · P2 · scope: parser

`finish_lambda` hard-code `LambdaBody::Expression`. Pas de support
multi-statement.

**Proposition.** Après `=>`, si `LBrace`, parser un block.

---

### 2.28 Lambda typed params

**PROP-066** · P2 · scope: parser

Doc :

```axle
let add = (x : i32, y : i32) => x + y;
```

Parser drop le type (`param_type: None` hard-coded).

**Proposition.** Optionnel `: type` après chaque param.

---

### 2.29 Ternary `?:` et null-coalesce `??` : précédence identique

**PROP-051** · P1 · scope: parser

```rust
Token::Question         => Some((4, 3)),
Token::QuestionQuestion => Some((4, 3)),    // même bp
```

Commentaire dit « Null coalesce sits just above ternary » mais le code
les met au même niveau.

**Proposition.** `??` à `(6, 5)` pour binder strictement plus.

---

### 2.30 Range et shift : précédence identique

**PROP-050** · P1 · scope: parser

```rust
Token::ShiftLeft | Token::ShiftRight => Some((19, 20)),
Token::DotDot | Token::DotDotEq      => Some((19, 20)),
```

`1..10 << 2` parse en `(1..10) << 2`. Peu intuitif.

**Proposition.** Donner à range une priorité distincte (e.g. (17,18)
sous les shifts).

---

### 2.31 `Token::Shared` / `Volatile` / `Ptr` aussi identifiers

**PROP-061** · P2 · scope: parser

`expressions/prefix.rs:51-60` ré-accepte ces tokens comme identifiers
en position d'expression.

**Proposition.** **Option A** — retirer cette branche, réserver
vraiment les keywords.

---

### 2.32 Tuple : `()` et `(x,)` impossibles

**PROP-053** · P1 · scope: parser

```axle
()        // PARSE ERROR
(i32,)    // PARSE ERROR
(i32)     // grouped expr, pas tuple
```

**Proposition.** Étendre parser pour accepter `()` (unit tuple) et
`(x,)` (singleton via trailing comma).

---

### 2.33 Function type `fn(T) -> R` documenté mais non parsé

**PROP-052** · P1 · scope: parser

Doc :

> `fn(T) -> R` — fn pointer type

HIR a `HirType::Function(FunctionSig)`. Parser n'a pas de cas
`Token::Fn` en parse_base_type.

**Proposition.** Ajouter :

```text
Token::Fn :
    advance
    expect LParen
    let params = parse_type_list_until(RParen)
    expect RParen
    let ret = if match Arrow then parse_type else Void
    Ok(AxleType::Function { params, return_type, is_async: false, is_variadic: false })
```

---

### 2.34 `T[N]` array size : IntLiteral only

**PROP-054** · P1 · scope: parser

```rust
match &size_expr.kind {
    ExpressionKind::IntLiteral(n) => ...,
    _ => return Err("Array size must be an integer literal"),
}
```

`i32[const MAX]` ou `i32[N]` (où N est un const) échoue.

**Proposition.** Accepter aussi `Identifier` (sema résout en const
compile-time).

---

### 2.35 Doc parle de `u8` — type inexistant

**PROP-055** · P1 · scope: documentation

`ptr<u8>` dans la doc. Pas de unsigned types dans le lexer.

**Proposition.** Corriger la doc. Note : "unsigned types are not
exposed in surface syntax — use `i8` for byte buffers".

---

### 2.36 `extends` sur interface : parsé, pas propagé

**PROP-042** · P1 · scope: documentation + sema

`interface.rs` commentaire :

> Interface-to-interface inheritance is parsed for forward-compat;
> sema records the parent list on the HIR but doesn't yet propagate
> method signatures.

**Proposition.** Documenter dans language.md.

---

### 2.37 Variant `enum X { V(T1, T2) }` parsé / doc dit non

**PROP-045** · P1 · scope: documentation + parser

| Source | Forme |
|---|---|
| Parser | accepte `V(T1, T2)` (variants avec data) |
| Doc | `enum X : i32 { Red, Green = 5, Blue }` (discriminator-based) |
| Doc | "Not yet: destructuring — gated on enums-with-data" |
| Parser doc-form `: i32` | **NON supporté** |
| Parser doc-form `Green = 5` | **NON supporté** |

**Proposition.** **Option B (Rust-style)** : enums avec data. Aligner
doc sur parser, compléter sema.

---

### 2.38 Destructor `~ClassName()` documenté mais inaccessible

**PROP-063** · P2 · scope: parser ou documentation

```axle
class MyClass {
    ~MyClass() { /* destructor */ }
}
```

Parser `parse_class_decl` ne détecte pas `~` dans member loop.

**Proposition.** **Option B** — retirer de la doc. `defer` +
`Closeable.close()` couvrent les cas.

---

### 2.39 Spread `...args` absent

**PROP-071** · P2 · scope: parser + AST + HIR

Aucun token spread. HIR `FunctionSig.is_variadic` existe mais
inaccessible.

**Proposition.** Documenter "not in this version, gated" OU
implémenter (moyenne charge).

---


---

## §3 Sémantique — incohérences détectées

> Cette section ne couvre PAS les ghost features (§4) ni les
> features lowered-mais-cachées (§5).

---

### 3.1 `for-of` sur Array rejeté

**PROP-022** · P0 · scope: documentation OR sema/codegen

`sema/error/code.rs:E0517` :

> `for … of <expr>` iterable is not a `Range<T>` and the iterator-protocol
> lowering for arbitrary iterables (collections, strings, …) is not
> implemented yet.

Codegen `stmt/dispatcher.rs:99` :

```rust
match &iterable.ty {
    HirType::Range(elem_ty) => { /* ok */ }
    _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE))
}
```

Compile_fail sample `for_of_int_iterable.axle` confirme.

**Problème.** `language.md` parle de `for (i of iter)` général. En
pratique, seul `for (i of 0..n)` fonctionne.

**Proposition.** Doc fix immédiat ; à terme compléter lowering pour
Array (cf roadmap §3.2).

**Complexité.** Triviale doc.

---

### 3.2 `catch (Exception e)` ne catch pas les subclasses

**PROP-023** · P0 · scope: documentation

Stdlib commentaire :

> Codegen's compile-time dispatch compares class ids exactly, so a
> `catch (Exception e)` only catches values whose static type IS
> `Exception` — subclass dispatch is queued behind RTTI / landing-pad
> work.

`language.md` ne mentionne PAS cette limitation.

**Proposition.** Ajouter une caveat explicite dans language.md
section Exceptions.

---

### 3.3 Coercions string : `+ null` accepté, `+ i32` rejeté

**PROP-024** · P0 · scope: sema

Cf roadmap §5.2 :

- `s + 55` (s : string) — rejeté.
- `s + null` (s : string) — accepté silently, produit `"null"`.
- `s = null` (s : string) — message wrong (`String` capital).

**Proposition.** **Option A (strict)** — rejeter `string + null`
aussi. Cohérent avec strict-types.

---

### 3.4 Erreurs : `String` (capitalisé) au lieu de `string`

**PROP-026** · P0 · scope: sema error rendering

Roadmap §5.2 :

> Message wrong : `Cannot assign void? to a slot of type String`
> (capital S = the boxed class form).

**Proposition.** Dans `pretty/*`, traduire `HirType::String` en
"string" (lowercase, primitive). Réserver "String" pour la classe
boxed (PROP-079).

---

### 3.5 Implicit `this.` qualifier — non documenté

**PROP-058** · P1 · scope: documentation

Sample `class_methods.axle` :

```axle
class Counter {
    value : i32,
    fn double() : i32 {
        return value + value;          // ← non-qualified !
    }
}
```

**Proposition.** Documenter : "Inside a method body, unqualified
field reads default to `this.<field>` when no local of the same name
shadows it."

---

### 3.6 Default constructor synthétisé — non documenté

**PROP-025** · P0 · scope: documentation OR sema

```axle
class Box { public value : i32; }
let p : Box = new Box();     // ← Pas de constructor défini !
```

**Proposition.** **Option A** — documenter l'existence du default
ctor synthétisé.

---

### 3.7 `is_final` parsé puis discardé

**PROP-010** · P0 · scope: lexer/parser

```rust
// Consume `final` modifier (immutability semantics handled in Phase 05+).
let _is_final = self.match_token(&Token::Final);
```

**Proposition.** **Option B** — retirer `Token::Final` du parser
(use `const`). Vérifier pas d'autre usage.

---

### 3.8 `is_abstract` stocké mais jamais enforcé

**PROP-011** · P0 · scope: sema

`abstract class X { }` parse mais `new X()` est accepté. Aucun check
sema n'utilise le flag.

**Proposition.** Ajouter check sema qui rejette
`HirExprKind::{HeapAlloc,StackAlloc,SharedAlloc,ArenaAlloc} { ty: User(tid) }`
quand `is_abstract == true`. Nouveau code E0022 ou réutiliser E0014.

---

### 3.9 `volatile` parsé puis ignoré

**PROP-012** · P0 · scope: documentation OR codegen

`language.md` :

> `volatile` (PARTIAL — not observed by codegen)

**Proposition.** Émettre un warning W01xx à chaque usage.

---

### 3.10 Catalogue d'erreurs : drift code vs doc

**PROP-015** · P0 · scope: documentation

Comparaison code vs doc — divergence majeure :

| Code | Doc dit | Vraie sémantique |
|---|---|---|
| E0004 | Catch subtype dispatch | Cannot assign to immutable |
| E0009 | Non-bool condition | Return type mismatch |
| E0013 | Unreachable statement | Continue outside loop |
| E0017 | Field not in struct | Undefined namespace |
| E0018 | Method not on class | Callee not callable |
| E0021 | Missing super() | Unreachable code after terminator |
| E0294 | Bounds OOB | Index proven negative |
| E0295 | Bounds violation | Not statically provable |
| E0502 | Double move | RESERVED |
| E0503 | Move out of borrow | RESERVED |
| E0505 | Closure capture | Conditional consume |
| E0506 | Flow states join | Use after free |
| E0507 | Move from destructor | RESERVED |
| E0508 | Self-reference cycle | Refcount imbalance |
| E0704 | Top-level global | unset(x) |

**Proposition.** Régénérer `catalogue.md` depuis `code.rs`.

---

### 3.11 Top-level global : sema accepte, codegen rejette

**PROP-021** · P0 · scope: sema

```axle
let counter : i32 = 0;       // top-level
fn main() : i32 {
    return counter;           // sema OK, codegen → Unsupported (no span!)
}
```

**Proposition.** Allouer **E0706** + check sema qui détecte les
accès Global depuis fn body et émet E0706 avec span.

---

### 3.12 Checked vs unchecked exception : partiel

**PROP-075** · P2 · scope: sema

Roadmap §5.4. Sema accepte n'importe quel `throw e` sans
distinguer checked/unchecked.

**Proposition.** Compléter en parcourant la hiérarchie : si `extends
RuntimeException`, unchecked ; sinon checked → `throws` requis.

---

### 3.13 `synchronized` sans lock — sémantique floue

**PROP-083** · P3 · scope: parser OR documentation

```axle
synchronized { ... }            // OK mais que synchronize ?
synchronized (mtx) { ... }      // OK, sémantique claire
```

**Proposition.** **Option A** — rendre `(lock)` obligatoire.

---

### 3.14 `is_shared` hard-coded false sur struct fields

**PROP-039** · P1 · scope: documentation

Pas de syntaxe `shared field : T`.

**Proposition.** **Option B** — documenter "fields are never shared
individually ; the whole instance is shared via `shared<T>`".

---

### 3.15 Visibility absente au top-level

**PROP-040** · P1 · scope: parser

`language.md` canonical order :

> [visibility] [static] [final] [volatile] [async] Type name [= value]

Mais `parse_declaration` ne lit aucun Public/Private/Protected.

**Proposition.** Court terme : documenter "Top-level visibility is
implicit (module-public)." Long terme : implémenter.

---

### 3.16 `static fn` parsé, `static field` non

**PROP-041** · P1 · scope: parser

`try_parse_method` consume `Token::Static`. `parse_struct_field` ne
le lit pas.

```axle
class C {
    static fn factory() : C { ... }    // OK
    static count : i32;                 // PARSE ERROR
}
```

**Proposition.** Étendre `parse_field_modifiers` pour
`Token::Static`. Sema : storage statique single-instance.

---

### 3.17 `spawn builtin(...)` — rejet silencieux

**PROP-059** · P1 · scope: sema diagnostic

Tripwire §14.9 :

> `spawn builtin(args)` against `println` is intentionally unsupported.

**Proposition.** Diagnostic dédié : "Cannot spawn a builtin
(println, print, …) ; wrap it in a free function then spawn that."

---

### 3.18 `for-of` induction var rejetée comme immutable

Pas de PROP active — comportement OK, juste à documenter dans
language.md :

> The iteration variable of a `for-of` loop is an immutable binding
> tied to the loop's induction phi. Reassigning or compound-mutating
> it is rejected (E0004).

---


---

## §4 Features parsées mais non lowered (ghost features)

> Tableau exhaustif. Chaque entrée reçoit une décision :
> **REJECT-AT-PARSER**, **GATE-VIA-E07xx**, ou **IMPLEMENT-COMPLETELY**.

### 4.1 Vue d'ensemble

| Feature | Parser | HIR variant | Sema rejection | PROP | Décision |
|---|---|---|---|---|---|
| Lambda `(x) => …` | OK | `HirExprKind::Lambda` | E0700 | PROP-016 | GATE-VIA-E07xx + DOCUMENT |
| Async block `async {…}` | OK | `HirExprKind::AsyncBlock` | E0701 | PROP-017 | GATE-VIA-E07xx + DOCUMENT |
| Try-with-resources | OK | `HirStmtKind::TryResources` | E0703 | PROP-018 | GATE-VIA-E07xx + DOCUMENT |
| `unset name` | OK | `HirStmtKind::Unset` | E0704 | PROP-019 | **REJECT-AT-PARSER** (remove keyword) |
| Nested type decl | OK | `NestedItemRef::Type` | E0705 | PROP-020 | GATE-VIA-E07xx + DOCUMENT |
| Top-level globals | OK | `HirExprKind::Global` | NONE (codegen) | PROP-021 | **GATE-VIA-E0706** (new) |
| `finally` block | NO (token reserved) | — | — | PROP-032 | REJECT-AT-LEXER |
| `extern "C"` | NO (doc-only) | — | — | PROP-008 | DOC fix |
| Enum `: i32 { Red = 5 }` | NO | — | — | PROP-045 | DOC-DECISION |
| `T?` nullable suffix | NO (actual `T \| null`) | — | — | PROP-002 | **IMPLEMENT** parser |
| Enum variants with data | OK | partial | partial | PROP-045 | **IMPLEMENT** (sema + match) |
| `fn(T) -> R` function type | NO | `HirType::Function` exists | — | PROP-052 | **IMPLEMENT** parser |
| Variadic `...args` | NO | `FunctionSig.is_variadic` | — | PROP-071 | GATE |
| Async lambda `async (x) =>` | NO | LambdaExpr.is_async exists | — | PROP-068 | **IMPLEMENT** parser |
| Lambda block body | NO | LambdaBody supports | — | PROP-067 | **IMPLEMENT** parser |
| Lambda typed params | NO | LambdaParam.param_type exists | — | PROP-066 | **IMPLEMENT** parser |
| `?.()` null-safe method | NO | — | — | PROP-049 | **IMPLEMENT** |
| `?.[]` null-safe index | NO | — | — | PROP-049 | **IMPLEMENT** |
| `??=` compound | NO | — | — | PROP-048 | **IMPLEMENT** |
| Bitwise compound assigns | NO | — | — | PROP-048 | **IMPLEMENT** |
| Logical compound assigns | NO | — | — | PROP-048 | **IMPLEMENT** |
| `()` empty tuple | NO | — | — | PROP-053 | **IMPLEMENT** or DOC |
| `(x,)` singleton tuple | NO | — | — | PROP-053 | **IMPLEMENT** or DOC |
| Labelled break/continue | NO | — | — | — | OUT OF SCOPE |
| `impl Trait for T` | NO | — | — | — | OUT OF SCOPE |
| Operator overloading | NO | — | — | — | OUT OF SCOPE |
| Properties (get/set) | NO | — | — | PROP-065 | OUT OF SCOPE |
| Destructor `~ClassName()` | NO | — | — | PROP-063 | **DOC** (remove from doc) |
| Spread `...` | NO | — | — | PROP-071 | GATE |
| Unsigned `u8`...`u64` | NO | — | — | PROP-055 | DOC (drop from doc) |
| `arena { ... }` block | TBD | — | — | PROP-082 | INVESTIGATE |

### 4.2 Détails

**E07xx existing gates (OK)** : E0700, E0701, E0703, E0704, E0705.
À documenter explicitement dans language.md (PROP-016 à PROP-020).

**Missing E0706** : top-level globals. PROP-021.

**Keywords to remove** : `unset` (PROP-019), `finally` (PROP-032),
`inline` (PROP-009), `final` (PROP-010), `auto` (PROP-013).

**Doc-only mentions** : `extern "C"` (PROP-008), `u8` (PROP-055),
destructor `~ClassName()` (PROP-063).

---

## §5 Features lowered mais inutilisables ou cachées

### 5.1 `HirType::Function` — pas de constructor surface

Le HIR a `HirType::Function(FunctionSig)`, le codegen sait lowerer les
appels indirects. Mais aucune expression surface ne produit une
fn-typed value (pas de `&my_function`, pas de coercion auto, lambdas
gated E0700).

**PROP-052** : ajouter parsing `fn(T) -> R` au parser.

### 5.2 `HirType::Borrow(T)` — borrow type sans surface

Roadmap §5.3 :

> Axle has no surface `&` operator today.

Mais `prefix.rs:76-80` accepte `&` prefix → `AddressOf`. Contradiction.

**PROP-062** : clarifier la doc (drop ou définir).

### 5.3 SIMD `Vec { elem, lanes }`

Phase 3 gated. `HirType::Vec` existe. Parser ne reconnaît pas `f32x4`
en tant que type primitif. Pas d'action immédiate.

### 5.4 `AsyncFuture<T>` — async fn body non lowered

Roadmap §3.5. `async fn f() : T { … }` parse, HIR variant existe,
codegen body non lowered.

**Doc fix** : préciser status SPEC dans language.md (PROP-017
related).

### 5.5 `HirCallTarget::Builtin` — accès indirect via classes facades

Builtins (`println`, `print`, etc.) ne sont pas appelables comme free
fns (cf `prelude.toml` commentaire). Toujours `Console.println(...)`.
**OK** comme c'est.

### 5.6 Memory-aware pointer types — pas de surface

HIR a `ArenaRef`, `HeapOwned`, `HeapShared`, `Borrow`. Le parser ne
sait construire que via `mut<T>` / `own<T>` / `shared<T>` sur params,
et via `new` / `malloc` pour heap.

**Documenter** le mapping clairement.

---

## §6 Naming utilisateur — incohérences

### 6.1 Tableau renommage proposé

| Actuel | Proposé | PROP | Rationale |
|---|---|---|---|
| `boolean` keyword | `bool` | PROP-001 | Aligner `i32`, `f32` ; aligner doc |
| `T \| null` | `T?` | PROP-002 | Aligner doc |
| `Nullable<T>` (HIR Display) | `T?` | PROP-002 | Idem |
| `Boolean` (AST Display) | `bool` | PROP-001 | Idem |
| `String` dans erreurs | `string` | PROP-026 | Surface-spell |
| `Token::Inline` | (retirer) | PROP-009 | Orphan |
| `final` modifier | (retirer) | PROP-010 | Use `const` |
| `Token::Auto` | (retirer) | PROP-013 | Use `let` inference |
| `Token::Unset` | (retirer) | PROP-019 | Semantics not pinned |
| `Token::Finally` | (retirer) | PROP-032 | `defer` suffices |
| `Token::Switch/Case/Default` | (retirer) | PROP-028 | `match` couvre |
| `Token::In` (for-loop) | (retirer) | PROP-004 | Use `of` only |
| `Token::Tilde` wildcard | (retirer) | PROP-005 | Use `_` only |
| `for-in` | (retirer) | PROP-004 | TS drift |
| `switch` | (retirer) | PROP-028 | `match` |
| `when` (doc) | `if` | PROP-006 | Code says `if` |
| `extern "C"` (doc) | `native fn` | PROP-008 | Code says native |
| `volatile` | gated/retirer | PROP-012 | No-op silencieux |
| `abstract` | enforce/retirer | PROP-011 | No-op silencieux |
| `inline` | retirer | PROP-009 | Orphan |
| `?.` | étendre `?.()` `?.[]` | PROP-049 | Incomplet |

### 6.2 Stdlib publique

Quelques noms à reviewer :

- `Console.println` / `printI32` / `printlnBool` etc — l'absence
  d'overload resolution oblige les suffixes. Acceptable.
- `process::argAt` — possible SIGSEGV connu (roadmap §2).
  Renommer ? `argv(i)` plus standard.

---

## §7 Complétude par axe

### 7.1 Opérateurs

| Famille | Op | État | PROP |
|---|---|---|---|
| Arithmétique | `+` `-` `*` `/` `%` | OK | — |
| Comparaison | `==` `!=` `<` `<=` `>` `>=` | OK | — |
| Logique | `&&` `\|\|` `!` | OK | — |
| Bitwise | `&` `\|` `^` `~` `<<` `>>` | OK | — |
| Assignment | `=` | OK | — |
| Compound arith | `+=` `-=` `*=` `/=` `%=` | OK | — |
| Compound bit | `<<=` `>>=` `&=` `\|=` `^=` | **MISSING** | PROP-048 |
| Compound null | `??=` | **MISSING** | PROP-048 |
| Compound logic | `&&=` `\|\|=` | **MISSING** | PROP-048 |
| Pre/Post-Inc/Dec | `++` `--` | OK | — |
| Range | `..` `..=` | OK | PROP-050 |
| Null coalesce | `??` | OK | PROP-051 |
| Null safe field | `?.` | partial | PROP-049 |
| Null safe call | `?.()` | **MISSING** | PROP-049 |
| Null safe index | `?.[]` | **MISSING** | PROP-049 |
| Ternary | `? :` | OK | — |
| Cast | `as` | OK | — |
| Type check | `is` `!is` | OK | — |
| Address of | `&` prefix | parsed | PROP-062 |
| Deref | `*` prefix | parsed | PROP-062 |
| Spread | `...` | **MISSING** | PROP-071 |
| Path | `::` | OK | — |

### 7.2 Contrôle de flux

| Construction | État | Note |
|---|---|---|
| `if` / `else` / `else if` | OK | — |
| `while` | OK | — |
| `do { } while cond;` | OK | `;` mandatory (PROP-037) |
| `for (init; cond; update)` | OK | — |
| `for x of <Range>` | OK | — |
| `for x of <Array>` | **REJECTED** E0517 | PROP-022 |
| `for x in …` | OK = `for-of` | PROP-004 |
| `for [x,y] of pairs` | OK | — |
| `match` (stmt + expr) | OK | — |
| Match guards `if` | OK | PROP-006 |
| Match or-patterns | OK | — |
| Match struct patterns | OK parser, partial sema | PROP-070 |
| Match variant w/ sub-pattern | partial | PROP-047 |
| Match exhaustivité | partial | — |
| `switch / case / default` | OK (à retirer) | PROP-028 |
| `try` / `catch` | OK (no subtype) | PROP-023 |
| `try` / `finally` | **REJECTED** | PROP-032 |
| `try-with-resources` | **REJECTED** E0703 | PROP-018 |
| `throw expr` | OK | — |
| `defer` | OK | — |
| `synchronized` | OK (lock optionnel — PROP-083) | — |
| `spawn` | OK | — |
| `await` | OK | — |
| `async { block }` | **REJECTED** E0701 | PROP-017 |
| `break` / `continue` | OK (no labels) | — |
| `return` | OK | — |
| Implicit return | partial (samples) | PROP-072 |

### 7.3 OO

| Feature | État | PROP |
|---|---|---|
| `class` | OK | — |
| `struct` | OK | — |
| `interface` | OK (sans `fn`) | PROP-030 |
| `enum` simple | OK | — |
| `enum` w/ data | parser OK, sema partial | PROP-045 |
| `enum X : T { …=N }` | **MISSING** parser | PROP-045 |
| `extends` (single) | OK | — |
| `implements` (multiple) | OK (no subtype dispatch) | PROP-023 |
| Interface `extends I, J` | parsed, not propagated | PROP-042 |
| `constructor` | OK | — |
| Default ctor | OK silencieux | PROP-025 |
| Destructor `~ClassName()` | **MISSING** | PROP-063 |
| `super(args)` head | OK | PROP-031 |
| `super(args)` body | OK | PROP-031 |
| `this` | OK | — |
| Implicit `this.field` | OK silencieux | PROP-058 |
| `static fn` | OK | — |
| `static field` | **MISSING** | PROP-041 |
| `abstract class` | parsed, not enforced | PROP-011 |
| `final class` | **MISSING** | PROP-064 |
| `final method/field` | parsed silently | PROP-010 |
| Visibility field | OK (default private) | — |
| Visibility method | **MISSING** parser | PROP-040 |
| Visibility top-level | **MISSING** parser | PROP-040 |
| Properties (get/set) | **MISSING** | PROP-065 |
| Method overload (FFI) | **MISSING** | (doc) |
| Generic class | partial mono | — |
| Generic method | partial mono | — |
| Type param bounds | parsed, not enforced | — |
| Variance | **MISSING** | — |
| `impl T { }` block | OK | PROP-036 |
| `impl I for T` | **MISSING** | (out of scope) |

### 7.4 Types

| Type | État | PROP |
|---|---|---|
| `i8` … `i64` | OK | — |
| `u8` … `u64` | **MISSING** | PROP-055 |
| `f32` `f64` | OK | — |
| `boolean` (surface) | OK → `bool` | PROP-001 |
| `char` | OK | — |
| `string` (surface) | OK | — |
| `String` (boxed class) | **NOT EXPOSED** | PROP-079 |
| `void` | OK | — |
| `T[N]` (fixed) | OK (N intliteral) | PROP-054 |
| `T[]` (dynamic) | OK | — |
| `(T,U)` tuple | OK (no `()`/`(x,)`) | PROP-053 |
| `Range<T>` | partial | — |
| `Future<T>` | OK | — |
| `AsyncFuture<T>` | partial | — |
| `T?` / nullable | OK via `T \| null` | PROP-002 |
| `ptr<T>` | OK | — |
| `fn(T) -> R` | **MISSING** parser | PROP-052 |
| Generic instantiation | partial mono | — |
| SIMD `f32x4` | gated Phase 3 | — |
| `auto` / inferred | OK (drift) | PROP-013 |

### 7.5 Async / concurrence

| Feature | État | PROP |
|---|---|---|
| `spawn fn(args)` | OK | — |
| `spawn obj.method(args)` | OK | — |
| `spawn builtin(args)` | rejected (intentional) | PROP-059 |
| `await fut` | OK | — |
| `async fn` declaration | parsed, body not lowered | doc |
| `async { block }` | **REJECTED** E0701 | PROP-017 |
| `async (x) => ...` | **MISSING** parser | PROP-068 |
| Double-await | partial sema | roadmap |
| Channels | **MISSING** | — |
| Locks (stdlib classes) | OK | — |
| ThreadPoolExecutor | **BROKEN** (stale meta) | roadmap §2 |
| AtomicReference<T> | gated generics | roadmap |
| Runnable callback | **MISSING** (closure ABI) | roadmap |

### 7.6 Mémoire

| Feature | État | PROP |
|---|---|---|
| `mut<T>` param | OK | — |
| `own<T>` param | OK | — |
| `shared<T>` param | OK | — |
| Default borrow | OK | — |
| `new ClassName(args)` | OK | — |
| `malloc<T>(count)` | OK | — |
| `free(expr);` | OK | — |
| `defer expr;` | OK | — |
| `arena { ... }` | **TO VERIFY** | PROP-082 |
| `&expr` borrow expr | parsed (contradicts doc) | PROP-062 |
| `*expr` deref | parsed (partial doc) | PROP-062 |

### 7.7 Exceptions

| Feature | État | PROP |
|---|---|---|
| `throws Exc1, Exc2` | OK | — |
| `try { } catch (X x) { }` | OK | — |
| Subtype catch dispatch | **NO** | PROP-023 |
| `finally` | **NO** | PROP-032 |
| `try-with-resources` | **REJECTED** E0703 | PROP-018 |
| `throw expr` | OK | — |
| Exception hierarchy | OK | — |
| Field inheritance | **NO** | PROP-043 |
| Ctor-throw with extends Exception | broken | PROP-044 |
| Rethrow | OK | — |
| Checked vs unchecked | partial | PROP-075 |

### 7.8 Modules / imports / visibility

| Feature | État | PROP |
|---|---|---|
| `use a::b;` | OK | — |
| `use a::b as c;` | OK | — |
| `use a::{X, Y};` | OK | — |
| `use a::{X as Y};` | OK | — |
| Trailing comma in group | OK | — |
| Empty group `use a::{};` | rejected | OK |
| `use a::b;` then `b::name` | rejected | PROP-057 |
| Deep groups `a::{b::{c}}` | rejected | PROP-074 |
| Top-level visibility | **NO** parser | PROP-040 |
| Re-export | **MISSING** | — |
| `mod` keyword | **MISSING** | — |

---


## §8 Comparatif avec TypeScript

### 8.1 Où Axle s'écarte volontairement (justifié)

| Concept | TS | Axle | Rationale |
|---|---|---|---|
| Types explicites | inférables | obligatoires sur signatures/fields | low-level, ABI clarté |
| GC | OUI | NON (arena/heap/shared/borrow) | low-level, perf |
| Nullable | `T \| undefined` | `T?` (proposé) | non-null par défaut |
| Generic mono | non | OUI (Phase 3) | perf, ABI mono FFI |
| Async runtime | event-loop | threads OS (spawn) + state machine (gated) | low-level, no runtime overhead |
| Memory model | GC implicit | `mut<T>` / `own<T>` / `shared<T>` | manual control |
| `extern "C"` | OUI | `native fn` | proc-macro shim Rust-side |

### 8.2 Où Axle s'écarte sans raison apparente — à corriger

| Concept | TS | Axle | Action |
|---|---|---|---|
| `boolean` keyword | OUI | OUI → rename `bool` | PROP-001 |
| `for-in` vs `for-of` | distincts (keys vs values) | identiques | PROP-004 |
| `_` wildcard | non TS, mais Rust standard | `_` ET `~` | PROP-005 |
| Nullable syntax | `T \| null` (TS) | `T \| null` mais doc dit `T?` | PROP-002 |
| Lambda syntax | `(x : T) => …` | `(x) => …` (no types) | PROP-066 |
| `class` body separator | `;` ou newline | `,` / `;` / nothing | PROP-029 |
| `interface` method | `name(p: T): R;` | `name(p:T):R;` ✓ | OK |

### 8.3 Où Axle copie TS mais devrait s'écarter pour rester low-level

| Concept | TS | Axle | Action |
|---|---|---|---|
| `boolean` | mot long | `boolean` | renommer en `bool` — PROP-001 |
| `String` boxed | unifié `string` | confusion `string` vs `String` | PROP-026, PROP-079 |
| `auto` keyword | — | TS-shaped, cassé doc | retirer — PROP-013 |
| `extern "C"` (doc TS-ish) | — | `native fn` correct | doc fix — PROP-008 |
| `final` keyword | TS-readonly | parsé silencieusement | retirer — PROP-010 |

---

## §9 Catalogue actionable des propositions

> Une ligne par proposition. Format optimisé pour le prompt Claude Code
> ultérieur. Chaque proposition est **indépendante**, sauf marquage
> `dépend de PROP-xxx`.

### 9.1 Propositions P0

| ID | Titre | Scope | Prompt suggéré | Tests à toucher |
|---|---|---|---|---|
| PROP-001 | Rename `boolean` → `bool` everywhere | lexer + parser + ast + hir + stdlib + samples + docs | "Renomme le keyword surface `boolean` en `bool`. Token::TypeBoolean → TypeBool, `#[token(\"bool\")]`, AxleType::Boolean → Bool, Display. Sed stdlib `.axle` et samples. Update language.md. HirType::Bool déjà OK." | Tous samples utilisant `boolean` à sed |
| PROP-002 | Adopt `T?` nullable suffix at parser | parser + samples + docs | "Dans parse_type, après parse_base_type+parse_array_suffix, si Token::Question suit, wrapper en Nullable. Retire la branche Pipe+Null. Sed samples `T \| null` → `T?`. Doc deja T?." | Sed samples |
| PROP-003 | Remove C-style function declaration | parser + tests | "Dans parse_declaration, supprime les branches is_type_token traitées comme fonction. Garde uniquement Token::Fn et Token::Native. Retire try_parse_method type-first, parse_function_decl_with_static, is_function_declaration." | Tests parser ciblés |
| PROP-004 | Remove `for-in`, keep only `for-of` | lexer + parser + sema + codegen + samples | "Dans finish_for_of_or_in, n'accepte que Of. Sema : retire for_in et HirForInStmt. Codegen : retire bras ForIn. Sed samples `for ... in` → `for ... of`. Token::In garde pour patterns." | Sed range.axle |
| PROP-005 | Remove `~` wildcard, keep `_` only | parser + tests | "Retire branche Tilde => Wildcard. Ajoute détection explicite Identifier(\"_\") → Wildcard." | Test parser |
| PROP-006 | Doc fix: guards `if` not `when` | docs | "Dans language.md, remplace `n when n > 100` par `n if n > 100`." | Aucun |
| PROP-007 | Explicit `_` wildcard at parser | parser + docs | "Étend PROP-005 + doc explicite." | Test |
| PROP-008 | Doc fix: `native fn` not `extern \"C\"` | docs | "Dans language.md section C interop, remplace extern \"C\" fn ... ptr<u8> par native fn ... ptr<i8>. Note u8 inexistant." | Aucun |
| PROP-009 | Remove orphan `Token::Inline` | lexer + tests | "Retire Token::Inline et `#[token(\"inline\")]`. Update keyword test." | Test lexer |
| PROP-010 | Remove `final` keyword | lexer + parser + tests | "Retire Token::Final. Retire les 2 lignes match_token(Final) dans parse_field_modifiers. Doc: retire final de canonical order." | Tests lexer/parser |
| PROP-011 | Enforce `abstract class` not instantiable | sema + samples | "Ajoute check sema rejetant HeapAlloc/StackAlloc/SharedAlloc/ArenaAlloc { ty: User(tid) } quand types[tid].is_abstract == true. Nouveau E0022 ou réutilise E0014. Sample compile_fail." | 1 sample nouveau |
| PROP-012 | Warning on `volatile` usage | sema + diagnostics | "Créer catégorie warning (si pas existante). W0101 sur chaque field is_volatile=true." | Test warning |
| PROP-013 | Remove `auto` type keyword | lexer + parser + docs | "Retire Token::Auto. Retire branche Auto => Inferred. `let x = v` continue via path inferré. Doc: réécris la doctrine inference." | Tests |
| PROP-014 | Drop `->` return type, keep `:` | parser + samples | "Dans parse_fn_function_decl_with_static, retire `|| match_token(Arrow)`. Token::Arrow garde au lexer (pour fn type PROP-052). Sed samples utilisant `-> R`." | Sed samples |
| PROP-015 | Regenerate error catalogue | docs | "Réécris .claude/docs/errors/catalogue.md depuis code.rs doc-comments. Liste seulement codes alloués (skip E0502/E0503/E0507 réservés)." | Aucun |
| PROP-016 | Doc lambdas SPEC-ONLY (E0700) | docs | "language.md section Lambdas, garde SPEC ONLY + précise rejection sema E0700 avec span. Lien roadmap §3.5." | Aucun |
| PROP-017 | Doc `async { block }` SPEC-ONLY (E0701) | docs | "Note dans language.md : async fn parsed mais body gated. async { ... } rejeté E0701. spawn+Future supportés." | Aucun |
| PROP-018 | Doc try-with-resources SPEC-ONLY (E0703) | docs | "Doc: syntaxe try (r:T=init) { body } SPEC ONLY rejetée E0703. Pointer defer comme alternative." | Aucun |
| PROP-019 | Remove `unset` keyword | lexer + parser + hir + sema + tests | "Retire Token::Unset, parse_unset, HirStmtKind::Unset, E0704, codegen Unset arm. Adapte sample pending malloc_free.axle. Retire test E0704 ou réutilise." | Sample pending modif |
| PROP-020 | Doc nested type decl SPEC-ONLY (E0705) | docs | "Doc: declarations de type imbriquées rejetées E0705. Seul fn imbriqué lift to top-level." | Aucun |
| PROP-021 | Add E0706 top-level globals | sema + samples | "code.rs: add E0706. unsupported_features.rs visit_expr étend pour rejeter HirExprKind::Global avec span via SemanticError::global_not_implemented. Codegen Global → internal_err(GLOBAL_LEAKED_PAST_SEMA). Sample compile_fail." | 1 sample nouveau |
| PROP-022 | Doc `for-of` over Array E0517 | docs | "language.md: for (i of <range>) seule forme supportée. Itérer array/collection rejeté E0517. Workaround classic for loop." | Aucun |
| PROP-023 | Doc catch no-subtype-dispatch | docs | "language.md Exceptions: warning explicite. catch (Exception e) ne catch PAS IOException lancé. Catcher la classe la plus précise. Lien roadmap §6.1." | Aucun |
| PROP-024 | Reject `string + null` strict | sema | "Sema check binary `+` quand opérande String et autre NullLiteral → E0001 (ou nouveau code). Aligner avec rejet string+i32." | 1 compile_fail |
| PROP-025 | Doc default ctor synthesis | docs | "language.md Classes: ajoute note default ctor zero-arg synthétisé." | Aucun |
| PROP-026 | Sema rendering surface name | sema (pretty) | "Pretty: HirType::String → `string` (lowercase). Réserver `String` capital pour boxed class (PROP-079). Idem Nullable → `T?`." | Update compile_fail msgs |

### 9.2 Propositions P1

| ID | Titre | Scope | Prompt |
|---|---|---|---|
| PROP-027 | Reject `let mut x` | parser | "parse_let_decl: remplace let _is_mut par rejection avec hint." |
| PROP-028 | Remove `switch` construct | lexer + parser + sema + codegen | "Retire Token::Switch/Case/Default. switch.rs entier. HirStmtKind::Switch + builder. switch_stmt::lower_switch. Sed si présent." |
| PROP-029 | Class field separator `;` mandatory | parser + samples | "parse_field_separator: retire acceptation Comma. Exige Semicolon entre fields ; optional avant }. Sed stdlib + samples." |
| PROP-030 | Interface methods require `fn` | parser + stdlib | "parse_interface_decl: exige Token::Fn avant name. Sed stdlib." |
| PROP-031 | Drop ctor head super clause | parser | "parse_constructor: retire bloc `if match Colon → super_args`. Ctor body seul porteur. Sema déjà émet E0021 si super manquant." |
| PROP-032 | Remove `Token::Finally` | lexer + tests | "Retire Token::Finally. defer suffit." |
| PROP-033 | Parens-around-condition convention | parser + docs | "Choix arbitré: laisser libres (option C) + style guide. Si retire: ~5 lignes par construction." |
| PROP-034 | Simplify for-loop syntaxes | parser + samples | "Garde 2 formes: for x of expr { body } (avec destructure [x,y]), for init; cond; update { body } (Go-style sans parens). Retire parens, typed, parens-destructure. Dépend PROP-033, PROP-004." |
| PROP-035 | Reduce var decl to `let` + `const` | parser + samples | "Réduit à: let name [: T] [= v]; const name : T = v; Retire type-first, shared/volatile modifiers sur var. Dépend PROP-012." |
| PROP-036 | Remove `impl T { }` block | parser | "Retire Token::Impl du dispatch. Retire impl_block.rs. Garde Token::Impl pour futur." |
| PROP-037 | Strict `;` after simple stmt | parser | "Exige `;` après statement simple (let, expr, throw, super, break, continue, return). Optional après bloc { }." |
| PROP-038 | Doc annotations scope | docs | "language.md: documente @vectorize/@unroll scope loops only." |
| PROP-039 | Drop `is_shared` on StructField | ast + parser | "Retire is_shared: bool de StructField. Doc: shared instance-level via ownership." |
| PROP-040 | Visibility for top-level fn/class/method | parser + samples | "parse_declaration consume Public/Private/Protected en tête. Idem try_parse_method. Stocke visibility. Doc fix canonical order." |
| PROP-041 | Parse `static field` | parser + sema | "parse_struct_field consume Token::Static. Sema: single-instance storage. Codegen: LLVM global." |
| PROP-042 | Doc interface extends limitation | docs | "Doc: interface X extends Y parsé, méthodes non propagées (classes doivent re-déclarer)." |
| PROP-043 | Doc field inheritance not wired | docs | "Doc: subclasses ne voient pas fields parent (cf roadmap §11.4)." |
| PROP-044 | Doc ctor-throw limitation | docs | "Doc: ctor extends Exception skip user body. Pas de logique dans ctor exception perso." |
| PROP-045 | Enum shape: Rust-style | parser + sema + docs | "Option B: retire syntaxe `enum X : i32 { Red = 5 }` (jamais parsée). language.md: enums supportent variants with data. Compléter sema enums-with-data." |
| PROP-046 | Pattern scoped-path → Variant | parser | "parse_base_pattern: si name a `::`, et pas de LParen/LBrace/DotDot suivant, émet Pattern::Variant {name, subs: vec![]}." |
| PROP-047 | Sub-patterns in variant | parser + ast | "Remplace expect_identifier par parse_pattern récursif. Rename bindings → subs: Vec<Pattern>." |
| PROP-048 | Add missing compound assigns | lexer + parser + sema + codegen | "Add tokens <<= >>= &= \|= ^= ??= &&= \|\|=. Extend compound_to_binary_op. Sucre pour ??=, &&=, \|\|=." |
| PROP-049 | Extend `?.` to call/index | parser + ast + hir + sema + codegen | "parse_postfix SafeNav: LParen → SafeMethodCall, LBracket → SafeIndexAccess. Ajoute variants HIR/sema/codegen." |
| PROP-050 | Adjust range precedence | parser + tests | "operator.rs: DotDot/DotDotEq à (17, 18) ou (21, 22). Documente." |
| PROP-051 | Bump `??` above `?:` | parser + tests | "QuestionQuestion: (4,3) → (6,5)." |
| PROP-052 | Parse `fn(T) -> R` type | parser | "parse_base_type: branche Token::Fn. Consume fn ( type-list ) -> type. AxleType::Function. Support async fn." |
| PROP-053 | Allow `()` and `(x,)` tuples | parser | "parse_base_type LParen: accepte vide (RParen immédiat) et trailing comma. Idem parse_paren_or_tuple côté expr." |
| PROP-054 | Allow constant ident as array size | parser + sema | "parse_array_suffix accepte Identifier en plus IntLiteral. Sema résout en const compile-time." |
| PROP-055 | Doc drop `u8` | docs | "language.md C interop: ptr<u8> → ptr<i8>. Note unsigned types not exposed." |
| PROP-056 | Doc clarify inference policy | docs | "language.md: réécris 'No inference at the declaration site'. let omet le type quand init non-ambigu." |
| PROP-057 | Module-qualified `use` | sema | "Roadmap §5.1 path 1: surface namespace binding quand use <module-path>; walk module exports pour alias::name." |
| PROP-058 | Doc implicit `this.field` | docs | "language.md Classes: unqualified field reads default to this.<field> if no local shadows." |
| PROP-059 | Improve `spawn builtin` diagnostic | sema | "Détecte spawn <expr> avec call target Builtin. Émet E0xxx avec message clair." |

### 9.3 Propositions P2 / P3

| ID | Titre | Scope | Prompt résumé |
|---|---|---|---|
| PROP-060 | Verify Native not duplicated | parser | grep & doc |
| PROP-061 | Decide ptr/shared/volatile as identifier | parser + docs | Drop branch ou documenter |
| PROP-062 | Clarify `&` `*` surface | docs | Roadmap "no surface &" mais parser accepte ; choisir |
| PROP-063 | Destructor decision (recommend remove from doc) | docs | `defer` + `Closeable.close()` suffit |
| PROP-064 | Parse `final class` / `final method` | parser + sema | Si on garde final (PROP-010 opt A) |
| PROP-065 | Properties (get/set) doc | docs | "not planned" |
| PROP-066 | Lambda typed params | parser | Dépend PROP-016 |
| PROP-067 | Lambda block body | parser | Dépend PROP-016 |
| PROP-068 | Async lambda | parser | Dépend PROP-016/PROP-017 |
| PROP-069 | Doc or-patterns | docs | OK |
| PROP-070 | Doc struct patterns status | docs | Parsed, partial sema |
| PROP-071 | Spread `...` decision | parser/docs | Implement or document |
| PROP-072 | Doc implicit return | docs | Verify supported, document |
| PROP-073 | Doc empty group rejected | docs | OK |
| PROP-074 | Deep groups decision | parser | Doc or implement |
| PROP-075 | Refine checked exception | sema | Compléter throws check |
| PROP-076 | Split E0001 gradually | sema | Long-term |
| PROP-077 | Align reserved E0502/E0503/E0507 | docs OR code | Allouer codes ou retirer du catalogue |
| PROP-078 | Doc match-arm separator | docs | Block body optional, expr body required |
| PROP-079 | Doc String boxed status | docs | gated boxing wrappers |
| PROP-080 | Doc ThreadPoolExecutor unusable | docs | roadmap §2 |
| PROP-081 | RTTI catch dispatch (long-term) | codegen + runtime | LLVM-EH funclets, gros chantier |
| PROP-082 | Investigate `arena { }` | parser + runtime | Verify/document/implement |
| PROP-083 | Synchronized lock mandatory | parser | Retire Option<lock> |
| PROP-084 | Drop `auto` from Inferred Display | ast | Display = `_` ou rien |
| PROP-085 | Doc Math.facade policy | docs | sqrt(x) direct rejeté |

---


## §10 Annexes

### 10.1 Notes diverses

#### 10.1.1 Tripwires §14 du roadmap — état après propositions

Les 9 tripwires sont **TOUS préservés** par les propositions :

| Tripwire | Risque |
|---|---|
| 1. HIR sérialisable `stdlib_meta.bin` | PROP-001 (bool), PROP-002 (T?) touchent Display, pas serde. PROP-039 (drop is_shared) : utiliser `#[serde(default)]` ou bumper version. |
| 2. `#[axle_native]` proc-macro | Aucune proposition ne touche. |
| 3. `MethodId.0` ordre dispatch table | Aucune proposition ne réordonne. |
| 4. `escape::promote_stack_allocations` | Aucune proposition n'ajoute champ metadata à HirExpr. |
| 5. `HirVisitMut` exhaustivité | PROP-019, PROP-028, PROP-004 retirent variants = compile errors propagées partout. C'est le bon comportement du tripwire. |
| 6. Tests codegen synthétisent HirFunction | PROP-021 introduit check sema sans toucher helpers analysis. |
| 7. `build.rs` stdlib mangling | PROP-001 (boolean→bool) touche source Axle, pas mangling (Bool reste i32 ABI). PROP-030 sed stdlib `.axle` sans toucher mangling. |
| 8. Pas de panic/unwrap | Aucune proposition ne suggère panic/unwrap. |
| 9. `spawn` argument shapes | PROP-059 renforce, ne viole pas. |

**PROP-068 (async lambda)** : ne viole aucun tripwire ci-dessus. Elle
complète une feature gated (lambda + async block) — E0700/E0701
rejettent toujours au sema.

#### 10.1.2 Ordre d'exécution recommandé

1. **Doc-only (zéro risque code)** : PROP-006, PROP-007, PROP-008,
   PROP-015, PROP-016 à PROP-020, PROP-022, PROP-023, PROP-025,
   PROP-038, PROP-042 à PROP-044, PROP-055, PROP-056, PROP-058,
   PROP-072 à PROP-074, PROP-079, PROP-080, PROP-085. (~23 PRs).
2. **Tokens orphelins / dead modifiers** : PROP-009, PROP-010,
   PROP-013, PROP-032, PROP-019. (5 PRs).
3. **Sema enforcement modeste** : PROP-011, PROP-012, PROP-021,
   PROP-024, PROP-026, PROP-027, PROP-059.
4. **Syntaxe canonicalisation** : PROP-001, PROP-002, PROP-014,
   PROP-004, PROP-005, PROP-030, PROP-029, PROP-031.
5. **Réduction syntaxes** : PROP-003, PROP-028, PROP-035, PROP-034,
   PROP-036, PROP-037, PROP-033.
6. **Compléments fonctionnels** : PROP-048, PROP-049, PROP-052,
   PROP-053, PROP-054.
7. **OO étendus** : PROP-040, PROP-041, PROP-045, PROP-046/047.
8. **Long-terme** : PROP-057, PROP-064, PROP-066/067/068, PROP-075,
   PROP-076, PROP-081.

#### 10.1.3 Checkpoint test après chaque PR

```bash
cargo test --workspace
cargo build --workspace
cargo clippy --workspace -- -D warnings
cargo run -p axle_cli -- build tests/samples/compile_pass/control_flow/try_catch_basic.axle
cargo run -p axle_cli -- build tests/samples/compile_pass/control_flow/try_catch_caught.axle
cargo run -p axle_cli -- build tests/samples/compile_pass/control_flow/try_catch_function_throw.axle
```

Ces trois derniers sont les invariants HIR-codegen (§13 du roadmap).

#### 10.1.4 Propositions à fusionner / co-dépendantes

- **PROP-002, PROP-026, PROP-079** : rendering surface (nullable +
  string). Une passe.
- **PROP-009, PROP-010, PROP-013, PROP-019, PROP-032** : retirer
  keywords orphelins/inutiles. Un PR "remove dead keywords".
- **PROP-016 à PROP-020, PROP-022, PROP-023** : doc-fixes gated. Une
  passe doc.
- **PROP-066, PROP-067, PROP-068** : lambda parser. Un PR.
- **PROP-004 + PROP-034** : drop for-in + simplify for. Même PR.
- **PROP-028 + PROP-019 + PROP-032** : retirer tokens. Un PR.

#### 10.1.5 Estimation grossière de la charge

| Catégorie | Nombre PROP | Effort cumulé |
|---|---|---|
| Doc-only | ~23 | 1–2 jours |
| Token cleanup | ~5 | 0.5 jour |
| Sema enforcement | ~7 | 2 jours |
| Syntaxe canonicalisation | ~8 | 3 jours |
| Réduction syntaxes | ~7 | 4 jours |
| Compléments | ~5 | 3 jours |
| OO étendus | ~4 | 4 jours |
| Long-terme | ~5 | 1–2 semaines (chacun) |

Total estimé P0+P1 : **≈ 3 semaines** dev expérimenté familier du
codebase, avec checkpoints `cargo test` entre chaque PR.

#### 10.1.6 Risques transversaux

1. **Stdlib metadata `stdlib_meta.bin`** : tripwire §14.1 — ajouter
   `#[serde(default)]`. Vérifier après PROP-001, PROP-039.
2. **Tests parser/lexer hardcodés** : beaucoup référencent
   `Token::Boolean` etc. — sed des tests aussi.
3. **Stdlib `.axle` files sed** : sed naïf sur `boolean` peut toucher
   strings (logs, doc-comments). Précis : mot complet + boundary.
4. **Ordre déterministe des erreurs** : `analyze_with_opts` trie par
   `(span, code)`. Ajouter E0706 ne casse pas. Split E0001 (PROP-076)
   **change** l'ordre user-visible — gérer doucement.

---

### 10.2 Questions ouvertes nécessitant arbitrage utilisateur

Ces questions ne peuvent pas être résolues sans une décision
explicite. Chacune bloque un sous-ensemble de propositions.

#### Q1. Identité du langage : TypeScript-shaped, Rust-shaped, ou hybride ?

Le mélange actuel produit beaucoup de doublons :

- **TS-shaped** : `fn`-decl, `class extends … implements`,
  `try/catch`, hiérarchie exceptions, `for-of`/`for-in`, semicolons
  optionnels, `?:`, `??`, `?.`.
- **Rust-shaped** : `use a::b;`, `impl T { }`, `mut<T>` / `own<T>` /
  `shared<T>`, `match` patterns/guards/ranges, `..` / `..=`, `let` /
  `const`, attributes `@vectorize`.
- **C++-shaped** : type-first `R name(...) { }` (PROP-003),
  parens-optional autour conditions, `switch/case/default`,
  destructor `~ClassName()` (doc only), `volatile`.
- **Java-shaped** : `throws`, exceptions hiérarchie, `native` modifier,
  `synchronized`, default Visibility, `try-with-resources`.

**Recommandation auteur audit** : positionner officiellement comme
**TS-shaped syntaxe + memory-aware sémantique** (low-level via
ownership keywords). Drop Rust-specific UNLESS justifié par memory
model. Drop C++-specific. Garder Java-shaped pour exceptions.

→ Impacte : PROP-003, PROP-028, PROP-036, PROP-033.

#### Q2. Lambdas / closures : SPEC ONLY ou priorité haute ?

E0700 bloque énormément (Optional.map, ArrayList.forEach, Stream,
Runnable callback). Le langage est utilisable sans, mais la stdlib
est artificiellement limitée.

**Recommandation auteur audit** : prioriser le closure ABI + dispatch
au plus haut. Unique vrai blocker pour une stdlib polie.

→ Impacte : PROP-016, PROP-066/067/068, priorité stdlib Stream.

#### Q3. Async : threads OS (`spawn`) vs state-machine (`async/await`) — un ou les deux ?

Aujourd'hui les deux prévus mais seul `spawn` marche.

**Recommandation auteur audit** : garder uniquement `spawn` + 
`Future<T>` + `await`. Drop `async fn` / `async {}` / `AsyncFuture<T>`.

→ Impacte : PROP-017, PROP-068, HIR `AsyncFuture(T)`.

#### Q4. `for-of` sur Array : feature obligatoire ou OK gated ?

Aujourd'hui rejeté E0517 — massivement inattendu.

**Recommandation auteur audit** : élever priorité de lowering for-of
sur arrays. ~1 jour de codegen.

→ Impacte : PROP-022 (doc only) vs implémenter.

#### Q5. Memory keywords : 4 ownership ou simplifier ?

`mut<T>`, `own<T>`, `shared<T>`, default-borrow.

**Recommandation auteur audit** : conserver. Documenter mieux le
mapping (table simple) dans language.md.

#### Q6. `enum` shape : Rust-style ou TS-style ?

Cf §2.37 / PROP-045.

**Recommandation auteur audit** : Option B Rust-style. Plus puissant,
parser déjà mi-chemin.

#### Q7. `final` keyword : implémenter ou retirer ?

Cf §3.7 / PROP-010.

**Recommandation auteur audit** : retirer. `const` couvre.

#### Q8. `volatile` keyword : implémenter ou retirer ?

Cf §3.9 / PROP-012.

**Recommandation auteur audit** : retirer du surface user. Quand
besoin atomics réel, introduire `atomic<T>`.

#### Q9. Destructeur `~ClassName()` : implémenter ou retirer doc ?

Cf §2.38 / PROP-063.

**Recommandation auteur audit** : retirer. `defer` + `Closeable.close()`.

#### Q10. `impl T { }` block : conserver ou retirer ?

Cf §2.11 / PROP-036.

**Recommandation auteur audit** : retirer. Stdlib n'utilise pas.

#### Q11. Visibility top-level : implémenter ou implicite ?

Cf §3.15 / PROP-040.

**Recommandation auteur audit** : court terme implicit. Long terme
implémenter.

#### Q12. Semicolons : strict ou optionnels ?

Cf §2.20 / PROP-037.

**Recommandation auteur audit** : strict (option A).

#### Q13. Parens autour de `if (cond)` : interdire, exiger, ou laisser ?

Cf §2.18 / PROP-033.

**Recommandation auteur audit** : laisser libres (option C).

#### Q14. `string + i32` auto-coercion : oui ou non ?

Cf §3.3 / PROP-024.

**Recommandation auteur audit** : non (strict).

#### Q15. Quel niveau de cohérence E0xxx visons-nous ?

E0001 fourre-tout 25+ helpers.

**Recommandation auteur audit** : long terme découper. Court terme
prioriser le **message** (descriptif).

#### Q16. RTTI / landing-pad / catch subtype : court ou long terme ?

Cf §3.2 / PROP-023.

**Recommandation auteur audit** : long terme (inkwell
catchpad/funclets). Court terme documenter.

---

### 10.3 Annexe — Inventaire keywords (token list)

| Token | Surface | Statut | PROP |
|---|---|---|---|
| Fn | `fn` | OK | — |
| Const | `const` | OK | — |
| Let | `let` | OK | — |
| Class | `class` | OK | — |
| Struct | `struct` | OK | — |
| Interface | `interface` | OK | — |
| Enum | `enum` | OK | — |
| TypeAlias | `type` | OK | — |
| If / Else | `if` `else` | OK | — |
| For / While / Do | `for` `while` `do` | OK | — |
| Switch / Case / Default | `switch` `case` `default` | À retirer | PROP-028 |
| Match | `match` | OK | — |
| Break / Continue / Return | OK | — | — |
| True / False / Null / Void | OK | — | — |
| Static | `static` | OK partial (méthodes only) | PROP-041 |
| Inline | `inline` | Orphan, à retirer | PROP-009 |
| Abstract | `abstract` | Flag-only, non enforcé | PROP-011 |
| Mut / Own / Native | OK | — | — |
| Public / Private / Protected | Field-only | — | PROP-040 |
| New / This / Super | OK | — | — |
| Extends / Implements / Impl | OK ; `impl` à retirer | — | PROP-036 |
| Constructor | OK | — | — |
| Malloc / Free / Defer / Unset / Ptr | `unset` à retirer | — | PROP-019 |
| Spawn / Async / Await / Shared / Volatile / Final / Synchronized | `volatile`, `final` no-op | — | PROP-010, PROP-012 |
| Try / Catch / Throw / Throws / Finally | `finally` orphan | — | PROP-032 |
| Use | `use` | OK | — |
| As / Is / Auto / Of / In | `auto` drift, `in` redondant | — | PROP-013, PROP-004 |
| Types primitives | `boolean` → `bool` | — | PROP-001 |

### 10.4 Annexe — Recap propositions par fichier source impacté

#### `axle_lexer/src/token.rs`

PROP-001 (TypeBoolean → TypeBool), PROP-009 (drop Inline),
PROP-010 (drop Final), PROP-013 (drop Auto), PROP-019 (drop Unset),
PROP-028 (drop Switch/Case/Default), PROP-032 (drop Finally),
PROP-048 (add 8 compound assign tokens).

#### `axle_parser/src/types.rs`

PROP-002 (T? suffix), PROP-013 (remove Auto branch),
PROP-052 (fn type), PROP-053 (`()`/`(x,)` tuples),
PROP-054 (const array size).

#### `axle_parser/src/declarations/`

PROP-003 (drop C-style fn), PROP-010 (drop Final modifier),
PROP-014 (drop `->`), PROP-027 (drop `let mut`),
PROP-029 (`;` field sep), PROP-030 (`fn` on interface),
PROP-031 (drop `: super`), PROP-040 (visibility top-level),
PROP-041 (static field), PROP-061 (keywords as identifier re-use).

#### `axle_parser/src/statements/`

PROP-004 (drop for-in), PROP-019 (drop unset), PROP-028 (drop switch),
PROP-033 (parens), PROP-034 (simplify for), PROP-035 (var decl),
PROP-037 (`;` discipline), PROP-083 (synchronized lock mandatory).

#### `axle_parser/src/expressions/`

PROP-005 (drop ~ wildcard), PROP-046 (scoped pattern),
PROP-047 (sub-patterns variant), PROP-048 (compound assigns),
PROP-049 (?.()/?.[]), PROP-050 (range bp), PROP-051 (?? bp),
PROP-066/067/068 (lambda polish).

#### `axle_sema/src/error/code.rs`

PROP-011 (E0022 abstract), PROP-021 (E0706),
PROP-024 (E0xxx string+null), PROP-059 (E0xxx spawn builtin),
PROP-077 (reserved E05xx alignement).

#### `axle_sema/src/hir_builder/checks/`

PROP-011 (abstract enforce), PROP-021 (E0706 reject),
PROP-024 (string+null), PROP-026 (rendering surface),
PROP-059 (spawn builtin diag), PROP-075 (checked exception).

#### `axle_codegen/src/hir_codegen/expr/dispatcher.rs`

PROP-021 (Global → internal_err).

#### `axle_codegen/src/hir_codegen/stmt/dispatcher.rs`

PROP-004 (drop ForIn bras), PROP-019 (drop Unset bras),
PROP-028 (drop Switch bras).

#### `.claude/docs/language.md`

PROP-006 (when→if), PROP-007 (`_` wildcard), PROP-008 (extern→native),
PROP-015 (errors regen), PROP-016 à PROP-020 (gated features),
PROP-022/023 (limitations), PROP-025 (default ctor), PROP-038
(annotations), PROP-042 à PROP-044 (interface/field/ctor),
PROP-055 (drop u8), PROP-056 (inference), PROP-058 (implicit this),
PROP-063 (destructor), PROP-070/072/073/074, PROP-085 (Math facade).

#### `.claude/docs/errors/catalogue.md`

PROP-015 (full regenerate).

#### Stdlib `.axle` + `tests/samples/**/*.axle`

PROP-001, PROP-002, PROP-004, PROP-014, PROP-029, PROP-030, PROP-031,
PROP-035.

---

### 10.5 Annexe — Snapshot avant audit

- **Archive** : `axle-main.zip`, daté 2026-05-18 01:15
- **Identifiant** : `9fb1e2cb1e3303428161e41c76a63cf1cc62d6f3`
- **Crates** : 14 — axle_ast, axle_bench, axle_cli, axle_codegen,
  axle_common, axle_diagnostics, axle_doc, axle_hir, axle_lexer,
  axle_lsp, axle_parser, axle_runtime, axle_sema, axle_stdlib,
  axle_stdlib_macros
- **Samples** : compile_pass (~200+ fichiers), compile_fail (~50+),
  pending_features (8 fichiers lus)
- **Documentation** : `.claude/docs/` + `.claude/roadmap/`
- **Tests count** (déclaratif) : ≈ 1174 tests / 64 suites, 9
  cross-pass invariants.

---

## Fin de l'audit

Ce document contient **85 propositions actionables** (PROP-001 → PROP-085) :

- **26 propositions P0** (must-fix avant stabilisation publique)
- **33 propositions P1** (à traiter avant 1.0)
- **20 propositions P2** (qualité/complétude)
- **6 propositions P3** (cosmétique / long-terme)

**Méta-recommandation finale** : ne pas chercher à traiter toutes les
85 propositions en un sprint. Le P0 doc-only (~23 PROP) est faisable
en 2 jours et débloque énormément la communication de l'état du
langage. Le P0 code-level (~3 PROP majeurs : PROP-001, PROP-002,
PROP-021) peut suivre en ~1 semaine. Le reste P0/P1 demande un
arbitrage préalable sur les Q1–Q16 (annexe §10.2).
