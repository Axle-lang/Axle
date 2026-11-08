# 04 — La surface : outils MCP, listing annoté, rendus ASCII

## Ce que l'agent doit pouvoir demander

| Question de l'agent | Aujourd'hui | Avec ce plan |
|---|---|---|
| combien ce corps peut-il allouer, au pire ? | lire de l'IR, compter | `axle_cost` → plages par site, avec symboles |
| quel site fuit ? | `axle_own unreleased`, sans taille | `axle_cost` : retenu conservateur **et** son poids |
| où est passée la RAM de cette exécution ? | `axle profile`, terminal | `axle_profile view=memory` : tiers, sites, pic et qui le tient |
| pourquoi cette ligne coûte ? | rien | `axle_listing fn:f` : la ligne, le nœud, la décision, le compte |
| qu'a retiré `-O3` ? | deux dumps | `axle_matrix stage=profile` : `-O0` contre `-O3`, ce qui diffère |
| comment ça passe à l'échelle ? | rien | `axle_profile sweep` : courbe, ajustement, plage statique |
| quelle est la pile quand ça déborde ? | rien | `axle_profile at=peak` : la pile, l'allocation franchissante |

## Nommage

Le serveur a des noms plats `axle_*`, et `AXLE_PROJECT_INTELLIGENCE_SPEC` propose des familles
(`analysis.analyze_memory`, `runtime.profiling`). Ce plan garde les noms plats déjà publiés ;
la correspondance, pour le jour où la proposition de familles est adoptée :

| Outil | Famille proposée |
|---|---|
| `axle_cost` | `analysis.analyze_memory` (+ travail) |
| `axle_profile` | `runtime.profile` |
| `axle_listing` | `analysis.explain` |
| `axle_matrix` (stage étendu) | `runtime.compare` |

## `axle_cost` — l'analyse sans exécuter

```text
entrée  : inline | file | project  +  fn:<nom> | body   (un corps sans main est admis)
          assume : { "n": [0, 1000000], "w": 64 }        (symboles → intervalle ou valeur)
mode    : summary | fn:<nom> | sites | tiers | stack | leaks | worst
sortie  : verdict-first ; data = le Report ; view = le rendu ASCII borné
```

- **Un corps sans `main`** : sema accepte `EntryPoint::Optional`. L'outil analyse la fonction
  nommée comme un point d'entrée sans exiger de programme complet.
- **`assume`** est la seule façon d'injecter une connaissance : il ne **prouve** rien, il
  **restreint** le domaine d'évaluation. Le rapport répète les hypothèses en tête, pour
  qu'un nombre ne soit jamais lu sans elles.
- **`worst`** : la chaîne d'appels de plus fort coût (mémoire ou travail), avec la plage de
  chaque maillon — c'est la « pile d'appel » du pire cas, statique.
- Chaque `unknown` imprime sa raison et `what_would_unblock()`.

## `axle_profile` — l'exécution mesurée

```text
entrée  : inline | file | project
run     : args, stdin, timeout_ms, memory_cap_mb      (les plafonds sont obligatoires, cf. 05)
entry   : fn:<nom> + gen:{...} | sweep:{ param, from, to, steps }      (cf. 05)
opt     : 0..3          counters: off | loops | statements | fn:<noms>
view    : summary | tree | top | flame | memory | timeline | peak | leaks | lines:<fn> | sweep | diff
at      : peak | first_over:<octets> | node:<id>           (la pile à un instant)
```

Le build porte `--profile-hooks` dans **le même processus** que le serveur : le MCP lie déjà
`axle_codegen`, il appelle `with_profile(Profiling::On)` et n'a pas besoin du `.axlemap`, car
il tient le `HirProgram` (noms, fichiers, lignes). Le binaire tourne dans le sandbox, sous
les plafonds de [05](05-entrees-et-oracle.md).

## `axle_listing` — l'objet qui vaut l'IR

C'est la pièce centrale : **une ligne de source par ligne de sortie**, avec ce que
l'agent aurait cherché dans l'IR.

```text
axle_listing fn:buildGrid  opt=0,3  profile=sweep(w=h=64)             verdict: pass
 L   NŒUD    SOURCE                         TIER   OCTETS (hi)   EXÉC   INSTR O0→O3   GARDE   NOTE
 3   n41     let cells = new i64[w*h]       heap   8·w·h+16        1     12 →  6        —       retenu → rendu
 5   n47     for (y of 0..h) {              —      —              64     7 →  2       —       trip=h (stampé)
 6   n52       let row = new i32[w]         stack  4·w            64     5 →  0       —       élidé à -O3 (alloca → registre ?)
 7   n55       for (x of 0..w) {            —      —            4096     9 →  4       —       vectorisé (vf=4)
 8   n61         cells[y*w+x] = f(x,y)      —      —            4096    14 →  3       oob 4096→0  garde prouvée par relational
 9   n66         let c = new Cell(x,y)      heap   24           4096     —            —       FUITE POSSIBLE : preuve refusée (E.1)
TOTAL INSTR  : 47 → 15       gardes de bornes : 4096 → 0      appels : 4161
```

