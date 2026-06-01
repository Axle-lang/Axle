# Axle — Rapport de cohérence syntaxique & proposition de syntaxe définitive

> Cible : faire d'Axle un langage à l'identité claire (Rust/TS-shaped, zéro-GC, exceptions vérifiées) en supprimant les doublons hérités de Java/C et en figeant *une seule* façon d'écrire chaque chose.

---

## 0. Constat général

Axle a une vraie idée directrice forte : **« ergonomie TypeScript, perf Rust, zéro GC »**. Le problème n'est pas le cœur du langage — il est très bon — mais la **sédimentation** : au fil du dev, trois familles syntaxiques se sont superposées sans qu'on en retire jamais une.

| Famille | Ce qu'elle a apporté | Statut idéal |
|---|---|---|
| **Rust/TS** (`fn`, `let`/`const`, `: T`, `match`, `as`, `..`/`..=`, `i32`, `own`) | l'identité d'Axle | **à garder, c'est la colonne vertébrale** |
| **Java** (`throw new`, `throws`, `try/catch/finally`, `switch/case`, `synchronized`, `public/private/protected`, `interface`/`implements`, `extends`, `final`, `volatile`, `Type.VARIANT`) | OOP + exceptions + concurrence | **à trier : garder la sémantique, réécrire la surface** |
| **C** (`T name()` type-first, `++`/`--`, `*deref`/`&addr`, `do/while`, `switch`) | bas niveau / FFI | **trié : type-first + `switch` retirés ; `++`/`--` + `do/while` GARDÉS ; `*`/`&`/`malloc` à confiner sous `unsafe`** |

Le symptôme mesurable : sur **382 fichiers `.axle`** de tes tests, des pans entiers de la grammaire ont **0 usage réel**.

### Surface morte mesurée (hors commentaires & `compile_fail`)

| Construction | Présente dans la grammaire | Usage réel dans les samples |
|---|---|---|
| `switch / case / default` | ✅ | **0** → **RETIRÉ ✅** (`match` la remplace : 23 fichiers) |
| `do { } while` | ✅ | **0** — **GARDÉ** (décision : utile) |
| ternaire `cond ? a : b` | ✅ | **0** — **GARDÉ** (décision) |
| `interface` / `implements` | ✅ (documenté dans le tour !) | **0** |
| `T name()` (fonction type-first C-style) | ✅ | **0** (tous utilisent `fn name() : T`) |
| `++` / `--` | ✅ | **0–1** — **GARDÉ** (décision) |
| `for` sans parenthèses | ✅ | **0** |
| `?.` (safe-nav) | ✅ | **0** |
| `??` (null-coalesce) | ✅ | **1** |
| `auto` (inférence explicite) | ✅ | **1** (jamais documenté) |
| `volatile`, `protected`, `abstract`, `inline`, `finally` | ✅ (mots réservés) | **0** — `inline` + `final`→`readonly` + `finally` **CÂBLÉS** ; `protected`/`abstract` réservés |
| `final` | ✅ | consommé puis **ignoré** (`_is_final`) |

**Conclusion :** ~30 % des mots-clés réservés ne servent à rien mais coûtent cher — ambiguïté pour le parser, charge mentale pour l'utilisateur, identifiants interdits sans raison (`final`, …).

---

## État des décisions (priment sur tout le reste du rapport)

Ce rapport est une *proposition*. Les décisions effectivement arrêtées priment — **toute ligne, au-dessus comme en dessous, qui recommande de retirer une construction marquée 🔒 GARDÉ est caduque.**

| Construction | Décision | Détail |
|---|---|---|
| type-first `T name()` + `->` (I-02/I-03) | ✅ **RETIRÉ** | commit `b0b28dc3` — seule forme : `fn name() : T` |
| `switch`/`case`/`default` (I-07) | ✅ **RETIRÉ** | commit `5251bce4` — `match` est la seule construction à cas |
| `do-while` (I-08) | 🔒 **GARDÉ** | boucle à condition terminale — vraie utilité |
| ternaire `cond ? a : b` (I-07) | 🔒 **GARDÉ** | `match`/`if` sont des alternatives, pas des remplaçants imposés |
| `++` / `--` (I-16) | 🔒 **GARDÉ** | incrément / décrément conservés |
| `inline` (mot-clé fn, I-09) | ✅ **CÂBLÉ** | commit `c68a5523` — `inline fn` → hint LLVM `inlinehint` (escalade ≥ `Hint` dans `inline_decision`) |
| `final`→`readonly` (champ, I-09) | ✅ **CÂBLÉ** | commit `0644261a` — champ `readonly` : assignable seulement dans le ctor (E0004 sinon) |
| `catch (X e)` → `catch e : X` (I-01/§3) | ✅ **CÂBLÉ** | forme name-first (cohérente avec `let x : T`) ; ~18 samples migrés ; ancienne forme C-style rejetée |
| multi-catch `catch e : X \| Y` (§3) | ✅ **CÂBLÉ** | une clause attrape plusieurs types ; le dispatch unit les id-sets de chaque membre ; la variable est liée à `Exception` (base commune) en multi |
| `exception Name { … }` (§4.6bis) | ✅ **CÂBLÉ** | mot-clé `exception` ; **grammaire de corps de classe** (champs + `constructor`), pas de raccourci `(params)` ; `extends` (exception→exception) ; un ctor dérivé appelle `super(message)` (1re instruction) ; base `Exception` ne porte que `message` (`code` = champ user) ; désucre en `class … extends Exception` (sema/codegen inchangés) |
| `throw new X()` → `throw X(args)` (§3) | ✅ **CÂBLÉ** | throw-only canonique : un appel d'un nom de classe-exception en position throw construit+lance ; `throw new X()` rejeté (E0001) ; tous les `throw new` migrés (samples + stdlib + docs) |
| interdire `class X extends Exception` (§4.6bis) | ✅ **CÂBLÉ** | un `class` user étendant `Exception` (ou une sous-classe) → E0001 ; flag `is_exception` sur `ClassDecl` exempte la forme `exception` désucrée ; racines (`Throwable`/`Error`/`Object`) non concernées ; **stdlib `lang.axle` (~20 feuilles) + ~14 samples + invariants migrés** vers `exception` |
| `finally` (try/catch) | ✅ **CÂBLÉ** | nettoyage exécuté sur **tous** les chemins (normal / catch / rethrow / return / break / continue) ; `try { } finally { }` sans catch légal ; throw checked dans `finally` = E0005 ; un `finally` qui sort abruptement supersède le transfert en vol |
| `protected` / `abstract` | 🔒 **réservés** | câblés/planifiés (PROP-040 visibilité, PROP-011 abstract) |
| `auto`, `volatile`, `for` C-style, `for` sans parens, Lots 2–4 | ⏳ **ouvert** | non tranché — au cas par cas |

