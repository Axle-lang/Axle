# L'arène dès qu'elle est sûre

> **Proposition, 15 novembre 2026.** Plan d'exécution. Le travail se prend au ledger
> (`§668` à `§672`, [`roadmap/perf.md`](../../../roadmap/perf.md)) ; cette fiche porte
> l'argument et la conception.

## Le constat

Un jeu réel de 97 fichiers (`ludax/games/blockland`) compilé à `-O1` et à `-O3` n'émet
**aucune** allocation d'arène : ni appel `axle_arena_*`, ni valeur ou bloc nommé
`arena.*`, dans un IR qui garde ses noms. Ses allocations vont à la pile (`alloca`, 106
objets à `-O1`) ou à libc (`malloc` 396, `calloc` 874).

Trois règles en sont la cause, et aucune n'est une limite de la machinerie :

| Règle | Où | Effet |
|---|---|---|
| Seul un objet de classe (`HeapAlloc`) est candidat ; un `new T[n]` ne l'est jamais | `escape/arena/` ne réécrit que `HeapAlloc` ; codegen refuse `ArenaBump` sur un tableau (`mem/new_array.rs`, `NEW_ARRAY_UNEXPECTED_TIER`) | les tampons temporaires, qui sont des tableaux, vont tous à libc |
| Un objet n'y va que s'il sort de son bloc sans sortir de la fonction | le point fixe `frame_escape` | un objet confiné à son bloc va à la pile, un objet qui sort de la fonction au tas ; le cas intermédiaire est rare |
| Une boucle n'a sa portée d'arène par itération que si aucune valeur d'arène n'est passée à un appel | `loop_arena_scope` (`checker.rs`) | presque toute boucle réelle passe ses temporaires à une fonction |

La machinerie, elle, sait déjà tout faire pour un bloc de taille quelconque : bump
intégré, chemin lent, gros objets hors chunk (`big_allocs`), marques et rembobinage par
fonction et par itération, finaliseurs LIFO, arène par tâche
([`memory/tiers/arena.md`](../../../docs/memory/tiers/arena.md)).

## La règle visée

