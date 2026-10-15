# 04 — Verbosité, redondance, sur-conception, et casse

Tout ce qui suit est **déjà dans le langage** — donc ce n'est pas une liste de
manques, c'est une liste de coûts qui n'achètent pas ce qu'ils valent.

Quatre sections, par ordre de gravité ressentie : la **casse** (le langage
trahit son utilisateur), les **annotations** (une mécanique interne qui a fui
dans la surface), les **redondances** (deux orthographes pour un concept), et
les **paris** (des choix défendables dont il faut connaître le prix).

---

## La casse des renommages

C'est le seul point de cette revue où le langage **casse son utilisateur**, et
il a coûté la bibliothèque vitrine.

Le `CHANGELOG` documente, à trois jours d'intervalle :

**0.16.0 — deux types de handle deviennent un.**
> *« A call to an `async fn` and a `spawn` used to mint two distinct handle
> types — a `Future<T>` for the first and a `Task<T>` for the second, each with
> its own verb and its own rules. (…) **`Future<T>` is the surviving name**, and
> `Task<T>` is gone. (…) **`.join()` is no longer a task verb.** »*

**0.17.0 — `let` devient immuable.**
> *« `let x = 0; x = 1;` compiled; it is now **E0004** (…) Write `let mut x = 0;`
> for a binding the body reassigns. »*

