# Axle — Audit de cohérence syntaxique & feuille de route

> Document de travail. Recense les incohérences syntaxiques relevées dans le
> code (lexer, parser, sema, codegen, stdlib, corpus de ~400 samples), la
> décision prise pour chacune, et les fichiers / tokens / codes d'erreur
> impactés. Sert de base à la refonte de la spec.

**Légende de statut**

| Statut | Sens |
|---|---|
| ✅ Acté | décision prise, prête à implémenter |
| 🟡 Ouvert | relevé, pas encore tranché |
| 🔧 À compléter | feature réelle mais inachevée |
| 📄 Doc | correction documentaire seule (pas de code) |

---

## 0. Racine du problème

Axle mélange 4–5 familles syntaxiques qui n'ont pas les mêmes conventions
d'accès / déclaration. La plupart des points ci-dessous en découlent.

| Famille | Apports dans Axle |
|---|---|
| Java | `class`, `interface`, `extends`, `implements`, `public/private/protected`, `new`, `throw/try/catch/finally`, `synchronized`, `constructor` |
| Rust | `fn`, `let`/`mut`, `match`, `::`, `impl`, `use crate::`, `pub`, enums à payload, `i32/i64/f64` |
| TS/JS | `for (x of …)`, `?.`, `??`, `??=`, interpolation `${}`, `T \| null` |
| C/C++ | `~Dtor`, `malloc`/`free`/`ptr`, `volatile` |
| Go | `defer` (function-scoped) |

---

## 1. Synthèse rapide

