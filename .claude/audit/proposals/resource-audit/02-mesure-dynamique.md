# 02 — Mesure dynamique : quoi mesurer en plus, et comment ne pas mentir

Le profileur instrumenté a la bonne architecture (hooks émis avant l'optimiseur, un arbre
par thread, un dump écrit à la sortie, un nom par fonction joint après coup). Cette fiche
n'y touche pas : elle l'**étend** par couches, chacune opt-in et chacune dite
« perturbante » ou non.

## M1 — Compter les allocations de la staticlib

Prérequis de tout le reste (§42, §493.1). Les « portes » du runtime qui allouent sans passer
par une déclaration que la redirection sait renommer :

| Porte | Fichier | Taille | Résidence |
|---|---|---|---|
| chunk d'arène | `mem/arena/chunk.rs` | `CHUNK_SIZE` (64 KiB) | libre-liste conservée jusqu'à `MAX_FREELIST_CHUNKS` (8) par contexte |
| bloc `Shared<T>` | `mem/shared/shared_obj.rs` + `mem/recycle/shared_cache.rs` | 16 B d'en-tête + charge, classes de 16 B jusqu'à 1024 | le cache garde les blocs libérés |
| frame de coroutine, args de `spawn` | `concurrency/frame_pool.rs` | taille exacte | seaux par taille, par thread |
| pile de tâche | `concurrency/stack/block.rs` | 1 MiB **réservés**, pages **committées** à la demande | la réservation ne coûte pas de RSS |
| pile de thread | `concurrency/thread/os_thread.rs` | 2 MiB | idem |
| tampon de `axle_string_concat_n` | runtime | variable | — |