**Conséquence.** Le sous-module de smalt présent dans ce dépôt
(`tests/programs/smalt`) est un arbre d'avant la migration : `let running =
true; … running = false;` dans le quick-start du README et dans
`examples/spinning_cube/src/main.axle`, `Task<i32>` + `.join()` dans le pool de
tâches, des `const` locaux. Sur cet arbre, la 0.17.0 fait échouer la
bibliothèque dans presque chaque fichier. La migration existe dans l'historique
de smalt (un commit `refactor(lang)!: let mut for the bindings these programs
write`), mais des sites ont été **oubliés** — `let running` en fait partie — et
rien ne signale un sous-module en retard.

Ce que ça change à l'argument : **le coût est réel mais il est mécanique.** Ce
n'est pas une réécriture, c'est une passe (`let` → `let mut` sur les bindings
réassignés, `Task<T>` → `Future<T>`, `.join()` → `await`) — exactement ce qu'une
commande `axle migrate` ferait en un diff. Ce qui reste, c'est qu'**aucun outil
ne l'a faite : elle a été faite à la main, et des sites ont été manqués.**

Il n'y a rien à redire à *chacune* des deux décisions. La fusion
`Task`/`Future` est **la bonne** (un handle, un verbe, le backing lu à
l'exécution — c'est plus simple que ce que fait JS avec `Promise` vs `Worker`).
`let` immuable par défaut est **la bonne** aussi (elle alimente l'analyse de
portée, qui n'existe que sur les immuables).

Ce qui est en cause, ce n'est pas le droit de casser — c'est **le rythme contre
le délai de resynchronisation**. Deux ruptures en trois jours, pendant qu'une
bibliothèque de dizaines de milliers de lignes est en cours d'écriture contre le
langage : même quand chaque rupture est bonne et la migration mécanique,
l'utilisateur passe des jours à suivre le compilateur au lieu d'écrire du code —
et il en oublie un site.

**Proposition, par ordre d'efficacité :**

1. **Une période de gel** avant de documenter une « v1 ». La mémoire du projet
   porte déjà « v1 = niveau de qualité v1.0.0 » — la revue propose d'y ajouter
   *surface gelée*.
2. **Un mode de compatibilité ou une passe de migration** pour les ruptures
   purement superficielles. `Task<T>` → `Future<T>` et `t.join()` → `await t`
   sont **mécaniques** : un `axle migrate --from 0.14` les fait en un diff, et
   le coût de la rupture tombe à zéro.
3. **Un avertissement de dépréciation, daté, dans le compilateur**, avant
   chaque rupture de cette famille : une version qui compile encore l'ancienne
   forme en émettant un avertissement.
4. La règle du dépôt pour le CHANGELOG est déjà bonne (une entrée **Breaking**
   avec la migration, une entrée **Added**, le badge README dans le même
   commit). Ce qui manque n'est pas le document, c'est **le délai**.

---

## `@upsert` — une annotation pour une sonde

C'est le seul endroit où la revue dit franchement **« c'est sur-conçu »**, et
c'est intéressant parce que la mécanique derrière est bonne.

Le problème : une optimisation d'idiome (fusionner `getOrDefault` + `put` en une
seule sonde de table de hachage) a exigé que **le conteneur déclare cinq rôles**
dans sa surface publique :

```axle
@upsert("probe")      fn find(self, key : K) : i64
@upsert("slot_read")  fn at(self, slot : i64, fallback : V) : V
@upsert("slot_write") fn store(mut self, slot : i64, value : V) : void
@upsert("lookup")     fn read(self, key : K, fallback : V) : V
@upsert("insert")     fn write(mut self, key : K, value : V) : void
```

Ce que ça coûte :

- **Cinq entrées d'API publiques** pour gagner **une** sonde sur **un** idiome.
  Les méthodes sont `__`-préfixées, donc au moins elles ne polluent pas la
  complétion — mais elles sont visibles dans la doc du module, expliquées en
  quinze lignes, avec un tableau de ce qui est prouvé et de ce qui est « sur
  parole de l'auteur ».
- **La moitié de l'annotation est une promesse non vérifiée.** Le tableau de
  `resources-and-annotations.md` est explicite :

  | Affirmation | Qui la tient |
  |---|---|
  | `slot_read`/`slot_write` ne bougent pas la géométrie | **prouvé** |
  | les signatures sont celles que la réécriture attend | **prouvé** |
  | `probe` nomme la case que `lookup` aurait lue | **l'auteur**, non vérifié |
  | `lookup`/`probe` ne mutent rien d'observable | **l'auteur**, non vérifié |
  | `slot_write` écrit une case **occupée** | **l'auteur**, non vérifié |

- **Seul `HashMap` en bénéficie.** Aucun conteneur utilisateur n'est
  mentionné comme l'ayant adopté.
- **Le gain est un `_` dans le code de l'utilisateur** : `m.getOrDefault(k,0)` +
  `m.put(k, c+1)` s'écrit **exactement pareil** avec ou sans. C'est un gain de
  performance, pas d'ergonomie — donc l'annotation ne devrait pas exister dans
  la surface du langage.

**Verdict : c'est un mécanisme interne qui a fui.** Trois issues, par ordre de
préférence :

1. **Reconnaître l'idiome par forme** (comme l'idiome de réallocation, qui
   "folds" `alloc; copy; free; publish` en un `realloc` sans annotation). Le
   compilateur sait déjà reconnaître des idiomes ; celui-ci serait
   `getOrDefault` suivi de `put` sur le même conteneur et la même clé — ce que
   la réécriture fait déjà comme **test d'entrée**. Il n'y a aucune raison que
   le conteneur doive *déclarer* ce que le compilateur *détecte*.
2. Si la reconnaissance par forme est impossible, **sortir l'annotation de la
   surface utilisateur** (la réserver au stdlib, comme `@wait`, qui est refusé
   dans un programme avec E0011).
3. Garder, mais **retirer les trois affirmations non vérifiées du contrat
   public** — si elles ne sont pas vérifiées, ce ne sont pas des contrats, et
   les présenter comme telles dans la doc est le vrai défaut.

---

## Les redondances

### Deux façons d'écrire un `Shared<T>`

| Forme | Où c'est documenté |
|---|---|
| `let p : Shared<Cell> = new shared Cell(42);` | `memory/ownership/keywords.md` |
| `Shared::wrap(x)` | `errors/codes/ownership-and-bounds.md` |
| l'annotation seule (`fn f(x : Shared<Cell>)`) | `declarations.md` |

`new shared T(…)` **produit** un shared ; `Shared::wrap(x)` **promeut** une
valeur existante (et E0521 refuse de promouvoir un emprunt, E0039 refuse un
payload primitif). Les deux sont donc nécessaires. Ce qui est redondant c'est
que le *nom du type* soit aussi le nom de la fonction de promotion, et que la
distinction ne soit pas visible dans l'orthographe : `new shared` (deux mots)
vs `Shared::wrap` (nom + `::`). **Verdict : mineur**, mais `shared T(…)` comme
constructeur unique, ou `Shared::wrap` renommé `Shared::promote`, dirait mieux
les deux gestes.

### `Console::println(…)` et `println(…)`

Même builtin, deux orthographes. Le scaffold `axle new` écrit la longue, le
`hello.md` recommande la courte, et la doc de `Console` doit expliquer pourquoi
la classe existe (la convention de surface ne la justifie pas — « the one entry
the convention does not justify »). **Verdict : garder `println` seul**, ou
donner à `Console` des membres que le builtin n'a pas (par exemple `Console::read`,
`Console::readLine`, une largeur de terminal). Une classe qui ne fait que
dupliquer un mot du prelude apprend au lecteur qu'il y a deux choses là où il y
en a une.

### `const` et `let` au niveau fichier

Synonymes, assumés comme tels (« The two spellings are synonyms *there* and
nowhere else »). Voir [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md). **Verdict :
retirer l'ancienne.**

### Le `use` qui est un symbole **ou** un module

`use std::io;` (module) et `use std::io::File;` (symbole) ont la même syntaxe et
le lecteur ne peut pas trancher sans la liste des modules de la bibliothèque.
C'est une économie de grammaire payée par la lisibilité, et le concept-index a
besoin de **deux entrées** pour l'expliquer. **Verdict : ajuster**, au minimum
au niveau du tour : la règle « importe le module pour ses fonctions libres, le
symbole pour un type » est déjà la bonne doctrine, elle devrait être *la*
syntaxe (`use module std::text;` / `use type ArrayList;`) au lieu d'être une
convention.

### `!` non-silence totale : le pari

Ce n'est **pas** une redondance, mais c'est un pari dont le prix mérite d'être
posé. La non-silence couvre **toutes** les familles, `RuntimeException` et
`Error` compris, sans exemption. Dans smalt, ce pari coûte **12 signatures
`! E`** — donc peu, parce que le code ne jette presque pas. Mais le stdlib y est
soumis aussi, et deux conséquences sont déjà visibles :

- `ArrayList.removeAt` / `argAt` jettent une **erreur de bug**
  (`IndexOutOfBounds`), donc chaque site d'appel exige un `try` ou une
  déclaration. C'est la taxe la plus fréquente du langage, et elle porte sur un
  cas qui n'arrive jamais dans un programme correct.
- Une fonction qui ajoute *un* appel à `s.toI32()` gagne `! ParseException` dans
  sa signature, ce qui se propage vers tous ses appelants. Le graphe des `!`
  suit le graphe des appels : une conversion de chaîne trois niveaux plus bas
  fait porter l'erreur à sept signatures.

**Verdict : garder le modèle, assouplir la liste.** La proposition est dans
[`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md) : autoriser les familles « proches du bug »
(`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`,
`ClassCastException`) à ne pas exiger de déclaration, en gardant l'obligation
pour les erreurs de *condition* (IO, parsing, timeout, exceptions utilisateur).
C'est exactement la distinction Java, mais posée sur le **type d'erreur** et non
sur la **classe d'origine** — plus simple et plus prévisible.

