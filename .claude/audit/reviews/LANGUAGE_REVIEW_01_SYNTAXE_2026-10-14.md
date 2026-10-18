# 01 — La syntaxe, du point de vue de celui qui l'écrit

Le tour est fait déclaration par déclaration, dans l'ordre où un développeur les
rencontre. Chaque point porte un **verdict** : *garder*, *ajuster*, *corriger*,
ou *manque*.

---

## Ce qui est excellent, et qu'il ne faut pas casser

Avant les critiques, parce qu'une revue qui ne dit pas ce qui marche ne dit rien
de ce qu'il faut préserver.

**1. L'erreur est dans le type de retour.**
```axle
fn read(path : string) : string ! IOException { … }
fn parse(src : string) : Config ! IOException, ParseException { … }
```
`! E` se lit comme une somme (« un `R`, **ou** un `E` »). À l'appel, trois
issues, toutes d'une ligne :

| | |
|---|---|
| propager | `let raw : string = read(p);` |
| gérer sur place | `let cfg = load("app.toml") catch e { defaultConfig() };` |
| gérer en bloc | `try { … } catch e : IOException { … }` |

C'est `Result` + `?` de Rust **sans le `match` et sans marqueur au site
d'appel** : le `!` de la signature est le contrat, et le site n'a rien à dire
(voir [« Les opérateurs »](#les-opérateurs) — le postfixe `?` de propagation a
été retiré). Aucune famille n'est exemptée, `RuntimeException` comprise. Le
`catch` en position d'expression est la partie que personne d'autre n'a : le
chemin de secours s'écrit **là où la valeur est consommée**, pas trois écrans
plus bas. À égalité avec `defer`, c'est le meilleur morceau du langage.

**2. La mémoire est inférée sans être magique.**
Trois préfixes sur les paramètres (`own` / `mut` / rien) + un type (`Shared<T>`)
+ quatre étages choisis par l'analyse d'échappement. La conséquence pratique est
celle de smalt : *un handle qui doit être fermé ne peut pas être oublié, c'est
E0511*. Ça remplace une classe entière de bugs par une erreur de compilation,
et ça ne coûte **aucune** annotation dans le cas courant.

**3. `defer`, et `try (r : T = init) { … }` comme sa forme en une ligne.**
Les deux se composent avec les destructeurs synthétisés et avec l'ordre des
`finally`/`catch`, et l'ordre est *spécifié* (les `defer` courent avant le
`catch`, eux-mêmes avant le `finally`) au lieu d'être laissé à l'implémentation.

**4. `T | null` est le seul marqueur de nullité**, et `?.` / `??` / `??=` en
sont les opérateurs. Pas de `Option<T>` à déballer, pas de `!` postfixe, pas de
`guard let`. `x?.field` yield `R | null` et `x ?? d` ferme la boucle. C'est plus
léger que TS (`?.` et `??` sont là, mais le narrowing de TS est plus faible et
n'a pas de variante valeur/non-valeur aussi nette).

**5. Le couple `struct` / `class` est une décision, pas un détail.**
Un `struct` est sa donnée (copie à l'affectation, `mut self` visible chez
l'appelant, traits possibles, pas d'héritage). Une `class` a une identité.
`struct` gagne en plus : défauts par champ, `..base`, *field shorthand*
(`Vec3 { x, y, z }`), littéral vide (`Opts { }`) quand tous les champs ont un
défaut. La couche « modéliser des données » est meilleure que celle de TS.

**6. `enum` + `match` exhaustif + `match type`.**
Un `enum` est une union étiquetée *inline* (jamais allouée), `match` est une
expression, l'exhaustivité est vérifiée, l'arm peut nommer la variante sans
préfixe, et `match type T` donne le *dispatch* sur un paramètre de type à la
compilation. C'est exactement ce que TS fait de travers (union de types +
`switch` non vérifié + narrowing à la main).

**7. La comparaison de `string` par contenu sous `==`.** Le piège Java
(`a == b` = identité) n'existe pas.

**8. Le système de ports.** Un `axle.toml` déclare `[port.win32] when = { os =
"windows" } dirs = ["win32"]`, et `use crate::platform::sys_clock::SysClock`
résout vers le fichier du port actif. Le fichier portable **n'apprend jamais
quel OS il a**. Ni Go, ni Rust, ni TS n'ont ça aussi propre, et smalt en tire
trois backends dans un seul arbre.

