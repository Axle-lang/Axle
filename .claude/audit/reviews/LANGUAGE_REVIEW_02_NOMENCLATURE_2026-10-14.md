# 02 — Nomenclature, stdlib, chemins

Trois questions, dans cet ordre : **est-ce que les mots-clés disent ce qu'ils
font ?** puis **est-ce que les noms de la stdlib tiennent la promesse du
langage ?** puis **est-ce que les chemins d'import coûtent ce qu'ils rapportent ?**

La convention de nommage du projet est explicite
(`docs/src/language/conventions.md`) : *« Stdlib follows mainstream OO
conventions deliberately — coming from C#, Kotlin or Swift, every name maps to
its expected shape (`size()` not `len`, `isEmpty()` not `is_empty`,
`IOException` not `IoError`) »*. C'est une bonne cible. La revue ci-dessous
mesure l'écart.

---

## Les mots-clés

| Mot | Ce qu'il fait | Verdict |
|---|---|---|
| `fn` | fonction | garder |
| `class` / `struct` / `enum` / `trait` / `exception` | les cinq sortes de types | garder — `exception` comme déclaration à part entière est une bonne idée (elle a une grammaire de `class` et **ne peut pas** être sous-classée par une `class` ordinaire) |
| `constructor` | le constructeur | garder, mais voir plus bas |
| `drop()` | le **destructeur** | **renommer** |
| `new` | l'expression d'instanciation | garder |
| `let` / `let mut` | binding immuable / réinscriptible | garder |
| `own` / `mut` | préfixes de propriété d'un paramètre | **voir `01`** (collision avec `let mut`) |
| `readonly` | champ écrivable seulement dans le `constructor` | garder |
| `static` | membre de classe | garder, mais **c'est une constante**, pas du stockage |
| `const` | constante de fichier (et **synonyme de `let`** au même niveau) | **retirer le doublon** |
| `defer` | nettoyage à la sortie du bloc | garder — excellent |
| `spawn` / `await` | les deux backings d'un seul handle | garder |
| `synchronized` | section critique | garder |
| `unsafe` | le bloc bas niveau | garder |
| `extern "C"` | la frontière ABI, en 5 positions | garder — un mot, cinq usages, c'est élégant |
| `when T : Bound` | groupe de méthodes conditionnel | garder |
| `is` / `!is` | test de type runtime | garder |

*(`volatile` était listé mais ne faisait rien ; il a été **retiré** — c'est un
identifiant ordinaire depuis.)*

### `drop()` est le mauvais mot

En Rust, `Drop` **libère la mémoire**. Ici, `drop()` est un **destructeur
utilisateur** : le compilateur synthétise déjà le nettoyage par champ, et le
corps de `drop()` tourne **avant**. Un développeur venu de Rust lira
`drop()` comme « je libère », ce qui est faux (et dangereux s'il libère à la
main ce que le compilateur va libérer aussi).

**Proposition :** `destructor` (qui suit `constructor` et complète la paire) ou
`destroy()` / `finalize()`. Le choix de la paire est meilleur — c'est
auto-documenté, et ça aligne le vocabulaire sur celui du `constructor`.

### `constructor` + `new`, et le constructeur qui jette

`constructor` est un mot-clé long pour un concept qui revient constamment, et
il **n'est pas** la façon d'instancier (`new T(…)` l'est). Deux mots pour un
concept, avec un troisième (`super(…)`) à l'intérieur.

Ce qui coûte vraiment, en revanche, c'est le **contrat d'erreur du
constructeur** : `constructor(...) ! E { … }` propage `E`, et un `new X(...)`
qui échoue démonte l'objet à moitié construit *et* les locals possédés de la
frame, exactement une fois. C'est **très bien** (c'est ce que Java fait mal et
ce que Kotlin rend maladroit), et la conséquence est visible : `Platform::new()?`
dans smalt, avec l'erreur portée par la signature au lieu d'un objet à moitié
construit à tester.

**Verdict : garder, mais documenter comme une fonctionnalité de premier plan** —
ce n'est pas mentionné une seule fois dans le tour utilisateur.