---

## Les mécanismes de nettoyage, et leur densité

Il y en a **cinq** qui se recouvrent partiellement :

| Mécanisme | Ce qu'il libère | Qui l'écrit |
|---|---|---|
| destructeur synthétisé | les champs possédés | le compilateur |
| `drop()` | ce que la classe ajoute | l'auteur |
| `defer` | n'importe quelle instruction, à la sortie du bloc | l'auteur |
| `try (r : T = init)` | l'appel à `r.close()`, à chaque sortie | l'auteur |
| `Closeable` + E0511 | **force** l'un des trois précédents | le compilateur |

Chacun est justifié séparément, et l'ordre d'exécution entre eux est
**spécifié** (c'est rare et c'est bien). Mais c'est cinq choses à apprendre pour
« libérer quelque chose », et `E0511` est **une contrainte**, pas un service :
un local `Closeable` qui atteint la fin de sa portée sans `close()` est une
erreur de compilation, même quand l'intention était légitime (par exemple
stocker un handle dans un champ pour le fermer ailleurs — ce qui est refusé ou
contourné).

**Verdict : garder, mais alléger `E0511`.** Le diagnostic devrait au minimum
nommer les deux issues (retourner la valeur, ou la passer à une fonction qui la
consomme), et **autoriser le stockage dans un champ** — le déplacement ne
« perd » pas la ressource, il la déplace.

