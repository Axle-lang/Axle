# Triage — review v2 « vue depuis smalt »

Chaque ligne de la review « vue depuis smalt » vérifiée contre la source du jour
(branche `fix/sema-audit-residuals`, smalt au submodule `4465f5d`). La review brute
est partie : elle ne portait rien que ce tableau ne restitue vérifié, et deux
documents disant la même chose dont un seul est contrôlé sont un piège.
La parole de la review ne compte pas : ce qui compte est le fichier cité.

**Le résultat qui change le plan** : sur 31 constats, **11 sont faux contre la
source actuelle** — la fonctionnalité existe déjà, souvent depuis longtemps, et
smalt ne s'en sert pas. Le premier chantier n'est donc pas dans le compilateur,
il est dans **smalt** (dépôt séparé, submodule) et dans **`docs/`** : une
fonctionnalité que l'auteur d'un projet de 17 k lignes ne trouve pas est, du
point de vue du produit, absente. Le §6 « `const` » est hors périmètre (autre
agent).

Légende **taille** : S = une journée · M = quelques jours · L = une conception d'abord.

> **Revérifié le 14 septembre 2026.** Les dix points de chute du tableau
> (§70→§79, plus §11.3, §17, §5.11, §3.2, §3.5) existent tous dans le ledger
> vivant : le résidu y est, pas seulement ici. Trois lignes du « do now » sont
> faites et sortent de la liste — le ternaire est documenté
> (`docs/src/language/tour.md`, §Operators), la mutabilité des paramètres est
> corrigée là où elle était **fausse** (`.claude/docs/language/declarations.md`
> promettait un E0004 qui ne se déclenche pas), et le commentaire périmé de
> `access_grp/lvalue.rs` ne décrit plus une règle `mut<T>` que `lower_param`
> n'implémente pas. Restent ouverts : les trois autres points de doc (field
> shorthand, `p[i]`, `A | B` + gardes), l'exemption de `_`, `static_assert`, la
> règle de namespacing — et les neuf décisions D1→D9 (§3), qui sont le vrai contenu
> de cette fiche et sont recensées dans
> [`../decisions/README.md`](../decisions/README.md).

---

## 1. Le tableau de vérification

### §2 — `ptr<T>`

| # | Constat | Vérifié ? | Preuve | Où ça atterrit | Taille | Déjà fiché ? |
|---|---|---|---|---|---|---|
| §2.1 | Pas d'auto-déréférencement : `(*st).champ` obligatoire (527 sites) | **confirmé** | `HirType::peel_class_id` (`crates/0-base/axle_hir/src/ty/peel.rs`) s'arrête à `HirType::Ptr` (test `test_peel_class_id_stops_at_a_pointer`) ; `resolve_field_or_error` (`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs:224`) l'appelle ⇒ `p.champ` = **E0016**. Côté écriture, `field_access_lvalue` (`.../lvalue.rs:63`) gate déjà `unsafe` (E0707) puis échoue sur le même peel | sema `hir_builder/expr/access_grp/{access,lvalue}.rs` + `axle_hir/ty/peel.rs` ; docs `language/` | M | non → **§70** |
| §2.2 | `let x : ptr<T> = e as ptr<T>` : type écrit deux fois (121 sites) | **faux** | `var_decl.rs::check` (`crates/2-sema/axle_sema/src/hir_builder/stmt/var_decl.rs:65`) : `declared == None ⇒ ty = init.ty` — aucune exclusion pointeur. `let p = addr as ptr<i8>;` compile | smalt (style) | S | n/a |
| §2.3 | Ni `p + i` ni `p[i]` sur `ptr<T>` | **partiel** | `p[i]` **livré** (CHANGELOG `[0.7.1]`, `HirType::peel_indexable` peel `Ptr(Some(inner))`) — lecture **et** écriture. `p + 1` ⇒ **E0001** (`hir_builder/expr/binary/arith.rs`, aucun bras `HirType::Ptr`) | résiduel : sema `expr/binary/arith.rs` + codegen `ops/` ; docs | M | non → **§70** (et **narrow §3.2**, qui liste encore « pointer arithmetic primitives » comme bloquant entier) |
| §2.4 | Un `ptr<T>` ne se stocke pas dans un champ | **faux** | Champ `pub p : ptr<Point>` déclaré, assigné en ctor, relu via `(*self.p).x` : build propre. Aucun refus en sema/codegen. smalt ne déclare aucun champ `ptr<T>` — choix de sa lib | smalt (style) | S | n/a |

### §3 — `unsafe`