**9. Le bas niveau est réellement confiné.** `extern "C" struct` + `@layout(packed)`
+ `sizeof`/`offsetof` + `ptr<T>` + `unsafe { }`. smalt a écrit Win32, X11,
Wayland, ALSA et le format BMP **sans une ligne de C**. Ce qui est gaté par
`unsafe` (déréférencement de `ptr`, cast `i64 ↔ ptr`) est court et
grep-exhaustible.

---

## Le tour, avec les verdicts

### Déclarations et visibilité

```axle
class Cache {
    entries : i32 = 0;                       // privé à la classe
    pub(file) hits : i32 = 0;                // tout ce fichier
    pub(crate) tag : i64 = 0;                // tout le crate
    pub fn get(self, k : string) : i32 { … } // partout
}
```

**Verdict : corriger le défaut.** L'échelle `(rien) → pub(derived) →
pub(file) → pub(crate) → pub` est bien conçue, et le fait qu'**un seul mot**
gouverne les champs et les méthodes est un vrai gain. Mais le défaut d'un
membre de `class` est **la classe**, pas le fichier.

Conséquence mesurée sur smalt : **1 544 marqueurs de visibilité**, dont **586
sont des restrictions explicites** (491 lignes `pub(crate)` + 95 `pub(file)`). Dans une
bibliothèque découpée en modules, la quasi-totalité des membres est consommée
par *un autre fichier du même crate*. On écrit donc des centaines de fois le
même mot pour dire « le défaut devrait être ça ».

> C'est d'autant plus visible qu'un `struct` a **déjà** le défaut au fichier
> (« un struct *est* son état, le cacher du fichier qui l'a écrit rendrait le
> littéral inécrivable »). Le raisonnement est bon ; il vaut aussi pour une
> méthode de classe. Proposition : défaut au fichier pour les deux, `pub(derived)`
> reste la règle fine, et `class`-privé devient un mot explicite.

**`static` sur un champ est une constante, pas du stockage** ([`§38`]) :
`Class::MAX = 7` n'a pas de forme, et l'initialiseur **doit être un littéral**.
smalt s'est cassé les dents deux fois dessus (LIMITATIONS §2.16) :

```axle
const FIGURE_BYTES : i32 = 32;
class Scratch {
    pub(file) static HEADROOM : i32 = FIGURE_BYTES;   // E0720
}
```

**Verdict : corriger.** Refuser une constante nommée dans un initialiseur
constant n'a aucun fondement — l'expression est évaluée à la compilation, et
c'est exactement le cas d'usage d'un `static`. La liste de ce qui est accepté
(« un littéral, éventuellement négatif ») devrait inclure toute expression
const-évaluable.

### `let`/`let mut` et le double sens de `mut`

Depuis la 0.17.0, `let` est immuable et `let mut` est la seule écriture
autorisée. C'est un **très bon défaut** (il alimente l'analyse de bornes, qui
n'existe que sur les immuables, et il attrape les réaffectations accidentelles).
Mais il crée une collision de vocabulaire que la doc elle-même doit expliquer
en trois paragraphes :

| Écriture | Sens | Canal |
|---|---|---|
| `let mut n = 0;` | le **binding** est réinscriptible | mutabilité |
| `fn f(mut x : Point)` | l'appelé peut écrire **à travers** l'argument | propriété |
| `fn m(mut self)` | la méthode écrit dans les champs de l'instance | propriété |

Trois significations pour un mot, sur deux canaux, à une ligne d'écart. Et le
cas piégeux est documenté comme tel : *un paramètre est toujours réassignable*
(`lower_param` stampe `Mutable` sur **tous**), donc `fn f(x : i32) { x = 7; }`
compile alors que `let x = 0; x = 7;` ne compile pas. Deux `x` identiques à
l'écriture, deux sémantiques opposées.

**Verdict : ajuster.** Deux pistes, à trancher :
- renommer le préfixe de propriété (`take` / `move` ? — mais `change`/`mut`
  pour un emprunt mutable), ou
- rendre un paramètre non réassignable comme un `let`, pour que le mot `mut`
  retrouve un sens unique (ce qui a un coût : `args[i] = …` sur un paramètre
  devient illégal).

**`const` est un synonyme de `let` au niveau fichier, et un mot interdit dans un
corps.** La doc l'assume (`declarations.md` : « The two spellings are synonyms
*there* and nowhere else »), et c'est deux fois plus de surface pour un
seul concept. **Verdict : supprimer l'ancienne**, maintenant que la 0.17 a déjà
fait une rupture sur ce sujet — le coût marginal est nul et la doc gagne une
ligne entière de règle.

### Types

**Ce qui marche bien :** les littéraux **sans suffixe** qui prennent le type du
slot (`let x : u8 = 300;` est E0001, `n != 4000000000` compare deux `u32`), et
la règle qui **descend dans l'expression** (`let c : u32 = ~0;`,
`let d : i64 = 2147483647 + 1;`) mais **s'arrête au premier opérande typé**
(`g + 100` sur un `i8` promeut en `i32`). C'est précis, ça évite la lèpre des
`1i64u32`, et l'asymétrie est justifiée en une phrase (« la promotion accepte
déjà le littéral, le typer `i8` changerait la réponse en silence »).

**Ce qui coûte :**

- **`.length` est une propriété sur `string`/tableau, `size()` est une méthode
  sur `ArrayList`.** Et `.length` sur `string` compte les **codepoints** tandis
  que `.byteLength` compte les octets — deux mots pour deux choses, mais le mot
  court est celui qui surprend. **Verdict : ajuster** (`size` partout, ou une
  propriété partout ; et `charCount` plutôt que `length` si on garde le mélange).

- **Un littéral de tableau ne coerçe pas en position d'argument** : `takes([1,2,3])`
  est E0001 alors que `let t : i32[] = [1,2,3]; takes(t);` marche. smalt a dû
  republier toutes ses tables de glyphes comme **fonctions** pour contourner ça
  (LIMITATIONS §2.15). **Verdict : corriger.** Le littéral a un type
  `T[N]` et le paramètre veut un `T[]` : c'est une coercition de *décrayage* que
  le compilateur fait déjà partout ailleurs (au `let`, au `return`).

- **Les alias de type ne sont pas transparents.** `type UserId = i64;` crée un
  `TypeId` propre et codegen matérialise **un struct à un champ** qui enveloppe
  la cible. Ce n'est pas un synonyme zéro-coût, et la doc le dit. **Verdict :
  ajuster** — soit rendre l'alias transparent (c'est ce que tout le monde
  attend du mot « alias »), soit le nommer `newtype`, ce qu'il est.

- **`T | null` est refusé sur un `struct` qui possède une ressource** ([`§21.8`]).
  Un `struct` portant une `string` ne peut pas être nullable, et devient un
  message d'erreur plutôt qu'une possibilité. Le bloqueur est nommé (le teardown
  conditionnel n'existe pas) et c'est un vrai bloqueur. **Verdict : manque, à
  surveiller** — mais le diagnostic est bon, donc ça coûte peu en attendant.

### Les opérateurs

**Ce qui marche bien :** la table est complète (y compris `??=`, `&&=`, `||=`,
`>>>=`, `++`/`--`), les littéraux acceptent `0xFF` / `0b1010_0011` / `0o17` /
`1_000_000`, les affectations composées **évaluent leur cible une fois**
(`a[f()] += 1` n'appelle `f` qu'une fois — c'est une propriété définie, pas une
optimisation), et le compilateur **recolle** les deux évaluations quand il peut
prouver que c'est indistinguable.

**`?` appartient désormais à l'absence.** Le postfixe `?` de propagation d'erreur
a été **retiré** : il ne faisait rien (sema l'effaçait — le `!` de la signature
est le seul contrat) et il coûtait une paire de parenthèses dès qu'on
l'enchaînait (`(read()?) + 1`), à cause de l'ambiguïté avec le ternaire. Les
trois formes qui restent — `c ? a : b` (ternaire), `x ?? d` (coalescence),
`x?.f` (navigation sûre) — n'ont plus d'ambiguïté de grammaire : `read()?` est
une erreur de parse nommée (« `?` does not propagate a failure — it is the
absence operator »), pas une propagation silencieuse.

**`!` porte deux sens** : NON logique, et *error set* dans le type de retour.
`fn f() : i32 ! E` ne prête pas à confusion en pratique (le contexte est
totalement différent), mais `x !is T` (test de type négatif) côtoie `x ! E` dans
le même fichier. **Verdict : garder**, c'est lisible.

**Pas de surcharge d'opérateurs** ([`§77`], rouge). C'est le plus gros manque
d'ergonomie du langage pour du calcul, et smalt le subit directement
(LIMITATIONS §2.4) : `Vec3`, `Mat4`, `Quat` s'écrivent `a.plus(b)`,
`m.times(v)`, `a.cross(b)`. Le bloqueur est nommé et sérieux : la résolution de
surcharge **ne détecte aucune ambiguïté** ([`§5.12`]), donc livrer la surcharge
au-dessus donne des appels silencieusement mal résolus. **Verdict : chantier**,
mais c'est celui qui rapprocherait le plus le langage de sa promesse.

**Division par zéro.** Un diviseur littéral nul est E0019, un diviseur runtime
nul **piège** — y compris en flottant, qui ne produit donc jamais `±Inf`/`NaN`.
C'est cohérent avec « l'erreur est une donnée », mais ça retire une propriété
IEEE à laquelle un développeur numérique s'attend, et smalt doit garder chaque
diviseur non nul par construction (LIMITATIONS §2.13). **Verdict : garder mais
documenter comme un choix, pas comme une évidence** — c'est un pari, et la
cible « bas niveau / SIMD » le rend discutable.

### Contrôle de flux

**Ce qui marche bien :** `match` en expression, `for (x of 0..n)` /
`for (x of 0..=n)`, l'équivalence de `for (v of xs)` avec la forme indexée
*comme définition* (donc la sémantique d'ownership des éléments suit), `defer`
**block-scoped** et ordonné LIFO avec le nettoyage du compilateur,
`try (r : T = init)` qui abaisse exactement vers `let` + `defer`.

**Ce qui coûte :**

- **Pas de bloc porteur de valeur** ([`§71`]). Donc : pas d'`if`-expression, pas
  d'`unsafe`-expression (`let h = unsafe { … };` est une erreur de syntaxe), pas
  de `let x = match … { }` — non, ça marche — mais pas non plus
  `let x = if (c) { a } else { b };`. Le ternaire `?:` couvre le scalaire et
  **rien d'autre**. Un développeur TS/Kotlin/Rust bute sur ce mur trois fois par
  jour, parce que c'est le geste.
  **Verdict : manque, gros.** Le bloqueur est nommé et c'est le bon : un
  *tail-store* transfère la propriété, et `drop_insertion` n'a pas la forme.
  C'est un chantier, pas une ligne de grammaire.

- **Pas de label de boucle.** `StatementKind::Break` ne porte pas de label
  (vérifié : `crates/0-base/axle_ast/src/statement.rs`), et la doc le dit
  sans le déplorer (« nested loops are swallowed by the inner-most »). Donc
  sortir d'une double boucle se fait avec un booléen sentinelle ou une fonction
  extraite. **Verdict : manque, pas cher.** Une case dans l'AST, un champ dans
  le HIR, un label LLVM. C'est le meilleur rapport bénéfice/coût de la liste.

- **`for` ne prend qu'un range ou un tableau** (E0517). Pas de `string`, pas de
  collection, pas de conteneur utilisateur. C'est le manque n°2 de la revue —
  voir [`03-ce-qui-manque.md`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md).

- **`do { } while` existe** mais la doc le mentionne une fois, dans une liste.
  C'est cohérent avec l'ensemble, rien à redire.

### Classes et héritage

**Le point dur : il n'y a pas de vtable.** Une méthode qui redéfinit celle de sa
base est résolue sur le **type statique du récepteur**, à la compilation. Donc :

```axle
class Biome { fn surface(self) : i32 { return 0; } }
class Dirt : Biome { fn surface(self) : i32 { return 1; } }