---

## 1. Les 18 incohérences à corriger

Classées par gravité (impact sur l'identité du langage × fréquence).

### 🔴 Gravité haute — touchent l'identité et la lisibilité quotidienne

#### I-01 — Les exceptions sont du Java pur au milieu d'un langage Rust/TS
C'est ton point de départ, et tu as raison. Aujourd'hui :
```axle
fn raise_io() : void throws IOException {
    throw new IOException()          // Java : "throw" + "new"
}
try { raise_io() } catch (IOException e) { ... }   // Java : catch (Type var)
```
Trois choses jurent :
1. `throw new X()` — le `new` est un mot Java ; ailleurs Axle construit aussi avec `new`, mais une exception levée n'a pas le « ton » d'une allocation.
2. `catch (IOException e)` — l'ordre `(Type variable)` est du C++/Java ; tout le reste d'Axle met **le nom d'abord, le type ensuite** (`e : IOException`).
3. `throws X, Y` accolé à la signature ressemble à une rallonge Java, pas à une partie typée du contrat.

→ Traité en détail **section 3** (c'est le cœur de ta demande).

#### I-02 — Deux syntaxes de fonction concurrentes
Le parser accepte **les deux** :
```axle
fn add(a : i32, b : i32) : i32 { ... }   // fn-first (Rust/TS)  → 100 % des samples
i32 add(a : i32, b : i32) { ... }        // type-first (C/Java) →   0 % des samples
```
La forme type-first n'apporte rien, complique `is_function_declaration()` (heuristique de lookahead spéculatif qui doit deviner « fonction vs variable »), et casse l'uniformité.
→ **Supprimer entièrement la forme type-first.**

#### I-03 — Deux marqueurs de type de retour : `:` et `->`
```axle
fn f() : i32 { ... }     // dominant
fn f() -> i32 { ... }    // 3 fichiers
```
Avoir les deux est un classique « on n'a jamais tranché ». Comme Axle utilise déjà `:` partout pour les annotations de type (`let x : i32`, `a : i32` en paramètre, `field : T`), **`:` est le choix cohérent**. `->` doit disparaître (ou être réservé aux types de fonction/closures si tu en veux un jour, mais alors *uniquement* là).

#### I-04 — Séparateur de champ optionnel ET libre
`parse_field_separator()` avale `,` **ou** `;` **ou** rien. Donc ces trois écritures coexistent dans ta base :
```axle
class A { x: i32, y: i32 }      // virgules
class B { x: i32; y: i32; }     // points-virgules
class C { x: i32  y: i32 }      // rien
```
→ **Choisir un seul séparateur, le rendre obligatoire.** Recommandation : **virgule** (cohérent avec les params, les enums, les tuples, les struct-literals). Le `;` interne aux classes évoque Java/C++.

#### I-05 — Deux syntaxes de déclaration de champ + visibilité non appliquée
```axle
value: i32,                 // sans modificateur → défaut = private (dit le parser)
public value : i32;         // avec modificateur + ;
```
Or les samples lisent `c.value` **depuis l'extérieur** de la classe alors que le défaut serait `private`. La visibilité **n'est donc pas vérifiée** par sema — elle est purement décorative aujourd'hui. C'est le pire des cas : un mot-clé qui ment.
→ Soit on applique vraiment la visibilité, soit on la retire. Voir **section 2 (modèle OOP)**.

#### I-06 — Point-virgule : optionnel ici, requis là, mélangé partout
`match_token(&Token::Semicolon)` (optionnel) après la plupart des statements, mais `expect(Token::Semicolon)` (obligatoire) après un corps de `native fn`. Résultat dans les samples : un fichier met `;` partout, le suivant n'en met nulle part, parfois dans le même fichier.
→ **Trancher une règle unique** (voir section 4 : je recommande *« `;` optionnel, sauts de ligne significatifs »*, à la Go/Swift, OU `;` obligatoire — mais **pas le flou actuel**).

### 🟠 Gravité moyenne — redondances de constructions

#### I-07 — Quatre façons de brancher
`if/else`, `match`, `switch/case/default`, ternaire `?:`.
→ `switch/case/default` **RETIRÉ ✅** (commit `5251bce4`). Le **ternaire `?:` est GARDÉ** (décision) : `match`/`if` restent des alternatives, mais le ternaire reste une façon valide d'écrire un choix court (`let x = match … {}` est *une* option, pas un remplacement imposé).

#### I-08 — Cinq façons de boucler
`for (init;cond;update)` (C), `for x of range`, `for x in map`, `while`, `do-while`.
→ Garder `while`, `for … of …`, `for … in …`. Le **`do-while` est GARDÉ** (décision : boucle à condition terminale, vraie utilité). Le `for` C-style reste **ouvert** (non tranché) : si gardé pour la perf, le documenter « bas niveau », pas en égal du `for of`.

#### I-09 — Trop de modificateurs morts sur les membres
`parse_field_modifiers` lit `[visibility] [const] [volatile] [final]`, et `volatile`/`final` peuvent même apparaître dans deux ordres différents. `final` est lu puis **jeté**. `volatile`, `protected`, `abstract`, `inline` : 0 usage.
→ Décision : **câbler ce qui est utile** plutôt que retirer. `inline` **CÂBLÉ** (`c68a5523`), `final`→`readonly` **CÂBLÉ** (`0644261a`, champ vérifié) ; `finally` (bloc try/catch) à câbler ; `protected`/`abstract` réservés (PROP-040/PROP-011) ; `volatile` ouvert.

#### I-10 — `interface`/`implements` (Java) vs `impl` (Rust) vs méthodes-dans-la-classe (TS)
Trois modèles d'abstraction se chevauchent. `interface`/`implements` = 0 usage ; `impl` = 3 ; méthodes dans le corps de classe = la norme.
→ **Choisir un modèle.** Voir section 2.

#### I-11 — Inférence de type : `let x = …` ET `auto`
`let x = "Alice"` infère déjà. `auto` (→ `Inferred`) fait doublon, 1 usage, jamais documenté.
→ **Supprimer `auto`.** L'absence d'annotation = inférence, c'est tout.

### 🟡 Gravité basse — surcharges symboliques & détails

#### I-12 — Accès membre incohérent : `.` vs `::`
`.` pour champs/méthodes/statics (`Console.println`, `Config.defaults()`), `::` pour variantes d'enum (`Color::Red`) et modules (`std::lang::X`). En plus, **le tour documente `Role.ADMIN`** (avec `.`) alors que l'implémentation exige `Color::Red` (avec `::`). La doc ment.
→ Trancher : `::` pour tout ce qui est **résolution de chemin statique** (module, type, variante, méthode statique), `.` pour tout ce qui est **accès sur une instance** (champ, méthode d'instance). C'est la règle Rust, nette et apprenable. → `Color::Red`, `Config::defaults()`, `console.println()` *sur instance* mais `Console::println()` si `Console` est un module/type. **À choisir et appliquer partout, y compris dans la doc.**

#### I-13 — Le symbole `:` est surchargé 6 fois
type annotation • return type • `else` du ternaire • `case X:` • contrainte générique `<T : Bound>` • appel super `constructor(...) : super(...)`.
Supprimer ternaire (I-07) et `case` (I-07) en retire deux. Le `: super(...)` est le plus douteux : un `:` qui introduit un *appel* est surprenant.
→ Remplacer `constructor(...) : super(a, b) { }` par un `super(a, b)` **première instruction du corps** (déjà supporté comme statement !) ou par `extends Base(a, b)`-style. Voir section 2.

#### I-14 — Le symbole `|` est surchargé 3 fois
OR binaire • nullable `T | null` • or-pattern `1 | 2 | 3`. Acceptable (le contexte désambiguïse), mais `T | null` n'autorise *que* `null` à droite — ce n'est donc pas une vraie union. Soit on assume les unions (`T | U`), soit on adopte le sucre `T?` pour le nullable (TS-style) et on réserve `|` aux or-patterns/unions.
→ Recommandation : **`T?` pour nullable** (compact, familier TS, libère `|`).

#### I-15 — `mut`/`own` en préfixe mais `Shared<T>` en type — et le README contredit l'impl
Le README annonce `mut<T>`, `own<T>`, `shared<T>` (forme générique homogène). L'implémentation fait `mut p : T`, `own p : T` (préfixes) + `p : Shared<T>` (type). Trois mécanismes, deux documentations divergentes.
→ Choisir **une** présentation et aligner README + tour + parser. Voir section 2.

#### I-16 — C-isms qui contredisent la sûreté mémoire
`++`/`--`, `*deref`, `&addressof`, `malloc<T>(n)` côtoient un modèle « zéro borrow-checker mais sûr ». Les **`++`/`--` sont GARDÉS** (décision). `*`/`&`/`malloc` doivent vivre **uniquement** sous `unsafe { }` / FFI, jamais en surface idiomatique.
→ `++`/`--` conservés. Confiner `*`,`&`,`malloc`,`ptr` au domaine `unsafe` (recommandation ouverte).

#### I-17 — `new shared T()` : un mot-clé glissé dans une expression
`new shared Counter()` insère `shared` entre `new` et le type. C'est une troisième position pour `shared` (après le type `Shared<T>` et… rien). Incohérent avec « `shared` est un tier choisi par le type ».
→ Unifier : `new Shared<Counter>(…)` **ou** un constructeur dédié, mais pas un mot-clé inline.

#### I-18 — Tuple à 1 élément ambigu & `T[N]` n'accepte pas les `const`
- En **type**, `(i32)` produit un tuple à 1 élément ; en **expression**, `(x)` est un simple groupe. Asymétrie.
- Le tour et les conventions promettent que `const N` peut dimensionner `T[N]`, mais `parse_array_suffix` **rejette tout sauf un littéral entier**. La doc ment.
→ Aligner : `(T)` = groupe de type (pas tuple) ; tuple unaire = `(T,)` (Rust). Et faire accepter les `const` constantes en taille de tableau, ou retirer la promesse de la doc.

---

## 2. Décisions de fond à trancher avant la syntaxe

Trois choix de modèle commandent toute la syntaxe. Il faut les figer en premier.

### A. Modèle d'abstraction OOP — **un seul**

Tu as aujourd'hui interface/implements (Java, mort), impl (Rust, marginal) et méthodes-dans-la-classe (TS, vivant). Garde le modèle **TS/Java léger** puisque c'est lui qui vit, et range les autres :

- **Classes** : champs + constructeur + méthodes dans le corps (déjà la norme).
- **`interface`** : garde-le *seulement si* tu actives `implements` pour de vrai et que la stdlib s'en sert. Sinon, supprime-le (ne laisse pas un mot-clé documenté à 0 usage).
- **`impl` (Rust)** : supprime-le — il fait doublon avec les méthodes-dans-la-classe et brouille le message.

> Règle d'or : **un concept = un mot-clé**. Si deux mots-clés font « ajouter du comportement à un type », l'un doit mourir.

### B. Visibilité — l'appliquer ou la supprimer

Aujourd'hui `private` est le défaut *annoncé* mais *non vérifié*. Deux issues honnêtes :

1. **TS-like, vérifiée** : défaut `public`, `private`/`protected` opt-in et **réellement contrôlés par sema**. Simple, ergonomique, cohérent avec « TS-shaped ».
2. **Pas de visibilité pour l'instant** : retire `public/private/protected` jusqu'à ce que sema les applique. Mieux que de mentir.

→ Recommandation : **(1)**, défaut `public`, et brancher la vérification dans `hir_checks`.

### C. Construction & ownership — une présentation homogène

Fige **une** écriture, alignée README ⇄ tour ⇄ parser :

```axle
// Paramètres : le nom d'abord, le mode en préfixe court.
fn read   (p : Point)         : i64  { ... }   // emprunt (défaut)
fn modify (mut p : Point)     : void { ... }   // mutation en place
fn consume(own p : Point)     : void { ... }   // transfert de propriété
fn share  (p : Shared<Point>) : void { ... }   // handle compté
```

- `mut` / `own` = **préfixes** (contrat d'appel, pas un type).
- `Shared<T>` = **type** (vrai wrapper compté).
- Allocation partagée = **`new Shared<T>(…)`** (et on supprime `new shared T()`).

→ **Action doc** : réécrire le README qui annonce `mut<T>`/`own<T>`/`shared<T>` — cette forme générique n'existe pas dans le parser.

---

## 3. Le modèle d'erreurs — réponse détaillée à ta question

C'est le cœur de ta demande. Tu proposes soit une annotation `throwable(...)`, soit forcer une doc `@throws`. Voici mon analyse d'expert, puis une recommandation tranchée.

### 3.1 Le vrai problème n'est pas le mot `throw`, c'est le *mélange des registres*

Ce qui jure n'est pas un seul token, c'est que **trois registres se télescopent** sur une même feature :

| Élément actuel | Registre | Problème |
|---|---|---|
| `throws X, Y` | **type / contrat** (vérifié) | OK sur le principe, mais écrit « à la Java » |
| `throw new X()` | **expression** | `new` superflu, ton Java |
| `catch (X e)` | **liaison** | ordre `(Type nom)` inversé vs tout Axle |
| `@throws` (doc) | **documentation** (non vérifié) | fait doublon avec `throws` |

Donc avant de choisir une syntaxe, il faut décider **où vit l'information « cette fonction peut échouer »** : dans le **type** (vérifié par le compilateur) ou dans la **doc** (non vérifié) ?

### 3.2 Pourquoi tes deux propositions, telles quelles, posent problème

**Proposition A — annotation `throwable(IOException, ...)`** (ou `@throws(...)` en *annotation*, pas en doc) :
- ✅ Cohérent avec ton système d'annotations existant (`@vectorize`, `@link_name`, `@noalias`).
- ⚠️ Mais une annotation est, par culture, **optionnelle et ignorable** (ton propre doc dit : « les annotations inconnues passent en silence »). Or `throws` est aujourd'hui **vérifié (E0005)**. Mettre une info *sémantique et vérifiée* dans un emplacement *réputé optionnel* brouille le contrat. Les gens croiront pouvoir l'omettre.

**Proposition B — forcer la doc `@throws`** (style JSDoc/TS, qui documente aussi args/returns) :
- ✅ Excellent **pour la documentation** (et tu l'as déjà : `axle_doc` parse `@param`/`@throws`/`@returns`).
- ❌ Mais **la doc ne doit jamais porter de sémantique vérifiée**. Si `@throws` devient obligatoire et vérifié, ce n'est plus de la doc : c'est une annotation déguisée en commentaire. Et un commentaire `///` qui fait planter la compilation quand il manque, c'est déroutant. TS lui-même ne *vérifie* pas `@throws` — c'est purement indicatif.

> Le piège de fond : **ne pas dupliquer l'info entre le type et la doc.** Si `throws` reste dans la signature (vérifié), alors `@throws` en doc devient redondant et finira par diverger (la doc dira `IOException`, le code lèvera `ParseException`).

### 3.3 Recommandation : garder les *checked exceptions* dans le **type**, mais réécrire la surface (style Swift typed-throws)

Ton compilateur a **déjà** toute la machinerie checked (E0005, hiérarchie, dispatch, propagation, rethrow). La jeter pour passer à `Result<T,E>` serait un énorme chantier. Donc : **on garde la sémantique, on aligne la surface** sur l'esthétique Rust/TS. Le modèle le plus proche et le plus moderne est le **typed-throws de Swift 6**, qui se marie parfaitement avec un langage `: T`-annoté.

#### Signature — `throws` reste un suffixe typé du type de retour

```axle
fn divide(a : i32, b : i32) : i32 throws ArithmeticException { ... }
fn load() : Config throws ParseException, IOException { ... }
fn parse(s : string) : Node throws { ... }   // "throws" nu = peut lever (untyped)
fn pure(x : i32)  : i32 { ... }              // pas de "throws" = ne lève jamais (garanti)
```
- `throws T` = **typed throws** (vérifié, c'est ce que tu fais déjà).
- `throws` nu = autorise n'importe quelle exception (échappatoire ergonomique, utile pour prototyper).
- Absence = **fonction infaillible**, garantie par le compilateur. *C'est ça la valeur : l'information vit dans le type et est vérifiée.*

> Pourquoi garder `throws` dans la signature et **pas** en annotation/doc : parce que c'est **partie du type de la fonction**. Au même titre que `: i32`. On ne met pas le type de retour dans un commentaire ; on ne met pas l'ensemble des erreurs dans un commentaire non plus.

#### `throw` — retirer `new`, et le justifier par un mot-clé `exception`

L'exception levée n'est pas « une allocation parmi d'autres », c'est un acte de contrôle. Aligne-la sur `return` :
```axle
throw ArithmeticException("division par zéro")    // ✅ pas de "new"
```
- `throw X(args)` se lit comme `return X(args)` : un verbe de contrôle + une valeur. Cohérent.
- Le `new` reste **uniquement** pour les objets ordinaires (`new Point(1,2)`), ce qui crée d'ailleurs une distinction utile : *« `new` alloue une donnée, `throw` propage un signal »*.

> **Décision (issue de la revue)** : les exceptions ne sont plus des `class` mais une **forme de déclaration dédiée `exception`** (cf. 4.6bis). C'est ce qui *justifie structurellement* l'absence de `new` : une exception n'est pas une donnée que l'utilisateur alloue, c'est un type spécial du langage. Conséquence : la règle sema « throw-must-extend-Exception » (vérifiée tardivement aujourd'hui) devient un **invariant garanti par construction**, et `catch e : T` peut rejeter à la compilation tout `T` qui n'est pas une `exception`.

#### `catch` — mettre le nom d'abord (comme tout Axle)

```axle
try {
    return divide(10, 0)
} catch e : ArithmeticException {
    return -1
} catch e : IOException {
    return -1
}
```
- `catch e : Type` met le **nom avant le type**, exactement comme `let e : Type`, `p : Point`, `field : T`. Plus aucun `(Type nom)` à la C++.
- Multi-catch type-union possible : `catch e : ParseException | IOException { ... }` (réutilise `|`).

#### Propagation au site d'appel — rendre l'échec **visible** (le gros gain ergonomique)

Aujourd'hui un appel qui peut lever est invisible : `r = mayThrow();` ressemble à un appel ordinaire. Swift et Rust forcent un marqueur au site d'appel, ce qui rend le flux d'erreur lisible. Deux options :

```axle
// Option 1 — "try" préfixe (Swift) : explicite, zéro nouveau symbole
let cfg = try load()

// Option 2 — "!" suffixe (compact) : "ce ! peut exploser"
let cfg = load()!
```
→ Recommandation : **Option 1 (`try expr`)**. Elle réutilise le mot-clé existant, se lit en français (« essaie de charger »), et ne crée pas de collision avec un `!` qui voudrait dire « not-null assert » par ailleurs.

#### Le sucre `?` pour propager (optionnel, plus tard)

Si tu veux un jour le confort Rust :
```axle
fn load() : Config throws IOException {
    let text = readFile("/etc/app.conf")?    // propage l'IOException au caller
    return parse(text)?
}
```
`expr?` = « propage si ça lève, sinon continue ». À n'introduire **que si** `try expr` est déjà là, comme raccourci — pas comme troisième mécanisme.

### 3.4 Et la doc `@throws` alors ? — oui, mais cantonnée à la *documentation*

Tu **gardes** `@throws` / `@param` / `@returns` (tu les as déjà dans `axle_doc`) pour la **prose de documentation** uniquement, jamais comme source de vérité sémantique :

```axle
/// Charge la configuration depuis le disque.
///
/// @param path   chemin absolu du fichier `.conf`
/// @returns      la configuration validée
/// @throws IOException    si le fichier est absent ou illisible
fn load(path : string) : Config throws IOException { ... }
```

R�gle de cohérence à ajouter dans `axle_doc` (lint, pas erreur) :
- **W-DOC-01** : si `@throws T` est documenté mais `T` n'est pas dans la clause `throws` de la signature → *warning* (la doc diverge du contrat).
- **W-DOC-02** : si un `@param x` ne correspond à aucun paramètre → *warning*.

Ainsi la **signature reste la seule source de vérité vérifiée**, et la doc reste de la doc — mais une doc qu'on peut *lint-er contre* le type. Tu obtiens le meilleur des deux mondes que tu cherchais, sans duplication sémantique.

### 3.5 Résumé du modèle d'erreurs recommandé

| Aspect | Avant (Java) | Après (Axle définitif) |
|---|---|---|
| Déclarer | `throws X, Y` | `throws X, Y` *(inchangé : c'est du type, et c'est bien)* |
| Infaillible | implicite | **absence de `throws` = garanti sans erreur** |
| Déclarer le type | `class X extends Exception` | `exception X { ... }` (dérive d'`Exception` implicitement) |
| Lever | `throw new X()` | `throw X(args)` (pas de `new` — `X` est une `exception`) |
| Attraper | `catch (X e) {}` | `catch e : X {}` (nom d'abord) |
| Multi-catch | clauses répétées | `catch e : X | Y {}` |
| Appeler | `r = f()` (invisible) | `let r = try f()` (visible) |
| Propager (sucre) | — | `f()?` *(optionnel, phase 2)* |
| Documenter | `@throws` mélangé | `@throws` **doc-only**, lint-é contre la signature |

> Alternative honnête : si tu préfères l'**identité Rust pure**, le modèle `Result<T, E>` + `?` est l'autre choix défendable. Mais il invalide toute ta machinerie checked-exceptions et la hiérarchie `Exception` de la stdlib. Vu l'investissement déjà fait, **le typed-throws ci-dessus est le meilleur rapport cohérence/coût.**

---

## 4. La syntaxe définitive — référence complète

Cette section est la **spécification cible**. Chaque construction a *une seule* forme. Ce qui est barré est supprimé.

### 4.1 Principes directeurs (les règles dont tout découle)

1. **Un concept = une syntaxe.** Jamais deux façons d'écrire la même chose.
2. **Nom avant type, toujours :** `x : T` (locals, params, champs, `catch`, ressources). Plus aucun `(Type nom)`.
3. **`:` = annotation de type** (et rien d'autre une fois ternaire/`case`/`super` retirés).
4. **`.` = accès sur instance ; `::` = résolution statique** (module, type, variante, méthode statique).
5. **Mot-clé de contrôle + valeur :** `return x`, `throw x`, `try x` se lisent pareil.
6. **`new` alloue une donnée ; `throw` propage un signal.** Deux verbes, deux intentions.
7. **Le bas niveau vit sous `unsafe` / FFI**, jamais en surface idiomatique.
8. **Sauts de ligne significatifs, `;` optionnel** (voir 4.9) — une seule règle, appliquée partout.

### 4.2 Déclarations de haut niveau

```axle
use std::collections::ArrayList                 // import (un symbole par ligne)
use std::collections::ArrayList as List         // alias
use std::collections::{ ArrayList, HashMap }    // groupe

const MAX_LINES : i32 = 1000                     // constante de module

fn add(a : i32, b : i32) : i32 {                 // fonction libre — fn-first UNIQUEMENT
    return a + b
}
```
- ❌ Supprimé : `i32 add(...)` (type-first), `fn add() -> i32` (`->`).
- `const` au niveau module pour les constantes ; `let` interdit au top-level.

### 4.3 Types

```axle
i8 i16 i32 i64        // entiers signés
f32 f64               // flottants
boolean               // true / false
char                  // code-point UTF-32
string                // UTF-8 immuable, compté
void                  // position-statement uniquement

T[N]                  // tableau fixe (N = littéral OU const entière — à corriger, cf I-18)
T[]                   // tableau dynamique
T?                    // nullable  (REMPLACE  T | null )
(T, U)                // tuple (≥ 2 éléments) ; (T) = simple groupe ; (T,) = tuple unaire
Shared<T>             // handle compté
Future<T>             // résultat de `spawn`
ptr<T> / ptr          // pointeur brut — RÉSERVÉ à unsafe/FFI
```
- ❌ Supprimé : `auto` (l'absence d'annotation infère déjà), `T | null` (→ `T?`).
- Le nullable compact `T?` libère `|` pour les unions de `catch` et les or-patterns.

### 4.4 Variables

```axle
let count : i32 = 0          // réassignable
count = 1                    // ok
let name = "Alice"           // type inféré → string

const PI = 3.14159           // immuable ; réassignation = E0004
```
Un seul couple `let` (mutable) / `const` (immuable). Pas de `mut` sur les locals — `mut` ne sert qu'aux **paramètres** (contrat d'appel).

### 4.5 Fonctions, paramètres, ownership

```axle
fn read   (p : Point)         : i64  { ... }   // emprunt (défaut)
fn modify (mut p : Point)     : void { ... }   // mutation en place
fn consume(own p : Point)     : void { ... }   // transfert
fn share  (p : Shared<Point>) : void { ... }   // handle compté

@noalias fn sum(@noalias a : Buf, @noalias b : Buf) : i32 { ... }  // hint LLVM
```
- `mut` / `own` : préfixes de paramètre (contrat). `Shared<T>` : type.
- ❌ Supprimé : la forme `mut<T>`/`own<T>`/`shared<T>` du README (n'existe pas dans le parser — aligner la doc).

### 4.6 Classes (le seul modèle OOP)

```axle
class User extends Entity {                 // héritage simple
    id   : i64,                             // champs — séparateur = VIRGULE obligatoire
    name : string,
    private role : Role,                    // visibilité RÉELLEMENT vérifiée (défaut public)

    constructor(id : i64, name : string, role : Role) {
        super(id)                           // appel super = 1re instruction (PLUS de `: super(...)`)
        this.id = id
        this.name = name
        this.role = role
    }

    fn isAdmin() : boolean {                // méthode d'instance
        return this.role == Role::ADMIN     // variante d'enum via `::`
    }

    static fn anonymous() : User { ... }    // méthode statique → appelée User::anonymous()
}
```
- ❌ Supprimé : `interface`/`implements` (sauf si tu actives la vérif et que la stdlib s'en sert), `impl` blocks, le `: super(...)` après la parenthèse, le séparateur `;`/absent entre champs, `final`/`volatile`/`abstract` tant qu'ils n'ont pas de sémantique.
- Ordre conventionnel : champs → constructeur(s) → méthodes.

### 4.6bis Exceptions — forme de déclaration dédiée

Les exceptions ne sont **pas** des classes ordinaires : elles ont leur propre mot-clé `exception`. La grammaire du corps est **exactement celle d'une `class`** (champs + `constructor` + méthodes) — il n'y a **pas** de raccourci `(params)` dans l'en-tête. La seule différence avec `class` : le mot-clé, et un `extends Exception` implicite.

```axle
exception AppError {                         // dérive d'`Exception` IMPLICITEMENT
    constructor(message : string) {
        super(message);                      // base `Exception` ne porte que `message`
    }
}

exception BadInput extends AppError {        // sous-classe une autre exception
    detail : i32,                            // champ propre
    constructor(message : string, detail : i32) {
        super(message);                      // 1re instruction : forwarde au parent
        this.detail = detail;
    }
}

exception NotFound extends AppError { }      // n'ajoute rien, pas de constructeur → throw NotFound()
```
Règles :
- **Grammaire de corps de classe** : champs déclarés dans le corps, `constructor(...)` explicite. Pas de raccourci `exception X(params)`.
- **`message` est le seul champ de base** porté par `Exception` ; un `code` (ou tout autre canal) est un **champ déclaré par l'exception qui en a besoin**, jamais un concept de base.
- **`super(message)` first** : toute exception qui déclare un `constructor` appelle `super(message)` comme 1re instruction (forwarde le message à la base). On ne réaffecte jamais `this.message` directement et on ne redéclare jamais le champ `message`.
- `exception Foo {}` (sans corps utile / sans ctor) dérive d'`Exception` et se construit `Foo()` — elle hérite le ctor de base.
- `extends` ne sert qu'à dériver d'une **autre exception** (refusé si la base n'est pas une `exception`).
- Construction **sans `new`** : `AppError("oops")` produit une valeur d'exception ; idiome `throw AppError("oops")`.
- `catch e : T` n'accepte que des `T` de type `exception` — garanti à la compilation.
- Built-ins stdlib (`IOException`, `RuntimeException`, `FileNotFoundException`…) sont des `exception` (feuilles sans champ) ; `Exception` reste la racine.
- ❌ Supprimé : `class X extends Exception` ; le raccourci `exception X(params)` ; la redéclaration/réaffectation du champ `message`.

### 4.7 Structs & enums

```axle
struct Point { x : i32, y : i32 }            // type valeur ; littéral : Point { x: 1, y: 2 }

enum Color { Red, Green, Blue }              // variantes simples → Color::Red
enum Result {                                // variantes à charge (style Rust)
    Ok(i32),
    Err(string),
}
```
Accès **toujours** via `::` : `Color::Red`, `Result::Ok(3)`. (Corrige le `Role.ADMIN` de la doc.)

### 4.8 Contrôle de flux

```axle
if (x > 0) { ... } else if (x == 0) { ... } else { ... }

while (i < n) { ... }

do { ... } while (cond)       // boucle à condition terminale (GARDÉE)

for (i of 0..n)  { ... }      // borne exclusive
for (i of 0..=n) { ... }      // borne inclusive
for (x of list)  { ... }      // tout itérable indexable
for (kv in map)  { ... }      // paires clé/valeur

let label = match value {     // match = EXPRESSION (remplace aussi le ternaire)
    0      => "zéro",
    1 | 2  => "petit",
    n if n > 100 => "grand",
    _      => "autre",
}
```
- **Parenthèses de condition obligatoires** pour `if`/`while`/`for` (cohérent avec l'usage réel : 112 `for (...)`, 0 sans parens).
- ❌ Supprimé : `switch/case/default` (fait). **Gardés (décision) : `do/while`, ternaire `?:`.** `for` C-style `(init;cond;update)` / `for` sans parenthèses : ouverts.
- `match` couvre littéraux, or-patterns `|`, ranges `0..10`/`0..=99`, gardes `if`, bindings, patterns de struct, `null`/`_`.

### 4.9 Terminaison d'instruction — **la règle unique**

Adopter **sauts de ligne significatifs, `;` optionnel** (modèle Go/Swift/Kotlin) :
- Une instruction se termine en fin de ligne, sauf si la ligne est syntaxiquement incomplète (opérateur en attente, parenthèse ouverte…).
- `;` autorisé pour mettre plusieurs instructions sur une ligne, mais jamais requis.
- Le lexer insère des terminateurs virtuels ; le parser ne fait plus `match_token(Semicolon)` « au cas où » à 15 endroits.

> Alternative : `;` **obligatoire** partout (modèle Rust/C). Choix défendable aussi. **Ce qui n'est pas défendable, c'est le flou actuel.** Je recommande le premier (plus « TS-shaped », et tes samples penchent déjà vers le no-semicolon).

### 4.10 Exceptions (cf. section 3)

```axle
fn divide(a : i32, b : i32) : i32 throws ArithmeticException {
    if (b == 0) { throw ArithmeticException("division par zéro") }
    return a / b
}

fn safe() : i32 {
    try {
        return try divide(10, 0)
    } catch e : ArithmeticException {
        return -1
    } catch e : IOException | ParseException {     // multi-catch via union
        return -2
    }
}
```
- `throws T` (typé, vérifié) ; `throws` nu (untyped) ; absence = infaillible garanti.
- `throw X(args)` (sans `new`, car `X` est une `exception` — cf. 4.6bis) ; `catch e : T` (nom d'abord) ; `try expr` au site d'appel ; `expr?` en sucre optionnel (phase 2).

### 4.11 Nettoyage déterministe

```axle
fn read(path : string) : string throws IOException {
    let f = openFile(path)
    defer f.close()                          // s'exécute à la sortie de fonction (LIFO)
    return f.readAll()
}

try (input : File = openFile(src)) {          // try-with-resources : close() garanti en fin de bloc
    ...
}
```
`defer` = sortie de **fonction** ; try-with-resources = sortie de **bloc**. Distinction nette et utile.

### 4.12 Concurrence — **deux systèmes distincts** (décision issue de la revue)

Axle distingue deux problèmes que la plupart des langages confondent :

| | **Multithreading** (CPU-bound) | **Async / IO** (coopératif) |
|---|---|---|
| But | faire plusieurs choses *en même temps* sur N cœurs | *entrelacer* des attentes IO sans bloquer un thread |
| Lancer | `spawn f(args)` | `async fn` colore la fonction |
| Type produit | `Future<T>` | `Task<T>` |
| Récupérer | `f.join()` — **bloque** ce thread | `await taskExpr` — **suspends**, jamais bloquant |
| Légal où | partout | **uniquement dans une `async fn`** |
| Verrou | `synchronized (obj) { }` | — (flux coopératif, pas de course) |

```axle
// 1) Parallélisme : calcul lourd sur des workers
fn crunch() : i32 {
    let a : Future<i32> = spawn heavyWork(42)
    let b : Future<i32> = spawn heavyWork(7)
    return a.join() + b.join()              // "join" = je bloque jusqu'au résultat
}

// 2) Async coopératif : IO non-bloquant, pas de thread gelé
async fn loadUser(id : i64) : User throws IOException {
    let row = await db.query(id)            // "await" = je suspends, le thread reste libre
    let pic = await http.fetch(row.avatarUrl)
    return User(row, pic)
}
```

**La frontière est lexicale, pas seulement typée** — c'est le point clé :
- voir `await` ⇒ « coopératif, rien ne bloque » ;
- voir `spawn`/`join` ⇒ « threads, je peux geler ce thread ».

Garanties compilateur :
- `await` hors d'une `async fn` → **erreur** (E-async-01).
- appeler une `async fn` sans `await` ni la piloter → **warning** « Task non consommée ».
- `synchronized` appartient au monde threads (verrou réentrant par identité d'objet).

Pont entre les deux (rare, volontaire) : `spawn someAsyncTask()` pour piloter une `Task` sur un thread dédié. Reste l'exception, pas la norme.

- ❌ Supprimé : le **partage** d'`await` entre les deux mondes (aujourd'hui `await f` sert au multithreading). On réserve `await` au coopératif et on récupère un `Future` via **`.join()`** — sinon un même mot voudrait dire « bloque » et « suspends ».

### 4.13 FFI & bas niveau (zone `unsafe` uniquement)

```axle
@link_name("write")
native fn libcWrite(fd : i32, buf : ptr<i8>, n : i64) : i64

fn writeBytes(fd : i32, msg : string) : i64 {
    unsafe {
        return libcWrite(fd, msg.bytesPtr(), msg.byteLength())
    }
}
```
- `*deref`, `&addressof`, `ptr<T>`, `malloc<T>(n)` : **uniquement** sous `unsafe`/FFI.
- ❌ Supprimé en surface idiomatique : `++`/`--`, `malloc` libre, déréférencement hors `unsafe`.

### 4.14 Annotations

| Cible | Annotations | Statut |
|---|---|---|
| Boucle | `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)`, `@unroll(N)` | ✅ gardées |
| Déclaration | `@link_name("...")` | ✅ gardée |
| Paramètre | `@noalias` | ✅ gardée |
| Inconnue | `@Name(...)` | tolérée (forward-compat), mais **jamais** porteuse de sémantique vérifiée (cf. 3.2) |

### 4.15 Commentaires & doc

```axle
// ligne
/* bloc */
/// doc-comment (Javadoc-style, consommé par axle_doc)
```

---

## 5. Doc-comments — récapitulatif (tu les as déjà, on les cadre)

`axle_doc` parse déjà `@param` / `@return`/`@returns` / `@throws`/`@exception` / `@see` / `@since` / `@deprecated`. On garde **tel quel pour la documentation**, et on ajoute deux lints de cohérence doc⇄type :

```axle
/// Charge et valide la configuration.
///
/// @param path  chemin absolu du `.conf`
/// @returns     la configuration validée
/// @throws IOException     fichier absent ou illisible
/// @throws ParseException  contenu mal formé
fn load(path : string) : Config throws IOException, ParseException { ... }
```

- **W-DOC-01** : `@throws T` documenté absent de la clause `throws` → warning.
- **W-DOC-02** : `@param x` sans paramètre `x` correspondant → warning.
- **W-DOC-03** : `@returns` sur une fonction `: void` → warning.

> Principe : la **signature est la vérité vérifiée** ; la doc l'enrichit en prose et peut être *lint-ée contre* elle. Aucune duplication sémantique.

---

## 6. Plan d'action priorisé

Ordonné par (impact sur la cohérence) ÷ (coût d'implémentation). Commence par le haut.

### Lot 1 — Suppressions pures (gros gain, coût quasi nul)
Retirer du lexer + parser, sans rien réécrire d'autre :
- [x] forme fonction type-first `T name()` + marqueur retour `->` (I-02, I-03) — **fait** (`b0b28dc3`)
- [x] `switch` / `case` / `default` (I-07) — **fait** (`5251bce4`)
- [ ] `auto` (I-11) — *ouvert*
- [ ] `for` C-style `(init;cond;update)` + `for` sans parenthèses (I-08) — *ouvert*
- [ ] mots réservés sans sémantique : `final`, `volatile`, `protected`, `abstract`, `inline`, `finally` (I-09) — *ou* les implémenter, mais pas les laisser fantômes
- ~~`do`-while (I-08)~~ — 🔒 **GARDÉ** (décision)
- ~~ternaire `?:` (I-07)~~ — 🔒 **GARDÉ** (décision)
- ~~`++` / `--` (I-16)~~ — 🔒 **GARDÉ** (décision)

→ **Effet :** libère ~10 mots-clés (donc autant d'identifiants à nouveau permis), simplifie le dispatch du parser, retire l'heuristique spéculative `is_function_declaration`.

### Lot 2 — Unifications mécaniques (cohérence visible immédiatement)
- [ ] Séparateur de champ = **virgule obligatoire** ; supprimer l'acceptation `;`/vide (I-04)
- [ ] Une **seule** règle de terminaison d'instruction (4.9) (I-06)
- [ ] `T?` à la place de `T | null` (I-14)
- [ ] `::` pour toute résolution statique, `.` pour instance — **corriger la doc** (`Role.ADMIN` → `Role::ADMIN`) (I-12)
- [ ] `new Shared<T>(…)` au lieu de `new shared T(…)` (I-17)

### Lot 3 — Le modèle d'erreurs (cœur de ta demande, section 3)
- [ ] **Nouveau mot-clé `exception`** : `exception X { }` (dérive d'`Exception` implicite ; `extends` = hiérarchie entre exceptions) ; refuser `class X extends Exception`. La vérif sema « throw-must-extend-Exception » devient un invariant de construction (I-01, 4.6bis)
- [ ] `throw X(args)` (retirer `new` — `X` est une `exception`) (I-01)
- [ ] `catch e : T` (nom avant type) + multi-catch `catch e : X | Y` (I-01)
- [ ] `try expr` obligatoire au site d'appel d'une fonction `throws` (I-01)
- [ ] Absence de `throws` = infaillible vérifié (tu l'as déjà via E0005 — juste documenter la garantie)
- [ ] `@throws`/`@param`/`@returns` cantonnés à la doc + lints W-DOC-01..03 (section 5)
- [ ] *(phase 2)* sucre `expr?` de propagation

### Lot 4 — Décisions de fond (à trancher, puis appliquer)
- [ ] Visibilité : défaut **public**, `private`/`protected` **réellement vérifiés** par sema (I-05, décision B)
- [ ] Modèle d'abstraction unique : garder classes+méthodes ; supprimer `impl` ; statuer sur `interface` (I-10, décision A)
- [ ] Concurrence : **deux systèmes séparés** (décision issue de la revue) — threads `spawn`/`Future`/`.join()` (bloquant) **et** async coopératif `async fn`/`Task`/`await` (suspension). Réserver `await` au coopératif (interdit hors `async fn`), récupérer un `Future` via `.join()`. Ne **pas** partager `await` entre les deux (I-19/4.12)
- [ ] `const` en taille de tableau `T[N]`, et `(T)` = groupe / `(T,)` = tuple unaire (I-18)
- [ ] Aligner **README ⇄ tour ⇄ parser** sur l'ownership (`mut`/`own` préfixes + `Shared<T>` type) (I-15)

### Lot 5 — Suivi documentaire
- [ ] Réécrire `docs/src/language/tour.md` (interface, `Role.ADMIN`, try-with-resources sans type, `T[N]` avec const)
- [ ] Réécrire la section ownership du `README.md` (la forme `mut<T>` n'existe pas)
- [ ] Mettre à jour les samples qui mélangent `;`/pas-`;` et les deux syntaxes de fonction

---

## 7. Avant / Après — un même programme

**Avant (état actuel, registres mélangés) :**
```axle
class AppError extends Exception {
    code: i32;
    constructor(c: i32) : super() { this.code = c; }
}

i32 divide(i32 a, i32 b) throws AppError {       // type-first + throws Java
    if (b == 0) { throw new AppError(1); }       // throw new
    return a / b;
}

fn main() : i32 {
    let r : i32 = 0;
    try { r = divide(10, 0); }                   // appel "invisible"
    catch (AppError e) { r = -1; }               // (Type nom)
    return r;
}
```

**Après (Axle définitif) :**
```axle
exception AppError {                              // extends Exception implicite
    constructor(message : string) { super(message) }
}

fn divide(a : i32, b : i32) : i32 throws AppError {
    if (b == 0) { throw AppError("division par zéro") }   // pas de "new" : AppError est une exception
    return a / b
}

fn main() : i32 {
    let r = 0
    try {
        r = try divide(10, 0)                     // l'échec est visible
    } catch e : AppError {                        // nom d'abord, comme partout
        r = -1
    }
    return r
}
```

Même sémantique (checked exceptions, E0005, ta machinerie intacte) — surface enfin homogène avec `fn`, `let`, `: T`, `match`.

---

*Fin du rapport. Les numéros d'incohérence (I-01…I-18) et de lot (1…5) servent de référence pour ouvrir les tickets correspondants.*