| # | Constat | Vérifié ? | Preuve | Où ça atterrit | Taille | Déjà fiché ? |
|---|---|---|---|---|---|---|
| §3.1 | `unsafe` est un bloc-instruction, pas une expression | **confirmé** | `Token::Unsafe` n'est traité que dans `parse_statement` (`crates/1-frontend/axle_parser/src/statements/mod.rs:48`) → `StatementKind::Unsafe`. `let h = unsafe { … };` ⇒ *unexpected 'unsafe' in expression position*. Cause commune avec §4.2 : **aucun bloc porteur de valeur** dans la grammaire | parser `expressions/` + sema lowering (queue de bloc, ownership du tail) | L | non → **§71** |
| §3.2 | Pas d'`unsafe fn` / `unsafe class` | **confirmé** | Aucun `unsafe fn`/`is_unsafe` dans `axle_ast`/`axle_parser` ; `unsafe_depth` est strictement porté par `StatementKind::Unsafe` via `LowerCtx::with_unsafe` (`.claude/docs/sema/checks/unsafe-gate.md`) | parser `declarations/` + sema `FunctionCtx` | M | non → **§71** |
| §3.3 | Le modèle est percé : un appel `extern "C"` n'exige pas `unsafe` | **confirmé** | `extern "C" fn abs(...)` appelé hors `unsafe` : build propre ; aucun gate dans `hir_builder/expr/dispatch/calls/free_function.rs`. `.claude/docs/memory/philosophy.md` énumère ce qui est gaté (déréf `ptr<T>`, cast `i64 ↔ ptr<T>`) — l'appel étranger n'y est pas. Pire, une page le contredit frontalement : `.claude/docs/language/interop-and-crates.md:179` affirme que la surface pointeur brut « stays confined and **grep-exhaustive** » — un appel `extern "C"` non gaté rend cette phrase fausse, et c'est elle que cite le badge « unsafe : OS edge only ». Le corollaire `Raw::at` est **documenté et voulu** : `unsafe_depth` vit sur `FunctionCtx`, il ne se propage pas aux appelants (`unsafe-gate.md`) | sema call-dispatch + stdlib/`.axle` corpus (rupture) | L | non → **§72** |

### §4 — Les manques