fn f(b : Biome) : i32 { return b.surface(); }   // → 0, même sur un Dirt
```

Pour retrouver du polymorphisme, il faut soit un `trait` (dispatch RTTI), soit
un test `is` + narrowing. C'est un choix assumé (« for a base that supplies
shared state and a default body that subclasses override, a plain `class`
suffices »), et il est cohérent avec la performance. Mais **il contredit
frontalement l'attente d'un développeur Kotlin/TS**, qui écrira `class Chien :
Animal` + `override` et n'aura **aucun signal** que ça ne dispatche pas
dynamiquement — le code compile, tourne, et appelle la mauvaise méthode.

**Verdict : manque de signal.** Au minimum, un avertissement quand une méthode
surcharge une méthode de base **et** qu'un récepteur de type base reçoit
l'appel. Mieux : `override` obligatoire, ou un mot qui marque la non-virtualité.
Le `dyn Trait` qui n'est qu'un « clarity marker » au-dessus du même RTTI
n'aide pas : il promet une distinction qui n'existe pas encore.

**`is` / `!is` + narrowing + `as`.** Le narrowing est *flow-scoped* et correct
(il tombe si le binding est réassigné). Le downcast `as` est refusé sans `is`
préalable — « il n'y a pas de downcast non vérifié ». C'est **mieux que Java et
que TS** (`as` y est toujours permis). Bon design à conserver.

**La surcharge de constructeur existe désormais** : une `class` peut déclarer
plusieurs `constructor`s, et `new C(args)` / `super(args)` choisissent par
arité puis par type d'argument (un argument que le compilateur élargirait
atteint plusieurs candidats : c'est **E0774**, refusé plutôt que résolu par
ordre de déclaration). Le motif *options record*
(`platform.open(WindowDesc { title: "game", w: 1280, h: 720, resizable: true })`)
reste bon — il se lit, il a des défauts par champ, il grandit sans casser les
appelants — mais il n'est plus la seule issue pour un type qui veut deux
chemins de construction.

### Structs

Rien à redire côté syntaxe : défauts par champ, `..base` évalué une fois, *field
shorthand*, littéral vide, méthodes intrinsèques et fonctions associées. Les
garde-fous sont nets (« un littéral nomme tous les champs », E0743 ; nommer deux
fois, E0744 ; `..base` d'un autre type, E0747 ; un défaut non constant, E0760).

Une méthode de `struct` **se résout sur tout le corps** : un appel à une méthode
sœur déclarée plus bas compile (elle était, à l'époque de la rédaction, un
`E0006: expected 0, found 3` trompeur ; c'est corrigé).

`@derive` sur un `struct` est refusé proprement — `E0012: @derive does not apply
to a struct`. *(J'avais écrit le contraire, sur la foi du parser ; c'est faux, et
la leçon sur les sources non-compilateur est conservée en
[`05`](LANGUAGE_REVIEW_05_DOC_CODE_2026-10-14.md).)*

### Enums et `match`

Rien à redire sur le cœur. Les patterns couvrent les littéraux (entier, bool,
char, string, null), les ranges (entiers et caractères), `_`, les bindings, les
gardes, les or-patterns, les variantes avec déstructuration du payload, et la
déstructuration de `class`. La comparaison de `string` passe par le contenu (pas
l'identité des pointeurs), et `match` sur un `string | null` garde le test de
présence. Le pattern constant (`match c { SPACE => … }` quand `SPACE` est un
`const` de fichier) est une jolie résolution d'ambiguïté, et la règle est
énoncée sans exception (« tout autre identifiant bind »).

**Ce qui manque :**

- **Pas de motif de tuple, pas de motif de flottant** ([`§112`]). Le bloqueur du
  flottant est *intellectuellement honnête* (`-0.0 == 0.0` est vrai,
  `NaN == NaN` est faux : quel `==` ?), et le stdlib lui-même tranche de deux
  façons incompatibles — donc c'est un vrai problème, pas une omission. Mais le
  motif de **tuple** n'a, lui, qu'un bloqueur d'exhaustivité, et l'absence se
  paie à chaque `let (a, b) = f(); match a { … }`.
- **Pas de `match` total sur une hiérarchie de classes** ([`§5.6`]) : pas de
  `sealed`, donc pas d'arms exhaustifs sur des sous-classes. Sur un langage qui
  promeut l'`enum` et refuse la vtable, c'est une vraie asymétrie.

*(Un motif de `struct` sur une scrutinee valeur était une erreur interne de
codegen ; c'est désormais **E0776**. Une erreur interne pour un programme
accepté était le bug le plus cher de la liste, et il a été retiré.)*

### Traits et génériques

`trait` est le seul contrat (pas d'`interface`, vérifié : `interface` lexe comme
identifiant ordinaire), avec corps par défaut, `impl Self` pour équiper un type
qu'on ne possède pas, et `when T : Bound` pour un groupe de méthodes
conditionnel. Les bornes `<T : A + B>` sont vérifiées au site d'instanciation.
Tout est **monomorphisé** (chaque argument de type produit son instance), donc
pas d'effacement, pas de boxe.

**Ce qui manque :**

- **`dyn Trait` n'est qu'un marqueur** : il résout vers le même type trait et le
  même dispatch RTTI. Pas de vrai *fat pointer*. La doc l'assume (« the real
  fat-pointer representation is a later phase ; today it is a clarity marker »).
  **Verdict : à finir ou à retirer.** Un mot qui promet une distinction et n'en
  livre aucune est plus coûteux que son absence.
- **Un trait générique ne lie pas ses arguments de type** ([`§116`]) : donc
  `class C : Iterator<i32>` perd le `i32`, `next` revient en `TypeParam(0)` non
  lié, et un implémenteur réel est **rejeté**. Corollaire : `Iterator`,
  `Collection`, `List`, `Map`, `Set` sont déclarés dans le stdlib et **n'ont
  aucun implémenteur**. Ce sont des contrats décoratifs. C'est le même sujet que
  le manque d'itération du `for`.
- **`@derive` n'existe que sur une classe concrète** — refusé proprement (E0012)
  sur un `struct`, un `enum`, une `fn` et une `exception`, et refusé sur une
  classe générique. Donc `Vec3`, `Mat4`, `Rect` de smalt — tous des types
  valeur — n'ont pas de `equals` dérivé, seulement écrit à la main ou absent.
  Le manque est réel (voir [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md)), le diagnostic ne l'est
  pas.

### Exceptions

Déjà couvert en tête et en [`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md). Deux détails de finition :

