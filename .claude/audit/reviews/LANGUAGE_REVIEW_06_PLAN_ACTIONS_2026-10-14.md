# 06 — Plan d'actions

Trois vagues, séparées par ce qu'elles coûtent **et** par ce qu'elles
engagent. La règle de tri : la vague A ne touche **aucune** sémantique, la
vague B change ce que le compilateur accepte, la vague C change ce que le
langage **est** et se tranche avant d'être codée.

Chaque action porte son critère de réussite, parce qu'une revue qui ne dit pas
comment vérifier ne dit rien.

*Les correctifs de surface livrés depuis la rédaction (constructeur dérivé sans
`super(…)` → E0777 ; méthode de `struct` résolue sur tout le corps ;
`println(struct)` / motif de `struct` → E0775/E0776 ; `println(bool)` ;
élargissement du *receiver gate* ; retrait du `?` postfixe) ne figurent plus
ici.*

---

## Vague A — correctifs, sans chantier

Ce qui peut être fait sans toucher à un pass, et qui rapporte dès la première
relecture d'un nouveau venu.

### A1. Les corrections documentaires encore ouvertes

Aucune ne touche au compilateur. Détail et lignes dans
[`05-incoherences-doc-code.md`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md).

| | Fichier:ligne | Correction |
|---|---|---|
| 1 | `docs/src/errors/error-handling.md:21` | retirer la ligne `expr?` de la table (`?` postfixe refusé) |
| 2 | `.claude/docs/stdlib/collections.md` (Reserved traits) | « non vérifié pour un trait générique » |
| 3 | `docs/src/language/conventions.md` | `let mut b` sur l'exemple d'`input.read()` |
| 4 | `tests/programs/smalt/{LIMITATIONS,README}.md` | `@derive`, `Task<T>`/`.join()`, `let mut`, version |

**Coût :** une heure au total.

### A2. `const X : u32 = 7;` au niveau fichier

**Fichier :** `global_const_eval.rs` — `eval_int_literal` n'a de bras que pour
`I8`/`I16`/`I32`/`I64`, et `ty_name` ne nomme aucun non-signé (d'où le message
faux : *« declared 'value' but its initializer is 'integer' »*).

**Garde :** un `compile_pass` qui déclare au niveau fichier les quatre largeurs
non-signées à leurs bornes, et un `compile_fail` pour `const X : u8 = 256;` —
c'est exactement la garde que le ledger [`§20`] demande déjà.

**Coût :** deux bras dans un `match`, deux samples.

### A3. Un `assert` runtime + une primitive d'abandon hors de `ffi/`

`std::ffi::runtime::panicMsg` est un `extern "C" fn` brut, et c'est le **seul**
moyen d'abandonner dur. Proposition : `std::sys::panic(msg)` (ou `fail`), et un
`assert(cond, msg)` par-dessus. Profiter du passage pour renommer
`std::core::checks` (`requireTrue`, `checkState`, `fail`, …) en quelque chose qui
dise *quand* l'appeler, et faire de `requireTrue` la primitive que les sept
autres spécialisent.

*(Note : pas de `static_assert` non plus — [`§73`] — alors que `sizeof`/`offsetof`
sont déjà des nœuds AST et qu'`int_eval` évalue déjà des entiers. Même passage,
autre moitié.)*

### A4. Rendre `of` / `malloc` / `free` contextuels

