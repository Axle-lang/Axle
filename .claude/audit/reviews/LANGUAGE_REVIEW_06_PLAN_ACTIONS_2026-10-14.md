# 06 — Plan d'actions

Ce qui reste à faire de la revue du 14 octobre, après rejeu sur le binaire du 7 novembre 2026.
Chaque action renvoie à l'entrée de ledger qui la porte : c'est là qu'elle se suit.

Trois vagues, séparées par ce qu'elles coûtent **et** par ce qu'elles engagent. La vague A ne
touche **aucune** sémantique, la vague B change ce que le compilateur accepte, la vague C change
ce que le langage **est** et se tranche avant d'être codée.

---

## Vague A — correctifs, sans chantier

### A3. Un `assert` runtime et une primitive d'abandon hors de `ffi/` — `§497`

`std::ffi::runtime::panicMsg` est un `extern "C" fn` brut, et c'est le **seul** moyen d'abandonner
dur. Proposition : `std::sys::panic(msg)` (ou `fail`), et un `assert(cond, msg)` par-dessus.
Renommer `std::core::checks` (`requireTrue`, `checkState`, `fail`, …) en quelque chose qui dise
*quand* l'appeler, et faire de `requireTrue` la primitive que les sept autres spécialisent.
Pas de `static_assert` non plus (`§73`), alors que `sizeof` / `offsetof` sont déjà des nœuds AST
et qu'`int_eval` évalue déjà des entiers. Un type `Never` (`§472`, I-19) permettrait à l'abandon
de tenir une position de valeur.

### A4. Rendre `of` et `drop` contextuels — `§252`, `§281`

Un mot réservé seulement dans son contexte (l'en-tête d'un `for` pour `of`, un opérande qui suit
pour `drop`) ne devrait pas être réservé partout. `malloc` et `free` ne le sont plus.

---

## Vague B — les leviers de confort

### B2. Constante associée à un type — `§292`

`i32::MIN` ne parse pas. La cause racine d'un vocabulaire laid : `math::i32Min()`,
`math::f64PositiveInfinity()`, `math::f64NotANumber()`, et pas de bornes pour `u32` / `u64`.
`::` sait déjà atteindre un membre statique (`Color::Red`, `Async::sleep`) ; il ne manque que la
résolution d'un nom sur un **type** primitif.

### B3. Bloc porteur de valeur — `if`, `unsafe` et `match` ensemble — `§71`

Bloqueur : le *tail-store* transfère la propriété, et `drop_insertion` n'a pas la forme. Prendre
les trois ensemble : `unsafe` seul laisse une asymétrie de grammaire à expliquer pour toujours.

### B4. Fermer la détection d'ambiguïté, **puis** ouvrir la surcharge d'opérateurs — `§5.12`, `§77`

La résolution de surcharge ne détecte aucune ambiguïté ; livrer la surcharge d'opérateurs
au-dessus rend des appels silencieusement mal résolus. Ordre imposé : `§5.12`, puis `§77`.

### B5. Motifs de tuple et de flottant — `§112`

`match (a, b) { (0, 0) => … }` ne parse pas. Bloqueur : la règle de couverture d'un produit à
labels, qui n'est pas locale ; poser le motif sans la règle donnerait un `match` d'apparence
exhaustive qui retombe sur `axle_panic_msg`. Le motif de flottant est une *décision* (quel `==`
pour `-0.0` et `NaN`), à trancher avant de coder ; en attendant, corriger le message
(`NON_LITERAL_EXPR` nomme la mauvaise cause).

### B6. Labels de boucle — `§251`

Le meilleur rapport coût/gain de la vague : un champ dans `StatementKind::Break` / `Continue`, un
dans le HIR, un label LLVM par boucle étiquetée.

### B7. `std::text` : sortir ce qui n'est pas du texte — `§299`

`csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`, `checksum` sous un module
qui veut dire « chaîne de caractères ». Le mangling est clé sur le *stem*, pas sur le groupe :
déplacer un module ne casse aucun symbole et peut se faire par petits morceaux.

### B8. `dyn Trait` : finir ou retirer — `§498`

Un marqueur de clarté au-dessus du même dispatch RTTI. Soit on livre le fat pointer, soit on le
retire du tour utilisateur et du concept-index.

### B9. Les propositions d'ergonomie — `§302`, `§253`, `§254`

Membre implicite `.Variant`, inférence depuis la cible (`let l : ArrayList<i32> = new ArrayList();`),
littéraux de collection, `using`, `! A | B`, dédup des `extern "C"` ; plus les paramètres par défaut
(`§253`) et la découverte automatique des modules (`§254`).

---

## Vague C — décisions à trancher avant de coder

### C1. Un paramètre est réassignable, pas un `let`

`fn f(x : i32) { x = 7; }` compile, tandis que `let x = 0; x = 7;` est `E0004`. Deux issues :
rendre un paramètre non réassignable comme un `let` (coût : `args[i] = …` sur un paramètre devient
illégal), ou assumer la différence et l'écrire. `mut` sur un paramètre `struct` écrira à travers :
c'est décidé, `§474`.

### C3. Les familles d'erreurs « proches du bug » — `§301`

`IndexOutOfBoundsException` est vérifiée, donc `xs.removeAt(i)` exige un `try` par site d'appel
pour une erreur qui ne peut pas arriver dans un programme correct. Proposition : autoriser
`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`, `ClassCastException` à
ne pas exiger de déclaration, en gardant l'obligation pour les erreurs de *condition* (IO, parsing,
timeout, exceptions utilisateur). Décision, pas code : elle change la sémantique de tout programme.

### C4. Les captures de closure — `§3.5`

Scalaire par valeur ou `Shared<T>`, rien d'autre : une closure ne peut pas capturer l'objet sur
lequel elle travaille, et `spawn` n'accepte aucune closure capturante. À décider : capture par
référence avec analyse, capture par `move` avec propriété du capturé, ou statu quo documenté.

### C5. Pas de vtable — un signal, au minimum

`class Chien : Animal` avec `override` compile, tourne, et appelle la méthode **de la base** quand
le récepteur est statiquement typé base, sans aucun signal. Le remède minimum n'est pas d'ajouter
des vtables : c'est un avertissement quand une méthode surcharge celle d'une base **et** qu'un
récepteur de type base la reçoit. *(Non rejoué sur le binaire : la sonde du 7 novembre était mal
écrite.)*

### C6. Politique de rupture et canal de migration — `§499`

Deux ruptures en trois jours (0.16, 0.17). À écrire : gel de la surface, avertissement daté avant
rupture, ou passe `axle migrate --from <version>` pour les ruptures mécaniques.

### C7. `@upsert` — sortir la mécanique de la surface — `§298`

Reconnaître l'idiome **par forme** (comme `realloc_idiom` le fait pour `alloc; copy; free; publish`,
sans annotation), ou réserver l'annotation au stdlib comme `@wait`. Dans tous les cas, retirer du
contrat public les trois affirmations « sur parole de l'auteur ».

### C8. Chaînage et conversion à la propagation — `§257`

`Exception.cause` (le wrap perd l'originale) et une conversion à la propagation (un `! Io` ne se
resserre pas en `! App` sans `try` / `catch` par frontière). Détail en
[`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md).