*(La surcharge de constructeur existe désormais : plusieurs `constructor`s par
classe, choisis par arité puis par type d'argument. Le motif *options record*
reste bon, mais n'est plus obligatoire.)*

### `readonly`, `static`, `const`, `let`, `mut`, `own`

Six mots pour trois canaux (mutabilité du binding / mutabilité du champ /
propriété du paramètre). Le tableau des modificateurs de
`declarations.md` en distingue correctement trois, mais un développeur qui
débarque voit six mots et doit apprendre lequel va où. C'est le prix d'un modèle
honnête ; le tableau existe, c'est suffisant. **Verdict : garder, mais le
tableau doit être dans le tour utilisateur**, pas seulement dans la spec interne.

---

## Les noms de la stdlib

### Ce qui est cohérent, et à préserver

- Une **règle de placement unique** : *une opération sur une valeur → méthode sur
  la valeur ; un état entre deux appels → classe avec constructeur ; ni l'un ni
  l'autre → fonction libre d'un module*. C'est écrit, c'est implémenté, et un
  `class Math` sans champ est explicitement interdit. Peu de langages ont une
  règle de placement aussi claire.
- `toString`, `equals`, `hashCode`, `compareTo` — le vocabulaire Java/Swift que
  tout le monde connaît, et il est **dérivé** par `@derive(Eq, Ord, Hashable,
  ToString, Clone)`.
- Les formes « sujet de l'opération » : `s.toI32()` (le texte est le sujet du
  parsing), `x.sqrt()`, `a.min(b)`. La règle « le sujet décide » est appliquée
  partout, y compris là où ça contredit l'habitude (`parseI32(s)` **et**
  `s.toI32()` coexistent, l'un comme alias de l'autre — voir la réserve
  ci-dessous).
- `ArrayList` / `HashMap` / `HashSet` — les noms attendus, monomorphisés, sans
  matrice de types fixe.

### Les incohérences relevées

| # | Fait | Où | Coût |
|---|---|---|---|
| 1 | `string.length` et `arr.length` sont des **propriétés**, `ArrayList.size()` est une **méthode** | `primitive_methods` / `builtin_properties` vs `collections.md` | on écrit `.length` sur un tableau et `.size()` sur une liste : il faut connaître le type du récepteur avant de savoir s'il y a des parenthèses |
| 2 | `s.length` compte les **codepoints**, `s.byteLength` les **octets** | `builtin_properties.rs` | le mot court est le surprenant ; `charCount` / `byteCount` dirait la vérité |
| 3 | `removeAt(index)` (liste) vs `remove(arg)` (set/map) | `collections.md` | documenté, mais deux verbes pour « enlever » sur trois conteneurs voisins |
| 4 | `ArrayList.set(i, v)` renvoie `bool` (pas de throw, rien écrit hors bornes) tandis que `removeAt` **jette** `IndexOutOfBoundsException` | `collections.md` | la lecture et l'écriture d'une liste ont deux modes d'échec distincts ; seul `removeAt` exige un `!` par appel |
| 5 | Quatre verbes pour « libérer » : `close()` (`Closeable`), `__release` (interne), `free(x)` (builtin), `dispose()` (`StringBuilder`) | `resources-and-annotations.md`, `text.md` | `dispose` est même documenté comme « logical clear — the buffer is not released », donc le mot dit l'inverse de ce qu'il fait ailleurs |
| 6 | `Random`, `Async`, `Float`, `Char`, `Console` sont des **classes sans état utilisateur** qui ne portent que des `static fn` | `surface-convention.md` | la doc le revendique comme une exception assumée ; ce sont des namespaces déguisés en classes, et l'appel est trois caractères plus long (`math::pi()` vs `Math::pi()`, soit l'inverse) |
| 7 | `i64` a `toHex`/`toBin` mais **pas** `toOct` (là où `i32` a les trois) | `text/boxing.axle` | trou dans une famille de trois |
| 8 | `nextRangeI32` / `nextRangeI64` / `randomI32` — la largeur est dans le **nom** | `numeric.md` | exactement ce que la convention prétend éviter (« one idea, one name ») ; mais ici il n'y a pas de receveur pour la porter, donc c'est le prix |
| 9 | Trois unités de temps nommées : `ms`, `millis`, `milliseconds` (`timeout(ms)`, `waitForMillis`, `durationFromSeconds`) | `concurrent.md`, `time.md` | cosmétique, mais un langage qui vend le confort peut se payer une unité |
| 10 | `sha`/`hash` : trois mondes — `hash_key` (builtin), `hashString`/`hashI64` (`std::text::hashing`), `crc32`/`adler32` (`std::text::checksum`) | `text.md` | `checksum` et `hashing` sont deux modules pour la même question |