**Une allocation va à l'arène quand elle ne peut pas aller sur la pile et que sa durée de
vie est bornée par la fonction (ou par l'itération) qui la crée.** La pile reste préférée
quand elle est possible (taille constante sous `STACK_ALLOC_BYTES_MAX`) ; le tas reste la
réponse pour ce qui sort de la fonction.

Une durée de vie bornée par la trame se prouve par trois faits, déjà calculés ou proches :

1. **Aucun chemin vers une place qui survit à la trame** : `return`, `throw`, `spawn`,
   champ ou case d'un objet qui survit, paramètre, global, fermeture capturée. C'est ce que
   `frame_escape` prouve pour les objets, et `FrameConfinement` pour les tableaux.
2. **Un appel qui reçoit la valeur ne la garde pas** : `OwnershipFacts::retains_arg` faux
   pour cette position, et le résultat de l'appel ne peut pas la nommer
   (`result_may_borrow_arguments`). C'est le fait qui manque aux règles d'aujourd'hui, qui
   traitent tout argument comme une fuite.
3. **Aucune libération ne vise le bloc** : pas de `FreeArray` / `DropArray` / `Free` /
   croissance par `realloc` sur une valeur d'arène. La libération est le rembobinage.

## Les phases

Chaque phase se livre seule, avec ses tests vus rouges sans elle.

### Phase 0 — la base (`§668`)

- **Garde** : un test sema qui prouve qu'un local lié à un `ArenaAlloc` ne reçoit aucune
  libération, sur une portée de fonction et sur une portée d'itération.
- **Le trou des fermetures, à vérifier d'abord** : le parcours `frame_escape` ne marque
  aucune origine capturée (`visit.rs`, `Closure` / `Lambda` / `EnvCapture` sans effet), et
  son commentaire suppose des captures scalaires. Une fermeture qui capture un local d'arène
  et survit à la trame serait un use-after-free. Le typage le ferme sans doute déjà (une
  capture est un scalaire ou un `Shared<T>`, le reste est `E0731`) ; l'échantillon
  `arena_closure_capture_does_not_dangle.axle` le garde.
- **Le commentaire périmé** de `escape/owned_util.rs` (« must never be arena-promoted »
  pour une classe à destructeur) : une telle classe va à l'arène avec un finaliseur
  (`arena/promote.rs`).
- **Dérives de doc** à corriger : `sema/transforms/escape-promote.md` et le `//!` de
  `escape/arena/mod.rs` disent que codegen émet `axle_arena_allocate` / `axle_arena_reset`
  (il n'émet que le bump intégré et `axle_arena_reset_to_mark`) ;
  `memory/README.md` parle d'une libération du pool entier ;
  `codegen/lowering/memory/allocation.md` liste `ArenaBump` pour des tableaux que codegen
  refuse ; le dépassement mémoire du chemin lent émis par codegen abandonne
  (`emit_refusable_alloc`), seule l'entrée runtime héritée lève : la doc doit dire lequel.

### Phase 1 — un argument prêté ne fait pas fuir (`§669`)

Le fait : **la position `i` d'un appel prête son argument** quand
`OwnershipFacts::retains_arg(target, i)` est faux et que le résultat de l'appel ne peut pas
nommer l'argument. Il s'écrit **une fois**, comme méthode de `OwnershipFacts`
(`lends_arg`), et sert aux trois lecteurs :

| Lecteur | Règle actuelle | Règle visée |
|---|---|---|
| `escape/arena/frame_escape` (objets) | déjà sensible à la rétention (`visit.rs`, `retains_arg_async`, `moves_into_container`) | inchangé ; épinglé par un test, et réécrit sur `lends_arg` pour qu'il n'y ait qu'une question |
| `loop_arena_scope` (`checker.rs`) | toute valeur d'arène passée à un appel disqualifie la boucle, sans regarder l'appelé | seule une position qui garde, ou dont le résultat peut nommer la valeur, disqualifie ; c'est la sur-approximation principale |
| `escape/frame_confinement` (tableaux) | tout appel fait fuir le tableau | un appel qui prête le tableau le laisse confiné |

Deux autres sur-approximations de la boucle sont à lever dans la même phase, chacune avec
son test : un `return` / `throw` dans le corps disqualifie la boucle même quand la valeur
qui sort n'est pas d'arène (le rembobinage de sortie couvre ce chemin), et une boucle
imbriquée qui alloue dans l'arène disqualifie la boucle externe alors que l'interne
rembobine elle-même. Les rails à **ne pas** relâcher : l'argument `own` d'un constructeur,
le rangement d'un objet possédé dans un champ d'un conteneur local, la classe poignée de
la stdlib — chacun protège un `libc::free` ou une poignée du registre.

Risque : un appelé qui range l'argument là où `retains_arg` ne le voit pas. `retains_arg`
répond déjà `true` pour un appelé inconnu, une méthode de trait dont une implémentation
garde, un natif ; un natif FFI qui libère reste refusé (position `own`).

### Phase 2 — les tableaux scalaires dans l'arène (`§670`)

- **Sema** : `HirNewArray` reçoit un second verdict de lieu, à côté de `FrameConfinement` :
  confiné à la trame (phase 1 incluse), éléments sans libération (scalaires, valeurs
  sans destructeur), jamais agrandi (pas de `supersedes`, pas cible de `realloc_idiom`).
  `decide_new_array` répond `StackAlloca` quand `lives_in_frame()` (taille constante sous
  le plafond), sinon `ArenaBump` quand le tableau est confiné, sinon le routage libc / huge
  d'aujourd'hui.
- **`uses_arena`** compte une `NewArray` routée `ArenaBump`, pour que la fonction
  rembobine.
- **`drop_insertion`** ne dépose aucune libération pour un tableau d'arène
  (`classify_array_buffer_init` répond `None`, comme pour un tableau de trame).
- **`loop_arena_scope`** accepte un tableau d'arène confiné à l'itération.
- **Codegen** : `new_array_core` gagne le bras `ArenaBump` — bump d'une taille calculée à
  l'exécution (`16 + count × elem`, avec le contrôle de dépassement du chemin libc),
  alignement 16, en-tête `[cap | len]`, remise à zéro quand `DataInit::Zeroed` (la mémoire
  d'arène ne l'est pas). `emit_arena_alloc` prend une taille `Int` déjà : la taille
  constante n'est qu'un cas.
- **Garde côté codegen** : une libération (`Free`, `DropArray`, `FreeArray`) sur un
  tableau stampé `ArenaBump` est une erreur interne typée, jamais un `free` émis.

### Phase 3 — les éléments qui se libèrent (`§671`)

Un tableau d'arène dont les éléments ont une libération (objets, chaînes, `Shared<T>`)
enregistre **un finaliseur par tableau** qui parcourt ses cases au rembobinage, comme un
objet d'arène enregistre son destructeur. Le parcours est celui de `FreeArray` sans le
`free` final.

### Phase 4 — les enfants possédés d'un objet d'arène (`§672`)

Aujourd'hui un enfant possédé (`a : Wrap`) d'un conteneur est forcé sur le tas, parce que
le destructeur du conteneur le libère avec `free`. Un conteneur d'arène dont le
destructeur est synthétisé peut placer ses enfants dans l'arène et ne pas les libérer
(le rembobinage le fait) ; c'est l'entrée `§6.1` de `perf.md`, élargie.

### Hors de ce plan

- **Les chaînes** : elles passent par le recycleur `string_cache`, et une chaîne d'arène
  demande une ABI de production vers l'arène de l'appelant (concat, `toString`). À
  concevoir à part.
- **Un objet frais rendu puis libéré par l'appelant** (`McWorld.update` →
  `McStreamReport`) : ce n'est pas de l'arène, c'est un placement dans la trame de
  l'appelant (retour par valeur ou `sret`). Entrée `§674`.
- **Le bug de réutilisation d'une case de pile en boucle**
  (`pending_features/codegen_incomplete/loop_object_escapes_to_outer_local.axle`) : un
  bug de tier existant (`§673`) ; la phase 1 ne doit pas le rendre pire : la portée d'arène
  par itération refuse un objet qui sort de son itération par un local externe.
- **Préalables de la phase 3** : `§663` (case écrasée sans `drop()`) et `§664`
  (`dyn Trait[]` sans destruction) ; le finaliseur copie leur parcours, qui doit être juste
  d'abord.

## Avant d'écrire : pourquoi blockland n'a aucune arène

Le parcours de trame des objets est déjà sensible à la rétention ; zéro objet d'arène dans
un jeu entier veut dire que les objets du jeu sortent de leur fonction (rendus, rangés dans
un champ) ou restent dans leur bloc (pile). Avant la phase 1, `axle_why` sur trois sites
représentatifs de blockland nomme le rail qui refuse, et la mesure se refait après chaque
phase : nombre de sites `arena.*`, et `malloc` + `calloc` dans l'IR à `-O1`.

## Comment chaque phase se prouve

| Preuve | Où |
|---|---|
| Un test sema par règle relâchée, et son contrôle qui reste refusé (une position qui garde, un `return`, un `spawn`) | `escape/arena/tests`, `loop_arena_scope/tests.rs`, `escape/frame_confinement` |
| Un test IR : une boucle chaude qui alloue un tableau de taille d'exécution n'appelle ni `malloc` ni `calloc` ni `free`, et porte des valeurs `arena.*` | `crates/6-tools/axle_cli/tests/integration/` |
| Des échantillons `compile_pass` exécutés et équilibrés (`--alloc-stats`) : par itération, par fonction, avec un appel qui prête, avec un appel qui garde (contrôle), avec une exception | `tests/samples/compile_pass/memory/arena_*.axle` |
| Le balayage d'équivalence entre niveaux (`opt_floor_equivalence`) et le corpus entier | `-- --ignored` |