Chaque colonne est un fait **déjà** calculé quelque part ; le listing est une **jointure** :

| Colonne | Source |
|---|---|
| NŒUD, SOURCE | HIR + `SourceMap` |
| TIER, OCTETS | [03](03-analyse-statique.md) |
| EXÉC | compteurs de [02](02-mesure-dynamique.md) (M4) |
| INSTR O0 | attribution IR → nœud, comptée par nœud |
| INSTR O3 | **comptée par fonction** (voir limite) ; par nœud si l'attribution par métadonnée est acceptée |
| GARDE | `bounds_traps` restants / élidés, journal de décisions |
| NOTE | le refus ou la preuve qui explique la ligne (`Blocker`, `what_would_unblock`) |

**La limite honnête.** À `-O3` les noms SSA ne survivent pas, donc une instruction ne
remonte pas à un nœud. Deux voies, dont la seconde est optionnelle :

1. **Par fonction** : le total d'instructions et les gardes restantes à `-O3`, mises face
   aux comptes par nœud à `-O0`. Suffisant pour « combien a-t-on gagné ici ».
2. **Par métadonnée** `!axle.node` posée sur chaque instruction émise, dans une compilation
   d'inspection seulement. LLVM conserve les métadonnées d'une instruction qu'il garde, et
   les perd ou fusionne quand il combine. C'est une approximation honnête, qui coûte une
   garde : l'IR optimisé **sans** les métadonnées doit être instruction pour instruction
   celui du build non annoté, sinon la voie est refusée (même exigence que le test
   d'attribution actuel : la présence de l'observateur ne change pas le module).

## `axle_matrix` étendu

La cellule est déjà un vecteur de comptes nommés (`Counts`) : ajouter un `stage` est
l'extension naturelle, et le delta par rapport à la base reste la même opération.

| `stage` | La cellule compte | Coût | Déterministe |
|---|---|---|---|
| `llvm`, `hir` | (existant) | compile | oui |
| **`cost`** | la plage statique évaluée sous `assume` : octets lo/hi, travail, retenu | compile + analyse | oui |
| **`profile`** | `calls`, `alloc`, `peak`, `held`, `work` après exécution | compile **+ exécution** | oui, pour une entrée fixée et un seul thread |

- Les configurations existantes servent telles quelles : `opt` et `without: [passes]`. Le
  « **ce que LLVM a acheté** » est `stage=profile` à `opt:0` contre `opt:3` ; le « **ce que
  cette passe a acheté** » est `without: ["licm"]` sous `stage=cost`.
- Parce qu'une cellule `profile` exécute, la grille est **bornée** : nombre de cellules,
  timeout par cellule, plafond mémoire, et une exécution par cellule (les métriques
  logiques n'ont pas besoin d'être répétées).
- Les cellules identiques à la base ne sont pas imprimées : la sortie reste lisible à
  4×4 comme aujourd'hui.

## Les rendus ASCII

Principes, dans l'ordre de leur importance pour un modèle :

1. **Les nombres d'abord, les barres ensuite.** La barre est une aide à la lecture ; la
   colonne exacte est ce qu'on cite.
2. **Déterministe.** Même rapport, mêmes octets : tri stable (valeur décroissante, puis
   nom), arrondis fixes, unités IEC (`KiB`, `MiB`), aucune date, aucun chemin absolu.
3. **Borné.** Largeur par défaut 100 colonnes (`width`), budget en octets comme `axle_hir`
   (14 000 par défaut), `truncated: true` et un curseur `next` quand on coupe.
4. **ASCII pur sur demande** (`ascii: true`) : les boîtes `│ ├ └ █ ▁▂▃▄▅▆▇` deviennent `| + - # . : o`.
5. **Aucun calcul dans le rendu.** Un rendu est une fonction pure d'un `Report`.

### Arbre d'appels (`view=tree`)