- **`throw NotFound(path)` construit *et* jette**, sans `new`, et `throw new
  X()` est une erreur. C'est concis, mais c'est une **magie positionnelle** : la
  même expression `NotFound(path)` est une construction dans un `let` et une
  construction + abandon dans un `throw`. Défendable (le contexte est explicite)
  mais à noter.
- **Pas d'`assert` au runtime.** Le stdlib a `checks::requireTrue` (qui **jette**
  `IllegalArgumentException`) et l'abandon dur passe par
  `std::ffi::runtime::panicMsg` — un `extern "C" fn` déclaré dans un module
  `ffi/`. Pour une assertion de programme, la voie recommandée traverse donc un
  module FFI. **Verdict : manque, pas cher** (voir
  [`02-nomenclature-et-chemins.md`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#les-chemins-à-raccourcir)).

### Modules et FFI

`use` fait trois choses avec une seule syntaxe — un symbole, une liste entre
accolades, ou un module — et **c'est la liste des modules du stdlib qui tranche**
(`use std::io;` vs `use std::io::File;` diffèrent seulement par le dernier
segment). Astucieux, mais le lecteur ne peut pas savoir sans la liste.

Le **chemin court** (`use std::math;` pour `std/numeric/math`) est dérivé d'une
règle, pas d'une table (« le module dont le dernier segment correspond, et
seulement s'il est unique »). Bonne règle — un nouveau module en hérite sans
ligne à ajouter — mais l'ambiguïté est **silencieuse** : `std::time` (le module)
et `std/time/datetime` coexistent, et `use std::core;` ne dit pas au lecteur ce
qu'il a pris.

**Pas de glob** (`use std::collections::*;` ne parse pas). C'est défendable
(diff lisible, grep plus rapide), mais un dossier de modules avec une
convention « importe le module pour ses fonctions libres, importe le symbole pour
un type » demande de connaître la forme de chaque nom avant de l'écrire.
Conséquence pratique mesurée : **le concept-index lui-même a deux entrées
séparées** pour expliquer « tu veux un type → importe le nom / tu veux une
fonction → importe le module ».

**FFI :** `extern "C" struct` + `@layout(packed)` + `sizeof`/`offsetof` +
`extern "C" fn` + `@link(symbol = …)` + `extern "C" from "lib" { … }` +
pointeurs de fonction fins avec `null` par défaut. C'est **complet, cohérent
(un seul marqueur `extern "<abi>"`, appliqué en 5 positions) et bien meilleur que
ce que Rust exige** pour le même travail. Le seul défaut est un silence :

> **Un appel `extern "C"` hors `unsafe` compile** ([`§72`]). Le gate `unsafe`
> couvre le *déréférencement* de `ptr<T>`, les casts `i64 ↔ ptr<T>` et les casts
> `ptr ↔ pointeur de fonction fin` (E0707), pas l'appel étranger. C'est un trou
> de **promesse**, pas de sûreté (l'appel est déclaré, typé, et le compilateur en
> connaît la signature). **Verdict : trancher et écrire.** Un `extern "C" fn` est
> une frontière où l'invariant peut mourir ; soit on le gate, soit on écrit noir
> sur blanc qu'il ne l'est pas.

### Concurrence et closures

`Future<T>` est le handle unique depuis la 0.16, avec un seul verbe `await`, et
`Thread` pour un thread OS consommé par `.join()`. Le mauvais verbe est E0719
dans les deux sens. `spawn` prend **un appel de fonction, jamais un bloc**.
`.isAlive()` est une lecture non consommatrice, `t.timeout(ms)` une attente
bornée. C'est un modèle très propre, et plus simple que le `Promise`/`async`/
`await` de JS **plus** le `Worker`/`SharedArrayBuffer`.

**Ce qui coûte :**

- **Les captures de closure sont minuscules** : un scalaire par valeur, ou un
  `Shared<T>`. Refusés : une valeur possédante (E0731), écrire dans une capture
  (E0733), une closure capturante vers `spawn` ou vivant à travers un `await`
  (E0734), un paramètre non typé sans contexte (E0730), `async (…) => …`, une
  closure référençant `self`, une closure capturante imbriquée (E0700). En
  pratique, **une closure Axle ne peut pas capturer l'objet sur lequel elle
  travaille**, ce qui est le cas d'usage n°1 d'une closure. C'est le plus grand
  écart avec TypeScript de toute cette revue, après l'itération.
  **Verdict : manque, gros.**
- **`spawn` n'accepte pas de closure capturante** — donc le parallélisme réel
  passe par des fonctions libres + un argument `Shared<T>` (motif que smalt
  documente : `spawn mixerLoop(mixer)` + `mixer.requestStop()` + `audio.join()`).
  Ça marche, mais ça impose de hisser à la main ce qu'une closure ferait.
- **`Thread` n'est pas dans le prelude** alors que `Future` l'est. Asymétrie
  gratuite : `use std::concurrent::Thread;` à chaque fichier.

---

## (A) Les bugs de surface

Il n'en reste qu'un, les autres ayant été corrigés depuis la rédaction (voir le
récapitulatif du [README](LANGUAGE_REVIEW_2026-10-14.md#verdict-global)).

### `const X : u32 = 7;` au niveau fichier est refusé

Vérifié et documenté ([`§20`]) : `eval_int_literal` n'a de bras que pour
`I8`/`I16`/`I32`/`I64` et `ty_name` ne sait nommer aucun non-signé, donc le
diagnostic est même *faux* :

> `Top-level global 'SEED' is declared 'value' but its initializer is 'integer'`

(`u8`, `u32`, `u64` ; `i64` passe ; le **même `const` en local est accepté**.)
Pour un langage qui livre les quatre largeurs non-signées depuis longtemps,
c'est un trou net dans la surface. **Correctif : deux bras dans un `match`.**

---

## Le coût en frappe, mesuré sur smalt

| Mesure | Valeur | Ce que ça dit |
|---|---|---|
| Marqueurs de visibilité | 1 544 | dont **586 restrictions explicites** (491 `pub(crate)`, 95 `pub(file)`) |
| Blocs `unsafe` | 174 | tous confinés au bord OS + `kernel/raw` + `io/bmp` |
| Déclarations `extern "C"` | 107 | aucun binding, aucune couche C |
| Signatures avec `! E` | 12 | la non-silence **ne coûte pas cher** quand le code ne jette pas |
| `for (… of 0..…)` | 79 | **la taxe de l'absence d'itérateur** |
| `hasNext()` / `next()` manuels | 12 | même taxe, sur les files d'événements |

La ligne qui porte la revue : **79 boucles indexées** là où TS écrirait
`for (const xs of list)`.

---

## Verdict de ce fichier, en cinq lignes

1. Le noyau (erreurs typées, mémoire inférée, `struct`/`class`, `enum`/`match`,
   ports, FFI) est **au-dessus de TS** et ne doit pas bouger.
2. Le confort casse sur **l'itération**, **les blocs-valeurs**, **les captures
   de closure** et **les opérateurs** — quatre manques, dont trois sont en
   chantier identifié.
3. Le `?` postfixe a été retiré : le site d'appel n'a plus de marqueur, et le
   `!` de la signature reprend seul le rôle de contrat.
4. La **verbosité de visibilité** (défaut au fichier) est la seule friction qui
   coûte à *chaque* fichier d'une bibliothèque.
5. La **casse des renommages** (0.16, 0.17) est le seul point où le langage
   trahit son utilisateur — voir [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md).