| # | Constat | Vérifié ? | Preuve | Où ça atterrit | Taille | Déjà fiché ? |
|---|---|---|---|---|---|---|
| §4.1 | `match` sans `A \| B` ni gardes | **faux** | `parse_pattern` construit `Pattern::Or` sur `Token::Pipe` (`crates/1-frontend/axle_parser/src/patterns.rs:194-207`) ; garde `if <expr>` par bras (`:222-230`) ; `HirPattern::Or` traité en exhaustivité et en lowering. Documenté : `docs/src/language/pattern-matching.md`, `tour.md:305` | smalt (style) + rien à faire côté compilo | S | n/a |
| §4.2 | Ni ternaire ni `if` expression | **mi-faux** | Ternaire **existe** : `ExpressionKind::Ternary` (`crates/0-base/axle_ast/src/expression/mod.rs:317`), `parse_infix_ternary`, test `test_ternary` — et **n'est documenté nulle part** dans `docs/`. `if` expression : réellement absent (pas de `ExpressionKind::If`) | docs (ternaire) ; `if`-expr = même chantier que §3.1 | S / L | `if`-expr → **§71** |
| §4.3 | Paramètres non réassignables | **faux, deux fois** | `mut p : T` existe (`declarations/functions.rs::parse_ownership_prefix`, `tour.md:747`) **et** tout paramètre est déjà mutable : `lower_param.rs:41` `let mutability = Mutability::Mutable;` inconditionnel. `fn shade(lum : f64)` avec `lum = 1.0;` compile | smalt (style) + **deux textes qui disent l'inverse** : le commentaire `access_grp/lvalue.rs:51-54` (CONV-029/031) **et** la page utilisateur `.claude/docs/language/declarations.md:111-112` — « Parameters without `mut` are also immutable; the same E0004 fires on parameter reassignment ». Aucun `compile_fail` ne fixe cette promesse : c'est la page, pas le compilateur, qui a coûté à smalt ses huit copies locales (CONV-035) | S | non → correctif dans **§17** (docs) |
| §4.4 | Pas de `static_assert` → ~300 lignes de vérif runtime | **confirmé** | Zéro occurrence de `static_assert` dans `crates/`, `.claude/docs/`, `docs/`. Le substrat existe pourtant : `SizeOf`/`OffsetOf` sont des nœuds AST (`axle_ast/src/expression/mod.rs:202,209`) et `int_eval` évalue déjà des entiers en sema | parser (item top-level) + sema const-eval + docs + samples | M | non → **§73** |
| §4.5 | Pas de surcharge d'opérateurs | **confirmé** | Aucun mot-clé `operator` dans le lexer/parser ; aucune trace de la question dans `.claude/docs/` ni dans le CHANGELOG — ni refus argumenté, ni plan | conception d'abord (sema : résolution, coercions, `§5.12` ambiguïté non détectée) | L | non → **§77** |
| §4.6 | Pas de field shorthand (75 sites) | **faux** | `parse_struct_init` (`crates/1-frontend/axle_parser/src/expressions/struct_literal.rs`) : `Name { x, y }` → `FieldInit{name:"x", value: Identifier("x")}`. Le doc-module cite littéralement `Vec3 { x, y, z }` | smalt (style) | S | n/a |
| §4.7 | Pas de `_` pour un paramètre inutilisé | **confirmé** | `_` est un identifiant ordinaire : un seul passe, **deux collident** — `fn f(_: u32, _: u32)` ⇒ 2× **E0003** `Duplicate parameter name '_'` (`hir_builder/function/lower_param.rs:27-32`). Et aucun lint de paramètre inutilisé n'existe pour justifier le silence | sema `lower_param.rs` (+ §75 pour le lint) | S | non → **§76** |
| §4.8 | La division flottante trappe au lieu de suivre IEEE-754 | **confirmé, et décidé** | `emit_float_div_guard` émet `if (r == 0.0) abort` (`crates/3-codegen/axle_codegen/src/hir_codegen/ops/div_guard.rs:190`) ; E0019 documenté : « A float `_ / 0.0` is a compile error, not an IEEE ±Inf/NaN producer » (`.claude/docs/errors/codes/types-and-members.md:24`) | — (voir liste 3) | L | décision écrite |
| §4.9 | Enum à payload ne peut pas porter un enum à payload | **confirmé** | `enum_payload_unsupported` = **E0001** (`crates/2-sema/axle_sema/src/error/msg/flow.rs:178-185`) : « a scalar, a payload-free `enum`, `string`, owning object, `Shared`/`Weak` reference, or dynamic array payload is supported … a tuple, vector, or payload-bearing `enum` is not ». Cause : union étiquetée **inline**, dimensionnée à la plus grande variante (`.claude/docs/memory/README.md:54`) | conception d'abord (indirection / boxing) | L | non → **§78** |
| §4.10 | Un trait ne peut pas être un type de champ | **partiel, et la conséquence annoncée est fausse** | Une **liste hétérogène** marche déjà : `dyn Draw[]` d'implémenteurs classes, dispatch par `__type_id` (`tests/samples/compile_pass/generics/dyn_trait_array_{class_only,dispatch,param}.axle`) — donc « pas de liste hétérogène, pas de système de plugins » ne tient pas ; seul le **champ** est fermé. Champ `dyn Trait` **boxé** : compile (`compile_pass/oop/primitive_to_trait_value_escaping.axle`), fuite conservatrice documentée. Implémenteur **classe** : **E0709** (`hir_checks::trait_field_gate`), parce que `type_def::lower_field` jette le qualificateur `own`/`shared` (`.claude/docs/sema/typing/traits-and-generics/dispatch.md:85-125`) | sema — le reste-à-faire est la représentation owned-trait | L | **oui — §5.11 (item 5)** |
| §4.11 | Pas de test runner | **confirmé** | Sous-commandes CLI : `New, Build, Run, Check, Ports, Fmt, Bench, Profile` (`crates/6-tools/axle_cli/src/cli_args.rs`) — pas de `Test`. `§16` du ledger est l'infra de test **du compilateur**, pas un `axle test` pour l'utilisateur | CLI + un mécanisme de découverte de tests | M | non → **§74** |
| §4.12 | Zéro générique, zéro closure, zéro conteneur | **faux comme constat langage** | Génériques utilisateur : 20 samples (`tests/samples/compile_pass/generics/`, dont `generic_class_methods.axle`, `generic_free_function.axle`). Lambdas : `lambda_block_body.axle`, `closure_capture_{local,shared,escaping_heap}.axle` — capture **par valeur de scalaires**, le reste refusé par **E0700** (capture de `self`, closure imbriquée) et **E0731** (capture d'une valeur possédante). Conteneurs : `arraylist/hashmap/hashset.axle` dans `crates/5-stdlib/axle_stdlib/axle/collections/` | résiduels déjà fichés | L | **oui — §3.5** (lambdas), **§3.2** (`T[]` générique / collections pur-Axle) |

### §5 — Nommage, chemins, stdlib

| # | Constat | Vérifié ? | Preuve | Où ça atterrit | Taille | Déjà fiché ? |
|---|---|---|---|---|---|---|
| §5.1 | Trois vocabulaires d'allocation ; `malloc<T>` mal nommé | **confirmé** | `malloc`/`free` sont des **mots-clés** (`Token::Malloc`, `crates/1-frontend/axle_lexer/src/token.rs:114`) → `HirExprKind::MallocArray` (borné, possédé). `libc_malloc`/`libc_free` portent le préfixe **parce que** `malloc`/`free` sont réservés (`docs/src/interop/ffi.md:55-56`). `Mem::take/release` est du code smalt, pas de la stdlib. Le fond — un mot-clé `malloc` qui n'est pas un malloc — n'est contredit nulle part | décision d'API (renommage = rupture) | L | non → **§11.3** (Open API decisions) |
| §5.2 | `floorToInt()` renvoie `i64` (37 `as i32`) | **confirmé** | `fn __f64FloorToInt(x : f64) : i64` (`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle:277`), cohérent avec `truncToInt`/`ceilToInt` ; documenté « Rounding (→ i64) » mais sans justification du choix | stdlib `numeric/math.axle` + docs | S | non → **§11.3** |
| §5.3 | L'indexation exige un cast selon le contexte | **faux** | `require_integer_index` (`hir_builder/expr/access_grp/access.rs:352-366`) accepte **tout** `idx.ty.is_integer()`. `x[i]` avec `i : i32` compile sans cast. Les `as i64` de smalt viennent d'ailleurs (mélange signé/non-signé, E0037) | smalt (style) | S | n/a |
| §5.4 | Trois conventions de chemins ; pas de glob, pas de prélude | **confirmé sur le fait, décidé sur le fond** | « **There is no glob form** : a `use` names what it brings in » (`.claude/docs/language/modules-and-imports.md:20-22`) et l'argument greppabilité (`docs/src/language/conventions.md:412-424`). `crate::a::B` et `a::B` résolvent pareil — liberté voulue, mais **aucun lint** ne tranche le style | rien côté langage ; lint éventuel (§75) | S | décision écrite |
| §5.5 | Le chemin de module ment sur l'emplacement (ports) | **confirmé, et argumenté** | `.claude/docs/overview/ports.md:29-32` : « if the path carried the backend, every portable caller of a seam would name one, and *is this file portable* would stop being answerable by reading it ». Mitigation livrée : `axle ports` imprime la matrice seam × port | — (voir liste 3) | — | décision écrite |
| §5.6 | Aucune convention de constantes appliquée | **confirmé** | La convention est écrite (`docs/src/language/conventions.md:13-24`, SCREAMING_SNAKE) ; **`axle fmt` existe bien** (`crates/6-tools/axle_cli/src/commands/fmt.rs`, avec `--check`) mais ne touche pas les identifiants, et aucun watchdog ne couvre le code utilisateur | canal de lint côté `axle check` | M | non → **§75** |
| §5.7 | `std::numeric::math` : import invisible | **faux** | Les méthodes sur primitives passent par une table statique (`crates/0-base/axle_hir/src/tables/primitive_methods.rs`), indépendante de tout `use` ; « the method form needs no import at all » (`crates/5-stdlib/axle_stdlib/axle/prelude.toml:55-61`, `modules-and-imports.md:223-225`). Les 11 imports de smalt servent la forme fonction (`math::pi`, `math::atan2`) | le vrai résidu : **aucun diagnostic d'import inutilisé n'existe** | S | non → **§75** |
| §5.8 | Pas de visibilité de répertoire (`pub(dir)`) ; `check_seam.sh` en bash | **confirmé** | `tests/programs/smalt/tools/check_seam.sh` : 177 lignes / 6 749 octets, `--selftest` inclus. Aucun `pub(dir)`/`pub(port)` dans `crates/`. Et `ports.md:269-274` **punte explicitement** la règle à la bibliothèque : « a library that wants *no portable file may name a port* enforces that on itself, where the invariant belongs » | conception d'abord si on rouvre | L | non → **§79** (différé) |

### §6 — Overkill (hors `const`, hors périmètre)

| # | Constat | Vérifié ? | Preuve | Verdict |
|---|---|---|---|---|
| `>>>` | Redondant depuis les unsigned | **faux** | `>>` suit le type (`ashr` signé / `lshr` non signé) ; `>>>` est `lshr` **quel que soit** l'opérande — tests `bit_shr_lowers_to_ashr` / `bit_ushr_lowers_to_lshr` (`crates/3-codegen/axle_codegen/src/hir_codegen/ops/tests.rs`), doc `.claude/docs/language/types.md:26-27`. Les usages restants de smalt sont **tous sur des `i32` signés** (`color.axle:82-88`, `msg_decode.axle:44-75`) : les remplacer par `>>` corromprait le résultat | **refus** |
| `let x : ptr<T> = e as ptr<T>` | À retirer | doublon §2.2 — **déjà inférable** | smalt |
| `unsafe` par méthode | À remplacer par `unsafe fn` | doublon §3.2 | **§71** |
| `Mem` (250 lignes) | Disparaît avec `p[i]` / `p + n` | **la moitié est déjà payée** : `p[i]` existe depuis 0.7.1, donc l'essentiel de `Mem` est supprimable **aujourd'hui** sans rien changer au compilateur | smalt |
| les trois `*_layout_check` | Disparaissent avec `static_assert` | doublon §4.4 | **§73** |
| Classes purement statiques vs fonctions libres | Deux façons de grouper, la lib hésite | **confirmé** : les deux formes sont de plein droit (`static fn` — `.claude/docs/language/classes-and-structs.md:22`; `fn` top-level — `docs/src/language/tour.md:38`), et **aucune** règle de `conventions.md` ni aucun lint ne guide le choix. `types.md:110` ne tranche que pour la surface stdlib | **docs, S** → **§17** |

### §8 — Le top 10, re-classé après vérification

| Rang review | Statut réel | Où ça va |
|---|---|---|
| 1. auto-déréf `ptr<T>` | réel, le plus gros gisement (527) | décision **D4**, puis M |
| 2. inférence sur `let … as ptr<T>` | **déjà là** | smalt |
| 3. `unsafe` expression + `unsafe fn` | réel | décisions **D1** / **D2** |
| 4. `A \| B` + gardes dans `match` | **déjà là** | smalt + docs |
| 5. `p[i]` et `p + n` | `p[i]` **déjà là** ; `p + n` réel | décision **D3** |
| 6. `static_assert` | réel | **do-now #5** |
| 7. ternaire ou `if` expression | ternaire **déjà là** (non documenté) ; `if`-expr réel | docs + **D1** |
| 8. field shorthand | **déjà là** | smalt |
| 9. surcharge d'opérateurs | réel | décision **D5** |
| 10. `axle test` + `static_assert` + `axle fmt` | `fmt` **déjà là** ; `test` réel ; `doc` absent (le générateur `axle_doc` est un outil `7-dev` qui alimente le site web, pas une sous-commande) | **§74** + do-now #5 |

### §9 — Les questions, répondues

| # | Question | Réponse par la source |
|---|---|---|
| 9.1 | Un champ peut-il être `ptr<T>` ? | **Oui**, sans restriction (vérifié en compilant). Le motif des 11 re-casts de `WinProcBlock` est un choix de smalt |
| 9.2 | Les génériques utilisateur existent-ils ? | **Oui** — `tests/samples/compile_pass/generics/` (classes, fonctions libres, deux paramètres, bornes). Résiduels fichés §5.11 / §3.2 (`T[N]` où `T` est un paramètre dégrade) |
| 9.3 | Les closures sont-elles utilisables ? | **Oui, bornées** : capture par valeur de scalaires (`closure_capture_local.axle`) ; **E0700** refuse la capture de `self` et l'imbrication, **E0731** la capture d'une valeur possédante. C'est pourquoi personne n'en écrit dans du code FFI/état — fiché §3.5 |
| 9.4 | `match` accepte-t-il déjà `\|` ? | **Oui**, avec gardes en plus (`patterns.rs:194-230`) |
| 9.5 | `for` : pas, `i64`, `T[]` ? | `i64` et `T[]` : **oui**, documenté (`tour.md:321-325`). Pas de pas dans le `for … of` — assumé (« Loop induction over a range steps by 1 », `error/msg/flow.rs:331`) ; le `for` classique couvre un pas arbitraire (`parse_for_classic`) |
| 9.6 | `axle fmt` / `test` / `doc` ? | `fmt` **oui** (`--check` compris) ; `test` **non** ; `doc` **non** en CLI (`axle_doc` est un outil de dépôt qui génère la référence du site) |
| 9.7 | `x.sin()` exige-t-il l'import ? | **Non** (`primitive_methods.rs`, `prelude.toml:55-61`). Ce que le compilateur ne dit pas, c'est qu'un `use` **inutilisé** est inutilisé — aucun diagnostic |
| 9.8 | `Shared` / `Weak` ? | Comptage de références : `Shared<T>` est le handle refcompté, `Weak<T>` la référence faible ; tous deux admis en payload d'enum (`error/msg/flow.rs:180`) et décrits dans `.claude/docs/memory/README.md:7,54` |

---

## 2. Do now — vérifié, petit, aucune question ouverte

Ordonné pour que chaque item soit indépendant du suivant.

1. **smalt (dépôt submodule) — récolter ce qui est déjà payé.** Aucun changement
   compilateur. Dans l'ordre décroissant de lignes gagnées : `p[i]` à la place de
   `Mem`/`recordAt` (~250 lignes, §6) · `A | B =>` + gardes dans `msg_decode` /
   `windowProc` (§4.1) · ternaire à la place du pré-déclaré-assigné (§4.2) ·
   suppression des 121 annotations `: ptr<T>` redondantes (§2.2) · field
   shorthand ×75 (§4.6) · suppression des copies `let l = lum;` (§4.3) ·
   suppression des `as i64` d'indexation (§5.3) · champs `ptr<T>` dans
   `WinProcBlock`/`wl_win_state`/`x_drawable` au lieu de 11 re-casts (§2.4) ·
   un `prelude.axle` de `pub use` — le glob est refusé mais la **ré-exportation
   existe** (`modules-and-imports.md:145-172`), donc la ligne de 220 caractères de
   l'exemple se coupe aujourd'hui, sans changement de langage (§5.4).
   Ordre de grandeur annoncé par la review pour ces postes : **~800 lignes**, sans
   une ligne de Rust.
2. **`docs/` — documenter ce qui existe et qu'un utilisateur expert n'a pas
   trouvé** : le field shorthand, `p[i]` sur `ptr<T>`, `A | B` + gardes. C'est le
   correctif le plus rentable de la liste : chacun de ces points a coûté du code à
   un utilisateur qui les cherchait. *(Le ternaire et la mutabilité des paramètres
   sont faits — le second était une page qui promettait un E0004 inexistant, donc
   une correction, pas un ajout.)*
3. **`_` répété en paramètre** : exempter l'identifiant `_` de la détection de
   doublon dans `lower_param.rs:27-32` (E0003). S, sans effet de bord — `_` reste
   un identifiant ordinaire partout ailleurs.
4. **`static_assert(cond, "msg")`"** : le substrat est là (`SizeOf`/`OffsetOf` sont
   des nœuds AST, `int_eval` évalue les entiers en sema). Périmètre volontairement
   fermé : comparaisons d'expressions entières constantes (`sizeof`, `offsetof`,
   littéraux, `const`). Supprime les trois `*_layout_check` de smalt et une
   méthode publique de son API. M.
