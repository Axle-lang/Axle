# Syntaxe d'Axle et DX — synthèse de vingt visions, deux rondes

> Date : 2026-12-15. Statut : **proposition, rien n'est implémenté.** Deux rondes d'agents Haiku
> (dix visions, puis dix études ciblées et relectures), fusionnées ici par l'orchestrateur.
> Dans la seconde ronde, les agents ont lu le registre des décisions et le code ; leurs
> corrections ont remplacé la première version de ce document.
> Visions brutes : [`experts/`](experts/). Études de la seconde ronde : [`ronde-2/`](ronde-2/).
> Programmes cibles : [`scratchpads/`](scratchpads/).

## 0. Ce que ce document est, et ce qu'il n'est pas

Chaque décision porte l'une de ces étiquettes, parce que la première version a mélangé le
construit et le proposé, et c'est la faute la plus grave que les relecteurs lui ont trouvée :

| Étiquette | Sens |
|---|---|
| **[construit]** | Existe dans le compilateur ou la doc publique aujourd'hui |
| **[tranché]** | Décidé dans `.claude/audit/decisions/`, construit ou non |
| **[proposé]** | Recommandation de ce document, jamais décidée |
| **[à toi]** | Désaccord réel ; une recommandation est donnée, la décision t'appartient |

Limites qui restent : les agents ont lu une partie de la doc publique ; aucun programme n'est
compilé ; les décomptes sont des `grep` d'agents, des ordres de grandeur ; les valeurs attendues
des tests (positions, messages) ont été calculées à la main.

**Décision ferme de l'utilisateur (2026-12-15) :** `if` n'est jamais une expression. Le choix
d'une valeur s'écrit `match`, et `match` sur `bool` est la forme préférée.

## 1. Verdict

Le langage a une bonne ossature (`match` exhaustif, `T | null`, effets visibles à la signature,
tiers inférés). Vingt lecteurs butent sur les mêmes irrégularités :

1. **Une règle dont le sens change avec le contenu** : `let b = a;` copie ou refuse selon les
   champs du struct (E0794).
2. **`.` contre `::` pour un membre statique** : `::` partout sauf les primitifs et les vecteurs SIMD.
3. **Deux verbes pour attendre** : `.join()` pour `Thread`, `await` pour `Future`.
4. **Plusieurs graphies pour une intention** : annotations, conversions, chaînes, imports.
5. **Des annotations sans verdict** : `@vectorize` ignoré en silence.
6. **Un code d'erreur pour des causes sans rapport** : E0001 en couvre au moins 38.
7. **Un contrat écrit nulle part** : la suspension d'une tâche (E0767) n'est dans aucune signature.

## 2. Décisions

### R1 · `::` pour les membres statiques des primitifs — [à toi]

Aujourd'hui **[construit]** : `::` pour une classe, un enum, un module ; `.` pour un primitif et un
vecteur SIMD (`i8.from(200)`, `i32.MAX`, `f32x8.splat(0.5)`), ce que la doc publique dit depuis le
correctif du 2026-12-15. Cinq experts demandent `::` partout. **Recommandation** : oui, derrière
une édition, avec `.` accepté et refusé ensuite ; le coût est une réécriture mécanique.

### R2 · Conversions numériques — [proposé]

| Intention | Écriture | Échec |
|---|---|---|
| Sans perte de valeur : élargissement, entier vers flottant | `x as i64`, `n as f64` | impossible ; l'entier vers flottant s'arrondit, c'est une précision |
| Peut perdre, `null` si perte | `i8.from(x)` | `null` |
| Peut perdre, plafonne | `i8.clamp(x)` | borne la plus proche |
| Ne doit pas perdre | `i8.exact(x)` | aborte, nomme valeur et plage |
| Flottant vers entier | `x.truncToInt()`, `floorToInt()`, `ceilToInt()` **[construit]** | selon la fonction |

`as` fait aujourd'hui trois choses selon la source (`tour.md` L778) : réduire, tronquer un
flottant, élargir. La proposition le restreint à l'élargissement. **Je n'ai pas inventé de noms
de plus** : `x.trunc()` et `x.floor()` n'existent pas, les noms réels sont ci-dessus. Les
décomptes de fichiers contenant `as` mêlent élargissements et réductions : le coût réel est à compter.

