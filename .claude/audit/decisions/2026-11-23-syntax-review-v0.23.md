# Axle v0.23 — Revue complète de la syntaxe et remédiations proposées

> Revue critique du *Language tour* et des pages associées de `doc.axle-lang.dev`
> (v0.23.0). Objectif : repérer ce qui est incohérent, surchargé ou anti-ergonomique
> dans la syntaxe, peser chaque point face à C++ et Rust, et proposer une surface
> épurée et cohérente. Format de raisonnement : chaque anomalie suit le schéma
> **Constat → Pourquoi ça pique → Benchmark C++/Rust → Remédiation (avant/après)**.

## Vérification contre le code (2026-11-23)

La revue part de la doc publique seule. Chaque affirmation a été vérifiée dans le
parser, sema, la stdlib et les samples. **Statut : D1 tranché (ci-dessous), D2–D14
ouvertes.**

### D1 — tranché le 2026-11-23

Deux axes, deux mots. `let` / `var` ne disent que l'**assignabilité** du nom
(l'équivalent de `const` / `let` en TypeScript) ; `mut` ne dit que la
**mutabilité à travers un appel**, sur un paramètre ou un receiver.

| Règle | Avant | Après |
|---|---|---|
| binding réassignable | `let mut x` | `var x` ; `let mut` = erreur de parse qui nomme `var` |
| écrire le contenu d'un `let` (champ, élément, `*p`, `mut self`, passage à un `mut`) | E0004 pour l'affectation, accepté pour l'appel | accepté partout |
| réassigner un `let` | E0004 | E0004 |
| réassigner un paramètre (tout préfixe) | accepté | E0004 ; copie dans un local de nom propre, `var left = n;` |
| un local qui reprend le nom d'un paramètre (`var n = n;`) | accepté | E0003 |
| `mut` sur un nombre, `bool`, `char`, `string` | accepté, sans effet | E0797 |

Écartés en chemin : figer le contenu sous `let` (option A/C de 3.1 : un alias
`var` l'écrivait déjà, et chaque collection remplie aurait demandé `var`) ;
`var` sur un paramètre (Swift l'a retiré, SE-0003) ; `let`/`const` (déjà refusé
dans `surface-refusals-2026-11.md`, et `const` est la constante de compilation).

| Point | Verdict | Preuve |
|---|---|---|
| 3.1 `let mut` = réassignation + écriture de champ ; `mut self` appelable sur un `let` alors que `b.x = 99` est E0004 | **confirmé** | `axle_parser/src/statements/variables.rs` ; `compile_pass/variables/let_mut_is_the_writable_spelling.axle` ; `hir_builder/expr/access_grp/lvalue.rs` (`check_const_root`) ; aucun contrôle de receiver côté appel |
| 3.1 `const` local refusé | **confirmé** | `statements/mod.rs` → `ERR_CONST_LOCAL_IS_LET` |
| 3.2 liste `:` non typée (classe, trait, enum backing + traits), E0033 | **confirmé** | `declarations/structs/{mod,trait_decl,enum_decl}.rs` ; `compile_fail/oop/multiple_base_classes.axle` |
| 3.3 `impl T : Trait { arm => … }` dans le corps du trait ; E0780/E0783/E0784 | **confirmé** | `trait_decl.rs` (`impl` contextuel) ; `hir_builder/type_def/trait_impl.rs` |
| 3.3 conformité structurelle, E0606 sur les défauts | **confirmé** | `stdlib_class/instantiate/bounds.rs` (`graft_structural_impl`) |
| 3.3 `r : Reader` ≡ `r : dyn Reader` | **partiel** | même comportement, mais `dyn` est porté dans l'AST (`is_dyn`) |
| **3.4 fuite 1 — un paramètre classe/tableau nu écrit l'appelant en silence** | **FAUX** | E0283 couvre déjà tout paramètre `Borrowed` : `hir_checks/ownership/receiver_mut.rs` ; `compile_fail/ownership/readonly_{class_param_field_write,array_param_element_write}.axle`. **D6 (1ʳᵉ moitié) est déjà construit** ; la conclusion « si une seule chose : D6 » tombe |
| 3.5 `get`→`T \| null`, `set`→`bool`, `removeAt`→throw checked | **confirmé** | `collections/arraylist.axle` ; et en plus : le trait `List` déclare d'autres signatures (`!`, `set : T`) qu'`ArrayList` n'implémente pas nominalement |
| 3.6 `===` (E0772), `==` qui convertit, E0761 sur agrégats, `@derive` sur struct = E0012 | **confirmé** | `hir_builder/expr/binary/cmp.rs` ; `compile_fail/operators/*_has_no_lowering.axle` ; `compile_fail/annotations/derive_on_a_struct.axle` |
| 3.7 deux protocoles ; E0517 (string, plage en variable, itérateur par trait) ; E0754 | **confirmé** | `collections/collections.axle` ; `compile_fail/loops/for_of_*.axle` ; pas de sample pour la string |
| 3.8 `if` statement, ternaire | **confirmé** | `axle_ast/src/statement.rs` ; `expressions/infix.rs` |
| 3.8 un bras de `match` en bloc ne rend pas de valeur | **FAUX** | `hir_builder/expr/ctrl/match_expr/mod.rs` : un bloc à queue-valeur rend sa valeur (aucun sample ne le fige) |
| 3.9 `"…"` et `` `…` `` → même token, interpolation | **confirmé** | `axle_lexer/src/token.rs` ; `axle_lexer/tests/literals.rs` |
| **3.10 `ArrayList<Point>` refusé pour un struct de données simples** | **FAUX** | `stdlib_class/instantiate/bounds.rs` (`element_needs_cleanup`) ne refuse que le struct qui tient une ressource (E0604) ; aucun sample `compile_pass` ne le fige |
| 3.11 E0709 (champ par trait), E0605 | **confirmé** | `hir_checks/traits/trait_field_gate.rs` (aucun sample E0709) ; `compile_fail/oop/trait_no_implementor_value_type.axle` |
| 3.12 capture de string (E0731), de `self` (E0700) | **confirmé** | `hir_builder/expr/ctrl/lambda_capture.rs` ; `compile_fail/functions/closure_capture_{owned,self}.axle` |
| 3.15 séparateur `;`/`,`/rien, pas de `break` labellisé, E0705, or-pattern sans binding (E0001), E0745, E0792/E0793 | **confirmé** | `declarations/structs/mod.rs` (`parse_field_separator`) ; `statements/mod.rs` ; samples correspondants |

### D1-bis — valeurs et poignées, tranché le 2026-11-24

D1 laissait écrire le contenu d'un `let` partout. Sur un struct, c'était une écriture
perdue en silence : `let p = pts[0]; p.x = 9;` modifie une copie. D1-bis distingue
la valeur de la poignée, comme Swift, et demande `copy` là où la copie piège.

**Règle 1 — `let` fige ce que le nom désigne.**

| Le `let` nomme… | `x.f = …`, `x.m()` avec `mut self`, `reset(mut x)` | `x = …` |
|---|---|---|
| une valeur (struct, tuple, `T[N]`) | ✗, hint `var` | ✗ |
| une poignée (objet, `T[]`, `Shared<T>`) | ✓, le contenu reste modifiable | ✗ |
| une valeur qui contient une poignée | les champs ✗ ; ce que la poignée désigne ✓ (`f.pixels[i] = …`, `fill(self)`) | ✗ |

Une variable de `for … of` est un `let` : écrire un champ de l'élément struct est refusé.
Le receveur n'est jamais marqué : `q.moveBy(1, 1)`, pas `mut q.moveBy(…)`.

**Règle 2 — modifier une copie prise ailleurs demande `copy`.**

Un `var` initialisé depuis un emplacement (`a[i]`, `h.pos`, un paramètre) puis modifié en
partie (un champ, un `mut self`, un passage à `mut`) est refusé sans `copy`. Le hint propose
les deux écritures : `var it = copy a[i];` pour une copie, `a[i].f = …` pour l'élément.
Remplacer toute la valeur (`albedo = albedo.times(…)`) ne demande rien, comme pour un nombre.

**Règle 3 — un paramètre `mut` de type valeur est la valeur de l'appelant.** `p.x = …` et
`p = Point { … }` l'écrivent tous deux (la 0.20). Un paramètre ne se rebranche jamais : `p = …`
reste E0004 sur tout autre paramètre.

Les mots sont ceux du miroir d'appel : rien (lire), `copy` (doubler), `mut` (écrire l'original,
paramètres et sites d'appel seulement), `own` (prendre). Il n'y a **pas** de liaison locale
`let r = mut a[i]` : elle se lisait comme un `let` qu'on écrit, et demandait des règles d'emprunt
locales ; `a[i].f = …` ou une méthode `mut self` font le même travail.

`let p = h.pos;` reste une lecture : la décision « aucune copie implicite d'agrégat » de
`memory/ownership/aggregates.md` est réduite au cas où la copie est modifiée (règle 2).

Effet sur smalt : `let mut` → `var` (516 lignes) ; quatre fonctions de `gpu/scene.axle` qui
copient un élément, le modifient et le réécrivent passent à `self.items[i].f = …` ou à `copy`.

Ordre de construction : le miroir d'appel, la règle 3, la règle 1, la règle 2.

**Conflit avec une décision existante** : D1 (`var`) n'est pas le « `let` mutable par
défaut » refusé dans [`surface-refusals-2026-11.md`](surface-refusals-2026-11.md) —
`let` reste immuable, seul `let mut` est renommé — mais il touche la même surface et
doit être tranché explicitement.

---

## 0. Verdict en 60 secondes

Axle a un vrai bon squelette : typage fort, `match` exhaustif, `T | null` + `?.`/`??`,
erreur sets visibles dans la signature, 4 tiers d'allocation inférés, `defer`,
monomorphisation, `@derive`. Ces fondations sont à **garder**.

Mais la surface syntaxique accumule des dettes de conception qui se voient dès la
première heure de lecture du tour :

| # | Sujet | Gravité | Remède principal |
|---|-------|---------|------------------|
| 1 | `mut` a 3 positions et 2 canaux de mutation incohérents entre eux | **P0** | `let`/`var` pour les bindings ; `mut` ne veut plus dire qu'une chose : « écrit à travers » |
| 2 | `:` a ~11 sens, dont une liste d'héritage non typée (1ʳᵉ entrée = base, le reste = traits) | **P0** | `extends` / `implements` ; `:` réservé à l'ascription de type et aux bornes |
| 3 | `impl Type : Trait { arm => expr }` écrit *dans* le trait + conformité structurelle + box path restreint | **P0** | `impl Trait for Type { … }` au top level, règle d'orphan, `dyn` obligatoire pour le dispatch |
| 4 | Égalité : `==` convertit, `===` existe, `==` refusé sur tout agrégat (E0761) | **P0** | Un seul `==` strict ; `@derive(Eq)` sur struct/enum ; `===` supprimé |
| 5 | Ownership/borrow pas toujours visibles : trou dans la lecture seule des params classe, moves silencieux, tiers invisibles | **P0/P1** | Fermer E0283, généraliser `copy`, diagnostics de flux + `--emit=ownership` |
| 6 | Erreurs : 3 modes de signalement dans une même collection (`get`→null, `set`→bool, `removeAt`→throw) | **P1** | Une convention par genre d'opération ; exceptions réservées à l'I/O et au parsing |
| 7 | Itération : 2 protocoles, string non itérable, plage non itérable depuis une variable, `dyn Iterator` non itérable | **P1** | Un protocole unique `next() : T \| null` ; string et plages itérables |
| 8 | `if` n'est pas une expression ; bras de `match` en bloc ne rendent pas de valeur | **P1** | `if` expression ; blocs qui rendent leur dernière expression |
| 9 | Deux syntaxes de littéral chaîne (« » et backticks) qui lexent vers le même token | **P1** | Une seule syntaxe + `"""` pour le multiligne |
| 10 | Lambdas : capture d'une `string` refusée, pas de `self`, pas d'async | **P1** | Capturer tout ce qui a un protocole de copie (string = ref-bump) |
| 11 | `ArrayList<Point>` refusé pour un struct de données simples (E0604/E0761) | **P1** | Collections sur tout type `Eq + Hashable`-able |
| 12 | Scories : `const` local impossible, pas de types imbriqués, pas de `break` labellisé, champs séparés par `;` *ou* `,`, … | **P2** | Détail par détail, section 3.15 |

Les sections 1 à 3 documentent et démontent chaque point ; la section 4 assemble
les remèdes en une syntaxe cible cohérente ; les sections 5 et 6 donnent le plan
de migration et la priorisation.

---

## 1. Périmètre et méthode

### 1.1 Pages lues intégralement

- `language/tour` (tour complet, ~1 240 lignes : déclarations top-level, types, variables, nullables, contrôle, opérateurs, tuples, structs, visibilité, ownership keywords, lambdas, exceptions, defer, concurrence, modules, FFI, annotations)
- `memory/memory` (memory model, 4 tiers, ownership keywords, drop, defer, garanties)
- `memory/structs-copy-and-own` (sémantique de copie, gestes `copy`/`own`)
- `memory/shared` (Shared<T>, verbes `share`/`unshare`/`downgrade`/`upgrade`, Weak<T>)
- `language/enums` (backing types, payloads, méthodes, traits)
- `language/pattern-matching` (tous les patterns, exhaustivité)
- `language/generics-and-traits` (bornes, `match type`, `impl` blocks, `@derive`, `when T : Bound`)
- `recipes/oop` (traits, défauts, `dyn Trait`, boxes, `super`)
- `errors/error-handling` (modèle `!`, checked partout, hiérarchie)
- `language/conventions` (naming, layout, idiomes ownership)
- `concurrency/tasks-and-async` (spawn/async/Thread, futures)

### 1.2 Critères d'évaluation

Un point de syntaxe est déclaré *à problème* si au moins un de ces critères tombe :

1. **Un mot, plusieurs sens non assimilables** (le lecteur doit connaître le contexte grammatical pour désambiguïser).
2. **Deux syntaxes, un seul sens** (redondance), ou **une syntaxe, deux sens** (surcharge).
3. **Règle à exception** : le cas général est simple mais porte 2 exceptions ou plus avec des codes d'erreur dédiés.
4. **Invisibilité** : une décision importante du compilateur (move, tier, dispatch) n'a pas de trace lisible à la ligne de code.
5. **Asymétrie d'API** : deux opérations sœurs signalent l'échec différemment.

---

## 2. Ce qui est bon — la keep-list

Avant de casser, ce qui mérite de rester tel quel (benchmarké contre C++/Rust) :

| Traitement Axle | Verdict | Référence externe |
|---|---|---|
| `T \| null` non-null par défaut + narrowing par flux + `?.`/`??`/`??=` | Garder — meilleur que C++ (`std::optional` verbeux, pointeurs nus) et que Rust (`Option` + `?` ; Axle est plus lisible pour le null) | Kotlin/Swift |
| `match` expression + exhaustivité compilée | Garder | Rust |
| Error sets dans le type de retour (`: i32 ! IOException`) avec checked *total* | Garder (voir 3.5 pour l'ergonomie) | Unique ; supérieur au `throws` Java (dans le type) et au `Result` Rust (zéro plomberie) |
| 4 tiers d'allocation (stack/arena/heap/shared) inférés, aucun GC, aucun borrow checker | Garder — le compromis le plus original du langage | Ni C++ ni Rust n'ont l'arène inférée |
| Verbes `share`/`unshare`/`downgrade`/`upgrade` préfixes | Garder — « un mot = un geste », lisible comme `Rc::clone`/`Arc::downgrade` sans parenthèses | Rust |
| `defer` par bloc + `try (r : T = init)` | Garder | Go/Swift |
| `@derive(Eq, Ord, Hashable, ToString, Clone)` | Garder (étendre, voir 3.4/3.10) | Rust |
| Monomorphisation + turbofish `make<i32>()` | Garder | Rust/C++ |
| Signed/unsigned stricts, `-x` refusé sur unsigned, casts saturants, littéraux sans suffixe | Garder — corrige des décennies de bugs C | C lesson, Rust parity |
| `const` replié à la compilation, forward references | Garder | C++ `constexpr` |
| Plages `0..n` / `0..=n`, patterns de plage | Garder | Rust |
| Arguments nommés *vérifiés* au call site + paramètre `_` discard | Garder (voir 3.15 pour le non-réordonnancement) | C#/Kotlin |
| Ladder `pub` / `pub(crate)` / `pub(file)` / `pub(derived)` | Garder (une remarque en 3.15) | Rust |
| Catalogue de diagnostics `E…` stables + `--emit=hir` | Garder — c'est un vrai avantage outillage | Unique |
| Interdiction du glob import (`use …::*`) | Garder — explicite > concis | Go |
| `synchronized (lock) { }` sur un lock utilisateur | Garder | Java |

---

## 3. Les anomalies, une par une
### 3.1 `mut` — trois positions, deux canaux de mutation, une incohérence au milieu

#### Constat

`mut` apparaît à trois endroits, avec deux sémantiques différentes, et le tour le
revendique explicitement :

> « One marker, one meaning: `mut` after `let` says the *binding* is written.
> The ownership keywords described below (`own` / `mut` on parameters) are a
> different channel — `mut` in a parameter list says the callee may write
> through the argument — and a declaration may carry both. »

Position 1 — binding (`let mut x`) : autorise la **réassignation** *et* l'écriture
des champs à travers le binding (sinon E0004, y compris `x.f = …`, `x[0] = …`,
`*x = …`).

Position 2 — paramètre (`fn f(mut p : T)`) : le callee peut écrire *à travers*
l'argument ; pour un struct, c'est un vrai in-out (écrit la valeur de l'appelant).

Position 3 — receiver (`pub fn bump(mut self)`) : la méthode mute le récepteur ;
appelable même sur un binding `let`.

Position 4 — tuple (`let mut (a, b)`) : un seul `mut` couvre tous les noms.

Le tour pose même l'exemple qui montre la fissure :

```axle
let b = new Box(1);
b.bump();        // ✓ `bump` is declared `mut self`
b.x = 99;        // ✗ E0004 — an ad-hoc write needs `let mut`
```

Autrement dit, sur un binding **immuable** :
- appeler une méthode qui **mute l'objet** : autorisé ;
- écrire `b.x = 99`, qui mute exactement le même objet par le même slot : refusé.

La permission d'écrire dépend donc de la *forme syntaxique* de l'écriture (appel
de méthode vs affectation de champ), pas de l'objet ni du binding. C'est le
point le plus incohérent de la surface.

#### Pourquoi ça pique

- **Deux canaux qui ne se composent pas.** « `let mut` = le binding s'écrit » et
  « `mut` en signature = on écrit à travers » sont deux axes de permission
  orthogonaux, portés par le même mot. Le lecteur doit mémoriser une table 3×3
  (binding mut ou pas × param mut ou pas × struct ou classe) pour savoir si une
  ligne modifie l'état.
- **La lisibilité du code est faussée.** Un `let b = new Counter();` est présenté
  comme immuable, mais il mute à travers `bump()`. L'immuabilité affichée est un
  mensonge pédagogique.
- **Surcharge mentale du même token.** `mut` fait déjà le travail de deux mots
  distincts (réassignation vs écriture traversante) ; chaque lecteur doit
  deviner lequel est visé à chaque occurrence.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** (`const`, `mutable`) | `const` sur la *variable* et sur la *méthode* sont deux axes nommés différemment ; `const T&` en paramètre est réellement enforce | `const`-poisoning viral, `mutable` et `const_cast` cassent le modèle, verbosité extrême |
| **Rust** (`let mut`, `&mut`) | **Un seul canal cohérent** : écrire, c'est avoir `mut` quelque part — binding (`let mut`) *et* signature (`&mut self` / `&mut p`) doivent l'exprimer ensemble ; `x.bump()` sur un `let` est refusé | Verbosité (`mut` partout), friction d'usage réelle |
| **Kotlin/Swift** (`val`/`let`) | Binding = réassignation seulement ; la mutabilité de l'objet est une affaire de type. Zéro friction | Pas de garantie « ce binding ne mute pas » ; l'aliasing non contrôlé est le prix |

Axle a écrit « la signature, pas le binding, porte la permission » — c'est le
modèle Kotlin appliqué aux méthodes, mais avec un Rust-style E0004 sur les
champs : il a pris **la moitié de chaque modèle**, d'où l'incohérence.

#### Remédiation

Deux sorties cohérentes sont possibles ; la recommandée est la (B).

**Option A (Rust/Swift, un canal fort).** Un binding immuable interdit *toute*
écriture à travers lui, méthode `mut self` comprise. Coût : `var` obligatoire
pour le pattern Counter/Builder ; le tour devra réécrire ses exemples.

**Option B (recommandée, Kotlin corrigé par la frontière d'appel).**
Séparer les deux axes avec **deux mots** et déplacer la discipline là où elle
compte vraiment :

- `let x` / `var x` : l'axe **réassignation**. `var` = le binding peut être
  réassigné. C'est le *seul* sens de ces mots.
- `mut` ne veut plus dire qu'une chose, partout où il apparaît (paramètre,
  receiver) : « **le callee peut écrire à travers** ». Il ne signifie plus jamais
  « réassignable ».
- L'écriture à travers un binding (champ, index, méthode mutante) est permise
  quelle que soit la déclaration `let`/`var` — parce que pour un struct, écrire
  dans sa propre copie est sans danger, et pour une classe, l'objet est partagé
  de toute façon.
- **La discipline d'immuabilité migre vers la frontière d'appel** : le paramètre
  « borrowed » par défaut devient réellement enforce en lecture seule
  (généralisation de E0283, voir 3.4). À l'intérieur d'un frame, on est libre ;
  aux frontières, le contrat est vérifié. C'est exactement le compromis
  *interior freedom, boundary discipline* : plus souple que Rust, plus sûr que
  Kotlin, et ça colle à la mécanique d'escape analysis d'Axle (un param
  read-only est la preuve du non-escape qui permet la promotion stack/arena).

```axle
// Avant
let mut n : i32 = 0;      // mut = réassignation + champs
let b = new Box(1);
b.bump();                 // ✓ via signature
b.x = 99;                 // ✗ E0004

// Après
var n : i32 = 0;          // var = réassignable, un point c'est tout
let b = new Box(1);
b.bump();                 // ✓
b.x = 99;                 // ✓ — même objet, même permission que bump()
let p = Point { x: 1, y: 2 };
p.x = 5;                  // ✓ — écrit dans SA copie, sans danger
```

Détails à trancher avec l'option B :
- `let mut (a, b)` → `var (a, b)`.
- Les méthodes d'enum `mut self` (acceptées mais inutiles aujourd'hui, voir
  3.15) perdent leur `mut`.
- Un lint `W-unused-var` signale les `var` jamais réassignés (miroir du lint
  Rust `unused_mut`).

---

### 3.2 Le deux-points `:` — onze sens, dont une liste d'héritage non typée

#### Constat

Inventaire des sens de `:` dans le tour seul :

1. Ascription de type : `let x : i32 = v;`
2. Type de retour : `fn add(a : i32, b : i32) : i32`
3. Types de paramètres : `a : i32`
4. **Liste de supertypes** : `class Sprite : Node, Renderable, Serialisable { … }` — « the base class and any traits in one `:` list… it accepts at most one class (a second class is E0033). Every other entry is a trait ».
5. **Backing type + traits d'un enum** : `enum Level : i8, Area { … }` — la même liste contient cette fois un *type entier* puis des traits.
6. Bornes génériques : `<T : A + B>`
7. Super-trait : `trait Reader : Closeable`
8. Cible d'impl : `impl i32 : Doubler { … }`
9. Rung de visibilité : `pub(crate)`, `pub(derived)`
10. Labels de tuple : `(w: i32, h: i32)`
11. Arguments nommés d'annotation : `@vectorize(width: 4)`

Le problème n'est pas le nombre (C++ et Rust surchargent aussi), mais les sens 4
et 5 : **la liste après `:` n'est pas typée**. La même ponctuation, dans la même
position grammaticale (juste après le nom déclaré), accepte :

```axle
class Sprite : Node, Renderable, Serialisable { … }   // Node = base, le reste = traits
enum Level : i8, Area { … }                           // i8 = backing type, Area = trait
```

Le lecteur doit savoir *ce qu'est chaque nom* (classe ? trait ? type entier ?)
pour interpréter la liste, et l'ordre est porteur de sens : « Only the first
entry may be a base class » (E0033 si deuxième classe). Le tour doit dessiner
des diagrammes ASCII pour expliquer la règle :

```
class Sprite : Node, Renderable, Serialisable { … }
─────  ──────────────────────────
base   traits (any number)
class  (at most one)
```

#### Pourquoi ça pique

- **Charge cognitive invisible.** Une déclaration `class A : B, C` ne se lit pas
  sans connaître la nature de B et C. En grep, impossible de distinguer
  l'héritage d'un trait.
- **Le sens 5 est le pire.** `enum Level : i8, Area` place un *type de
  représentation* dans la liste des supertypes. Deux notions orthogonales
  (représentation mémoire vs contrat comportemental) dans une seule liste.
- **Le sens 8 double le sens 6** : `impl i32 : Doubler` réutilise la ponctuation
  des bornes génériques pour exprimer une relation d'implémentation.
- **Erreur de frappe silencieuse en sémantique.** Écrire `class A : Trait,
  Base` (traits avant base) est une erreur E0033 *à la deuxième classe* — le
  diagnostic est correct mais la cause est la syntaxe elle-même.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** (`class D : public B`, `:` aussi pour labels d'accès et initialiseurs) | Concis, historique | Le `:`-liste C++ a exactement le même défaut (ordre porteur de sens, `public/protected/private` à répéter) ; personne ne le cite comme exemple de lisibilité |
| **Rust** (`struct/enum`, `impl Trait for Type`, bornes `<T: B>`) | `:` = **un seul** sens langagier (ascription/borne) ; l'héritage n'existe pas, l'implémentation a sa propre syntaxe verbale `impl X for Y` | Pas d'héritage de classe du tout (ne répond pas au besoin OO d'Axle) |
| **Kotlin** (`class C : Base(), Trait`) | Même concision qu'Axle | **Le même défaut** : liste non typée, ordre porteur de sens ; Kotlin l'assume avec des parenthèses sur la base (`Base()`) — un bruit de plus |
| **Java** (`extends` / `implements`) | Deux mots, zéro ambiguïté, grep-able, la nature de chaque entrée est lisible | Verbeux |

C++ et Kotlin prouvent que le `:`-liste fonctionne mais reste un point de
frottement permanent ; Rust prouve qu'un mot dédié (`impl … for …`) rend la
relation lisible sans ambiguïté grammaticale.

#### Remédiation

Réserver `:` à **un seul sens** : « de type / borné par » (ascription, retour,
paramètres, bornes génériques, labels de tuple). Déplacer la relation de
supertype vers des mots :

```axle
// Avant
class Sprite : Node, Renderable, Serialisable { … }
trait Reader : Closeable { … }
enum Level : i8, Area { … }
impl i32 : Doubler { double => self * 2, … }

// Après
class Sprite extends Node implements Renderable, Serialisable { … }
trait Reader extends Closeable { … }
@repr(i8) enum Level implements Area { … }
impl Doubler for i32 { … }        // voir 3.3
```

- `extends` : exactement une entrée possible, la base — classes *et* traits
  (super-traits). L'impossibilité d'en avoir deux devient syntaxique, plus un
  E0033 à expliquer.
- `implements` : les traits, sans limite, sans ordre contraint.
- `@repr(i8)` pour le backing type d'enum : la représentation n'est pas un
  supertype, elle rejoint la famille d'annotations existante (`@derive`,
  `@link`, `@vectorize`, `@float`). Si l'équipe tient à la concision, garder
  `enum Level : i8` **uniquement** quand il n'y a pas de traits — mais
  l'annotation élimine le cas mixte qui force la règle « premier entry ≠ trait ».
- `<T : Marker>` reste tel quel : dans les crochets de generics, `:` a un sens
  unique et Rust l'a normalisé.

Coût : deux mots-clés de plus ; bénéfice : les déclarations deviennent
auto-descriptives et grep-ables, et E0033 disparaît.

---

### 3.3 `impl Type : Trait` dans le trait — un mécanisme à trois chemins et une table d'arms

#### Constat

Le design des traits d'Axle a **trois chemins** pour satisfaire une borne :

1. `class C : Trait` — clause nominale.
2. `impl Type : Trait { arm => body }` — un bloc écrit **à l'intérieur du corps
   du trait**, côté auteur du trait, qui équipe un primitif, une `string`, un
   struct ou un enum.
3. **Conformité structurelle** — « the class already has every method the trait
   declares, even without naming the trait. The compiler checks the signatures
   and accepts the match » (avec l'exception E0606 pour les défauts de trait).

Le bloc `impl` a sa propre micro-syntaxe, une table d'arms qui ressemble à un
`match` mais n'en est pas un :

```axle
trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
    impl i32 : Doubler {          // à l'intérieur du trait, trait répété
        double => self * 2,
        triple => self * 3,
    }
}
```

Et la mécanique de dispatch ajoute deux restrictions lourdes :

- Le **box path** : un type équipé par `impl` ne peut flotter dans un slot de
  trait que si sa copie ne possède rien — « take(s) with s : string is E0001,
  because a box holding a string would own a buffer that the box's copy does
  not release ». Une `string` pourtant *refcounted* ne peut pas entrer dans un
  slot de trait.
- « A class is **not** a target » (E0784), « a generic trait is refused for now »
  (E0780), deux impl pour un même couple (E0783).

S'y ajoutent des refus du polymorphisme qui rendent le modèle à trous ( traités
en 3.11) : champ typé par trait refusé (E0709), trait sans implémenteur refusé
comme type de slot (E0605).

#### Pourquoi ça pique

- **Le corps du trait devient un dépotoir.** Toutes les implémentations pour
  tous les primitifs vivent dans la déclaration du trait. Un trait de stdlib
  équippant 8 types numériques est illisible ; il faut le lire avec un
  ascenseur.
- **Micro-langage supplémentaire.** `double => self * 2` est un troisième usage
  de `=>` avec une sémantique différente (table statique, pas de pattern
  matching, pas de gardes). Chaque syntaxe supplémentaire est une page de doc.
- **Répétition du nom du trait** dans son propre corps (`impl i32 : Doubler`
  *dans* `trait Doubler`) — le tour l'assume (« the trait name is repeated on
  purpose »), mais c'est du bruit.
- **Trois chemins = zero predictabilité.** Pour savoir si `T : Marker` passe, il
  faut vérifier la clause, les impls du trait, *et* la conformité structurelle —
  avec une exception (E0606). C'est la pire propriété d'un système de types :
  devoir demander au compilateur au lieu de lire.
- **La conformité structurelle casse la sûreté du refactoring.** Ajouter une
  méthode à une classe peut la faire entrer *accidentellement* dans une borne
  (et donc changer le dispatch d'un générique monomorphisé) sans toucher à
  aucune déclaration.
- **L'asymétrie classes/primitifs.** Le chemin 2 est refusé pour les classes
  (E0784) — donc l'équipement rétroactif ne marche que pour les types sans
  clause possible ; c'est un patch pour un trou du design nominal, pas un
  mécanisme.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** (concepts + templates duck typing) | La conformité structurelle d'Axle est exactement le duck typing des concepts — zéro déclaration | Erreurs de compilation kilométriques, « concept satisfait par accident », messages illisibles ; c'est le reproche classique fait aux concepts |
| **Rust** (`impl Trait for Type` + coherence/orphan) | Un chemin, une syntaxe de méthodes normale, règle d'orphan qui rend les conflits impossibles, impls grep-ables au top level | L'orphan rule interdit `impl TraitÉtranger for TypeÉtranger` (contournement par newtype) ; les impls sont dispersés dans les fichiers |
| **Kotlin/Java** (interfaces nominale + extension functions) | Extension functions pour équiper les primitifs sans impl | Pas de dispatch statique générique équivalent |

Le chemin 2 d'Axle est en fait **un sous-ensemble de l'orphan rule de Rust** :
« le crate qui déclare le trait peut l'implémenter pour ses types étrangers ».
Axle a réinventé ce cas particulier, mais avec une syntaxe moins bonne et
placée au mauvais endroit.

#### Remédiation

1. **Sortir les impls du trait, au top level, syntaxe de méthodes normale :**

```axle
// Avant — dans le trait, table d'arms
trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
    impl i32 : Doubler {
        double => self * 2,
        triple => self * 3,
    }
}

// Après — au top level, méthodes normales
trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
}

impl Doubler for i32 {
    pub fn double(self) : i32 { return self * 2; }
    pub fn triple(self) : i32 { return self * 3; }
}
```

2. **Coherence rule à la Rust :** un `impl` n'est légal que si le trait *ou* le
   type est déclaré dans le crate courant. Le cas actuel « auteur du trait équipe
   un primitif » devient un cas particulier ; les utilisateurs gagnent la
   capacité d'implémenter leur trait sur les types de la stdlib.
3. **Supprimer la conformité structurelle** (chemin 3) : nominal uniquement.
   Une seule réponse possible à « est-ce que `T` satisfait `B` ? » — lire les
   déclarations. Pour le boilerplate, `@derive` et les blanket impls
   (`impl<T> Printable for Wrapper<T> when T : Printable`) couvrent le besoin.
4. **`dyn Trait` obligatoire pour tout slot de dispatch dynamique** (paramètre,
   champ, retour, variable). Aujourd'hui `r : Reader` et `r : dyn Reader` sont
   identiques (« dyn Trait is another spelling for a trait-typed receiver ») ;
   rendre le coût visible à chaque site répond directement à votre exigence de
   visibilité. Le bare `Reader` en slot devient une erreur avec fix automatique.
5. **Réparer le box path** : une box est un `Shared`-slot — donc toute valeur
   *refcountable* peut y entrer. La `string` est déjà refcounted : son box
   coûte un `inc`, zéro copie de buffer. Autoriser string et `Shared<T>` dans
   les slots de trait supprime l'E0001 le plus surprenant du langage.
6. **Lever E0709 et E0605** (voir 3.11) : un champ `dyn Trait` devient un slot
   boxé `Shared`, cohérent avec `dyn Trait[]` déjà supporté.

Ce changement supprime E0780, E0783, E0784, E0606, la moitié des lignes de la
table *Limits / Uncabled* de la page Generics, et le micro-langage `arm => body`.

---

### 3.4 Ownership et borrow — ce que le code ne montre pas

#### Constat

Le modèle mémoire d'Axle est volontairement invisible : pas de borrow checker,
pas de lifetime, 4 tiers inférés. C'est un choix défendable — mais il y a quatre
fuites de visibilité précises.

**Fuite 1 — le paramètre « borrowed » des classes n'est pas read-only.**
La doc est ambiguë, et l'ambiguïté est le symptôme :

> « The read-only contract of a plain parameter is enforced (E0283) for self
> and for a struct parameter, whose write would land in a private copy: declare
> it mut p to write the caller's value. **A class or an array parameter is an
> address and its writes reach the caller.** »

Donc : pour `self` et les structs, l'écriture à travers un paramètre nu est
refusée ; pour les classes et les tableaux, elle **atteint l'appelant** — et
rien n'indique si elle est légale ou pas. Une fonction `fn hit(e : Enemy) { e.hp
= e.hp - 1; }` mute-t-elle l'appelant ? Le contrat dit « read-only by
contract », l'implémentation laisse écrire. C'est le trou exact dans lequel
l'escape analysis peut prendre une mauvaise décision, et le lecteur ne voit
rien dans la signature.

**Fuite 2 — les moves de classes et d'enums sont silencieux.**
Pour les struct-with-refs, Axle impose un geste à la ligne d'appel
(excellent) :

> « A struct that holds an array, an object or a `Shared<T>` is never copied in
> silence. `let b = a;` on one does not compile (E0794)… `keep(copy a)` or
> `keep(own a)` »

Mais pour une classe, le move vers un paramètre `own`, un champ ou un payload
d'enum se fait **sans aucun geste** :

> « Storing an owned buffer into an object moves it. `h.w = mine` and
> `new Holder(mine)` give mine's buffer to the object, whose teardown frees it,
> so reading mine afterwards is a compile-time error (E0501) »

Le move est découvert *après coup*, par l'erreur E0501 à la ligne d'utilisation
suivante — pas à la ligne qui a fait le move. C'est exactement votre remarque :
« le borrow/ownership n'est peut-être pas toujours visible ».

**Fuite 3 — le tier d'allocation est invisible** (stack / arena / heap). Le
compilateur route un même `new T(...)` vers trois régions différentes avec des
coûts et des moments de libération différents (« the tier of an object is not
written in the source »). Seul recours aujourd'hui : `--emit=hir`.

**Fuite 4 — `Shared<T>` est profondément mutable et sans version read-only.**
`cache.hits = 1` à travers le handle, `record(mut self)` appelable à travers le
handle, et deux tâches qui écrivent le même champ sont une course que « the
compiler detects neither ». Il n'existe pas de `Shared` en lecture seule (ni
l'équivalent de `Arc<const T>` C++, ni la distinction `&Arc<T>` / `Arc<T>` de
Rust).

#### Pourquoi ça pique

- Un modèle d'ownership *inféré* ne tient que si le compilateur fait respecter
  le contrat par défaut. La fuite 1 casse ce contrat : le « read-only » du
  paramètre nu est une convention, pas une contrainte.
- Les moves invisibles transforment E0501/E0506/E0513 en erreurs de *second*
  rang : le développeur découvre le modèle par les diagnostics, pas par le
  code.
- L'invisibilité des tiers est un gain d'ergonomie (zéro annotation) mais un
  coût de débogage perf : quand l'arène retient la mémoire d'un objet avec
  destructeur jusqu'à la fin de la fonction (« the rewind happens when the
  function returns, not when your last use of the object is »), rien dans le
  source ne l'explique.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | `const T&` est un contrat *enforce* ; les moves sont explicites (`std::move`) et visibles dans le code | Le move C++ laisse la source dans un état indéterminé ; rien de compilé ne l'empêche d'être relue |
| **Rust** | Les moves sont *silencieux aussi* (`f(a)` consomme `a`) — mais le borrow checker refuse toute réutilisation, donc l'invisibilité ne coûte rien à la sûreté ; `&T` est enforce en lecture seule | Le checker impose son prix en friction et en lifetimes |
| **Axle visé** | Pas de checker, gestes seulement là où le sens est ambigu | Le contrat par défaut doit alors être *enforce*, et les erreurs doivent pointer la ligne qui *déclenche* |

La leçon des deux benchmarks : l'invisibilité est acceptable si (a) le défaut
est enforce, et (b) l'outil montre la décision. Rust tient (b) avec ses
diagnostics de move ; Axle a les codes mais pas l'outillage de flow.

#### Remédiation

1. **Fermer la fuite 1 (priorité haute) :** généraliser E0283 — tout paramètre
   nu (classe, tableau, trait) est enforce en lecture seule : écriture de champ,
   d'élément, appel de méthode `mut self` à travers lui = erreur, fix = `mut p`.
   La signature redevient un contrat réel, et la preuve de non-escape
   redevient fondée.
2. **Fuite 2 — garder les moves silencieux, rendre le *diagnostic* immédiat :**
   l'alternative syntaxique (exiger `move x`/`copy x` pour toute classe passée à
   un `own` param) alourdit chaque call site pour une information que Rust
   lui-même ne montre pas dans la syntaxe. À la place :
   - le diagnostic E0501 pointe les **deux** lignes (celle du move et celle de
     l'usage), comme Rust E0382 ;
   - `axle build --emit=ownership` (ou une vue IDE) annote chaque ligne de
     transfert et le tier de chaque allocation — même mécanisme que
     `--emit=hir` déjà documenté ;
   - un lint optionnel `strict-ownership` (activable par fichier via
     `axle.toml`) exige le geste explicite à chaque transfert depuis un binding
     nommé — pour les codebases qui veulent la visibilité totale.
3. **Fuite 3 —** garder les tiers inférés, mais publier `--emit=ownership` (ci-
   dessus) et documenter dans les messages des codes E05xx *quel tier* est
   concerné.
4. **Fuite 4 —** introduire la lecture seule dans le handle :
   `Shared<readonly Cache>` (construit par `share readonly x` ou par upcast
   automatique depuis `Shared<Cache>`) : champs et méthodes `mut self`
   interdits à travers lui. C'est le `Arc<const T>` de C++ à coût zéro, et ça
   donne le vocabulaire pour documenter les invariants en concurrence.
5. **Uniformiser le verbe de copie.** Aujourd'hui : `copy` pour les structs,
   `[...xs]` pour les tableaux, `clone()` pour les classes, ref-bump implicite
   pour `Shared`, `share x` pour promouvoir. Proposer `copy x` comme geste
   universel (struct→deep copy, classe→`clone()`, tableau→duplication,
   `Shared`→ref-bump, `string`→ref-bump) et déprécier `[...xs]` comme sucre
   conservé. Un seul mot à apprendre, un protocole de copie à déclarer par type.

---

### 3.5 Erreurs : un bon modèle `(R ! E)` trahi par trois conventions de la stdlib

#### Constat

Le modèle est solide : l'ensemble d'erreurs vit dans le type de retour
(`fn divide(a : i32, b : i32) : i32 ! ArithmeticException`), checked *sans
exception* (pas de famille unchecked), trois façons de décharger
(handle inline `expr catch e { … }`, propagation silencieuse, `try/catch`),
`finally`, `try (r : T = init)` pour les ressources, `defer` en filet.

Mais la page du tour documente elle-même une asymétrie d'API dans les
collections :

| Opération | Hors bornes | Pourquoi (selon la doc) |
|---|---|---|
| `get(i)` — lecture | renvoie `null` (`T \| null`), à dérouler avec `??` | « The read has an obvious “no value” answer » |
| `set(i, v)` — écriture | renvoie `false` et n'écrit pas | « A boolean answer, not an exception » |
| `removeAt(i)` — suppression | **throw `IndexOutOfBoundsException` (checked)** | « There is no value to return, so it signals failure as an exception » |

Trois modes de signalement dans une même classe, pour des opérations de même
nature (accès indexé). Et le tour précise que l'oubli du catch est E0005 — donc
le coût du troisième mode est du boilerplate obligatoire partout :

```axle
try {
    xs.removeAt(5);
} catch e : IndexOutOfBoundsException {
    println("index out of range");
}
```

Autres frottements du modèle :
- `catch` a deux formes grammaticales (opérateur d'expression et clause de
  `try`) — acceptable mais à documenter côte à côte.
- Le handler inline doit « end on a value statement of the guarded type » —
  une règle fine qui mérite un sucre.
- `!` en position de type entre en collision visuelle avec trois autres sens de
  `!` : négation logique (`!ok`), `!=`, `!is`. Quatre sens, désambiguïsés par le
  contexte grammatical.
- Le `throw` sans `new` (`throw NotFound(path)`) est une exception à la règle
  générale de construction.

#### Pourquoi ça pique

- L'asymétrie `get`/`set`/`removeAt` force le lecteur à connaître *chaque* API
  pour savoir comment traiter l'échec. C'est exactement la charge que le modèle
  `(R ! E)` était censé supprimer.
- Les exceptions checked pour des violations d'index (un bug de programmeur, pas
  un état prévisible) remplissent le code de `try/catch` qui ne rattrape rien —
  l'anti-pattern Java que le modèle prétendait corriger.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | Exceptions non-checked : zéro boilerplate ; `at()` throw, `[]` UB — le choix du mode est à l'appelant | Rien n'est visible dans les signatures ; le modèle qu'Axle corrige |
| **Rust** | Un seul mode : `Option`/`Result` + `?` ; `get(i) -> Option<&T>`, `remove(i) -> Option<T>` ; pas d'exception du tout | Le `Result` est verbeux pour l'I/O riche en erreurs ; `?` compense |
| **Axle visé** | `(R ! E)` garde la visibilité sans la plomberie `Result` | La stdlib doit **unifier** le mode par genre d'opération |

#### Remédiation

1. **Une convention par genre** (appliquée à toute la stdlib) :
   - lecture/consultation → nullable : `get(i) : T | null`, `removeAt(i) : T | null` (renvoie la valeur enlevée ou `null`) ;
   - écriture booléenne → `bool` ;
   - **exceptions réservées aux échecs environnementaux** (I/O, parsing, réseau) et aux invariants internes — plus jamais à l'indexage.
   `removeAt` cesse de throw ; l'exemple du tour devient `let v = xs.removeAt(5) ?? return 1;` ou un test explicite.
2. **Alléger le catch** : autoriser `catch { … }` sans binding (le set d'erreurs
   est inféré de la clause), et `catch e { … }` sans type (idem). Garder
   `catch e : T` pour le filtrage.
3. **`rethrow` explicite** dans un handler (relancer `e` sans le retyper).
4. Garder `!` (le coût de migration d'un mot pour un autre est supérieur au
   gain), mais ajouter une règle de formatage officielle : espaces autour de
   `!` en position de type (`: i32 ! IOException`) pour le distinguer de la
   négation.
5. Documenter `throw T(...)` comme *l'unique* forme de construction en position
   throw, à côté de `new T(...)` — ou l'abandonner pour `throw new T(...)` si la
   régularité prime.

---

### 3.6 Égalité : `==` qui convertit, `===` qui traîne, agrégats sans égalité

#### Constat

Trois couches de règles :

1. `==` « converts operands (widening, nullable payloads) » — la comparaison
   convertit silencieusement (héritage du C/JS).
2. `===` « is equality with nothing converted: both sides must be the **same
   type** » (E0772 sinon) — un second opérateur existe parce que le premier est
   laxiste ; sur les strings il compare aussi le contenu, sur les objets
   l'adresse.
3. `==` est **refusé** sur tout agrégat : « A `struct`, a tuple, a fixed-size
   array, a SIMD vector, or a `T | null` over one of them cannot be compared
   with `==` » (E0761). Conséquence en cascade documentée : un struct de données
   simples ne peut même pas être stocké dans une `ArrayList` (« a collection
   compares its elements, and a struct has no equality »).

#### Pourquoi ça pique

- Deux opérateurs d'égalité, c'est la maladie JS ; Axle ajoute une couche C
  (conversion implicite) qui *crée* le besoin du second.
- L'E0761 sur les agrégats est le trou le plus profond du langage en pratique :
  `p == q` sur un `Point` struct est refusé, `ArrayList<Point>` est refusé, un
  `HashMap<Point, V>` est impensable — alors que le `@derive` d'Axle sait déjà
  générer `equals`… uniquement pour les classes.
- La règle « string compare par contenu sous `==` **et** sous `===` » rend le
  couple d'opérateurs incohérent avec lui-même (pourquoi deux opérateurs qui
  font la même chose sur les strings ?).

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | `==` résolu par surcharge ; conversion implicite possible (danger historique) | Pas de valeur par défaut pour les structs (avant C++20 `= default`) |
| **Rust** | Un seul `==` (`PartialEq`), **aucune** conversion implicite, `#[derive(PartialEq, Eq)]` partout — structs, enums, tuples, arrays inclus | Nécessite la notion de traits dérivables sur tout type (Axle l'a, mais restreinte aux classes) |
| **JS/TS** | `==` convertissant + `===` strict : le cauchemar que tout le monde cite | — |

Rust démontre qu'**un seul opérateur strict + dérivation universelle** couvre
tous les besoins ; le couple `==`/`===` d'Axle est un coût permanent sans
bénéfice dès lors que `==` cesse de convertir.

#### Remédiation

1. **Supprimer `===`** (et la page E0772 avec lui).
2. **Rendre `==` strict** : aucune conversion d'opérande (le régime
   signed/unsigned strict le fait déjà pour les entiers ; généraliser aux
   widening numériques et aux payloads nullables).
3. **Autoriser `@derive(Eq, Ord, Hashable)` sur `struct` et `enum`** (aujourd'hui
   E0012) et faire de `==` le sucre de `equals` quand il est dérivé. Les tuples
   et les `T[N]` de types `Eq` gagnent l'égalité structurelle gratuitement.
4. Les classes restent en égalité par identité par défaut (`@derive(Eq)` pour
   la valeur), et `equals()` reste appelable — la distinction identité/valeur
   devient une propriété du type, pas de l'opérateur.

```axle
// Avant
struct Point { x : i32; y : i32; }
// p == q  → E0761 ; pas de ArrayList<Point> ; pas de derive

// Après
@derive(Eq, Ord, Hashable) struct Point { x : i32; y : i32; }
if (p == q) { … }                       // structurel
let seen : HashSet<Point> = …;          // possible
// === supprimé ; == n'convertit plus rien
```

---

### 3.7 Itération : deux protocoles, quatre refus E0517, et une contradiction interne

#### Constat

- Deux protocoles d'itération coexistent : `Iterator<T>` (`hasNext`/`next`) et
  `Iterable<T>` (`nextSlot`/`elementAt`, « the form for elements that live in
  storage with holes »).
- Refus documentés : string non itérable (E0517 — « index over a range instead »),
  `T | null` non itérable, **une plage tenue dans une variable/champ/call non
  itérable** (« for … of over a range held in a variable, field or call | Refused
  (E0517) »), tuple-binding dans la tête de boucle refusé (E0754).
- Et une **contradiction interne** : la table des opérateurs affirme « Range |
  `0..n` `0..=n` | **First-class values** » tandis que la table Limits refuse
  d'itérer une plage qui n'est pas écrite littéralement dans la tête du `for`.
  Une valeur de première classe qui ne traverse pas une variable n'est pas de
  première classe.
- Un itérateur typé par trait n'est pas itérable : « A trait-typed value
  (`it : Iterator<i32>`) is not iterable by `for … of`. Take the concrete
  class. » — ce qui interdit de retourner un itérateur polymorphe depuis une
  fonction.
- `HashMap` n'itère que sur ses clés ; pas d'itération paires `(K, V)`.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** (`begin()/end()`) | Un protocole unique, arbitrary iterator types | Le protocole est bas niveau (pas de sûreté), mais *un* |
| **Rust** (`Iterator::next() -> Option<Item>`) | **Un protocole** ; la fin est `None` — un seul `fn next` remplace `hasNext`+`next` ; `for` accepte tout `IntoIterator`, y compris les ranges, les `&str` (chars), les itérateurs boxed (`Box<dyn Iterator>`) | — |
| **Axle** | Le dual protocole répond à un vrai cas (slots creux) mais au prix de deux contrats à implémenter | Chaque refus E0517 est un mur dans le flux normal du code |

Le `next() -> Option` de Rust résout *en même temps* le dual-protocole (fin =
`null`) et le problème des slots creux (`nextSlot` n'est qu'une optimisation
interne, pas un contrat de surface).

#### Remédiation

1. **Un protocole unique** : `trait Iterator<T> { fn next(self) : T | null; }`.
   La fin = `null` ; `hasNext` disparaît ; `Iterable`/`nextSlot` redevient un
   détail d'implémentation de la stdlib, pas un second contrat public.
2. **String itérable** : `for (c of s)` rend un `char` (UTF-32). L'indexation
   reste disponible ; l'E0517 sur les strings disparaît.
3. **Plages réellement first-class** : `let r = 0..n; for (i of r)` autorisé.
4. **`dyn Iterator<T>` itérable** via le box path (cohérent avec 3.3.5) —
   retourner un itérateur polymorphe depuis une fonction redevient possible.
5. **Paires sur les maps** : `for ((k, v) of map)` — lève E0754 pour le cas
   légitime d'un itérateur de tuples.

---

### 3.8 `if` n'est pas une expression, et les blocs ne rendent rien

#### Constat

- « `cond ? a : b` … An expression; an `if` is a statement » et le tour
  l'assume : « an `if` is a statement, so there is no `let x = if …` form to
  reach for instead ».
- Les bras de `match` en position expression sont des expressions nues ; en
  position statement ils peuvent être des blocs `{ … }` mais « it does not
  *yield* a value the way a Rust block does ».
- Résultat : pour choisir une valeur, trois outils disjoint — ternaire (2
  branches), `match` (n branches), et aucune forme `if/else` expression.

#### Pourquoi ça pique

- Le ternaire est illisible dès la deuxième condition imbriquée ; le `match`
  devient obligatoire pour un simple `if/else` à valeur ; la cérémonie `match`
  avec `_` arm pour deux cas est du bruit.
- L'asymétrie `match`-bloc (valeur en expression, rien en statement) est une
  subtilité de plus à enseigner.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | Ternaire + statement `if` ; C++ n'a pas d'`if`-expression non plus (les tableaux d'init servent de contournement) | Personne ne cite C++ comme référence d'ergonomie ici |
| **Rust** | `if` est une expression, les blocs rendent leur dernière expression — le ternaire n'existe pas et personne ne le regrette | Les blocs-valeurs exigent la discipline « pas de `;` sur la dernière expression » (source classique d'erreurs de `;`) |
| **Kotlin/Swift/Scala** | `if` expression partout | — |

#### Remédiation

1. **`if` devient une expression** : `let level = if (lum > 0.5) 7 else 3;`.
2. **Les blocs en position expression rendent leur dernière expression**
   (sans `;`), ce qui unifie les bras de `match` : `x => { let t = f(x); t * 2 }`
   devient légal en expression.
3. **`?:` gardé en sucre** pendant la migration, retiré dans l'édition suivante
   (ou conservé — c'est le moindre des maux ; mais il ne doit plus être le seul
   choix pour deux branches).

---

### 3.9 Chaînes : deux syntaxes de littéral qui lexent vers le même token

#### Constat

> « A `string` literal has two interchangeable spellings — the classic
> double-quote and the TS-style backtick — that lex to the same token and both
> support `${…}` interpolation » — les backticks spannent en plus les newlines.

```axle
println("hi ${name}");
println(`hi ${name}`);     // identical; backticks also span newlines
```

#### Pourquoi ça pique

- Deux graphies pour un même sens = divergence involontaire de style entre
  fichiers, diff de review bruitées, règles de linter à écrire.
- Les backticks sont *presque* interchangeables — sauf le multiligne — donc la
  règle réelle est « deux sens pour deux graphies, mais l'un des sens est
  permis par les deux » : le pire des mondes.
- Confusion avec les template literals TS *et* avec un usage futur possible des
  backticks (raw strings à la Rust `r#"…"#` ou Go).

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | `"…"` et `R"(…)"` raw : deux sens distincts (échappé vs brut) | La graphie `R"(…)"` est moche mais univoque |
| **Rust** | `"…"` + interpolation via macros ; `r"…"` pour le brut | — |
| **TS/JS** | `'` `"` `` ` `` : trois graphies, deux sens — historique d'ES5, cité comme dette | — |

#### Remédiation

Une seule graphie ordinaire `"…"` avec `${…}`. Multiligne : `"""…"""` (Python/
Swift/Rust-2021) ou conserver les backticks **exclusivement** pour le multiligne
(rôle distinct, plus de synonymie). La première option est recommandée : un
seul token de plus, zéro synonyme.

---

### 3.10 Collections génériques × structs : le trou pratique le plus profond

#### Constat

> « A struct that holds an array, an object or a `Shared<T>` is refused as
> their element (E0604). A struct of plain data is refused too, for another
> reason: a collection compares its elements, and a struct has no equality
> (E0761). Use a plain array of the struct, or hold the data in a class and
> store `Shared<T>` handles. »

Bilan : `ArrayList<i32>` marche, `ArrayList<Point>` (struct de deux `i32`) est
**refusé** — alors que le même `Point` en tableau natif (`Point[]`) fonctionne.
S'y ajoute E0604 : un élément avec destructeur possédé est refusé dans les
collections (« Owned class element with a destructor in a stdlib collection…
Refused (E0604) | Use `Shared<T>` »).

#### Pourquoi ça pique

- Le cas d'usage n°1 d'une collection générique (empiler des petites valeurs
  typées) est interdit ; la réponse officielle est « un tableau natif ou
  `Shared<T>` » — c'est-à-dire perdre la taille dynamique ou payer le refcount.
- La cause racine n'est pas technique (la monomorphisation sait tout faire) mais
  l'absence d'égalité dérivable sur les structs — voir 3.6, même racine.
- E0604 est la conséquence directe de la règle « un own param exige un geste du
  caller pour les structs » : la collection ne sait pas quel geste écrire. La
  solution C++/Rust (collections qui déplacent) est disponible dès que les
  moves de struct sont traités *par la collection*, pas par le call site.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** (`std::vector<Point>`) | N'importe quel type copiable/movable ; la valeur par défaut partout | Pas de contrôles, copies profondes implicites |
| **Rust** (`Vec<Point>`, `HashMap<Point, V>`) | Tout type `T` ; `Eq`/`Hash` dérivés pour les clés ; moves explicites du point de vue du borrow checker | — |
| **Axle** | La contrainte E0604 protège contre une double-libération possible | Le prix est l'interdiction du cas le plus banal |

#### Remédiation

1. Étendre `@derive(Eq, Ord, Hashable)` aux structs/enums (déjà la remédiation
   de 3.6) → la contrainte d'égalité des collections tombe.
2. Définir le contrat d'élément de collection : l'élément doit être **copyable
   via le protocole de copie unifié** (3.4.5) ou **movable par la collection**
   (la collection prend l'élément avec le même droit qu'un `own` param —
   l'appelant écrit `list.add(move p)` *seulement* si `p` n'est pas copyable).
   `ArrayList<Point>` avec `Point` dérivé `Eq` : autorisé, zéro gesture.
   `ArrayList<Buf>` (struct avec array) : autorisé via `copy`/`move` explicites.
3. Les éléments avec destructeur possédé rentrent par le même mécanisme (la
   collection possède, son teardown libère) — E0604 tombe.

---

### 3.11 Polymorphisme à trous : `dyn Trait[]` ok, champ `dyn` refusé, primitif non-boxable pour une string

#### Constat

Quatre refus qui forment un damier incohérent :

| Capacité | État |
|---|---|
| Paramètre typé par trait (dispatch dynamique) | OK (boxed pour les value types) |
| `dyn Trait[]` — tableau hétérogène | OK |
| **Champ** typé par trait | Refusé E0709 — « Store the concrete class type in the field instead of the trait » |
| Slot de trait pour un **trait sans implémenteur** | Refusé E0605 |
| **String** dans un slot de trait | Refusé E0001 (box non release-safe) |
| Itérateur typé par trait via `for…of` | Refusé E0517 |

#### Pourquoi ça pique

- Un champ `r : Reader` est la brique de base de l'OO (injection, stratégie) ;
  son refus interdit le pattern le plus banal du monde, alors qu'un *tableau*
  du même type passe.
- E0605 rend illégale la déclaration d'une API devant exister avant ses
  implémenteurs (contrat d'abord, impls ensuite) — Java, C++ et Rust l'autorisent
  tous.
- La string non-boxable est particulièrement criante : elle est *déjà*
  refcounted ; son box est un `inc`.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | Pointeur/référence de base partout : champs, tableaux, avant tout impl (`virtual` ensuite) | Nécessite l'héritage ; pas de trait sur primitif |
| **Rust** | `Box<dyn Trait>` dans un champ, un param, un retour, avant tout impl ; `impl Trait for str`/`i32` libres | Fat pointers (coût mémoire) — Axle a choisi le tag-in-object, un choix légitime |
| **Axle** | Tag RTTI + box à la volée : le mécanisme existe déjà (paramètres et `dyn Trait[]` le prouvent) | Les refus E0709/E0605/E0001(string) sont des gardes conservatrices, pas des limites de mécanisme |

#### Remédiation

Le box devient `Shared`-slot (voir 3.3.5) : tout type refcountable ou movable
dans un `Shared` peut flotter dans un slot `dyn`. Alors :
- champ `dyn Trait` autorisé (stocké comme handle boxé) — E0709 tombe ;
- E0605 tombe (le slot n'exige plus d'implémenteur *déjà présent*, seulement
  au moment du box) ;
- string boxable par ref-bump — E0001(string) tombe ;
- `for (x of it)` accepte `dyn Iterator<T>` — le dernier E0517 tombe.

---

### 3.12 Lambdas : capture d'une `string` refusée, pas de `self`, pas d'async

#### Constat

> « A lambda that reads an enclosing binding captures it by value. The capture
> is restricted: a by-value scalar, or a `Shared<T>` handle. »

Table des refus : capturer « an owning / non-scalar value » (E0731), écrire une
capture (E0733), une closure capturante dans `spawn` ou vivant au-delà d'un
`await` (E0734), référencer `self` ou imbriquer une lambda capturante (E0700),
pas d'`async (params) => body` (parse error).

#### Pourquoi ça pique

- **Capturer une `string` est refusé** alors qu'elle est refcounted — son
  capture est un `inc`, exactement comme `Shared<T>` déjà autorisé. C'est le
  refus le plus contre-intuitif du langage : une closure `let greet = (x :
  i32) => "hello ${name} " + x` est illégale si `name` est une string locale.
- Pas de capture de `self` : les callbacks OO (listener, visitor) ne
  s'écrivent pas.
- Pas d'async lambda : cohérent avec « async doit être un fn », mais ça pousse
  à des fns nommées en cascade pour deux lignes.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | `[=]`, `[&]`, `[x = std::move(x)]` : tout est capturable, la gestion est manuelle | Dangling references par capture par référence — le bug C++ classique |
| **Rust** | Capture par mode d'usage (move/borrow automatique), `move` explicite, `Fn/FnMut/FnOnce` | Les annotations de trait de closure sont verbeuses dans les signatures |
| **Axle visé** | La restriction au copiable est une position *défendable* (zéro dangling possible) | Mais elle sous-inclut les types refcounted (string) que le modèle sait déjà gérer |

#### Remédiation

1. **Autoriser la capture de tout type à protocole de copie** (3.4.5) :
   scalaires, `string` (ref-bump), `Shared<T>` (ref-bump), enums simples,
   structs de données (`copy`). Les types ownership-only restent capturables
   via `move` explicite : `(x) => … move owner` (la closure devient propriétaire,
   un seul appel possible — l'équivalent `FnOnce`).
2. **Autoriser la capture de `self`** sous forme de `Shared<Self>` (ref-bump) —
   la classe doit être shareable, sinon erreur explicite.
3. Garder l'interdiction d'écrire les captures (copie par valeur, cohérent) et
   l'interdiction async-lambda (un `async fn` nommé suffit ; garder la règle).

---

### 3.13 Constructeurs : cérémonie à trois volets

#### Constat

- Mot-clé `constructor`, surcharge par arité/type avec refus d'ambiguïté
  (E0774), `super(...)` obligatoire en première instruction (E0777),
  champs-référence non assignés = E0740, initialisateurs de champs prépendés
  aux constructeurs.
- Un struct s'écrit en un littéral `Point { x, y }` ; une classe exige
  constructor + assignments + `self.x = x` répété.

#### Pourquoi ça pique

- Le boilerplate `constructor(x : i32, y : i32) { self.x = x; self.y = y; }`
  est la ligne la plus tapée du langage ; le tour l'affiche dans *chaque*
  exemple.
- Le trio E0774/E0777/E0740 est cohérent mais laisse le débutant face à trois
  erreurs d'assemblage avant son premier objet.

#### Benchmark C++/Rust

| | Pour | Contre |
|---|---|---|
| **C++** | Member init lists, constructeurs délégués, CTAD | Syntaxe lourde (`: x(x)`), pas de répétabilité |
| **Rust** | Pas de constructeur : convention `Point::new(x, y)` + struct update syntax `..base` | Boilerplate identique, déplacé dans une fonction |
| **Kotlin** | **Constructeur primaire dans l'en-tête** `class Point(val x: Int, val y: Int)` — zéro corps | — |
| **Swift** | `init` + memberwise initializer automatique | — |

Kotlin prouve qu'on peut garder un constructeur explicite *et* supprimer le
boilerplate d'assignation.

#### Remédiation

1. **Constructeur primaire dans l'en-tête**, champs déclarés dans les paramètres
   :

```axle
// Avant
class Point {
    x : i32;
    y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

// Après
class Point(pub x : i32, pub y : i32) { … }   // champs auto-déclarés, auto-assignés
```

2. `constructor` reste pour les secondaires et la logique complexe.
3. `super(...)` reste explicite quand la base en exige un (la règle est bonne) ;
   possibilité de l'omettre si la base n'a qu'un constructeur compatible.
4. E0740 reste (excellente règle non-null à la construction).

---

### 3.14 API et nommage : les petites fissures

| Fissure | Constat (doc) | Remède |
|---|---|---|
| Taille | `.length` *propriété* sur array/string ; `.size()` *méthode* sur collections ; `size()` défendu dans Conventions (« size() not len ») | Un seul nom : `.length` (propriété, O(1), partout) — array, string, ArrayList, HashSet, HashMap |
| Arrondis | `x.round() : i64`, `x.floorToInt()`, `x.ceilToInt()`, `x.truncToInt()` — deux familles de noms pour quatre frères | `.round() .floor() .ceil() .trunc()` — tous `: i64`, saturants |
| Conversions | `x.toString()` (méthode) vs `text::f64ToString(2.0)` (fonction libre) vs `idx.toString()` | `ToString` implémenté (via les impls de 3.3) sur tout primitif ; les `xToString` libres dépréciés |
| `math::` | Méthodes sur primitifs (`x.sqrt()`) + fonctions libres (`math::atan2`) — règle « two-line » assumée | Assumer la règle et la documenter dans l'IDE (hover) ; sinon tout en méthodes d'extension via impls |
| Collections | `get`→null, `set`→false, `removeAt`→throw | Voir 3.5 |
| `Iterable` vs `Iterator` | Deux protocoles | Voir 3.7 |
| `mut self` sur enum | Accepté mais « there is nothing to write through » — assigning self = E0001 | Retirer `mut self` des enums (erreur de parse avec fix) |
| `clone()` / `copy` | Classes : `clone()` ; structs : `copy` ; arrays : `[...xs]` | Protocole de copie unifié (3.4.5) |
| Mélange de conventions | `toString`/`equals`/`hashCode`/`compareTo` (Java), `is…` (Kotlin), `Serialisable` (anglais britannique) | Assumer un dictionnaire unique et le documenter dans Conventions ; garder les noms Java, qui ont un précédent massif |
| `void` | Statement-position only | Garder (rarement douloureux) |

---

### 3.15 Scories : tout le reste, avec remède

1. **Séparateurs de champs `;` *ou* `,`** — « Fields are separated by `;` (or
   `,`, which the parser also accepts) ». Accepter deux séparateurs est une
   dette de parseur, pas une tolérance : les exemples de la doc mélangent les
   deux (`pub owner : string,` dans une classe, `value : i32;` dans une autre).
   **Remède** : un seul — `;` (les champs sont des déclarations, comme `let` ;
   les variantes d'enum restent en `,`).
2. **Pas de `const` local** — « `const` … Not a local-binding keyword ». **Remède**
   : autoriser `const` dans tout scope (replié à la compilation comme les
   file-scope), usage : temporaires nommés de calculs de layout.
3. **Types imbriqués interdits** — « A nested class / struct / enum / trait / type
   … Refused (E0705) ». **Remède** : autoriser classes/structs/enums privés dans
   les corps de fonction et de classe (cas : nodes d'arbre locaux, state
   machines) ; garder l'interdiction des `use` en statement.
4. **Pas de `break`/`continue` labellisés** — « a break or continue applies to
   the innermost enclosing loop ». **Remède** : `break outer;` (C/Java/Rust) ;
   les boucles imbriquées sans label imposent des flags booléens.
5. **Or-patterns : interdiction totale de binder** — « `Some(x) | None` is
   rejected, because the `None` branch would leave `x` uninitialised ». **Remède**
   : autoriser quand *toutes* les branches bindent les mêmes noms/types (règle
   Rust) ; garder le refus pour les bindings hétérogènes.
6. **Gards non comptés dans l'exhaustivité** — standard et correct (Rust
   identique). Garder, mais l'erreur devrait suggérer l'arm irrefutable.
7. **Patterns de classe refusés sur les structs** (E0776 — « read its fields
   directly »). Acceptable (value semantics), mais le message devrait citer la
   forme littérale de comparaison ; à revoir si les structs gagnent l'égalité
   dérivée (3.6).
8. **Pas de patterns flottants** (« Float literal in pattern position | Not
   parsed »). Correct (comparaison flottante naïve est un piège), garder, mais
   offrir un pattern `approx(1.5, tol: 0.01)` dans la stdlib.
9. **Arguments nommés non réordonnables** — « `checker(cells: 1, size: 2)` is
   an error (E0745), not a reorder ». Le label vérifie mais ne réordonne pas :
   la moitié de l'utilité de la feature C#/Kotlin. **Remède** : autoriser le
   réordonnancement entre arguments *nommés* (les positionnels restent en tête).
10. **Ambiguïté struct-literal / bloc** — `if x { … }` vs `if (P { a: 1 }.ok)`
    : la doc décrit la résolution contextuelle (« A `{` opens a block only at
    the head of a construct… »). Fragile. **Remède** : exiger des parenthèses
    quand un littéral de struct ouvre un `if` (`if (p.ok) { … }` reste simple) —
    garder la règle actuelle mais l'écrire dans le style guide, pas seulement
    dans le tour.
11. **Entiers wrap-on-overflow** — « signed integers (wrap on overflow) », alors
    que la division par zéro *aborts* et que les `const` overflow sont des
    erreurs de compilation. Incohérence de philosophie : une opération
    arithmétique fausse passe en silence, un index nul termine le processus.
    **Remède** : checks d'overflow en build debug (parité Rust), wrap en
    release, `checked.add()`/`saturating.add()` dans la stdlib — et le tableau
    des opérations devient cohérent.
12. **`mut` struct param non première classe** — « A function with a `mut`
    struct parameter cannot be used as a function value (E0792) » ; ni
    constructor, async fn, extern "C", lambda, spawn target (E0793). La cause
    est l'ABI (« a call through a value passes every argument by value »).
    **Remède** : ABI unifié — un `mut p : Point` passe *toujours* par adresse
    (c'est un in-out) ; les E0792/E0793 disparaissent.
13. **`use std::a::b::name` sans glob ni ré-exports** — verbeux sur les gros
    modules. Garder (explicite), mais ajouter les ré-exports de module
    (`pub use …`) pour que les crates exposent des façades.
14. **Pas de commentaires de documentation** — la doc n'utilise que `//` ; pas
    de `///` ni de blocs `/* */` documentés nulle part. **Remède** : documenter
    (ou ajouter) `///` + `/* */`, et un `axle doc`.
15. **`!` quatre sens** (`!x`, `!=`, `!is`, set d'erreurs) — contexte
    grammatical suffit, mais le style guide doit imposer les espaces en
    position de type.
16. **`pub(derived)`** — rung nommé par un *ensemble de types* dans un ladder
    de *lieux*. Nom clair, mais le tour doit l'expliquer deux fois. Garder tel
    quel (P3) ou renommer `pub(sub)`.
17. **`@derive` refusé sur générique** — « Write the members by hand ». Avec
    l'édition monomorphisée, le derive pourrait s'appliquer à l'instantiation ;
    P2, pas bloquant.
18. **`>>>=` et la famille compound poussée à l'extrême** — la famille est
    complète (chaque binaire a sa forme `op=`) mais `>>>=` est illisible ; P3 :
    l'interdire avec un hint (Rust l'a fait pour le même motif).

---

## 4. La syntaxe cible — « Axle épuré »

Les remédiations ci-dessus s'assemblent en **quatorze décisions** (D1–D14).
Chacune est référencée à l'anomalie qu'elle ferme.

### 4.1 Les décisions

| # | Décision | Ferme | Résumé |
|---|----------|-------|--------|
| **D1** | `let` / `var` pour les bindings ; `let mut` supprimé | 3.1 | `var` = réassignable, un point c'est tout. La mutabilité traversante n'est plus une affaire de binding |
| **D2** | `mut` ne veut dire qu'une chose : « le callee écrit à travers » | 3.1 | Un seul sens en paramètre et en receiver ; ABI unifié (in-out toujours par adresse) → E0792/E0793 supprimés |
| **D3** | `extends` / `implements` à la place du `:`-liste ; `@repr(i8)` pour le backing type d'enum | 3.2 | `:` réduit à « de type / borné par » (ascription, bornes génériques, labels) |
| **D4** | `impl Trait for Type { méthodes }` au top level ; orphan rule ; conformité structurelle supprimée ; `dyn` obligatoire en slot de dispatch | 3.3 | Une syntaxe, un chemin nominal, le coût du dispatch visible |
| **D5** | Box path = Shared-slot : string, `Shared<T>` et movable boxables ; champs `dyn Trait` autorisés | 3.3, 3.11 | E0709, E0605, E0001(string) supprimés ; le polymorphisme n'a plus de trous |
| **D6** | Paramètre nu = read-only *enforce* partout (généralisation E0283) ; `Shared<readonly T>` pour le handle lecture seule | 3.4 | Le contrat par défaut redevient réel ; la discipline vit aux frontières d'appel |
| **D7** | Constructeur primaire dans l'en-tête : `class Point(pub x : i32, pub y : i32)` | 3.13 | Zéro boilerplate d'assignation ; `constructor` reste pour les secondaires |
| **D8** | Un seul `==` strict, sans conversion ; `===` supprimé ; `@derive(Eq, Ord, Hashable)` étendu aux structs et enums | 3.6 | Égalité structurelle dérivable partout ; classes = identité par défaut |
| **D9** | Collections sur tout élément copiable/movable ; `ArrayList<Point>` légal | 3.10 | Fin de E0604/E0761 pour les cas légitimes |
| **D10** | Un protocole d'itération : `fn next(self) : T \| null` ; string, plages et `dyn Iterator` itérables ; paires `(k, v)` sur les maps | 3.7 | Les quatre E0517 tombent ; la contradiction « first-class range » disparaît |
| **D11** | `if` expression ; blocs qui rendent leur dernière expression ; `?:` sucre en voie d'extinction | 3.8 | `let level = if (lum > 0.5) 7 else 3;` |
| **D12** | Une seule graphie de littéral chaîne + `"""…"""` multiligne | 3.9 | Backticks supprimés |
| **D13** | Erreurs : convention par genre (`get`/`removeAt` → `T \| null`, `set` → `bool`, exceptions = I/O/parse) ; `catch` sans type ; `rethrow` | 3.5 | La stdlib cesse de mélanger trois modes |
| **D14** | Captures de lambda : tout type à protocole de copie (`string`, enums, structs dérivés) + `move` explicite ; capture de `self` via `Shared` | 3.12 | La closure banale compile enfin |

Scories P2 (3.15) : un séparateur de champs (`;`), `const` local, types
imbriqués, `break outer;`, or-patterns homogènes, arguments nommés
réordonnables entre eux, checked overflow en debug, `.length` unifié, famille
d'arrondis `.round/.floor/.ceil/.trunc`, `ToString` sur les primitifs via les
impls.

### 4.2 La charte « un token, un sens »

État actuel → cible :

| Token | Sens actuels | Sens cibles |
|-------|--------------|-------------|
| `:` | 11 (ascription, retour, params, supertypes, backing type enum, bornes, super-trait, impl, visibilité, tuple labels, args d'annotation) | 3 (ascription incl. retour/params/labels, bornes génériques, args nommés) |
| `mut` | 2 canaux (binding vs traversant) × 3 positions | 1 (« écrit à travers », params/receiver) |
| `let` | 1 (+ variante `let mut`) | 1 (binding immuable), `var` (réassignable) |
| `own` | 3 positions cohérentes (expression, param, receiver) | inchangé — déjà bien |
| `=>` | 4 (match, match type, arms d'impl, lambda) | 2 (match, lambda) |
| `!` | 4 (`!x`, `!=`, `!is`, error set) | 4 inchangés + règle d'espacement en position de type |
| `==`/`===` | 2 opérateurs, `==` convertissant | 1 opérateur strict |
| `::` | 4 cohérents (statique, module, variante, associé) | inchangé |
| `.` | instance members | inchangé |
| `..` / `..=` | plage + spread struct | inchangé (parité Rust) |
| `@` | annotations | inchangé (+`@repr`) |
| littéraux string | 2 graphies synonymes | 1 graphie + `"""` |

### 4.3 Le programme d'exemple, avant / après

**Avant (tour, section Top-level declarations, transcrit) :**

```axle
use std::collections::ArrayList;

fn add(a : i32, b : i32) : i32 {
    return a + b;
}

class Counter {
    value : i32;
    constructor(initial : i32) {
        self.value = initial;
    }
    pub fn bump(self, delta : i32) : i32 {
        return self.value + delta;
    }
}

trait Greeter {
    fn greet(self, name : string) : string;
}

@derive(Eq, ToString)
class Point {
    x : i32;
    y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

enum Shape {
    Circle(i32),
    Rect(i32, i32),
    Empty,
}

trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
    impl i32 : Doubler {
        double => self * 2,
        triple => self * 3,
    }
}

class Sprite : Node, Renderable, Serialisable { … }

enum Level : i8, Area { … }
```

**Après (cible D1–D14) :**

```axle
use std::collections::ArrayList;

fn add(a : i32, b : i32) : i32 {
    return a + b;
}

class Counter(initial : i32) {            // D7 : primary constructor
    value : i32;
    fn bump(self, delta : i32) : i32 {    // D7 : plus de self.x = x à écrire
        return self.value + delta;
    }
}

trait Greeter {
    fn greet(self, name : string) : string;
}

@derive(Eq, ToString)
class Point(pub x : i32, pub y : i32) { … }   // D7 + D8

enum Shape {
    Circle(i32),
    Rect(i32, i32),
    Empty,
}

trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
}

impl Doubler for i32 {                     // D4 : top level, méthodes normales
    pub fn double(self) : i32 { return self * 2; }
    pub fn triple(self) : i32 { return self * 3; }
}

class Sprite extends Node implements Renderable, Serialisable { … }  // D3

@repr(i8) enum Level implements Area { … } // D3

// --- usage ---------------------------------------------------------------
let name = "Ada";                          // D1 : immuable
var count = 0;                             // D1 : réassignable
count += 1;

let greet = (x : i32) => "hi ${name} ${x}";   // D14 : string capturée

let s : Shape = Shape::Rect(4, 5);
let area = match s { Shape::Rect(w, h) => w * h, Shape::Empty => 0, _ => 0 };
let level = if (area > 10) 2 else 1;       // D11 : if-expression

let p1 = Point(1, 2);                      // D7 : plus de `new` obligatoire* (option)
let p2 = Point(1, 2);
if (p1 == p2) { … }                        // D8 : == structurel dérivé
let seen : HashSet<Point> = new HashSet<Point>();   // D9 : collections sur structs

fn total(bufs : ArrayList<Buf>) : i32 { … } // D9/D6 : contrat visible et enforce
```

\* Note : garder `new Point(1, 2)` reste possible ; la variante sans `new` est
optionnelle (Swift/Rust ne l'ont pas, Kotlin l'a) — à trancher selon le goût
de l'équipe, cela ne change rien au reste.

**Ownership, avant / après (inchangé là où c'est déjà bon) :**

```axle
struct Buf { pub data : i32[]; pub len : i32; }

fn keep(own b : Buf) : i32 { return b.len; }

let a = Buf { data: [1, 2, 3], len: 3 };
let k = keep(copy a);      // inchangé — les gestes struct sont déjà visibles
let last = keep(own a);    // inchangé

// Ce qui change :
fn hit(e : Enemy) { e.hp -= 1; }   // AVANT : écrit l'appelant en silence
                                   // APRÈS (D6) : refusé — écrire `mut e`
let s = share readonly Cache();    // D6 : handle lecture seule
```

**Itération, avant / après :**

```axle
// AVANT : for (i of 0..s.length)   (string non itérable, E0517)
//         let r = 0..n; for (i of r)   (refusé, E0517)
for (c of "axle") { … }            // D10 : char par char
let r = 0..n;
for (i of r) { … }                 // D10 : plages réellement first-class
for ((k, v) of map) { … }          // D10 : paires
```

**Erreurs, avant / après :**

```axle
// AVANT
try { xs.removeAt(5); } catch e : IndexOutOfBoundsException { println("boom"); }

// APRÈS (D13)
let v = xs.removeAt(5) ?? empty;   // null si absent — pas d'exception pour un index
```

---

## 5. Plan de migration

Le principe : **ajouter d'abord, retirer par édition**. Rust a démontré la
mécanique (éditions coexistantes, lint + codemod) ; C# l'a fait avec les
`LangVersion`. Aucune des remédiations ci-dessus n'exige un changement ABI,
sauf D2 (ABI in-out unifié), qui est local.

| Phase | Contenu | Compatibilité |
|-------|---------|---------------|
| **0 — Outillage** | Diagnostics de move bi-lignes (E0501 pointe le move *et* l'usage), `--emit=ownership`, docs `///` | Nul |
| **1 — Additifs** | `var` (alias exact de `let mut`), `extends`/`implements` acceptés en parallèle du `:`-liste, `impl Trait for Type` top-level, `if`-expression, `@derive` sur struct/enum, `"""`, `const` local, `break outer;`, or-patterns homogènes, string itérable, `Seq<T>` (`next()->T \| null`) en plus des deux protocoles, captures étendues, `Shared<readonly T>`, collections sur dérivables | Nulle (tout est additif) |
| **2 — Lints + codemod** | `axle fix` : `let mut`→`var`, `:`-liste→`extends/implements`, impl-in-trait→top-level, `===`→`==`, `[...xs]`→`copy xs`, `removeAt`-try→`??`. Lints `deprecated-syntax` activables par crate | Nulle |
| **3 — Édition suivante** | Retrait dans la nouvelle édition (`axle.toml` : `[language] edition = "next"`) : `let mut`, `===`, `:`-liste, impl-in-trait, `removeAt` throwing, conformité structurelle, backticks, `?:` | Breaking par choix d'édition, jamais en patch |
| **4 — Stdlib** | Convention erreurs par genre (D13), `.length` unifié, arrondis renommés, paires de map — versionnés avec la 0.24 | SemVer majeure |

Points de vigilance :
- D6 (E0283 généralisé) est le seul fix qui **casse du code existant correct
  en apparence** (les fonctions qui écrivaient à travers un paramètre classe
  sans `mut`). Le codemod propose `mut` automatiquement ; c'est voulu : ce
  code trichait avec le contrat documenté.
- D4 supprime la conformité structurelle : auditer les codebases avec
  `--emit=hir`/un lint « structural conformance detected » en phase 1 pour
  lister les sites qui en dépendent.
- D2 : le nouveau ABI in-out unifié doit être serialisé dans le mangling FFI
  (cf. la page *FFI dimensions* — ajouter un tag `inout`).

---

## 6. Priorisation

| Fix | Impact ergonomie | Effort compilateur | Risque compat | Priorité |
|-----|------------------|--------------------|---------------|----------|
| D1+D2 (`var`, `mut` un seul sens) | Très haut | Faible–moyen | Faible (phase 1 alias) | **P0** |
| D3 (`extends`/`implements`, `@repr`) | Très haut | Faible | Faible | **P0** |
| D4 (`impl Trait for Type`, orphan, dyn obligatoire) | Très haut | Moyen | Moyen | **P0** |
| D8 (`==` strict, `===` supprimé, derive struct/enum) | Très haut | Moyen | Moyen | **P0** |
| D6 (E0283 généralisé, `Shared<readonly T>`) | Haut | Moyen | Moyen (code qui trichait) | **P0** |
| D5 (box path, champs `dyn`, E0605) | Haut | Moyen | Nul | **P1** |
| D9 (collections × structs) | Très haut | Moyen | Nul | **P1** |
| D10 (itération unique + string/plages/dyn) | Haut | Moyen | Moyen | **P1** |
| D13 (convention erreurs stdlib) | Haut | Faible (API) | Moyen (SemVer) | **P1** |
| D11 (if-expression, blocs-valeurs) | Moyen | Faible | Nul | **P1** |
| D12 (chaînes) | Moyen | Faible | Nul | **P1** |
| D14 (captures lambda) | Moyen | Faible | Nul | **P1** |
| D7 (primary constructor) | Haut | Faible | Nul | **P1** |
| Scories 3.15 (const local, break label, `;` unique, overflow debug, `.length`, arrondis…) | Moyen | Faible | Faible | **P2** |

Si une seule chose devait être faite avant tout : **D6**. Fermer le trou du
paramètre classe read-only est le prérequis de confiance pour tout le reste du
modèle d'ownership inféré — sans contrat enforce par défaut, l'invisibilité
n'est plus un confort, c'est une dette.

---

## Annexe A — Inventaire des surcharges relevées

| Token | Occurrences relevées dans la doc (v0.23) |
|-------|------------------------------------------|
| `:` | ascription (`let x : T`), retour, paramètres, supertypes de classe (base+traits), backing type + traits d'enum, bornes génériques `<T : B>`, super-trait, cible d'impl, rungs `pub(...)`, labels de tuple `(w: i32)`, args nommés d'annotation |
| `=>` | arms de `match`, arms de `match type`, arms de table `impl`, lambda |
| `!` | négation, `!=`, `!is`, séparateur d'error set |
| `=` | assignation, discriminant d'enum (`Red = 5`), défaut de champ (`= 0.5`), initialisateur de const |
| `..` | plage exclusive, spread de struct (`..dull`), spread de tableau (`[...xs]`) |
| `*` | multiplication, déréférencement (`*x = …` dans E0004) |
| `@` | `@derive`, `@link`, `@vectorize`, `@unroll`, `@float`, `@target` |
| verbes préfixes | `copy`, `own`, `share`, `unshare`, `downgrade`, `upgrade`, `drop` — 7 mots-mouvements (cohérents entre eux, mais à documenter ensemble) |

## Annexe B — Diagnostics touchés par les remédiations

| Code | Relevé dans la doc | Fix qui le supprime ou le transforme |
|------|--------------------|--------------------------------------|
| E0004 | écriture à travers binding immuable | D1 (requalifié : deviendra lint/hint sous `var`) |
| E0027 | `.` sur membre statique | conservé |
| E0033 | deuxième classe dans la liste `:` | D3 (devient impossible syntaxiquement) |
| E0283 | lecture seule enforce (self, struct) | D6 (généralisé aux classes/tableaux) |
| E0501/E0506/E0513 | use-after-move/drop, borrow qui fuit | phase 0 (diagnostics bi-lignes + `--emit=ownership`) |
| E0517 | non itérable (string, plage en variable, `T \| null`, dyn itérateur) | D10 |
| E0601 | borne non satisfaite | conservé |
| E0604/E0761 | élément de collection refusé | D8 + D9 |
| E0605 | trait sans implémenteur en slot | D5 |
| E0606 | conformité structurelle + défaut | D4 (conformité supprimée) |
| E0700/E0701 | lambda `self` / bloc async | D14 / conservé (pas d'async bloc, assumé) |
| E0719 | mauvais verbe de consommation (`join`/`await`) | conservé |
| E0720 | initialisateur non constant | conservé |
| E0740 | champ-référence non assigné | conservé (bonne règle) |
| E0745 | label non réordonnant | 3.15.9 (réordonnancement entre nommés) |
| E0761 | `==` sur agrégat | D8 |
| E0772 | `===` type mismatch | D8 (opérateur supprimé) |
| E0774 | ambiguïté de constructeurs | conservé |
| E0776 | pattern de classe sur struct | 3.15.7 |
| E0780/E0783/E0784 | refus du mécanisme impl-in-trait | D4 (mécanisme remplacé) |
| E0792/E0793 | `mut` struct param non première classe | D2 (ABI unifié) |
| E0794/E0795/E0796 | gestes struct `copy`/`own` | conservés (bon design) + `copy` généralisé (3.4.5) |

## Limites de cette revue

- La revue est fondée exclusivement sur la documentation publique v0.23.0
  (pages listées en 1.1) ; aucun programme n'a été compilé. Un comportement
  d'implémentation peut différer d'une formulation de doc — les citations sont
  néanmoins exactes et localisables.
- Les pages non couvertes ici (SIMD, optimisations, FFI détaillé, internals,
  référence stdlib complète) touchent peu la *syntaxe de surface* ; leurs
  annotations (`@vectorize`, `@link`) sont intégrées aux annexes.
- Les propositions D1–D14 sont une cible cohérente, pas un monolithique : chaque
  décision peut être adoptée isolément, dans l'ordre de la table de
  priorisation.