Voir [`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md) entrée 5. Un mot réservé seulement dans
son contexte (matcher de `for`, builtin) ne devrait pas être un mot réservé
partout.

### A5. Un garde qui compile les blocs de doc

`tour.md` promet « the self-contained ones (those with a `fn main`) compile
as-is ». Rien ne le vérifie. Une passe qui extrait les blocs `axle` contenant
`fn main` et les compile est le pendant, sur le contenu, de ce que
`axle_doccheck` fait déjà sur les liens.

**Coût :** un chantier de tooling.

---

## Vague B — les leviers de confort

Ce qui change ce que le compilateur accepte. Ordonné par gain décroissant.

### B1. Itération — `Iterator<T>` implémentable, puis `for` par-dessus

**C'est le chantier n°1 de la revue**, et il est déjà entièrement spécifié
([`§116`]) : il manque un **porteur d'arguments de type sur l'arête classe→trait**
(ou sur `HirTypeDef::Trait`), substitué à la conformance **et** au site de
désucrage, plus au moins un implémenteur concret.

**Désucrage cible** (la forme que le ledger donne) :
`for (x of it)` → `while (it.hasNext()) { let x = it.next(); … }`, en réévaluant
la garde à chaque tour.

**Critère de réussite :** `for (v of arrayList)` compile, `for (c of string)`
compile, et un `Iterator<T>` écrit par un **utilisateur** compile — c'est le
point que l'entrée du ledger souligne (il ne suffit pas que `ArrayList` soit
itérable ; le trait doit être implémentable depuis dehors).

**Ce qui en dépend, et qu'il faut toucher en même temps :**

- `ArrayList` / `HashMap` / `HashSet` deviennent des implémenteurs (donc les
  cinq traits réservés cessent d'être décoratifs).
- Les boucles indexées de smalt deviennent des `for … of`, et le
  `xs.get(i) ?? 0` disparaît — donc la taxe la plus visible du langage tombe.
- Les files d'événements deviennent un `for (e of events)`.

**Coût :** le plus gros de la liste. **Valeur :** le plus haut de la liste.

### B2. Constante associée à un type — `i32::MIN`

**Pourquoi :** c'est la cause racine de tout un vocabulaire laid. Le stdlib
l'écrit lui-même : *« Axle has **no type-associated constant**. A type's bounds
therefore cannot be written where they belong (`i32::MIN`), and they are not a
value's method either. »* D'où `math::i32Min()`, `math::f64PositiveInfinity()`,
`math::f64NotANumber()`, et l'absence totale de bornes pour `u32`/`u64`.

`::` sait **déjà** atteindre un membre statique (`Color::Red`,
`Account::MAX_OVERDRAFT`, `Async::sleep`). Il ne manque que la résolution d'un
nom sur un **type** primitif.

**Ce que ça débloque :** `i32::MIN`, `u32::MAX`, `f64::NAN`, `f64::INFINITY`,
`char::MAX` — et la disparition d'une dizaine de fonctions libres du stdlib.

### B3. Bloc porteur de valeur → `if`-expression et `unsafe`-expression

**Bloqueur** ([`§71`]) : le *tail-store* transfère la propriété, et
`drop_insertion` n'a pas la forme. Le ledger note que le périmètre se décide
d'un bloc : `unsafe` seul laisse une asymétrie de grammaire à expliquer pour
toujours ; `if` + `match` + `unsafe` ensemble est cohérent.

**Recommandation :** prendre les trois ensemble. C'est le geste que tout
développeur TS/Kotlin/Rust écrit sans y penser.

### B4. Fermer la détection d'ambiguïté, **puis** ouvrir la surcharge

**Bloqueur** : [`§5.12`] — la résolution de surcharge ne détecte aucune
ambiguïté. Tant que c'est vrai, livrer la surcharge d'opérateurs ([`§77`]) rend
des appels **silencieusement mal résolus**, ce qui est pire que l'absence.

**Ordre imposé :** `§5.12` d'abord, surcharge d'opérateurs ensuite, par trait ou
par membre `operator`. *(La surcharge de constructeur est déjà livrée et n'est
plus à faire.)*

### B5. Motifs de tuple

**Bloqueur** ([`§112`]) : la règle de couverture d'un produit à labels, qui n'est
pas locale. À faire **avec** un `match` sur tuple qui reste exhaustif — poser le
motif sans la règle donnerait un `match` d'apparence exhaustive qui retombe sur
`axle_panic_msg`.

**Le motif de flottant est un sujet séparé** : le bloqueur est une *décision*
(quel `==` pour `-0.0` et `NaN`), et le stdlib tranche déjà de deux façons
incompatibles. À trancher, pas à coder. En attendant, **corriger le message**
(`NON_LITERAL_EXPR` nomme la mauvaise cause).

### B6. Labels de boucle

**Le meilleur rapport coût/gain de la vague B**, tant le chantier est petit : un
champ dans `StatementKind::Break` / `Continue`, un dans le HIR, un label LLVM par
boucle étiquetée. Vérifié : rien de tout ça n'existe
(`crates/0-base/axle_ast/src/statement.rs`).

### B7. `std::text` : sortir ce qui n'est pas du texte

`csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`,
`checksum` sous un module qui veut dire « chaîne de caractères ». Le README du
stdlib dit lui-même que **le mangling est clé sur le *stem*, pas sur le groupe**
— donc déplacer un module entre groupes ne casse **aucun symbole** et peut se
faire par petits morceaux, sans rupture.

### B8. `dyn Trait` : finir ou retirer

Aujourd'hui c'est un marqueur de clarté au-dessus du même dispatch RTTI. Un mot
qui laisse croire à une distinction et n'en produit aucune coûte plus cher que
son absence. Soit on livre le fat pointer (chantier identifié), soit on le retire
du tour utilisateur et du concept-index.

### B9. Les propositions de la seconde revue, à prendre en bloc

Sept items d'ergonomie relevés par la revue croisée
([`07`](LANGUAGE_REVIEW_07_LECTURE_CROISEE_2026-10-14.md)),
presque tous « gratuits » par rapport à leur effet :

| # | Proposition | Effet |
|---|---|---|
| 1 | **Membre implicite** `.Variant` quand le type attendu est connu (`match e.kind { .Quit => … }`) | retire le bruit `Enum::` de tout un fichier |
| 2 | `fn main() ! E` (affiche l'erreur, sort avec 1) | supprime le wrapper `try { return run(); } catch …` répété dans chaque exemple |
| 3 | **Inférence depuis la cible** : `let l : ArrayList<i32> = new ArrayList();` | c'est la ligne la plus répétée de la doc |
| 4 | **Littéraux de collection** : `[a, b, c]` → `ArrayList<T>` / `HashMap<K,V>` | le motif `new` + trois `add` disparaît |
| 5 | **Paramètres par défaut** (`fn f(x : i32, scale : f64 = 1.0)`) | supprime les familles `appendI32/I64/F64/Bool`, `substring`/`substringFrom` |
| 6 | **`using`** (TS 5.2) : `using f = open(p);` | retire des paires `let`/`defer` du quick-start de smalt ; E0511 l'accepte comme preuve |
| 7 | **Découverte automatique des modules** + **`! A \| B`** + dédup des `extern "C"` | supprime la liste manuelle de `lib.axle`, aligne le séparateur sur `T \| null`, supprime les `malloc.1` |

---

## Vague C — décisions à trancher avant de coder

Rien ici n'est du code : ce sont des questions dont la réponse change ce que le
langage **est**, et qui doivent être écrites (dans la doc, pas dans un ledger)
avant d'être implémentées.

### C1. `mut` sur un paramètre — renommer, ou aligner le paramètre sur `let`

Trois significations pour un mot, sur deux canaux, à une ligne d'écart. Le cas
qui blesse : `fn f(x : i32) { x = 7; }` compile (un paramètre est toujours
réassignable) tandis que `let x = 0; x = 7;` est E0004.

Deux issues : renommer le préfixe de propriété, ou rendre un paramètre
non-réassignable comme un `let` (ce qui a un coût : `args[i] = …` sur un
paramètre devient illégal). **Trancher et écrire** — l'ambiguïté actuelle est
documentée en trois paragraphes, ce qui est le signe qu'elle est réelle.

### C2. Le défaut de visibilité d'une `class` — la classe ou le fichier ?

586 restrictions explicites dans smalt, une toutes les 36 lignes. Le raisonnement
du langage est bon (`struct` → fichier parce qu'un `struct` *est* son état) ; il
vaut aussi pour une méthode de classe dans une bibliothèque découpée en modules.

**Recommandation :** défaut au **fichier** pour les deux formes,
`pub(derived)` reste la règle fine, et « privé à la classe » devient un mot
explicite. C'est une rupture — donc à mettre dans un lot, pas à faire seul.

### C3. Les familles d'erreurs « proches du bug »

Aujourd'hui `IndexOutOfBoundsException` est vérifiée, donc `xs.removeAt(i)` exige
un `try` **par site d'appel** pour une erreur qui ne peut pas arriver dans un
programme correct. Proposition : autoriser `IndexOutOfBoundsException`,
`ArithmeticException`, `NullPointerException`, `ClassCastException` à ne pas
exiger de déclaration, en gardant l'obligation pour les erreurs de *condition*
(IO, parsing, timeout, exceptions utilisateur).

C'est la distinction Java posée sur **le type d'erreur** et non sur la classe
d'origine — plus simple et plus prévisible, et ça déverrouille le modèle sans le
renverser. **Décision, pas code** : elle change la sémantique de tout programme.

### C4. Les captures de closure — le plus grand écart restant avec TS

Aujourd'hui : scalaire par valeur, ou `Shared<T>`. Donc une closure **ne peut pas
capturer l'objet sur lequel elle travaille**, et `spawn` n'accepte aucune closure
capturante.

C'est un chantier d'analyse de fuite (l'environnement `{ code, env }` doit
survivre à la frame créatrice, ou être déplacé). **À décider** : capture par
référence avec analyse (coûteux, riche), capture par move avec propriété du
capturé (plus simple, cohérent avec `own`), ou statu quo assumé et documenté
comme tel.

### C5. Pas de vtable — un signal, au minimum

Aujourd'hui `class Chien : Animal` + `override` compile, tourne, et appelle la
méthode **de la base** quand le récepteur est statiquement typé base. Aucun
signal. Le remède minimum n'est pas d'ajouter des vtables : c'est
**un avertissement** quand une méthode surcharge celle d'une base **et** qu'un
récepteur de type base la reçoit.

### C6. Politique de rupture et canal de migration

Deux ruptures en trois jours (0.16, 0.17) ; la bibliothèque vitrine ne compile
plus. Le sujet est traité en [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#la-casse-des-renommages) ;
la décision à écrire est : **gel de la surface**, **avertissement daté avant
rupture**, ou **passe `axle migrate --from <version>`** pour les ruptures
mécaniques (`Task<T>` → `Future<T>`, `.join()` → `await` sont purement
mécaniques).

### C7. `@upsert` — sortir la mécanique de la surface

Détail en [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md#upsert--une-annotation-pour-une-sonde).
Recommandation : reconnaître l'idiome **par forme** (comme `realloc_idiom` le
fait pour `alloc; copy; free; publish`, sans annotation), ou réserver
l'annotation au stdlib comme `@wait`. Dans tous les cas, retirer du contrat
public les trois affirmations « sur parole de l'auteur ».

### C8. Chaînage et conversion à la propagation

Les deux manques de fond du modèle d'erreur, détaillés en
[`08-exceptions.md`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) : **`Exception.cause`** (le wrap perd
l'originale) et une **conversion à la propagation** (un `! Io` ne se resserre
pas en `! App` sans `try`/`catch` par frontière). Ce sont des décisions de
modèle, pas des correctifs.

---

## Ce que la revue ne demande pas

Pour que le plan reste lisible :

- **Ne pas ajouter de vtable.** Le modèle `struct`/`class` sans dispatch virtuel
  est cohérent et rapide ; il manque un avertissement, pas un mécanisme.
- **Ne pas ajouter de GC, ni de `free` manuel, ni d'`Option<T>`.**
- **Ne pas renverser la non-silence totale** — seulement assouplir la liste des
  familles (C3).
- **Ne pas toucher `defer` / `try (r : T = …)` / `Closeable`**, sauf pour
  alléger E0511 (autoriser le stockage dans un champ : déplacer une ressource
  n'est pas la perdre).
- **Ne pas renommer `trait`, `enum`, `struct`, `class`, `defer`, `spawn`,
  `await`, `unsafe`, `extern`, `is`, `match type`.** Le vocabulaire est cohérent
  et vaut mieux que celui de TS.