---

## Les annotations

`@derive`, `@link`, `@layout`, `@upsert`, `@float`, `@inline`, `@heat`,
`@target`, `@vectorize`, `@unroll` (plus `@wait`, réservé au stdlib).

| Annotation | Qui devrait l'écrire | Verdict |
|---|---|---|
| `@derive(Eq, Ord, …)` | tout le monde | **garder**, c'est le meilleur des dix |
| `@link(symbol = "…")` | qui touche au C | garder |
| `@layout(packed)` | qui touche au C | garder |
| `@target(os = …)` | qui touche au C, **et** le stdlib | garder |
| `@vectorize` / `@unroll` / `@float(fast)` | qui optimise | garder, mais **trois annotations de perf** pour une surface qui a déjà l'auto-vectorisation : le défaut devrait suffire dans 95 % des cas, et il ne le fait pas (sinon elles n'existeraient pas) |
| `@inline(always/never)` | qui optimise | garder, c'est le levier de dernier recours |
| `@heat(cold)` | rarement | garder (mais `@inline(never) + @heat(cold)` combinés sont E0001 — une contrainte à retenir) |
| `@upsert("…")` | **personne** sauf la stdlib | voir ci-dessus |

**Le problème de densité n'est pas le nombre, c'est la découvrabilité** : rien
dans le langage ne dit à un développeur *quand* atteindre `@vectorize`. Le tour
les présente en fin de page sous « Performance hints », ce qui est le bon
endroit. **Verdict : garder l'ensemble, mais écrire pour chacune ce qui se passe
si on ne l'écrit pas** — c'est la seule information qui permet de décider.

---

## Le défaut de visibilité, chiffré

Déjà argumenté en [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#déclarations-et-visibilité). Résumé :

| | |
|---|---|
| marqueurs de visibilité (smalt) | **1 544** |
| dont restrictions explicites | **586** (491 `pub(crate)` + 95 `pub(file)`) |
| soit | **une restriction explicite toutes les 36 lignes** |

C'est le seul item de cette section qui touche *chaque* fichier d'un projet
réel. Le raisonnement du langage (le défaut suit la forme de déclaration :
`class` → la classe, `struct` → le fichier) est **bon** ; ce qui est à revoir est
le barreau par défaut d'une `class`, parce qu'en pratique l'unité de travail est
le fichier.

---

## Les paris qu'il faut connaître (et qui ne sont pas des défauts)

Deux choix défendables dont le prix est réel, listés pour mémoire :

1. **Pas de vtable.** Une méthode qui redéfinit celle de sa base est résolue au
   type **statique** du récepteur. Le polymorphisme passe par `trait` (RTTI) ou
   par `is` + narrowing. C'est cohérent avec la performance, mais un développeur
   Kotlin/TS écrira `class Chien : Animal` + `override` et **n'aura aucun
   signal** que ça ne dispatche pas dynamiquement. Le seul remède actuel est de
   lire la doc. Voir [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#classes-et-héritage).
2. **Division par zéro qui piège, en flottant aussi.** Cohérent avec « l'erreur
   est une donnée », mais ça retire une propriété IEEE et smalt doit garder
   chaque diviseur non nul par construction.