```text
total 2.31 s   alloc 612 MiB   pic 412 MiB   calls 1 904 112                 [-O3, hooks, hook_ns=41]
main                              incl 100.0%  self   0.4%  alloc    0 B
├─ load                           incl  38.2%  self   3.1%  alloc 288 MiB  peak 288 MiB  held 288 MiB  ← tient le pic
│  └─ parseRow            ×812 340 incl  35.1%  self  35.1%  alloc 288 MiB
├─ simulate                       incl  57.9%  self   1.2%  alloc 324 MiB  peak 124 MiB  held   0 B
│  ├─ step                ×1 200   incl  56.7%  self  49.8%  alloc 320 MiB
│  └─ collide             ×1 200   incl   6.9%  self   6.9%  alloc   4 MiB
└─ report                         incl   3.5%  self   3.5%  alloc   0 B
```

### Icicle (`view=flame`) — la largeur est le temps

```text
|main                                                                                      |100%
|load                      |simulate                                              |report |
|parseRow                  |step                                        |collide  |       |
|##########################|############################################|#########|#######|
```

Un cadre plus étroit que `width/100` est replié dans son parent (`…`) pour que la ligne
reste lisible ; la somme repliée est imprimée.

### Mémoire dans le temps (`view=timeline`)

```text
live (MiB)   événements mémoire : 0 ──────────────────────────────────────────► 1.9 M
 412 |                                          ▄▇██▇▅▃
 300 |                              ▂▄▆▇█▇▇▇▇▇▇█████████▆▄▂
 150 |              ▂▃▅▆▇▇▇▇▇▇▇▇▇▇▇▇
   0 |▁▁▂▃▃▄▅▆▇
     +---------+---------+---------+---------+---------+
     load ──────────────► simulate ─────────────────────► report
  ▲ pic 412 MiB @ evt 1 204 330 par load > parseRow  (L14: new Row[])      pente finale: monotone
```

### Qui tient le pic (`view=peak`)

```text
pic 412.0 MiB @ evt 1 204 330      franchi par  main;load;parseRow  site L14 (new Row[n])
 held                  site                         tier    part
 288.0 MiB   load;parseRow     L14 new Row[n]       heap    69.9 %
 124.0 MiB   simulate;step     L31 new Cell[w*h]    heap    30.1 %
   0.0 MiB   (reste)                                 —        0.0 %
```

### Balayage et ajustement (`view=sweep`)

```text
sweep entry=sortRows  param=n  ladder: 0 1 2 4 8 … 262144   (10 points, 1 exécution chacun)
   n   calls      alloc_B      peak_B       work         static hi(alloc)   ✓
 1024   2 049      32 784       16 400      183 296       ≥ 16 400+16           ✓
 8192  16 385     262 160      131 088    1 982 464                          ✓
65536 131 073   2 097 168    1 048 592   25 165 824                          ✓
 fit alloc_B : 32·n + 16        résidu 0 sur 10 points   (exact — ajustement affine)   empirical_estimate
 fit work    : ≈ n·log₂n·a      pente log-log 1.12→1.07   (n log n plausible)           empirical_estimate
 static      : alloc hi = 32·n + 16  ⇒ mesuré = borne haute   (serré)
```

### Diff (`view=diff`, `axle_matrix`)

```text
cellule            base(O0)   O3        Δ
calls              4 161      4 161     0        (les hooks précèdent l'optimiseur)
alloc_count        4 160      1         −4 159   LLVM a retiré 4 159 paires new/free (non échappantes)
bounds_traps       4 096      0         −4 096   preuve relationnelle (axle_why not:bounds → vide)
instr              47         15        −32
```

## Les trois façades du même `Report`

| Façade | Rend | Consomme |
|---|---|---|
| MCP | enveloppe verdict-first, `data` JSON + `view` ASCII | l'agent |
| CLI | `axle profile --format ascii\|json\|svg` ; ASCII par défaut quand stdout n'est pas un terminal | l'humain, la CI |
| SVG | les deux flamegraphs existants + le chronogramme | l'humain |

C'est la forme de §X1 : un `Report` calculé une fois, trois projections. Le SVG reste, pour
l'humain ; il n'est plus le seul rendu.

## Le contrat avec l'enveloppe

- `verdict` : `pass` (rapport produit), `degraded` (un plafond a coupé l'exécution, la
  mesure est une borne basse), `fail`, `blocked` (outil d'exécution indisponible).
- `summary` tient en une ligne : `pic 412 MiB, alloc 612 MiB, 1.9 M appels ; tient le pic :
  load;parseRow`. Un agent décide de la suite avec elle seule.
- Chaque grandeur porte `kind` : `static_fact` ou `empirical_estimate` (le vocabulaire de
  §X12), et les champs muraux sont isolés pour que le reste soit comparable octet pour octet
  (§92, empreinte déterministe).