### R3 · Grammaire d'annotation — [proposé, coût élevé]

Aujourd'hui **[construit]** : `@link(symbol = "write")` avec `=` (38 occurrences relevées). La
proposition `@nom(clé: valeur)` est donc **un changement et non un consensus déjà acquis**, à
chiffrer avant de s'engager.

Classement des annotations en trois catégories, qui répond à « vaut-il la peine de l'écrire ? » :

| Catégorie | Sens | Existe aujourd'hui |
|---|---|---|
| **Contrat** | Vérifié ; refus = erreur à la ligne de l'annotation | `@derive` (partiellement) ; `@noalloc`, `@local`, `@overflow` n'existent pas |
| **Forme** | Déclare un ABI ou un layout | `@link`, `@target` |
| **Indice** | Peut être ignoré, le compilateur répond pourquoi | `@vectorize`, `@unroll` |

`@wait(parks)` est **réservé à la stdlib** (E0011 pour un programme, E0012 sur un corps) et sort
donc de cette grille. **`axle check --receipts` n'existe pas** : la réponse « verdict par
annotation » est à construire, sous forme de ligne de diagnostic ou d'indice côté LSP
(`inlay_hints.rs` existe). `@vectorize(must | may | off)` avec la raison du refus est la pièce
la plus défendable (experts 04, 10).

### R4 · La nature d'un type se décide à sa déclaration — [à toi]

**Verdict de la seconde ronde** : le camp A (`struct` copiable refusé à la déclaration s'il tient
une ressource, `own struct` pour le déplacement) **tient, à des conditions qui sont lourdes**. Il
ne réduit aucune marque : son gain est la stabilité du diagnostic (E0794 n'est plus fonction du
contenu), pas la lecture.

Les six conditions, issues de l'étude 01 et de l'avocat du diable (étude 02) :

1. Un `own struct` ou `own enum` ne se déplace ni ne se copie **jamais** à une liaison sans mot :
   `let x = n;` est refusé sur un `own struct`, seul `return` d'une liaison locale reste muet.
2. Un littéral écrit `own` (ou `copy`) devant chaque champ qui reçoit un nom de ressource,
   raccourci de champ compris : `Matrix { own rows, cols }`.
3. La nature d'un paramètre générique se lit dans sa borne : un `T` nu est un handle,
   `T : own` ou `T : copy` admet une valeur à ressource ; violation = E0601 à l'instanciation.
   Aujourd'hui un `T` nu n'est **jamais jugé** (`contract.rs` L72-74) : sonde à écrire.
4. Un struct qui tient une ressource (ou un `T` nu) est refusé à sa déclaration (E0823, nouveau).
5. Un enum ne porte ni enum à charge utile (E0001) ni `Shared` d'enum (E0789) : un arbre
   récursif passe par `class`. Le scratchpad 06, bâti sur des `own enum` récursifs, n'est pas
   écrivable en l'état.
6. E0501 s'écrit sur deux lignes ; `copy` est refusé sur un `own struct` avec renvoi vers un
   `clone()` écrit à la main ; un marqueur redondant est accepté sur un argument générique.