5. **Une règle de convention pour le namespacing** dans
   `docs/src/language/conventions.md` : classe `static`-only *vs* fonctions libres
   — aujourd'hui le langage propose les deux et ne dit rien. S.

---

## 3. Il faut d'abord trancher

Chaque décision est écrite comme une question fermée, avec ses réponses
candidates et ce que chacune coûte.

**D1 — Axle a-t-il des blocs porteurs de valeur ?** (§3.1, §4.2 moitié `if`, §8-3/7)
- (a) **Blocs-expression généraux** : `if`, `match`, `unsafe` rendent tous une
  valeur. Débloque l'inférence sur ~150 `let` de smalt et supprime le
  pré-déclaré-assigné. Coût : parser + lowering + **ownership de la valeur de
  queue** (`drop_insertion` doit savoir qu'un tail-store transfère) — précisément
  le trou déjà connu « value-position block tail store » de §3.2.
- (b) **`unsafe` expression seulement** : narrow, une seule forme, aucune
  interaction avec `if`. Laisse `if`-expr ouvert pour toujours et crée une
  asymétrie de grammaire à expliquer.
- (c) **Rien** : le ternaire couvre déjà le cas de la review (`notches`), le
  pré-déclaré-assigné reste pour `unsafe`.
- Recommandation : (b) si le but est de fermer §3.1 ce trimestre, (a) si
  `if`-expression est jugé structurant — mais (a) est un chantier L qui touche
  l'insertion de destructeurs.

**D2 — `unsafe` se propage-t-il aux appelants ?** (§3.2 + §3.3, un seul choix)
- (a) **Modèle Rust** : `unsafe fn` oblige l'appelant, et **tout appel `extern "C"`
  est unsafe**. Rend vraie la promesse « unsafe : OS edge only ». Coût : rupture
  sur tout le corpus `.axle` (stdlib comprise, qui appelle libc partout) et sur
  smalt ; il faut une migration et un `--edition`-like ou un warning d'abord.
- (b) **Marqueur de corps seulement** : `unsafe fn` = « le corps est un contexte
  unsafe », aucune obligation à l'appel. Supprime ~100 niveaux d'indentation
  (§3.2) pour un coût de conception nul, et **laisse le modèle percé** — la
  confinement reste une discipline de bibliothèque, comme aujourd'hui.
- (c) **Statu quo**, et on écrit dans `memory/philosophy.md` que l'appel étranger
  est délibérément hors gate (il n'y est pas dit aujourd'hui : c'est un silence,
  pas une décision).
- Conséquence à ne pas manquer : (b) sans (a) rend le `grep unsafe` **plus** vrai
  qu'aujourd'hui (un fichier marqué une fois) sans rien promettre de plus.

**D3 — Quelle arithmétique de pointeur ?** (§2.3 résiduel)
- (a) **`p + n` mis à l'échelle de `sizeof(T)`** (sémantique C) : ce que la review
  attend, mais deux opérandes entiers voisins n'ont plus la même unité.
- (b) **`p.offset(n)` / `p.byteOffset(n)`** en méthodes : l'unité est dans le nom,
  aucune surprise, aucune grammaire nouvelle.
- (c) **Rien** : `p[i]` couvre l'accès ; ce qui manque est de *produire* un
  pointeur décalé à stocker ou à passer.
- Question annexe qui doit être répondue en même temps : le résultat est-il gaté
  `unsafe` (cohérent avec `i64 ↔ ptr<T>`) ? Et que voient les passes de bornes —
  aujourd'hui un `ptr<T>` est opaque aux preuves (`relational`, `bounds`), donc
  chaque octet adressé ainsi sort du domaine prouvé.

**D4 — `p.champ` est-il du sucre pour `(*p).champ` ?** (§2.1, 527 sites, le plus gros gain)
- (a) **Sucre, même gate** : `peel_class_id` peel `Ptr`, et l'accès garde le gate
  E0707 existant (lecture comprise, qui n'est gatée aujourd'hui que parce qu'elle
  échoue avant). 527 sites, aucune nouvelle sémantique.
- (b) **`->`** : le déréférencement reste visible, rien n'est ambigu, mais c'est un
  opérateur de plus dans un langage qui n'en veut pas.
- (c) **Refus assumé** : « tout déréférencement est visible » devient une propriété
  écrite du langage — ce qu'elle n'est pas encore (`memory/philosophy.md` parle du
  gate `unsafe`, pas de la visibilité du `*`).
- Recommandation : (a), à condition d'écrire la propriété que (c) aurait défendue —
  c'est le `unsafe` qui rend le déréférencement visible, pas l'étoile.

**D5 — Surcharge d'opérateurs ?** (§4.5)
- (a) **Par trait** (`impl Add for Vec3`) : cohérent avec les traits existants et
  avec la conformance structurelle déjà en place ; passe par la résolution
  d'overload, dont §5.12 dit qu'elle **ne détecte aucune ambiguïté**.
- (b) **Membre `operator +`**, réservé aux `struct` valeur, opt-in explicite :
  périmètre minimal, aucun risque de conversion implicite à la C++.
- (c) **Refus** : `vec.axle` reste en méthodes nommées, et on l'écrit une fois pour
  toutes dans `docs/` au lieu de le laisser en commentaire de fichier utilisateur.
- Préalable dans les deux cas : fermer §5.12 (ambiguïté non détectée) d'abord, ou
  la surcharge livre des appels silencieusement mal résolus.

**D6 — Enums à payload imbriqués** (§4.9)
- (a) **Indirection pour le cas imbriqué** (le payload enum devient un `Shared`/
  boxé) : lève la limite, met un `malloc` là où le modèle promet une union inline.
- (b) **Rester refusé, mais le dire mieux** : E0001 devient un code dédié avec la
  raison (dimensionnement inline) et le contournement (`Shared<Inner>`, déjà
  admis en payload).
- (c) **Union inline récursive avec plafond de profondeur** : garde la propriété
  « jamais de tas », coûte une analyse de taille et un diagnostic de récursion.

**D7 — `malloc<T>` / `floorToInt` : on renomme ?** (§5.1, §5.2)
- `malloc<T>(n)` : (a) garder (rupture nulle, le mot-clé continue de mentir) ·
  (b) ajouter `new T[n]` comme orthographe canonique et déprécier `malloc` ·
  (c) renommer sec (rupture sur tout le corpus, y compris `tests/samples`).
- `floorToInt` : (a) ajouter `floorToI32` à côté (S, aucune rupture) ·
  (b) changer le type de retour (rupture silencieuse : le code existant compile
  encore et tronque) · (c) `floor() : f64` + cast unique explicite.
- À trancher ensemble : ce sont les deux mêmes questions d'API, et §11.3 du ledger
  est déjà l'endroit où vivent ces décisions.

**D8 — Quelle forme pour `axle test` ?** (§4.11)
- (a) **Attribut + runner intégré** (`@test fn …`, découverte par le compilateur,
  rapport par nom) : c'est ce que la review demande, c'est un chantier CLI + sema.
- (b) **Convention + bibliothèque d'assertions** : `tests/*.axle` compilés et
  exécutés par la CLI, assertions en stdlib, aucun attribut nouveau.
- (c) **Rien** : les exemples-qui-renvoient-un-code restent la méthode, et on
  l'écrit comme une position.

**D9 — Le compilateur prend-il la règle de seam ?** (§5.8)
- (a) `pub(dir)` / `pub(port)` : la règle passe du bash au compilateur, pour tous
  les projets. Contredit frontalement `ports.md:269-274`, qui la punte à la
  bibliothèque — donc c'est un revirement à écrire, pas un ajout.
- (b) **Un gate outillé** : `axle ports --check` vérifie « aucun fichier portable
  ne nomme un port », sans nouvelle syntaxe de visibilité.
- (c) **Statu quo** : chaque bibliothèque écrit son `check_seam.sh`.

---

## 4. Refus / report — et pourquoi c'est déjà écrit

| Constat | Verdict | La décision, et où elle est écrite |
|---|---|---|
| §4.8 division flottante IEEE | **report, décision existante** | E0019 : « A float `_ / 0.0` is a compile error, not an IEEE ±Inf/NaN producer : codegen's float-div guard traps a runtime float-zero divisor » (`.claude/docs/errors/codes/types-and-members.md:24`), garde émise par `emit_float_div_guard` (`ops/div_guard.rs:190`, `OEQ` attrape `±0.0` et laisse passer `NaN`). Honnêteté due au lecteur : la raison écrite est la **cohérence avec la garde runtime**, pas une position sur IEEE — l'argument « code graphique » de la review n'est réfuté nulle part. Rouvrir = une décision de langage, pas un correctif |
| §5.4 glob `use x::*` / prélude | **refus, décision existante** | « **There is no glob form** : a `use` names what it brings in » (`modules-and-imports.md:20-22`) et l'argument : « Greps for callers are faster and the diff says exactly what each file pulls in » (`docs/src/language/conventions.md:412-424`). La ligne de 220 caractères de l'exemple est le prix assumé de cette règle |
| §5.5 le chemin ne dit pas le port | **refus, décision existante** | `ports.md:29-32` : nommer le backend dans le chemin ferait que « *is this file portable* would stop being answerable by reading it ». Mitigation livrée : `axle ports` imprime la matrice |
| §6 retirer `>>>` | **refus, faux** | `>>` suit le type, `>>>` est `lshr` inconditionnel : deux opérations différentes, verrouillées par `bit_shr_lowers_to_ashr` / `bit_ushr_lowers_to_lshr`. Les 13 usages de smalt sont sur des `i32` **signés** — les convertir en `>>` corromprait les pixels et les LPARAM |
| §5.8 `pub(dir)` | **report** | `ports.md:269-274` place explicitement l'invariant côté bibliothèque. À ne rouvrir que par **D9** |
| §4.10 trait en type de champ | **report, déjà fiché** | `§5.11` item 5 : la représentation owned-trait est le préalable ; sans elle un champ `own D` fuit et un `shared D` n'est jamais rééquilibré — d'où E0709 plutôt qu'un miscompile silencieux (`traits-and-generics/dispatch.md:85-125`) |
| §4.12 « zéro générique / closure / conteneur » | **refus comme constat** | Les trois existent (samples cités §4.12 ci-dessus). Les limites réelles sont déjà fichées : **§3.5** (capture de `self`, closure imbriquée — E0700/E0731) et **§3.2** (`T[]` générique, collections pur-Axle) |
| §5.7 / §9.7 import invisible | **refus, faux** | `primitive_methods.rs` + `prelude.toml:55-61`. Le résidu réel (un `use` inutilisé n'est jamais signalé) part en **§75** |
| §2.2, §2.4, §4.1, §4.3, §4.6, §5.3 | **rien à faire côté compilateur** | Fonctionnalités présentes, preuves au tableau §1. Le travail est dans smalt et dans `docs/` (do-now 1 et 2) |

---

## 5. Delta de ledger

Ids neufs à partir de **§70**, jamais réutilisés, une ligne chacun dans la table de
[`../../roadmap/README.md`](../../roadmap/README.md). Le plus haut id de la table
est `§59`, mais la plage `§60`–`§69` est **laissée libre** : `.claude/docs/sema/tree.md:313`
cite déjà « Ledger §60 » pour l'inventaire compté à la main que la table range sous
`§59` — une divergence à trancher séparément, et un id qu'on ne réattribue pas
tant qu'elle tient.

**Entrées nouvelles**

| id | Sujet | Fichier | Ce qui la bloque (ce qui compte dans l'entrée) |
|---|---|---|---|
| `§70` | `ptr<T>` n'est pas un type de première classe : ni auto-déréf, ni `p + n` | `features.md` | D4 et D3. `peel_class_id` s'arrête à `Ptr` ; `arith.rs` n'a pas de bras `Ptr` ; un `ptr<T>` est opaque aux passes de bornes |
| `§71` | `unsafe` n'a ni forme expression ni marqueur de fonction ; aucun bloc ne porte de valeur | `features.md` | D1/D2. La grammaire n'a aucun bloc-expression ; `unsafe_depth` vit sur `FunctionCtx` |
| `§72` | Un appel `extern "C"` n'est pas une opération unsafe | `features.md` | D2(a) est une rupture sur tout le corpus `.axle`, stdlib comprise ; `philosophy.md` énumère le gate sans exclure l'appel étranger — silence, pas décision |
| `§73` | Aucune assertion à la compilation (`static_assert`) | `features.md` | Rien ne bloque : `SizeOf`/`OffsetOf` sont des nœuds AST, `int_eval` évalue les entiers. Reste à choisir le périmètre const-évaluable |
| `§74` | Pas de `axle test` : les tests utilisateur sont des exemples à code de sortie | `tooling.md` | D8 (forme de la découverte). `§16` est l'infra de test du compilateur, pas celle de l'utilisateur |
| `§75` | La famille de warnings est déclarée et jamais émise | `tooling.md` | `W0101`/`W0102`/`W0103` existent dans `axle_diagnostics/src/code.rs:76-79` et **aucun site ne les produit** ; d'où : import inutilisé, paramètre inutilisé, convention de nommage — tous muets |
| `§76` | Deux paramètres `_` collident (E0003) | `features.md` | Rien : `_` est un identifiant ordinaire, il suffit de l'exempter du doublon |
| `§77` | Pas de surcharge d'opérateurs | `features.md` | D5, et §5.12 (aucune détection d'ambiguïté de surcharge) est un préalable |
| `§78` | Un enum à payload ne peut pas en porter un autre | `features.md` | D6. L'union étiquetée est **inline**, dimensionnée à la plus grande variante (`memory/README.md:54`) |
| `§79` | Pas de visibilité de répertoire / de port | `features.md` | D9, qui est un revirement de `ports.md:269-274`, pas un ajout |

*(Pas d'id pour `if`-expression ni pour le nommage d'API : le premier est replié
dans `§71` — même mécanisme, même décision — et les seconds vont en `§11.3`, qui
existe pour ça. Voir ci-dessous.)*

**Entrées existantes que la review modifie**

- **`§3.2`** (« What blocks pure-Axle collections ») — la ligne « dynamic-size
  buffers + grow + memcpy need … **with pointer arithmetic primitives** » est à
  **rétrécir** : `p[i]` est livré depuis 0.7.1 ; ce qui reste bloquant est `p + n`
  (→ renvoyer vers `§70`).
- **`§11.3`** (Open API decisions, `reference.md`) — reçoit deux décisions d'API :
  `malloc<T>`/`free` comme mots-clés qui ne décrivent pas ce qu'ils font (§5.1) et
  le type de retour de `floorToInt`/`truncToInt`/`ceilToInt` (§5.2). Pas d'id neuf :
  c'est exactement ce que §11.3 collectionne.
- **`§17`** (Documentation debt, `docs.md`) — reçoit le do-now 2 (ternaire, `mut` /
  mutabilité des paramètres, field shorthand, `p[i]`, `A | B` + gardes non
  documentés) et le do-now 6 (classe statique *vs* fonction libre).

**Ce que la review couvre déjà, sans id neuf**

| Constat | Id existant |
|---|---|
| §4.10 trait en type de champ | `§5.11` item 5 (représentation owned-trait) |
| §4.12 closures / capture | `§3.5` (lambdas ; E0700 / E0731 sont ses garde-fous) |
| §4.12 conteneurs, `T[]` générique | `§3.2` |
| §5.4 style de chemin non tranché | rien à ficher — décidé (`modules-and-imports.md:20-22`) ; le lint éventuel est `§75` |

**Rien à retirer du ledger** : aucune entrée vivante n'est rendue obsolète par
cette review — les points qu'elle croit ouverts et qui sont clos (§2.2, §2.4,
§4.1, §4.3, §4.6, §5.3, `>>>`) n'avaient jamais d'entrée, ce qui est le
comportement correct du ledger.