| # | Incohérence | Décision | Statut |
|---|---|---|---|
| 1 | Accès statique : `.` (classes) vs `::` (enums/modules) | Tout le statique → `::` | ✅ Acté |
| 1a | Double API `Math.sqrt()` / `math::sqrt()` | Fusionner sur `::` | ✅ Acté |
| 1b | Synthèse cachée `new ClassName()` pour pseudo-statiques | Bannir, exiger `static fn` réel | ✅ Acté |
| 2 | Instanciation : garder **`new MyClass()`** ; `constructor` conservé | Revu : on garde `new X()` (pas `X::new()`) | ✅ Acté (revu) |
| 3 | Exceptions construites sans `new` (`throw X()`) | Voulu : `throw` est le verbe constructeur | ✅ Acté |
| 3a | Spec se contredit (`new X(...)` pour exception) | Corriger la doc | 📄 Doc |
| 4 | Destructeur `~ClassName()` asymétrique avec `new()` | Membre réservé `drop()` (dtors synthétisés) — câblé | ✅ Acté |
| 5 | Nullable : `T?` (doc) vs `T \| null` (réel) | Rester `T \| null` (voir `Optional<T>` plus tard) | ✅ Acté |
| 6 | Points-virgules optionnels sans règle ASI | `;` obligatoire partout (corpus migré) | ✅ Acté |
| 7 | Visibilité : `pub` + `public/private/protected` | À trancher | 🟡 Ouvert |
| 8 | `mut`/`own`/`Shared<T>`/`readonly`/`const` : 3 mécanismes | Partiel (cf. 8a, 8b) | 🟡 Ouvert |
| 8a | `let mut x` redondant | Supprimé | ✅ Acté |
| 8b | `atomic` modificateur | Supprimé (n'est pas un token) | ✅ Acté |
| 9 | `impl` mot-clé mort | Retiré (lexer/parser/ast/sema) | ✅ Acté |
| 10 | Liste `KEYWORDS` désynchronisée des tokens | Resynchronisée + test de complétude | ✅ Acté |
| 11 | `is`/`!is` : RTTI réelle mais feature inachevée | Garder + compléter | 🔧 À compléter |
| 12 | `for (x of …)` restreint aux ranges | À noter | 🟡 Ouvert |
| 13 | Virgules de champs vs juxtaposition des méthodes | À noter (mineur) | 🟡 Ouvert |

---

## 2. Détail des points actés

### 1 — Accès statique : `.` → `::` ✅

**État actuel.** Le « statique » est éclaté sur deux opérateurs :

- `::` : variants d'enum (`Color::Red`), modules (`std::math`, `math::sqrt`),
  constantes de module (`config::SCREEN_W`), chemins de crate (`mathx::triple`).
- `.` : méthodes d'instance, champs, accès tuple `.0` — **mais aussi** les
  « méthodes statiques » des classes utilitaires : `Console.println()`,
  `Math.sqrt()`, `System.now()`, `Random.seed()`, `Path.from()`,
  `F64.isNaN()`, `I64.toString()`, `Shared.wrap()`, `Bool.parse()`.

**Preuve.** Corpus : `Console.println(` ×246, `Math.sqrt(` etc. en `.` ;
`Color::`, `LogLevel::`, `math::`, `std::` en `::`.
Parser : `crates/axle_parser/src/expressions/postfix.rs` — `.` → `MethodCall`/
`FieldAccess`, `::` → `ScopedPath`.

**Décision.** Tout accès statique (méthode/constante de classe) passe à `::`,
alignant les classes sur la convention déjà utilisée par enums + modules.
`Console::println()`, `Math::sqrt()`, etc.

**Impact.** Lexer/parser : autoriser `Type::member` en position d'appel
statique. Sema : `static_method_call` à rebrancher sur `::`. Migration
mécanique de tous les `Type.method()` statiques de la stdlib + samples.

---

### 1a — Double API `Math.` / `math::` ✅

**État actuel.** Le module `math` expose des fonctions libres
(`math::sqrt`, `math::pi`) **et** une `class Math` dont chaque méthode ne fait
que déléguer (`Math.sqrt()` → `return sqrt();`). Même fonction, deux
orthographes, deux séparateurs.

**Preuve.** `crates/axle_stdlib/axle/numeric/math.axle:468` — `class Math` =
façade sur les fonctions libres du même fichier.

**Décision.** Une seule surface, en `::`. Supprimer la façade-classe
redondante (ou la convertir en vrais `static fn` si on garde la forme
`Math::sqrt`, mais sans doublon avec `math::sqrt`).

---

### 1b — Synthèse cachée `new ClassName()` ✅

**État actuel.** Quand `Type.method()` cible une méthode **non** `static fn`,
le sema **synthétise `new Type()`** comme receveur. Les méthodes de
`class Math` n'étant pas marquées `static`, `Math.sqrt(2.0)` alloue en
réalité une instance `Math` jetable : `(new Math()).sqrt(2.0)`.

**Preuve.** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs`
— `static_method_call`, commentaire *« synthesise `new ClassName()` as the
receiver. Real allocation »*.

**Décision.** Bannir cette synthèse. Un appel via `Type::method()` exige une
méthode **réellement** `static fn`. Plus de receveur fantôme.

---

### 2 — Instanciation & constructeur ✅

**État actuel.** Instanciation `new Box(v)`, `new HashMap()`. Constructeur
déclaré avec le mot-clé `constructor`. Destructeur `~ClassName()`.

**Décision.**
- Instanciation : `MyClass::new(args)` (au lieu de `new MyClass(args)`).
- Constructeur : `new()` (au lieu de `constructor`).
- `new` cesse d'être un mot-clé d'expression et devient un **membre statique
  réservé** — cohérent avec `Type::staticMember`, et libère `new` ailleurs.

**Impact.** Lexer : `constructor` retiré, `new` requalifié. Parser :
`new MyClass(...)` → expression `MyClass::new(...)`. Sema/codegen : le site
d'allocation se branche sur le membre `new`.

---

### 3 — Exceptions : `throw` est le verbe constructeur ✅

**État actuel.** Les exceptions se construisent **sans** `new` :
`throw IOException(msg)`. `throw new X()` est rejeté (E0001). Une exception
attrapée (`catch e : T`) reste une **valeur** (`throw e`, `e.message`).

**Preuve.** Corpus : `throw IOException(`, `throw Boom(`, etc. (jamais `new`).
Spec : `language.md` §Exceptions.

**Décision (voulu).** `throw` est l'unique verbe de construction d'exception ;
`new` ne s'y applique pas. Le résultat circule comme valeur une fois attrapé —
voulu et logique. Le constructeur **interne** d'une exception suit la même
règle que les classes : `exception X { new(...) { super(...) } }`.

#### 3a — Contradiction de la spec 📄

`language.md` §Exceptions écrit *« there is no `new` »* puis
*« `new X(...)` propagates `E` »* trois phrases plus loin. **Corriger la doc.**

---

### 5 — Nullable : reste `T | null` ✅

**État actuel.** La spec annonce `T?` comme forme canonique, **mais le parser
n'accepte que `T | null`** (`crates/axle_parser/src/types.rs:45`,
commentaire *« Only `| null` is a nullable marker »*). `T?` = 0 occurrence
dans le corpus ; `T | null` = 21. Les opérateurs de nullité, eux, utilisent
`?` : `?.`, `??`, `??=`.

**Décision.** Rester sur `T | null` pour l'instant. Revoir `Optional<T>` plus
tard.
**Garde-fou :** ne pas finir avec trois formes de nullité
(`T | null` + `Optional<T>` + opérateurs `?`). Si `Optional<T>` arrive, soit
il remplace `| null`, soit les opérateurs `?.`/`??` sont redéfinis dessus.
**Doc :** retirer `T?` de la spec tant qu'il n'est pas supporté.

---

### 8a — `let mut x` supprimé ✅

**État actuel.** `let mut x = …` accepté comme *« redundant-but-legal »* (les
`let` sont déjà mutables). `mut` est donc polysémique : préfixe de paramètre
= emprunt mutable ; `let mut` = no-op.

**Décision.** Supprimer `let mut`. `mut` ne subsiste qu'en **préfixe de
paramètre** (emprunt mutable). Une seule sémantique. `own` reste le préfixe de
consommation.

---

### 8b — `atomic` supprimé ✅

**État actuel.** `atomic` figure dans le tableau des modificateurs de la spec,
marqué `(SPEC)` — mais **n'est même pas un token** dans le lexer.

**Décision.** Supprimer. Impact = suppression d'une ligne de doc, **zéro**
impact lexer/parser. La concurrence atomique passe par la stdlib (types
dédiés).

---

### 11 — `is` / `!is` : garder et compléter 🔧

**État actuel (corrigé).** Axle a une **RTTI partielle**. Chaque struct de
classe porte un slot caché `__type_id : i32`, estampillé à l'allocation. `x is
T` fait un **vrai test runtime** : charge le tag du receveur, le compare à
l'ensemble statique `{ T ∪ descendants(T) }`, émet `(tag == c1) || … `.

```axle
let b : Biome = dirt;   // b porte le tag runtime de Dirt
b is Dirt               // → true à l'exécution
```

**Preuve.** `crates/axle_codegen/src/hir_codegen/expr/rtti.rs` +
`rtti_tag.rs`. `!is` est un token soudé désucré en
`Unary(LogicalNot, TypeCheck)` (`type_ops.rs`).

**Le vrai problème.** `is` est **inachevé**, pas inutile :

1. **Contradiction interne du code.** `type_ops.rs:53` refuse le downcast en
   disant *« needs RTTI we don't have yet »* — alors que `rtti.rs`
   l'implémente. Même tag, deux croyances opposées.
2. **Demi-feature.** On peut *tester* le type mais rien en *faire* :
   - pas de downcast checké (`b as Dirt` rejeté) ;
   - pas de narrowing (après `if (b is Dirt)`, `b` reste `Biome` → E0025) ;
   - pas de dispatch virtuel.
   → d'où **1 seule** utilisation réelle de `!is` dans ~400 programmes.

**Décision.** Garder `is`/`!is` et le **compléter** :

| Niveau | Action | Coût |
|---|---|---|
| (1) | Downcast checké sur le tag existant (`b as Dirt` → succès si tag matche, sinon `throw`/`null`) ; **supprimer le commentaire/refus mensonger** dans `type_ops.rs` | faible (infra présente) |
| (2) | Narrowing par `is` (`if (b is Dirt) { /* b vu Dirt */ }`), sur le modèle du narrowing `null` existant | moyen |
| (3) | Dispatch virtuel (vtable) | élevé — probablement hors scope |

Cible recommandée : **(1) + (2)**.

**Sites.** `type_ops.rs` (classifieur de cast + refus à retirer),
`if_stmt.rs` (narrowing, cf. `null_scope.rs`/`null_propagate.rs` comme
modèle).

---

## 3. Points ouverts (non tranchés)

### 4 — Destructeur `~ClassName()` 🟡

Avec `constructor → new()`, l'ouverture devient une méthode-mot-clé
symétrique, mais la fermeture reste du C++ (`~` + nom de classe redit).
Asymétrie. **À trancher :** garder `~ClassName` ou adopter un membre réservé
cohérent (`delete()` / `drop()` / `~new()` …).

### 6 — Points-virgules optionnels sans ASI 🟡

`crates/axle_parser/src/statements/mod.rs` fait `match_token(&Token::Semicolon)`
partout → `;` **toujours optionnel**, sans règle d'insertion automatique. Le
même fichier mélange les deux :

```axle
let sock : Socket = new Socket("127.0.0.1", 8080)   // sans ;
if (sock.getPort() != 8080) { return 1; }           // avec ;
```

**À trancher :** `;` obligatoire **OU** ASI spécifié (Go/JS) **OU**
terminaison par newline. Un seul choix.

### 7 — Visibilité : double paradigme 🟡

Le lexer porte `pub` (Rust, déclaré canonique) **et**
`public`/`private`/`protected` (Java, *« deprecated mais parse »*). `private`
est à la fois le défaut implicite **et** un marqueur explicite déprécié.
**À trancher :** garder un seul système (`pub` + défaut privé est cohérent
avec le virage `::`).

### 8 — Mutabilité / ownership : 3 mécanismes 🟡

Après suppression de `let mut` (8a) et `atomic` (8b), il reste :
- préfixes de paramètre : `mut`, `own` (défaut = borrow) ;
- type : `Shared<T>` (partage, pas un préfixe) ;
- modificateurs de champ : `readonly`, `const`, `volatile`.

Trois canaux pour des notions voisines (mutabilité / partage / durée).
**À décider :** rationaliser ou documenter clairement les rôles.

### 9 — `impl` mot-clé mort 🟡

`impl` est lexé, parsé, mais **1 seule** occurrence dans le corpus (un test
`compile_fail`). Les classes portent leurs méthodes inline (TS-style) ; pas
de vrai bloc `impl`. **À trancher :** supprimer le mot-clé ou l'implémenter.

### 10 — Liste `KEYWORDS` désynchronisée 🟡

`crates/axle_lexer/src/keywords.rs` se déclare *« single source of truth »*
mais 19 mots-clés réels y manquent : `as`, `bool`, `char`, `constructor`,
`exception`, `free`, `impl`, `inline`, `is`, `malloc`, `native`, `ptr`,
`pub`, `string`, `super`, `synchronized`, `type`, `void`, `volatile`.
**Conséquence :** l'outillage (LSP, collisions d'identifiants) laisse nommer
une variable `type` ou `constructor`. **À resynchroniser** (et à recadrer une
fois `constructor`/`is`/`impl` supprimés).

### 12 — `for (x of …)` restreint aux ranges 🟡

`of` (JS) suggère l'itération générale, mais un tableau en itérande est rejeté
(E0517) — il faut indexer sur `0..arr.length`. La syntaxe promet plus que la
sémantique. **À noter** (cohérence syntaxe ↔ sémantique).

### 13 — Virgules de champs vs méthodes 🟡 (mineur)

Dans un même bloc `{}`, les champs de classe/struct sont séparés par `,`, les
méthodes par juxtaposition. Rôle ambigu de la virgule dans le conteneur.

---

## 4. Codes d'erreur cités (référence)

| Code | Sujet |
|---|---|
| E0001 | Erreur de typage / nullable non narrowé / `throw new X()` |
| E0004 | Écriture sur binding immuable (`const`, `readonly`) |
| E0022–E0025 | Classes/méthodes abstraites, dispatch base-typé |
| E0517 | `for … of` sur non-range |
| E0707 | Opération raw-pointer hors `unsafe` |
| E0719 | `await` sur `Task` |
| E0720 | Constante top-level non constante |
| E0721–E0726 | Gates `async` |

---

## 5. Prochaines étapes suggérées

1. Trancher les 🟡 ouverts (4, 6, 7, 8, 9, 10, 12, 13).
2. Geler la spec cible à partir de ce document.
3. Migration mécanique des `.`-statiques → `::` (stdlib + samples).
4. Implémenter `new()` / `MyClass::new()` et retirer `constructor`/`new`-expr.
5. Compléter `is` (downcast checké + narrowing) + nettoyer la contradiction
   `type_ops.rs`.
6. Resynchroniser `KEYWORDS`.

---

## 6. Décisions finales & avancement

Tranchage des 🟡 (avec l'utilisateur) :

| # | Décision finale |
|---|---|
| 4 | Destructeur réservé = **`drop()`** (les dtors restent synthétisés ; surface symétrique de `new()`). |
| 6 | **`;` obligatoire** partout (plus de `;` optionnel, pas d'ASI). |
| 7 | **Retirer** `public/private/protected` ; garder `pub` + privé par défaut. |
| 8 | **Documenter** les rôles (3 canaux orthogonaux : prefixes d'ownership `own`/`mut` ; type `Shared<T>` ; modificateurs d'écriture `const`/`readonly`/`volatile`). |
| 9 | **Retirer** le mot-clé `impl` (format-classe à méthodes inline ; un `impl` Rust = trop de changement). Commit isolé/optionnel. |
| 10 | **Resynchroniser** `KEYWORDS` sur l'état final des tokens. |
| 12 | **Noté** (doc) : `for…of` itère les ranges seulement (E0517). |
| 13 | **Noté** (doc) : la virgule sépare les champs ; méthodes/ctor/dtor juxtaposés. |

Avancement (plan de commit 14 étapes) :

- **C1 — fait.** Spec alignée : contradiction Exceptions (3a) corrigée, `T?`→`T | null`
  (5) dans `language.md` + `sema/typing/{nullable-narrowing,assignability}.md`, ligne
  `atomic` retirée (8b), note `for…of` range-only confirmée (12), note virgule
  champs/méthodes ajoutée (13), rôles d'ownership documentés (8).
- **C2 — fait.** `let mut` rejeté directement au parse (`parse_let_decl`), 5 samples
  migrés, sample `compile_fail` + tests parser (8a).
- **C3 — fait.** `is`-narrowing (smart-cast) des bindings de classe. **Révision de
  design du point 11** (acté avec l'utilisateur) : pas de downcast runtime-checké.
  `is` est le test runtime ; dans la portée prouvée le binding est *vu* comme la
  sous-classe (résout les membres, lève E0025), et un `as` downcast n'est autorisé que
  là où un `is` l'a prouvé → reinterpret zéro-coût. Infra : `type_scope.rs` +
  `type_propagate.rs` (calqués sur `null_*`), `HirType::with_class_id`, câblage
  if/while/for + with_scope + invalidation à la réassignation, consommation à la
  lecture rvalue (`identifier`). Doc : `sema/typing/type-narrowing.md` + section
  `is`/`as` de `language.md`.
- **C4 — fait.** Diagnostic du downcast non-prouvé affiné : `downcast_needs_rtti`
  → `downcast_without_is_proof` (message + hint pointant vers `if (x is T)`),
  commentaires « RTTI we don't have yet » retirés de `type_ops.rs`, comments des
  samples `compile_fail` downcast mis à jour (`cast_downcast_no_rtti.axle` →
  `cast_downcast_unproven.axle`). E0001 inchangé.
- **C5 — fait.** `::` accepté pour l'accès statique de classe (additif, `.` marche
  encore). Dispatch statique extrait de `method_call` en `static_identifier_call`
  (Shared/Weak/vector/builtin-class/user-static) ; `scoped_path_call` y route après
  le check enum-ctor. Sample `compile_pass` (`Console::println`, `MathX::triple`).
- **C6 — fait.** Migration mécanique `.`→`::` du statique sur 194 fichiers (479 sites)
  pour les receveurs statiques stdlib/builtin (Console, Async, Math, Path, F64, F32,
  System, Random, I64, I32, Bool, Shared, Weak, InetAddress, LocalDateTime, HttpClient,
  ByteArrayInputStream, Process, Optional, Result). Stdlib+cli rebuild ; corpus
  compile-and-run vert (hors 2 échecs pré-existants `spawn_throw_caught`/`arg_at`).
  Le `.` statique marche encore (retrait en C7).
- **C7 — partiel (point 1 fait).** Accès statique par `.` désormais **rejeté**
  (E0027, nouveau, `oop.rs`) avec hint vers `::` ; dispatch statique partagé via
  `static_identifier_call`, gardé par `is_static_receiver` (vecteurs SIMD exclus —
  gardent le `.`). Migration du Axle embarqué dans les `.rs` (tests sema +
  `invariants.rs`, templates `axle new`, `emit.rs`/`merge.rs`, hints) vers `::`.
  Sample `compile_fail` E0027. **Reporté (1a/1b) :** la conversion des classes
  utilitaires-façade (Math/F64/I64/Path/…) en vraies `static fn` + suppression de
  la synthèse `new ClassName()` — gros sweep stdlib mixte statique/instance, à
  faire en effort dédié (la synthèse reste, inoffensive pour les classes sans état).
- **C7b — fait.** Conversion façades→`static fn` (@stdlib) : Math (44), boxing
  F64/I64/I32/Bool, Random, System, Path/net/io/process — méthodes appelées en
  statique marquées `static fn` (les natives à handle-first restent `native fn`,
  la synthèse leur sert encore de receveur). Migration `.`→`::` finalisée
  **partout** : runtime (`console.axle`), `tests/bench/*`, `tests/programs/*`
  (donut/mario/snake/tetris), corpus fuzz (259 fichiers, 899 sites). Workspace
  build + corpus compile-and-run 11/11 verts. Dédup des wrappers libres : voir C7c.
- **C7c — fait (dédup 1a).** Doublon `math::X` (libre) vs `Math::X` (classe)
  supprimé : les 45 fonctions libres de `numeric/math.axle` inlinées dans les
  méthodes `static fn` de `class Math` puis supprimées (surface unique = `Math::`).
  10 samples migrés (`use std::numeric::math::*` → `Math::*`). Corpus 11/11 vert.
- **C11 — fait (point 7).** Visibilité Java-style retirée : tokens `public`/
  `private`/`protected` supprimés (lexer + `KEYWORDS`), parser réduit à `pub`
  (sinon privé par défaut) dans `parse_item_visibility` + `parse_field_modifiers`.
  86 fichiers migrés `public `→`pub `. `axle_doc` aligné (enum `Visibility` local
  sans `Protected`). `language.md` : table modificateurs réduite à `pub`. L'enum
  `ast::Visibility::Protected` reste (encore produit par `stdlib_metadata`). Corpus
  11/11 vert.
- **Point 2 (instanciation) — révisé, NON migré.** Décision finale (utilisateur) :
  **garder `new MyClass()`** (et le mot-clé `constructor`), PAS `MyClass::new()`. La
  migration `::new` / `new()`-ctor avait été tentée puis **uncommitée** (l'historique
  ne la contient pas). `new`/`constructor` restent inchangés ; seul l'accès statique
  *méthode* utilise `::`. L'instanciation et la déclaration de constructeur gardent
  leur forme d'origine.
- **C12 — fait (point 9).** Mot-clé `impl` retiré de bout en bout : token `Token::Impl`
  (lexer), `parse_impl_block` + dispatch + `mod impl_block` (parser), `ImplBlockDecl` +
  `DeclarationKind::ImplBlock` + visitor `visit_impl_block`/`walk_impl_block` (ast),
  `on_impl_block` (trait `DeclarationVisitor` + 3 passes sema), arm `stmt/mod.rs`,
  messages `ERR_*_IMPL*`, factory morte `pre_pass_label::impl_method`. Sample
  `compile_fail/impl_unknown_type.axle` supprimé (feature disparue). Aucune réf restante
  hors `Implements`. Build + tests workspace verts.
- **C13 — fait (point 4).** Destructeur utilisateur câblé sur le membre réservé
  **`drop()`** (token `Token::Drop`, `parse_destructor` → `ClassMember::Destructor(body)`
  dans `parse_class_body`). Tout l'aval sema/codegen anticipait déjà ce variant
  (synth_dtor, escape/arena « user destructor », drop_insertion, `convert_destructor`) :
  point purement parser. Tests parser (parse OK, params rejetés, `drop` réservé hors
  classe) + sample `compile_pass/memory/drop_user_destructor.axle` (preuve runtime :
  exécution unique du dtor via compteur heap). Docs `~ClassName()` → `drop()`
  (language.md, memory/runtime/destructors.md, README, docs/src, commentaires codegen/hir/sema).
- **C14 — fait (point 10).** `KEYWORDS` resynchronisé sur l'état final des tokens
  (déclarations, contrôle, qualifiers, OOP `constructor`/`drop`, mémoire, concurrence,
  exceptions, `as`/`is`/`of`, types primitifs) — `impl` retiré, `drop` ajouté, +16
  mots-clés manquants (type, exception, void, inline, native, pub, super, malloc, free,
  ptr, volatile, synchronized, bool, char, string, …). Tests `test_reserved_words_are_listed`
  (sens complétude) + `test_no_duplicate_keywords`. Consommé par l'LSP (complétion) sans régression.
- **C15 — fait (point 6).** `;` rendu **obligatoire** : 6 sites parser passés de
  `match_token` à `expect(Token::Semicolon)` (break, continue, super, expression, throw,
  déclaration de variable ; `return`/`free` l'exigeaient déjà ; les `;` séparateurs de
  champs / bras de match / ressources `try` restent optionnels). Pas d'ASI. Migration
  mécanique du corpus via un fixeur utilisant le parser comme oracle (insertion d'un `;`
  exactement là où le parser l'exige, itératif, vérifié) : **326 fichiers .axle, 1339 `;`
  insérés** ; 453 seeds fuzz en syntaxe obsolète laissés intacts (déjà non-parsables),
  3 `compile_fail`/pending volontairement non-parsables préservés. Fixtures Rust inline
  corrigées (invariants sema interne + externe, `emit.rs`). Spec : section « Statement
  termination » ajoutée. Workspace tests + 724 samples sema + corpus compile-and-run +
  clippy + fmt + watchdogs : verts.