**Prérequis non construit** : le geste `copy`/`own` sur tableaux et objets (`aggregates.md`
L340-361 décide déjà le camp A, sans l'avoir construit). **Conflits avec le registre** : `own`
sur un champ est refusé au parse (`struct_decl.rs` L123) ; D1-bis règle 2 serait à amender ;
D9 (E0604) à mettre à jour.

**Le chiffre** : 644 lignes `let/var x = y;` dans les samples sont la borne haute de ce que le
camp B toucherait, contre 174 lignes de champ tableau pour le camp A, soit 3,7 fois moins de
sites. À six extraits réels, les deux camps pèsent 41 mots chacun : **le bruit ne tranche pas**.

**Recommandation** : camp A, conditions 1 à 6 incluses. Si la condition 3 (génériques) ne
s'écrit pas simplement, le camp B repasse devant.

### R5 · Concurrence : verbes et handles — [proposé, par paliers]

Table de vérité de l'étude 03, avec ce qui existe :

| Forme | Rend | Statut | Remarque |
|---|---|---|---|
| `spawn f(x)` | `Future<T>` | **[construit]** | Délai dépassé : la tâche est abandonnée, elle continue |
| appel d'une `async fn` | `Future<T>` | **[construit]** | Aujourd'hui `let f : Future<string> = greet("w")` est accepté |
| `async f(x)` (mot de démarrage écrit) | `Future<T>` | **[proposé]** | Palier 2 ; l'appel nu serait refusé (E0800) et casse `async_fn_basic` |
| `await h` | `T`, `void` pour un `Thread` | `await` sur `Future` **[construit]** | Sur `Thread` : `.join()` est **[tranché]** gardé |
| `await all hs` | `T[]` dans l'ordre, première erreur par index après règlement de tous les enfants | **[construit]** | `Async::all` rend le handle |
| `h.timeout(ms)` | délai | **[construit]** | `within` n'existe pas : mon choix précédent rouvrait cette forme à tort |
| `thread f(x)` | `Thread`, **pas** `Future<T>` | **[proposé]** | Pas de valeur, pas de `timeout` : `.join()` seulement. **Règle des programmes** : qui veut une valeur ou un délai écrit `spawn`, pas `thread` |
| `detach spawn\|thread f(x)` | rien | **[proposé]** | `detach async` refusé (E0803) |
| handle jamais réglé | erreur | **[proposé]** | E0802 : chantier de flux, coût élevé ; commencer par un avertissement |

**Corrections par rapport à la première version** : `thread` ne rend pas `Future<T>` ; `within`
est remplacé par `.timeout(ms)` ; `await async f(x)` n'existe pas (E0801 le refuserait) et `await f(x)`
suffit. **À toi** : unifier `await` sur `Thread` alors que `.join()` + `.isAlive()` sont décidés
(mémoire du projet, 2026-09-23) ; recommandation : oui pour le verbe seulement, les types ne changent pas.
`TimeoutException` est le nom construit (`lang.axle` L95), pas `TimeoutError` ; `Duration` et
`250.ms` n'existent pas encore.

### R6 · La suspension s'écrit séparément des exceptions — [proposé]

La première version écrivait `! IoError, parks` : **c'était une erreur**. `! E` dit ce qui peut
sortir par exception, la suspension est un autre axe.

- `parks` est un **modificateur d'en-tête**, au rang de `pub`, `static`, `async` ; jamais dans `!`,
  jamais dans le type de retour, jamais marqué au site d'appel.
- Il dit qu'une fonction **synchrone** peut bloquer la tâche appelante.
- Écrit aux frontières (`pub`, `extern`, méthode de trait) **seulement quand la fonction parque** ;
  inféré à l'intérieur d'un module ; vérifié dans les deux sens.
- Une `async fn` ne l'écrit **jamais** (elle suspend, elle ne parque pas de pile) ; `main` n'écrit rien.
- Une implémentation de trait peut parquer **moins** que le trait, jamais plus.
- Attendre sous `synchronized` : refusé en `async` (E0722, E0767, existants) ; **accepté** en
  synchrone, parce que ce n'est pas décidable statiquement, et signalé.
- La signature trop longue se règle par un alias de **liste d'exceptions** (`failures NetFailure
  = IoError, TimeoutException;`) où `parks` n'entre jamais.

**Aujourd'hui [construit]** : `parks` n'est pas un token ; le compilateur le dérive déjà
(`suspending/derive.rs` : `await` dans une fonction sync, `synchronized`, natif `@wait`). La règle
proposée **vérifie ce que le compilateur sait déjà** et le rend lisible.

`never` : ce n'est **ni un mot-clé ni un type** aujourd'hui (`error-handling.md` L851), et `panic`
n'existe pas. `NEVER_RETURNS` (`EXIT`, `PANIC_MSG`, `PANIC_NARROW`, `PANIC_OOB`,
`UNHANDLED_EXCEPTION`) est une table du compilateur. Introduire `never` remplacerait cette table pour le code de
l'utilisateur. **[proposé]**, coût moyen. **À toi** : `throw` comme expression de type `never`
(`?? throw X`) ; ergonomique, mais `throw` devient instruction et expression.

### R7 · Une relation de type s'écrit avec un mot — [à toi]

Aujourd'hui **[construit]** : `class Sprite extends Node : Renderable` (`tour.md` L119-127) : `extends`
existe et `:` introduit les traits (en-têtes `: Trait` : 179 samples, 21 fichiers stdlib).
`implements` est D3 du registre v0.23 (la première version citait D2 par erreur). Quatre experts
contre un (`with`) le demandent. **Recommandation** : `implements`.

Un **super-trait** reste `trait Sub : Base` **[construit]** (`oop/trait_supertrait_dispatch.axle`,
`trait Feed : Closeable`) : `implements` ne concerne que la relation classe vers trait, jamais
`extends` entre traits.

Sous-décision : supprimer la **conformité structurelle**. Coût chiffré par l'étude 06 : 3 classes
stdlib (`ArrayList`, `HashMap`, `HashSet`) pour 7 couples trait-classe, 14 couples dans 12 samples
(3 tests `structural_*`) ; il faut ajouter `implements` à ces 3 classes avant de retirer la greffe
(`bounds.rs` L126-161) et garder verts 33 fichiers `for-of`. Le coût est donc **petit**.
**Recommandation** : supprimer. Le registre contient des conflits internes à arbitrer à part
(§866 `:` = implements construit ; D4 item 4 `dyn` obligatoire contre `dyn` refusé ; D5 item 6
levée d'E0709 contre E0709 maintenu).

### R8 · Constructeur primaire et inférence — [proposé]

Règles de l'étude 06 :

- Un paramètre sans marque de champ (`pub`, `pub(…)`, `readonly`) **n'est pas un champ** ; il est
  visible dans les initialiseurs, dans `extends Base(args)` et dans `constructor { }`, pas dans
  les méthodes. `var` et `let` ne sont pas des marques de champ.
- **Une seule graphie pour « ce paramètre devient un champ »** (les programmes l'appliquent) :
  `readonly` si le champ n'est écrit que par le constructeur (privé dans une `class`, car le
  défaut du type s'applique) ; sinon un champ déclaré dans le corps, `var current : i64 = start;`.
  `pub(file)` n'est **pas** une marque de paramètre : elle élargit la visibilité pour contourner une règle.
- Une exception se construit **sans `new`**, y compris hors de `throw` :
  `Response::fromFailure(BadRequest("…"))`.
- `! E` après la liste de paramètres, avant `extends` ; délégation `this(…)`.
- Visibilité : propre au **champ**, pas au paramètre ; `pub(crate) store : Store`.
- `exception X(pub a : T) extends Base { message = "…${a}" }` remplace `super(message)`
  (43 occurrences dans les samples, 80 dans le dépôt). `throw X(…)` **sans `new`** reste cohérent :
  `exception` n'est pas une classe, `new` signale une allocation (249 occurrences contre 2).
- `new Box(42)` infère `Box<i32>` ; `new Table(64)` exige l'annotation ou les arguments écrits.
- Un `= default` sur un paramètre primaire n'est **pas implémenté** (`declarations.md` L341).

Chiffres corrigés : 1 336 constructeurs dans `compile_pass`, dont 834 à une instruction ;
`exception` reste un mot-clé distinct **[tranché]**.

### R9 · Motifs et énumérations — [proposé]

1. Variantes à charge **nommée** `Shape::Rect { w, h }` : protège contre l'inversion. (La première
   version disait que `Rect(h, w)` « calcule faux » ; c'est faux, la liaison positionnelle est
   juste, il manque la protection du nom.)
2. La casse porte le sens : minuscule = liaison, MAJUSCULE = constante comparée, variante qualifiée.
   **Cette règle n'existe pas aujourd'hui** : un nom inconnu devient une liaison silencieuse, y
   compris une constante `f64`. C'est un risque réel de faute de frappe silencieuse.
3. Variante nue sans accolades ni parenthèses = toute charge, aucune liaison ; `V()` et `V {}` refusés.
4. `null` est un mot-clé ; il rétrécit les bras suivants.
5. L'exhaustivité descend dans les motifs imbriqués. Or-motif qui lie : même type des deux côtés
   (`E0001` frappe aujourd'hui l'or-motif **avec** liaison).
6. **Les tuples ne sont pas des motifs** dans `axle_ast::Pattern`. Les scratchpads 05 et 06 en
   écrivent six (`(false, null) =>`) : syntaxe à ajouter ou à réécrire. PROP-047 (sous-motifs de
   variante, P1 ouvert) bloque aussi ces programmes.
7. `=> { …; valeur }` rend la valeur ; un `;` final fait le bras `void`. Le code et le registre
   (§3.8) le disent ; **`pattern-matching.md` dit l'inverse** : page publique à corriger.
8. `x is Trait` rétrécit la branche ; `m.flee()` se résout sans `as`. Aucun sample ne l'écrit :
   à ajouter avant de changer la doc.

### R10 · Chaînes, expressions, erreurs d'expression — [proposé]

- `"…"` avec `${}`, `"""` multi-ligne dont le retrait du délimiteur fermant est retiré de chaque
  ligne ; plus de backtick **[tranché]** (point 9 du v0.23). `println` sans `Console::`.
- Plus de ternaire. **`if` reste une instruction.**
- Le type de fonction reste **`(A) => R`** **[construit]** (`types/paren.rs` L44, `tour.md` L1368). La
  forme `fn(A) : R` de la première version n'existe pas. Un type de fonction ne porte pas `! E` :
  aujourd'hui c'est une erreur de parse anonyme ; refus nommé proposé (E0834).
- `catch e => valeur` sur un appel qui rend une valeur ; sur un appel `void`, ou pour jeter la
  valeur, c'est une erreur (E0824) et on écrit le bloc.

### R11 · Visibilité et échelle du projet — [proposé, réduit]

**La première version proposait un défaut « privé au fichier » : c'était faux.** Le défaut par
type existe : un membre sans marque est **privé** dans une `class` et **ouvert** dans un `struct`
ou un `enum` ; `pub(file)`, `pub(crate)`, `pub(derived)` existent (`concept-index.md` L36, `tour.md` L1122).
Ce qui reste : supprimer la convention `__nom` de la stdlib (09), un seul style d'import. Une façade
`mod.axle` **est** un ré-export : la règle « `pub(crate) use` ne peut pas élargir » demande donc
une décision sur `pub use`.

### R12 · Tests et documentation dans le langage — [proposé]

`test "nom" { assertEq(a, b); }` et `axle test` ; `///` en Markdown, exemples exécutés (09).

### R13 · Bas niveau — [proposé, à vérifier]

`unsafe fn` (**n'existe pas** : seul `unsafe { }` existe), `@repr(C)`, `@align(N)`, `sizeof<T>()`,
`Mask<V>` distinct de `V`, `for (i of a..b step k)`, accesseurs bruts en méthodes. Les bornes d'entiers
(`i32<0..N>` ou `i32 in 0..N`) relèvent du dossier `proposals/types-and-contracts/`, à lire avant
de trancher. Un pas négatif avec borne inclusive descendante demande une sémantique écrite.

### R14 · Diagnostics, éditions — [proposé]

- **E0001 garde les écarts de type de valeur** ; il couvre au moins **38 causes** et `errors.md`
  L263 le définit à tort comme « classe qui étend Exception ». Quatorze codes nouveaux, E0823 à
  E0836, après E0822, sans renumérotation, dont trois refus nouveaux (E0825 clause `catch` masquée,
  **rupture** ; E0833 `never` ; E0834 type de fonction).
- Champ `fix: Option<Fix>` avec modifications `Replace`/`Insert`/`Delete`.
- **Prérequis** : le harnais de samples accepte « au moins un code » ; il doit exiger que chaque
  code produit figure dans l'en-tête, sinon la migration de ~172 en-têtes E0001 ne se vérifie pas.
- Édition : `edition = "2027"` dans `axle.toml` et codemod `axle fix --edition` ; sans cela aucune
  rupture ne peut s'appliquer à 3 190 fichiers `.axle` (mesure, remplace le « 2 300 » de la
  première version).

### R15 · Ordre canonique d'une signature — [proposé]

Étude 05, qui réunit ce que le parseur lit déjà :

```
@annotations  visibilité  static  async  extern "ABI"  [parks]  fn  nom  <génériques>
(paramètres)  : retour  ! exceptions  corps
```

Un paramètre : `@noalias`, puis `mut` ou `own`, puis `nom : type`. `copy` n'est pas un préfixe de
paramètre. `where` est refusé par le parseur : les bornes s'écrivent `<T : A + B>`, et `when T : B`
pour une méthode. `static` ne s'écrit que sur un membre.

## 3. Ce qui est déjà tranché dans le dépôt, et que les experts ont rouvert

| Proposition | Décision | Où |
|---|---|---|
| `T?` pour le nullable | **Refusé**, `T \| null` reste | `decisions/surface-refusals-2026-11.md` |
| `exception` fusionné dans `class` | **Refusé** | idem |
| Retirer `new` | **Refusé** | idem |
| `mut x.m()` marque le receveur | **Refusé** : le receveur n'est jamais marqué | `decisions/2026-11-23-syntax-review-v0.23.md` D1-bis |
| `let` n'autorise aucune écriture, handles compris | **Contredit D1-bis** | idem |
| `&T`, `borrow`, `self` implicite | **Refusés** | `surface-refusals` |
| `.within` pour le délai | **Non construit** ; le construit est `.timeout(ms)` | `docs/internal/concurrency/README.md` |
| Défaut de visibilité « fichier » | **Contredit un défaut par type construit** | `tour.md` L1122, `concept-index.md` L36 |

**Le marqueur `own x` à l'appel est un conflit interne du registre, et il conditionne R4.**
`surface-refusals` L25-28 dit qu'il est « kept, the removal has not landed » ; le README des
décisions dit « removed » ; `features.md` §484 l'appelle « the marker still accepted by the parser ».
Aujourd'hui il est **exigé** (E0795, E0798) et apparaît 972 fois dans les samples. Les
scratchpads l'écrivent 51 fois. **À toi** : le garder ou appliquer la suppression décidée.

## 4. Désaccords entre experts, et l'arbitrage

| Sujet | Positions | Arbitrage |
|---|---|---|
| `!` ou `try` | 03 : `try expr` ; 04, 05, 07, 08 : garder `!` | **`!` gardé.** Raisons de l'étude 08 : double encodage de la preuve E0005 au site, trois sens possibles pour `try`, contrat public « no marker » (`error-handling.md` L337-338). Le grief de lecture se traite par un indice LSP **à construire**. |
| `!` ou `try` (ronde 3, [`ronde-3/`](ronde-3/)) | 01 défend `try` : obligatoire, 1 095 à 1 911 marques dans `compile_pass` ; 02 compare sept options | Les deux concluent **de ne pas imposer `try` maintenant**. Le défenseur lui-même : « si rouvert, option A stricte, `try await` pour les handles », et un inlay LSP livré le ferait rester sur `!`. Blocage : `propagation_needs_no_marker.axle` épingle une marque facultative. **À toi**, voir §7 |
| Parenthèses autour des conditions | 03 : toutes ; 01 : aucune | **Statu quo** : `if (c)`. |
| `for (x of xs)` ou `in` | 03 : `in` ; 01 : `for i, v of xs` | `of` gardé ; l'index sans variable manuelle reste à décider. |
| `with` ou `implements` | 01 contre 03, 04, 05, 08 | `implements` (quatre contre un). |
| `Duration` typé | 09, 02 (l'attribution à 02 seul était fausse) | `250.ms` n'existe pas : **[proposé]**, non construit. |
| `Vec<T,N>` générique, `parallel for` | 10 les refuse lui-même | Rejeté. |

## 5. Erreurs de documentation trouvées

**Corrigées** le 2026-12-15 (non committées) : `tour.md` L728-733 (exception des primitifs et des
vecteurs SIMD, retrait de `share p`), `errors.md` E0027, `simd.md` L595 (`let mut` vers `var`),
`structs-copy-and-own.md` L25-27, `docs/internal/memory/ownership/keywords.md` L174 (E0797),
commentaire du sample `ffi/link_name_sqrt.axle`.

**À corriger, vérifiées par les agents** :

| Où | Quoi |
|---|---|
| `docs/public/errors/errors.md` L263 | E0001 défini comme « classe qui étend Exception » ; il couvre au moins 38 causes |
| `pattern-matching.md` | Dit qu'un bras bloc ne rend pas de valeur ; le code et le registre disent le contraire |
| `docs/public/errors/error-handling.md` L851 | Dit qu'il n'y a pas de type divergent ; à relier à la proposition `never` |
| `tour.md` L1615-1626 | `async fn f() : i32` rend un `Future<i32>` ; la signature ne le dit pas |
| `snake.axle`, `tetris.axle` | `trait World { fn step(); }` sans receveur, contre la spec (non revérifié) |

**Retiré à tort de la première version** : `north-star.md` « absent ». Il est à
`docs/internal/north-star.md` et `language.md` le lie correctement ; c'est le chemin donné aux agents
qui était faux.

## 6. Ordre de livraison proposé

```
 ┌───────────────────────────────────────┐
 │ 0  Éditions + codemod + harnais codes  │  prérequis de tout le reste
 ├───────────────────────────────────────┤
 │ 1  Corrections de doc (§5)             │  sans code
 ├───────────────────────────────────────┤
 │ 2  Codes d'erreur : un code par cause  │  mécanique, pas de syntaxe
 ├───────────────────────────────────────┤
 │ 3  R1 `::`, R10 chaînes et ternaire    │  réécriture mécanique
 ├───────────────────────────────────────┤
 │ 4  R6 `parks`, R5 palier 1 (`thread`,  │  une passe sema ; rend lisible
 │    `detach`)                           │  ce que le compilateur dérive déjà
 ├───────────────────────────────────────┤
 │ 5  R8, R9 constructeur et motifs       │  parser + HIR
 ├───────────────────────────────────────┤
 │ 6  R4, R7, R2 (nature, traits,         │  les ruptures coûteuses, chacune
 │    conversions), R3 (`=` vers `:`)     │  précédée d'un décompte réel
 └───────────────────────────────────────┘
```

## 7. À toi, dans l'ordre d'impact

1. **Marqueur `own x` à l'appel** : le garder (exigé aujourd'hui) ou appliquer la suppression
   décidée. Conditionne R4 et 51 occurrences des programmes. Recommandation : le garder tant que
   l'inférence de nature n'est pas construite.
2. **R4** : camp A, avec les six conditions. Recommandation : oui, sous réserve des génériques.
3. **R7** : `implements` et suppression de la conformité structurelle (coût petit, chiffré).
4. **R5** : unifier le verbe `await` sur `Thread` alors que `.join()` est décidé ; `thread f(x)` et `detach`.
5. **R6** : `parks` modificateur d'en-tête ; `never` comme type ; `throw` expression de type `never`.
6. **R1** : `::` aussi pour les primitifs.
7. **R3** : `=` vers `:` dans les annotations (38 `@link`, coût à compter).
8. **`!` contre `try`** : arbitré en faveur de `!`.

## 7 bis. Trous que l'écriture des programmes a révélés

Dix rédacteurs, deux rondes : ces cas ne sont décidés ni par ce document ni par le registre.
Chaque ligne donne ma recommandation ; aucune n'est tranchée.

| # | Question | Recommandation |
|---|---|---|
| Q1 | Un `Thread` n'a ni valeur, ni `timeout` | **Résolu dans les programmes** : `spawn` quand on veut une valeur ou un délai (04 l'applique) ; `thread` + `.join()` sinon (02) |
| Q2 | `await` ou `.timeout(ms)` dans une boucle d'une `async fn` (E0721, **les deux** sont refusés) | Règle construite ; le scratchpad 07 la viole dans `readRequest` (L931, L963), `Server.run` et `reap` ; restructuration à faire, non réalisée |
| Q3 | Paramètre primaire lu par les méthodes | **Résolu** (R8) : `readonly`, ou un champ `var` déclaré dans le corps ; `pub(file)` retiré des programmes |
| Q4 | `mut` sur un argument à l'appel (13 usages en 05, 4 en 04) | Forme existante, non refusée : seul le **receveur** marqué est refusé [tranché] |
| Q5 | `trait X extends Closeable` | **Résolu** : `trait X : Closeable`, forme construite (R7) |
| Q6 | `catch e { … throw … }` en position valeur | Un bloc de rattrapage qui ressort par `throw` ou `continue` reste valide |
| Q7 | `new X(…)` sur une exception hors `throw` | **Résolu** (R8) : `X(…)` sans `new` partout |
| Q8 | `fn match` : nom de méthode qui est un mot-clé | **Résolu** : renommé `resolve` dans 07 |
| Q9 | Enum portant des `struct` ou des enums à charge (05, `Event`) | Refusé par la doc (E0001) ; à aplatir ou à autoriser |
| Q10 | Un champ de type trait est refusé (E0709) ; 10 rend `KeyValueStore<C : Clock>` générique | Le générique `KeyValueStore<C : Clock>` est retenu : passer `nowMillis` en argument répète l'horloge à chaque appel. `LruCache` garde l'argument parce que son appelant a déjà l'heure ; le fichier 10 montre donc les deux, et c'est assumé |
| Q11 | `share new X(…)` après le retrait de `share p` de la doc | À vérifier dans le registre avant d'en faire un exemple |
| Q12 | `await all hs` exige un `Future<T>[]`, pas une `ArrayList` | La conversion `.toArray()` n'existe pas ; à décider |
| Q13 | `await blocking f(url)` (idée du scratchpad 02) | Remplacé par `await spawn f(url)`, dont la cible est exempte de E0767 |
| Q14 | Bornes d'entiers `i32<1..=MAX>` sur un champ force une fabrique à gardes | À lire dans `proposals/types-and-contracts/` avant de trancher |
| Q15 | Pas négatif avec borne inclusive descendante | Sémantique à écrire |
| Q16 | `charAt` rend un `i32` et non un `char` | Fait de la stdlib, pas de la syntaxe |

**Noms de stdlib** : `Eq`, `Hashable` et `Closeable` **existent** (`crates/4-runtime/axle_runtime/axle/lang.axle`
L49, L65, L76) ; la liste d'« inexistants non marqués » de `ronde-2/10/rapport.md` les cite à tort,
faute d'avoir cherché dans le runtime. `Shared::value()`, `Duration`, `Instant`, `Date`, `TempFile`,
`.toArray()`, `.takeAt()` n'existent pas. Les noms hors liste (`sorted`, `keys`, `entries`,
`appendLine`, `File::exists`, `toUtf8`, `getU32BE`, `removeLast`, `sortAscending`) n'ont pas tous été vérifiés.

## 8. Les dix scratchpads

Dix programmes de plus de 450 lignes, réalignés sur ce document après la seconde ronde :
voir [`scratchpads/README.md`](scratchpads/README.md). Ils ne compilent pas avec le compilateur
actuel ; leurs en-têtes le disent.

## 9. Index

| Expert | Lentille | Vision | Programme |
|---|---|---|---|
| 01 | Lisibilité | [`vision`](experts/expert-01-vision.md) | [`axle`](experts/expert-01-scratch.axle) |
| 02 | Écriture et apprentissage | [`vision`](experts/expert-02-vision.md) | [`axle`](experts/expert-02-scratch.axle) |
| 03 | IA auteur et relectrice | [`vision`](experts/expert-03-vision.md) | [`axle`](experts/expert-03-scratch.axle) |
| 04 | Dialogue avec le compilateur | [`vision`](experts/expert-04-vision.md) | [`axle`](experts/expert-04-scratch.axle) |
| 05 | Cohérence et orthogonalité | [`vision`](experts/expert-05-vision.md) | [`axle`](experts/expert-05-scratch.axle) |
| 06 | Mémoire et ownership | [`vision`](experts/expert-06-vision.md) | [`axle`](experts/expert-06-scratch.axle) |
| 07 | Erreurs et concurrence | [`vision`](experts/expert-07-vision.md) | [`axle`](experts/expert-07-scratch.axle) |
| 08 | Modélisation des données | [`vision`](experts/expert-08-vision.md) | [`axle`](experts/expert-08-scratch.axle) |
| 09 | Échelle et stdlib | [`vision`](experts/expert-09-vision.md) | [`axle`](experts/expert-09-scratch.axle) |
| 10 | Système et performance | [`vision`](experts/expert-10-vision.md) | [`axle`](experts/expert-10-scratch.axle) |

Seconde ronde, dans [`ronde-2/`](ronde-2/) : `01` nature des types (quatre objections), `02` avocat
du camp B, `03` verbes et handles, `04` suspension séparée des exceptions, `05` signatures,
`06` classes et constructeurs, `07` motifs, `08` erreurs, `09` relecture de ce document,
`10` cohérence des scratchpads.