**Le point 4 mérite un mot de plus**, parce qu'il touche le cœur de la promesse
« moins de verbosité » : la non-silence totale (aucune exemption, même
`RuntimeException`) est un bon pari, mais elle est **payée au site d'appel pour
des erreurs qui sont des bugs**, pas des conditions. `xs.removeAt(i)` peut jeter
`IndexOutOfBoundsException` — un bug du programmeur, pas un cas à traiter. Le
langage le traite comme une condition, donc `try { xs.removeAt(i); } catch e :
IndexOutOfBoundsException { }` ou une déclaration `! IndexOutOfBoundsException`
dans la signature.

> **Proposition :** autoriser les familles marquées comme *proches du bug*
> (`IndexOutOfBoundsException`, `ArithmeticException`,
> `NullPointerException`, `ClassCastException`) à ne **pas** exiger de
> déclaration, en gardant l'obligation pour `IOException` / `ParseException` /
> `TimeoutException` / les exceptions utilisateur. C'est la distinction Java
> checked/unchecked, mais posée sur *le type d'erreur* et non sur *la classe
> d'origine*.

### Le bégaiement des modules

Le module est déjà dans le chemin, et chaque nom le répète :

| Aujourd'hui | Le nom utile |
|---|---|
| `json::jsonValidate` / `json::jsonQuoteString` | `json::validate` / `json::quote` |
| `csv::csvField` / `csv::csvFieldCount` / `csv::csvEncode` | `csv::field` / `csv::fieldCount` / `csv::encode` |
| `uuid::uuidV4` / `uuid::uuidIsValid` | `uuid::v4` / `uuid::isValid` |
| `version::versionCompare` / `version::versionMajor` | `version::compare` / `version::major` |
| `url::urlScheme` / `url::urlEncode` | `url::scheme` / `url::encode` |
| `hash*` : `hashString`, `hashI64`, `hashCombine` | `hashing::string` / `hashing::i64` |
| `text::text` (le module `std/text/text.axle`) | — |

Le `module::` est ce qui dit d'où vient un nom (et c'est le principe assumé de la
convention : *« the `module::` prefix documents the origin at every call site »*).
Répéter le module **dans** le nom ne documente rien de plus et allonge chaque
appel. C'est le défaut de nommage le plus visible de la stdlib, et le moins cher
à corriger (dépréciation + alias, aucun changement de mangling puisque le stem
change, donc **si** — attention : renommer le *stem* change les symboles, donc
c'est une vraie rupture, à faire dans un lot avec les alias).

### Les fausses classes

`Float`, `Char`, `Random`, `Async`, `ProcessBuilder`, `Process`, `Console` —
sept entrées dans `[builtin_classes]` (`prelude.toml`).

Le *receiver gate* admet désormais `f32`, `char` et les quatre largeurs
non-signées, donc `x.sqrt()` marche sur un `f32`, `c.toI32()` sur un `char`, et
`n.abs()` sur un `u32`. **`Float` et `Char` ne survivent plus que pour les
producteurs** (`Float::parse`, `Char::fromI32`) qui n'ont pas de receveur sur
lequel dispatcher, et la doc le dit. Ce n'est donc plus le correctif le moins
cher de la section — c'est un résidu minimal et assumé.

`Console` est l'autre aveu explicite : *« the one entry the convention does not
justify, and it stays for a reason stated in `runtime/console.md` »*. Il
duplique exactement `println` (`Console::println(…)` « calls the same builtin »),
et le scaffold `axle new` écrit la forme longue pendant que `hello.md`
recommande la courte. **Verdict : garder `Console` seulement s'il gagne des
membres propres ; sinon deux orthographes pour un seul mot est une leçon
inutile.**

---

## Les chemins à raccourcir

La règle actuelle est bonne : **importe le symbole pour un type, le module pour
ses fonctions libres**. Ce qui suit ne la contredit pas ; ce sont les cas où le
chemin est plus long que ce que le concept vaut.

### Le pire cas : `std::ffi::runtime::panicMsg`

Le seul moyen d'abandonner dur un programme (un bug qu'on ne veut pas surfacer)
est :