Mécanisme : chaque porte appelle `profile::note_runtime_alloc(kind, bytes)` /
`note_runtime_free(kind, bytes)`. Un build non profilé ne paie qu'une **charge atomique
relâchée** de « le profileur est armé » (le drapeau qu'`is_active` lit déjà). Le `kind` est
un enum de **tier** : le dump distingue enfin `arena`, `shared`, `frame`, `stack_reserved`,
`stack_committed`, `heap`, `huge`, `string_pool`.

Deux conséquences à écrire dans le rapport, pas dans un commentaire :

- une pile de tâche se compte **deux fois** (réservé / committé) — seul le second est du RSS ;
- le cache ne rend pas la mémoire : `libéré` ≠ `rendu à l'OS`. Le rapport donne les deux
  colonnes (`live`, `resident`), la seconde bornée par la capacité des caches.

La garde est celle de §42 : `frees == allocs` redevient un gate correct sur le corpus
marqué `ALLOC_BALANCED` (plancher de 90 échantillons), et le sous-système `async` cesse
d'être à `N/0`.

## M2 — L'attribution au **site**, pas seulement à la fonction

Aujourd'hui un chemin dit « `hot()` a demandé 400 Mo ». Il faut « ligne 14, le `new
i64[n]` ».

`alloc_track.rs` garde déjà, par pointeur, le chemin d'appel de l'allocation (il sert aux
diagnostics de double libération). L'extension est une colonne : `site: SiteId`, posé par
un appel `__axle_prof_site(site)` que codegen émet **juste avant** chaque allocation d'un
build profilé et que le runtime consomme (valeur par thread, remise à zéro après usage).

- **Pourquoi pas un argument en plus.** La redirection renomme des déclarations au niveau du
  module ; faire porter un `site` à la signature de `malloc` multiplierait les variantes.
  Un appel séparé est le seul geste qui ne touche aucune signature.
- **Où.** Codegen l'émet depuis le lowerer d'allocation, qui connaît le nœud (`HirNodeId`)
  qu'il transcrit : rien n'est dérivé (CONV-001). La table `SiteId → (fonction, nœud, span,
  genre)` est écrite dans `<binaire>.axlemap` v2, par le pilote, qui a le `SourceMap`.
- **Bénéfice annexe : la table des fuites.** Chaque pointeur encore vivant à la sortie est un
  triplet (site, chemin, octets). C'est la liste des fuites **avec leur pile**, sans
  tampon supplémentaire : la table par pointeur existe.

## M3 — Une série temporelle bornée, un pic qui sait qui le tient

**L'horloge de la série est logique** : le nombre d'événements mémoire (allocation +
libération) depuis le début. Elle est déterministe, donc comparable d'une exécution à l'autre ;
le temps mural est une colonne à part.

- **Série.** Un échantillon `(clock, live, alloc_total)` tous les `stride` événements ; quand
  le tampon atteint 4096 points, on jette un point sur deux et `stride` double. Borné,
  déterministe, sans allocation après l'armement.
- **Pic.** Le compteur global `live` garde son maximum. Quand il dépasse le maximum précédent
  d'au moins 1 %, le runtime copie `live` de **chaque nœud** (O(nœuds)) dans un instantané
  unique — le dernier, donc celui du plus haut pic — avec l'horloge et le chemin de
  l'allocation qui l'a franchi. L'amortissement est logarithmique en la croissance.
- **Ce que ça permet.** « Le pic est à 412 Mo à l'événement 90 211 ; voici qui tenait quoi à
  cet instant, du plus gros au plus petit ; voici la pile de l'allocation qui l'a franchi. »
  C'est la question que le profil actuel ne peut pas poser, parce que `peak_live` par nœud
  somme des pics qui n'ont pas eu lieu au même moment (le commentaire de `total_peak` le dit).
- **Fuite.** Une série dont `live` ne redescend jamais entre deux points du même chemin est
  signalée « monotone » ; ce n'est pas un verdict, c'est un indice avec la plage d'événements.

## M4 — Des comptes d'exécution exacts : l'horloge logique du CPU

Le temps mural d'une fonction n'est pas citable ; le **nombre de fois qu'une ligne s'est
exécutée** l'est. Les compteurs de nœud sont la pièce qui fait du listing annoté
([04](04-surface-mcp-et-ascii.md)) un objet exact.

| Niveau | Ce qui est compté | Perturbation |
|---|---|---|
| `off` | rien de plus que les entrées de fonction (déjà là : `calls`) | aucune de plus |
| `loops` | les entrées de corps de boucle et les bras d'`if` | une incrémentation par itération |
| `statements` | chaque instruction HIR | maximale |

- **Émission.** À l'endroit où l'attribution observe déjà (`expr/dispatcher.rs`, et
  `stmt/dispatcher.rs`, que la page d'attribution note comme non câblé) : le dispatcher
  prend l'identifiant du nœud et émet `atomicrmw add monotonic` sur un tableau global de
  `u64`. **Le dispatcher ne décide de rien** : il transcrit l'identifiant que sema a
  attribué, et la sélection (`loops` / `statements`, ou « seulement `fn:foo` ») est un
  paramètre du build, pas une dérivation de la forme du HIR.
- **Identité d'un compteur.** Un `CounterId` dense, minté à l'émission, écrit dans
  `.axlemap` v2 avec `(fonction, nœud, span, genre)`. Jamais une table indexée par
  `HirNodeId` côté runtime : les ids de nœud ne sont pas un index (leur unicité est un
  contrat que dix tables portent déjà, et un nœud re-matérialisé rend un id inconnu).
- **Le prix, dit.** Un `atomicrmw` dans une boucle **interdit la vectorisation** et gêne
  l'inlining. Le rapport porte `perturbation: {counters: statements, vectorise: no}` et le
  mode par défaut est `off`. C'est aussi pourquoi la restriction à des fonctions nommées
  existe : on mesure la boucle suspecte, pas tout le programme.
- **Rendu déterministe.** `travail(ligne) = comptes × poids statique du nœud` donne un
  « CPU logique » identique d'une machine à l'autre. Les poids sont des constantes de
  modèle ([03](03-analyse-statique.md)), jamais des mesures.

## M5 — La pile : profondeur et octets natifs

Le crochet d'entrée lit l'adresse d'une variable locale : c'est le pointeur de pile à
l'appel, sans coût mesurable. Par thread et par nœud, on garde le minimum, d'où :

- **`stack_bytes`** d'un chemin = pointeur de pile du premier frame − minimum atteint ;
- **`depth_max`** = profondeur maximale de la pile d'ombre (déjà connue, jamais exportée) ;
- le **headroom** d'une tâche = `1 MiB − stack_bytes`, ce qui répond à « cette récursion
  tient-elle sur une tâche ? » sans qu'une pile soit débordée pour le savoir.

## M6 — Le temps mural, corrigé de l'instrument

Les hooks coûtent deux lectures d'horloge et un verrou par appel. Au démarrage, le runtime
mesure `hook_ns` (un million de paires vides) et le dump le porte. Le rapport affiche
`self_ns` **et** `self_ns − calls × hook_ns` (borné à 0), l'étiquette `empirical_estimate` et
la phrase « surestime les fonctions courtes et très appelées ». Ça ne rend pas la mesure
exacte ; ça empêche qu'une fonction d'une instruction paraisse chaude parce qu'elle est
appelée dix millions de fois.

## M7 — Les chemins d'exception

Le crochet de sortie n'est émis que sur la sortie propre (§491). La pile d'ombre ne se
répare qu'à la prochaine sortie englobante. Le correctif est local au `catch` : relire
`prof_depth_slot` à l'entrée du handler et appeler `__axle_prof_exit` avec. **Garde** :
un échantillon qui attrape puis appelle `h()`, dont le dump doit contenir `g;h` et jamais
`g;f;h`.

## M8 — Le format `axle-profile 2`

Texte, comme aujourd'hui : on l'écrit une fois, un lecteur le consomme, et un humain peut
l'ouvrir. L'en-tête est la constante partagée `axle_common::abi::profile_format::HEADER`,
qui monte à `# axle-profile 2` ; le lecteur refuse une version qu'il ne comprend pas.

```text
# axle-profile 2
meta   clock=logical+wall hook_ns=<n> counters=loops opt=3 target=<triple> threads=<n>
thread 0 main
node   12;7;3 <calls> <self_ns> <alloc> <live> <peak> <stack_bytes>
tier   12;7;3 <tier> <alloc> <count> <live> <resident>
site   12;7;3 <site> <alloc_bytes> <count> <peak>
count  <counter_id> <hits>
series <clock> <live> <alloc_total>            # ≤ 4096 lignes
peak   <clock> <live> 12;7;3                   # le chemin qui a franchi le pic
held   12;7;3 <site> <bytes>                   # qui tenait quoi à cet instant
leak   12;7;3 <site> <bytes>                   # encore vivant à la sortie
```

Les colonnes de `node` ne bougent pas d'ordre ; une colonne nouvelle s'ajoute à droite.
Le mot-clé de ligne et l'ordre des colonnes passent dans `profile_format` (aujourd'hui
seul l'en-tête y est : §495).

## Ce que la mesure ne fait pas, et le dit

- Elle ne mesure pas le programme livré : `perturbation` est un champ du rapport.
- Elle ne voit pas l'intérieur d'un natif Rust : le temps y est le `self_ns` de l'appelant.
- Elle ne dit rien des verrous : un thread parqué sur un `synchronized` n'a pas de colonne.
- Un programme à plusieurs threads a des **totaux** déterministes et un **pic** qui ne l'est
  pas ; le rapport porte `nondeterministic: peak (threads)`.
- LLVM peut retirer une paire allocation / libération à `-O2` (la déclaration redirigée
  garde ses attributs d'allocateur). La mesure est donc celle du binaire **optimisé** ; la
  différence entre un profil à `-O0` et un à `-O3` est exactement ce que LLVM a acheté.
