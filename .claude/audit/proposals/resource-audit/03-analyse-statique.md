# 03 — Analyse statique : des plages d'octets et de travail, par site, par fonction, par appel

> Ce qui est demandé : « du moins la range pour chaque truc, avec des variables
> mathématiques pour les trucs dynamiques ». C'est une analyse de **ressources**
> (borne supérieure et inférieure d'un coût en fonction des entrées), une classe connue de
> l'analyse statique. La contribution ici n'est pas l'algorithme : c'est qu'**Axle a déjà
> les trois quarts de la matière**, stampée et testée.

## 1. Ce qu'on réutilise

| Besoin | Pièce existante |
|---|---|
| tier de chaque allocation | `alloc_routing` (`StackAlloc` / `HeapAlloc` / `SharedAlloc` / `ArenaAlloc` / `NewArray` / `ArrayRepeat` + `strategy`) |
| qui libère, quand | `escape_analyse`, `drop_insertion`, le ledger de libération du noyau ; `axle_own` en tire déjà la liste des bindings non libérés |
| compte d'éléments constant | `buf_count`, `len_source`, `field_len` |
| polynômes sur des clés opaques | `axle_sema_kernel::induction::Poly<K>` — addition, soustraction, produit, bornés en termes, degré et coefficients |
| formes affines des indices d'une boucle | `Recurrence<K>` et le canonicaliseur `axle_hir_facts::loops::canon` |
| relations `i < n ≤ size` | l'analyse relationnelle (différences bornées), ses faits d'entrée interprocéduraux |
| intervalles de valeurs | `value_range` (domaine d'intervalles du noyau) |
| graphe d'appels et cycles | `hir_analyses/shared/call_graph.rs` (`recursive_functions`, qui délègue à `nodes_on_cycle`) |
| terminaison | `effects/termination` (un point fixe sur le graphe d'appels) |
| un refus qui dit quoi faire | `axle_hir::decision::Blocker` + `what_would_unblock` |
| tailles en octets | `AbiLayout::abi_size` (noyau de codegen) |

Ce qui **manque** : l'assemblage. Aujourd'hui `HirTripCount` ne sait dire qu'une borne
supérieure **littérale** (« la boucle tourne au plus 3 fois »), parce que son seul lecteur est
un poids de branche ; une boucle `0..n` reste `Unknown`. Il faut la borne **symbolique**.

## 2. Le domaine

```text
Sym      = Param(i) | Len(Param(i)) | Size(Param(i))   -- clés d'interface canoniques, déjà en place
         | Input(k)                                     -- une valeur lue de l'extérieur (args, stdin, fichier)
         | Trip(loop)                                   -- le nombre d'itérations d'une boucle non affine
         | Depth(fn)                                    -- la profondeur d'une récursion
Bound    = Poly<Sym>  |  Unknown(CostBlocker)
Range    = { lo: Bound, hi: Bound }
```

Une grandeur est l'un de : `exact(v)` (lo = hi, constante), `range(lo, hi)` (constantes),
`poly(lo, hi)` (symbolique), `unknown(raison)`.

- Un **polynôme** couvre `w·h`, `2·n + 16`, `n²`. Un coût en `n log n`, `2ⁿ` ou
  `n / k` n'est pas un polynôme : il devient `Unknown(NonPolynomial)`, **jamais** une
  approximation silencieuse.
- Les symboles sont **ceux de l'analyse relationnelle** (κ0, paramètres, `Len`,
  `ContainerSize`), à des positions fixes : un résumé survit à la table de clés qui l'a
  produit. C'est une seule infrastructure avec §X25.
- `Max(a, b)` n'est pas un polynôme. L'analyse garde une liste d'au plus quatre candidats ; au-delà
  elle prend l'enveloppe haute et marque la borne `loose`.
- Une boucle de tendance non affine (`i *= 2`) donne `Trip(loop)` avec la relation
  `Trip ≤ ⌈log₂ n⌉ + 1` si la forme est reconnue, sinon `Unknown(NonAffineTripCount)`.

### Les raisons de ne pas savoir (`CostBlocker`)

Même vocabulaire et même discipline que les refus de `axle_why`. Chacune a sa phrase
`what_would_unblock()` :

| Raison | Ce qui la lève |
|---|---|
| `NonAffineTripCount(loop)` | une garde `i < 1000`, ou une boucle réécrite en forme affine |
| `RecursionWithoutMeasure(fn)` | un paramètre qui décroît (`n - 1`) vers un cas de base testé |
| `IndirectCall(site)` | un appel direct, ou un programme dont la classe de la cible est unique |
| `NativeUndeclared(fn)` | une ligne dans le fichier de coûts de la stdlib pour ce natif |
| `ForeignCall(fn)` | rien : une fonction étrangère n'est pas comptée, le rapport dit « hors de portée » |
| `UnboundedInput(sym)` | un `assume` sur ce symbole, ou une garde qui le borne |
| `NonPolynomial(expr)` | un recadrage du calcul du compte en forme affine |
| `ClosureUnknown(site)` | un appel à la lambda connue |

## 3. Les règles de transfert

Une marche structurée du HIR après `drop_insertion`, qui calcule pour un bloc le
quadruplet `(alloué, pic transitoire, retenu à la sortie, travail)`.

| Construction | Effet |
|---|---|
| allocation d'un site | `alloué += n × sizeof(T) + en-tête(tier)` ; vie lue chez `drop_insertion` : `Frame` (libéré à la sortie), `Iteration` (libéré à chaque tour), `Escapes(vers)` (retourné, stocké), `Retenu` (propriétaire sans libération : fuite conservatrice) |
| séquence | `retenu` s'additionne ; `pic = max(pic, retenu_avant + pic_de_l'instruction)` |
| `if` | enveloppe : `lo = min`, `hi = max` des bras ; un bras qui `throw` ne contribue pas à `retenu` |
| boucle de `k` tours (symbolique) | `alloué × k` ; `retenu × k` ; `pic = (k−1) × retenu_par_tour + pic_du_corps` |
| appel direct | le résumé de l'appelé, ses paramètres remplacés par les expressions affines des arguments |
| appel récursif | `Depth(fn)` si une mesure décroissante est reconnue (le paramètre diminue d'une constante vers un cas de base) ; sinon `Unknown(RecursionWithoutMeasure)` |
| appel indirect / trait / lambda | union des cibles **seulement** si le programme est fermé et la table des cibles connue (même porte que `SealedCallees`), sinon `Unknown` |
| `spawn` / `await` | l'allocation de l'appelé compte à l'endroit du `spawn` ; le pic concurrent est la **somme** des tâches vivantes (borne haute) |
| `throw` / `catch` | le chemin de levée libère ce que les enregistrements de déroulement libèrent ; l'enveloppe de l'`if` couvre « avant le throw » |
| appel étranger | non compté, marqué |
| `defer` | libération ajoutée à la sortie de portée |

### Les bornes de la plage, et ce qu'elles veulent dire

Pour la mémoire **retenue à la sortie** :

- `lo` = ce qui est **prouvé** retenu (un résultat qui s'échappe, un champ possédé) ;
- `hi` = `lo` + tout ce que l'analyse de propriété a **refusé de prouver libéré** (la fuite
  conservatrice, que `axle_own unreleased` liste déjà).

La largeur de la plage est donc la mesure de ce que les preuves de propriété ont coûté, et
c'est un résultat utile en soi : « ce corps retient entre 0 et 8·n octets ; la différence
est le binding `tmp` à la ligne 31, non libéré faute de preuve ».

Pour l'**alloué au total** et le **pic**, la borne basse est ce que **Axle émet**. LLVM peut
retirer une paire allocation / libération à `-O2`, donc une mesure sur un binaire optimisé
peut tomber sous cette borne ; l'oracle de [05](05-entrees-et-oracle.md) compare à `-O0`.

## 4. Les octets : où `sizeof` est décidé

`Poly` compte des **éléments** ; l'octet est un produit par `sizeof(T)`. Le plan n'ajoute
**aucun** calcul de taille côté sema : la page de la disposition des champs l'interdit
explicitement (« un `sizeof` qui divergerait de la structure émise est le bug le plus cher
que ce compilateur puisse produire »). Le fait stampé est `(type d'élément, compte)` ; la
résolution en octets se fait à la lecture, à travers `AbiLayout::abi_size`.

- **Aujourd'hui** `layout_query::size_of` est une fonction privée de codegen. Il faut une
  porte publique : `Compiler::type_sizes(&HirProgram) -> TypeSizes`, qui rend les tailles
  et alignements de la cible. `axle_mcp` lie `axle_codegen` et l'appelle ; un lecteur qui ne
  lie pas codegen (le LSP n'en dépend pas nécessairement : à confirmer) affiche `n × T` sans
  l'octet.
- Les constantes du runtime que la plage consomme (taille d'un chunk d'arène, en-tête de
  `Shared`, taille de pile par défaut) vivent aujourd'hui **dans** `axle_runtime`. Elles
  passent dans `axle_common::limits` (CONV-007), lues par le runtime et par l'analyse.

### Table des tiers (ce que la plage ajoute à `n × sizeof(T)`)

| Tier | Octets demandés | Résidence ajoutée | Compté comme |
|---|---|---|---|
| pile (`alloca`) | `n × sizeof` | aucune | **cadre** : s'additionne le long de la chaîne d'appels, pas du tas |
| arène | `n × sizeof` arrondi à l'alignement | `⌈octets / 64 KiB⌉` chunks ; les libérés restent dans la libre-liste (≤ 8) | tas |
| tas (`malloc`) | `n × sizeof` | l'allocateur ajoute un reliquat que le programme ne connaît pas : `+ε`, nommé | tas |
| huge (≥ seuil) | `n × sizeof` | arrondi à la page huge | tas |
| `Shared<T>` | 16 + `sizeof(T)`, arrondi à la classe de 16 B | le cache garde les blocs libérés (classes ≤ 1024) | tas |
| frame de coroutine | taille de la structure de frame, par appel `async` vivant | pool par taille exacte | tas |
| pile de tâche | — | 1 MiB réservés, committés à la demande | headroom |

Le **headroom** est un résultat à part : `1 MiB − chaîne d'appels la plus profonde` (la somme
des cadres sur le chemin le plus coûteux du graphe d'appels, `Depth(fn)` pour une récursion).

## 5. Les conteneurs de la stdlib

Un `ArrayList.add` n'a pas de coût polynomial simple : la capacité double.

- `ArrayList` double sa capacité (`__growTo(cap * 2)`) ; l'analyse relationnelle reconnaît déjà
  cette forme pour prouver `size ≤ cap`. Elle sert de **graine** à une reconnaissance de
  récurrence géométrique.
- Après `n` ajouts, la capacité `c` vérifie `n ≤ c < 2n` (pour `n` au-delà de la capacité
  initiale), d'où des octets **stables** dans `[n·s, 2n·s)` et un pic **transitoire** à
  chaque croissance de `c_ancien + c_nouveau ≤ 3n·s` (l'ancien tampon et le nouveau
  coexistent le temps de la copie ; pour un tampon du tier huge, `realloc` est
  allouer-copier-libérer).
- Ces deux enveloppes sont **affines** : la plage s'exprime en `Poly` sans fonction `log`.
  Deux colonnes, donc, pour un conteneur : `stable` et `transitoire`.

Où vivent les résumés des méthodes de la stdlib ?

1. **Corps `.axle`** : la même analyse tourne sur le HIR de la stdlib, et le résumé est
   **porté par le blob de métadonnées** (`stdlib_meta.bin`) — c'est un bump de
   `CURRENT_SCHEMA_VERSION`, une entrée de `METADATA_VERSIONS.md` et un nouveau
   `PINNED_SCHEMA_VERSION`, parce que le blob est du bincode positionnel.
2. **Natifs Rust** (`is_native`, sans corps) : un **fichier de coûts** de données, par
   module, que `build.rs` valide contre `native_scan` (chaque natif a une ligne, ou une ligne
   `opaque` explicite). Pas de nouvelle annotation de langage : l'annotation relève de
   l'engin `axle_attr`, jamais pris. Un natif sans ligne donne `NativeUndeclared`.

## 6. Le travail (CPU statique)

Même marche, une deuxième grandeur : le **travail** `W`, en unités abstraites.

| Événement | Poids (constante de modèle) |
|---|---|
| opération arithmétique, comparaison, chargement, rangement | 1 |
| garde de bornes conservée | 1 + un compteur `bounds_traps` à part |
| sondage d'exception conservé | 1 + un compteur à part |
| appel | surcoût fixe + résumé de l'appelé |
| allocation | selon le tier : pile < arène < tas < huge, `Shared` ajoute un atomique |
| incrément / décrément de refcount | poids d'un atomique |

Les poids sont des **constantes du modèle** (un module `axle_common::cost_model`, chacune
documentée par ce qu'elle mesure), jamais des figures mesurées dans un commentaire
(CONV-038). Ils sont **étalonnés**, non fixés : `axle bench` fournit un `ns / unité` par
machine, stocké hors de l'arbre source. Le rapport donne toujours `W` d'abord (exact,
`static_fact`) et un temps estimé ensuite (`empirical_estimate`).

## 7. Où ça vit dans le pipeline

- **Sema**, `hir_analyses/cost/` : une famille de passes **optionnelle** (`PassTier::Optimise` :
  nul lecteur obligatoire, donc sûre à omettre), activée par `AnalyzeOptions`, **non** par
  défaut dans `axle build`. Elle `requires` `alloc_routing`, les analyses de longueur, la
  relationnelle et le graphe d'appels, et tourne **après** `drop_insertion`.
- Écriture : un seul écrivain, par un setter nommé (CONV-040), sur `HirProgram`. Le stockage
  est **par fonction** (`FunctionId` → `FunctionCost { sites, résumé }`), avec le `HirNodeId`
  du site comme **donnée** et non comme clé : les tables indexées par `HirNodeId` ont déjà
  coûté deux miscompiles quand un id valait 0 ou qu'un nœud était re-matérialisé.
- **Journal** : chaque `unknown` est un `Decision` de sujet `ResourceBound`, avec son
  `CostBlocker` — donc `axle_why not:cost` répond sans code nouveau.
- Aucun lecteur dans codegen. Les lecteurs sont le MCP (`axle_cost`), le LSP (hover : la
  tranche « un site, un tier, sans plage » du plan de hover de tier, déjà prête), et la CLI.
- **Compatibilité LSP.** Le LSP tourne avec `inline_trivial` et d'autres passes **éteintes**
  (`for_lsp()`). Pour le coût, c'est un avantage : les frontières de fonction sont intactes.

## 8. Fermer par défaut, comme l'interprocédural

Les portes de l'analyse relationnelle interprocédurale sont la bonne discipline : un résumé
n'est conclu que pour un appelé **scellé** (tous ses appelants connus, programme du premier
ordre, aucune lambda ne le cache). L'analyse de coût copie cette règle : sur un appel dont
elle ne peut pas fermer l'ensemble des cibles, elle dit `unknown(IndirectCall)` et ne
suppose jamais « zéro ».

## 9. Exemple (valeurs illustratives)

```text
axle_cost fn:buildGrid  assume w∈[1,4096] h∈[1,4096]                   verdict: pass  (1 inconnue)
SITE  LIGNE  TIER   FORME        COUNT   OCTETS                          VIE
 a1    L3    heap   i64[]+hdr    w·h     8·w·h+16  ∈ [24, 134 217 744]   retenu → rendu (l'appelant possède)
 a2    L6    stack  i32[]        w       4·w       ∈ [4, 16 384]         cadre, chaque tour de y
 a3    L9    heap   Cell         h·w     24·h·w    ∈ [24, 402 653 184]   RETENU CONSERVATEUR — preuve refusée
                                                                          (E: sorti par un champ — axle_why not:release)
TOTAL alloué     : [ 48 , 536 870 976 ]
      pic        : [ 24 ,   4 194 328+ ]   transitoire: a2 une fois
      retenu rendu: [ 24 , 536 870 960 ]   dont fuite possible: [0, 402 653 184] (a3)
      pile (cadre): [ 8 , 16 392 ]         headroom tâche: ≥ 1 032 184
      travail     : 6·w·h + 3·h + 11       (static_fact ; unités du modèle)
```