```axle
std::ffi::runtime::panicMsg("invariant broken");
```

C'est un `extern "C" fn` brut, dans un module `ffi/`, décrit dans la doc comme
*« for an unrecoverable bug you don't want to surface, hard-abort with
`std::ffi::runtime::panicMsg` instead of `throw` »*. Autrement dit : la
recommandation officielle pour dire « j'abandonne » traverse le module réservé
aux liaisons C.

**Proposition :** une fonction libre de `std::sys` — `abort(msg)` (elle existe
déjà sous ce nom pour `SIGABRT`, donc `fail` / `panicMsg` / `die`) — et un
`assert(cond, msg)` par dessus, qui jette ou abandonne selon un flag de build,
remplacerait la moitié des `checks::requireTrue` de la stdlib.

### `std::numeric::math` et ses onze alias courts

La résolution par **dernier segment** est une bonne règle (pas de table à
maintenir), mais elle produit des chemins qui se ressemblent sans être les
mêmes :

| Court | Canonique |
|---|---|
| `std::math` | `std/numeric/math` |
| `std::regex` | `std/text/regex` |
| `std::path` | `std/io/path` |
| `std::util` | `std/core/util` |
| `std::process` | `std/sys/process` |
| `std::log` | `std/system/log` |

`std::util` → `std/core/util` est le plus coûteux : le mot `util` ne dit rien,
et la cible ne dit rien non plus ; c'est le module qui contient `Pair` et
`Optional` — deux types qui méritent chacun leur nom.

**Proposition :** garder la règle, mais **traiter la longueur du chemin comme un
signal** : si un module a besoin d'un alias court pour être utilisable, c'est
que son chemin canonique est mal rangé. `math` est un très bon cas (le nombre de
`math::` par fichier le justifie). `util` en est le contre-exemple.

### Les modules fourre-tout

| Module | Contient | Verdict |
|---|---|---|
| `std::text` | `regex`, `csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`, `checksum`, `boxing`, `text` | **ce n'est pas un thème, c'est un sac.** Neuf sujets sans rapport sous un mot qui veut dire « chaîne de caractères » |
| `std::core` | `ascii`, `bits`, `bytes`, `checks`, `util` | idem, `core` est un nom qui ne dit rien |
| `std::collections` | `arraylist`, `hashmap`, `hashset`, + 5 traits réservés sans implémenteur | cohérent, mais le module le plus utilisé du langage demande 3 `use` pour 3 types |

**Proposition (text) :** sortir `csv`, `json`, `encoding`, `escape`, `uuid`,
`url`, `version`, `hashing`, `checksum` de sous `std::text` — ils ne manipulent
pas tous des `string`. Un `std::data` ou un `std::format` les regrouperait mieux
que « texte ». Mais attention : **le mangling est clé sur le *stem*, pas sur le
groupe**, donc déplacer un module entre groupes ne casse **aucun** symbole et
peut se faire par petits morceaux. C'est le meilleur rapport risque/gain de la
section.

### Les noms trop longs

| Aujourd'hui | Proposition |
|---|---|
| `math::f64PositiveInfinity()` | `f64::POSITIVE_INFINITY` (une fois les constantes de type là — voir juste après) |
| `math::i32Min()` / `math::i64Max()` | `i32::MIN` / `i64::MAX` |
| `durationFromSeconds(s)` / `durationToSeconds(ms)` | `Duration::fromSeconds` / `d.toSeconds` |
| `instantPlusMillis(t, ms)` | `t.plusMillis(ms)` (une fois `Instant` en classe) |
| `buildEpochMillis(y, m, d, h, mi, s, ms)` | 7 arguments positionnels de **même type** — c'est exactement le cas d'usage des args nommés, et le nom ne les donne pas |
| `parseIso8601` / `formatIso8601` | garder |
| `localDateTime` | garder (le nom est standard) |

### L'absence de constante associée à un type

C'est **la** cause racine de plusieurs noms ci-dessus, et le stdlib le dit :
*« Axle has **no type-associated constant**. A type's bounds therefore cannot be
written where they belong (`i32::MIN`), and they are not a value's method
either. »* D'où `math::i32Min()`.

**Verdict : manque, à combler.** `Type::CONSTANT` résoudrait d'un coup les
bornes de tous les types numériques, `f64::NAN`/`INFINITY`, et les maxima des
non-signés (qui n'ont aujourd'hui **aucun** nom, et s'écrivent
`4294967295` ou `~(0 as u32)`). C'est un chantier de résolution de noms, pas de
grammaire — `::` sait déjà atteindre un membre statique.

### Les constantes de précondition

`std::core::checks` fournit `requireTrue`, `requireFalse`, `requirePositive`,
`requireNonNegative`, `requireInRange`, `requireNonEmpty`, `checkState`, `fail`
— huit fonctions, toutes avec un paramètre `message` obligatoire, toutes dans un
module dont le nom (`checks`) ne dit pas *quand* les appeler. **Verdict :
renommer le module** (`preconditions`, `assert`, `require`) et faire de
`requireTrue(cond, msg)` la primitive que les sept autres spécialisent — la
plupart s'écrivent en une ligne au-dessus.

---

## Le prelude

Le prelude contient, en tout et pour tout :
`print`, `println`, `eprint`, `eprintln` ; `exit`, `sleep`, `now`, `nanoTime`,
`argc`, `hasEnv`, `pid`, `parentPid` ; les types d'exception, `Object`,
`String`, `Console`, `Future` ; et sept `builtin_classes`.

Les deux règles d'admission sont bonnes (un nom **sans ambiguïté** dans tout
programme, et appelé assez souvent pour que le qualificatif coûte). Mais
appliquées à la lettre, elles laissent dehors quatre noms dont le qualificatif
est un coût pur :

| Nom | Aujourd'hui | Pourquoi il devrait être dedans |
|---|---|---|
| `Thread` | `use std::concurrent::Thread;` | **`Future` est dans le prelude.** Deux moitiés du même modèle de concurrence, deux règles. C'est une incohérence, pas un arbitrage |
| `ArrayList` | `use std::collections::ArrayList;` | c'est le type le plus utilisé du langage (le `hello.md` en construit un à la troisième ligne d'exemple). Le nom est sans ambiguïté |
| `HashMap` / `HashSet` | idem | idem ; c'est ce qui distingue une stdlib utilisable d'une stdlib qu'on importe dix fois par fichier |
| `Path` | `use std::io::path::Path;` | trois segments pour le type de tous les I/O fichier |

**Contre-argument à considérer sérieusement** : le langage a déjà tranché que
`sqrt`, `round`, `pow`, `seed`, `sin` restent dehors **parce qu'un programme est
en droit de les définir**. Le même argument s'applique à `Path` (fréquent dans
les programmes de jeu) et marginalement à `ArrayList`. Mais pas à `Thread`, pas
à `HashMap`, et pas à `ArrayList` au vu de la place qu'il occupe dans la doc.

**Verdict : au minimum `Thread`**, pour aligner les deux moitiés de la
concurrence. Le reste est un pari de philosophie (prelude = vocabulaire du
langage, pas index de la bibliothèque) que la revue ne demande pas de renverser
— juste de mesurer : dans smalt, `use` apparaît en tête de presque chaque
fichier, et des centaines de `pub(crate)` montrent que le fichier est l'unité de
travail. Une bibliothèque écrite en Axle paie l'import sur *chaque* fichier.

---

## Résumé des propositions

| Priorité | Proposition | Nature |
|---|---|---|
| 1 | `Thread` dans le prelude (aligner avec `Future`) | config |
| 2 | `std::sys::panic(msg)` + un `assert` runtime, hors du module `ffi` | stdlib |
| 3 | Constante associée à un type (`i32::MIN`) | résolution de noms |
| 4 | `destructor` au lieu de `drop()` | **rupture** — à mettre dans un lot |
| 5 | Retirer `const` au niveau fichier (garder `let`) | **rupture**, mineure |
| 6 | `charCount` / `byteCount` au lieu de `length` / `byteLength` | **rupture**, mineure |
| 7 | Sortir `csv`/`json`/`encoding`/`url`/… de `std::text` | stdlib, sans rupture (mangling par stem) |
| 8 | Familles « proches du bug » non-vérifiées (voir point 4 ci-dessus) | **décision de design** |
| 9 | `Duration` / `Instant` en classes (les free fns actuelles sont l'aveu) | stdlib |
