# Perf ⚡

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Gains de débit ; sains par omission aujourd'hui (aucune régression de
correction). Le catalogue par fait manquant, avec le prérequis qui bloque chaque
levier, vit dans [`optimisations.md`](optimisations.md).*

Les entrées sont regroupées par nature du coût : valeurs et bornes, allocation
et propriété, appels et attributs LLVM, boucles, runtime de concurrence, entrées
et sorties, taille et temps de build. Chaque entrée porte **Coût** (🔴 chemin
chaud, 🟡 occasionnel, 🟢 froid).

## Index

| id | Titre | Coût | Zone |
|---|---|---|---|
| 306 | `floorDiv` garde un `sdiv` corrigé là où un `ashr` suffit | 🟡 | sema + codegen |
| 308 | Un champ de `self` lu par pointeur brut est rechargé à chaque itération | 🔴 | codegen + sema |
| 309 | Une sortie `axle_panic_*` écarte la boucle du vectoriseur (les appelés stables, directs ou par trait, sont livrés ; restent les appelés qui bouclent et les stockages non scalaires) | 🔴 | sema bornes + transforms |
| 310 | `default<O3>` n'est pas à point fixe (la queue vectoriseur est livrée, reste la seconde passe) | 🟡 | pipeline LLVM |
| 312 | `floorToInt() as i32` : conversion saturante 64 bits puis troncature | 🟡 | stdlib + codegen |
| 315 | Indice `i64` vers `i32` : `shl 32` / `ashr` avant le `gep` | 🟢 | sema bornes |
| 316 | Agrégats par valeur : `extractvalue` et bruit SLP | 🟡 | codegen ABI |
| 317 | Bruit d'IR : `fadd contract 0.0`, `assume` à `-O3`, `vectorize.enable=false` à `-O1` | 🟢 | codegen |
| 319 | `main` libère tout juste avant `__axle_exit(0)` | 🟢 | sema mémoire |
| 322 | TBAA : un élément de tableau et un champ de même type partagent une feuille | 🟡 | codegen metadata |
| 323 | Le niveau par défaut `-O1` laisse 1,1× à 2,7× sur le code numérique | 🟡 | pipeline LLVM |
| 324 | `f64x8.fma` devient huit appels `fma` de la libm à la cible de base | 🟡 | simd + runtime |
| 325 | `StringBuilder._reserve` ne se replie pas en `realloc` dans la stdlib livrée | 🟢 | stdlib + sema |
| 328 | Une classe qui a une base paie toujours le `memset` pré-constructeur : un `throw` alloue par `calloc` | 🟢 | sema + codegen |
| 330 | Pas de multiversion des boucles auto-vectorisées (base v2 contre CPU moderne) | 🟡 | runtime + codegen |
| 395 | `ArrayList.removeAt` réalloue tout le tampon à chaque suppression | 🟡 | stdlib + sema |
| 396 | `indexOf` / `lastIndexOf` sont des scans naïfs, et `charAt(i)` est O(n) | 🟡 | stdlib |
| 356 | `huge_calloc` peuple de force une mapping que `calloc` laisserait paresseuse | 🟡 | runtime |
| 668 | L'arène : base de sûreté, trou des fermetures, dérives de doc | 🟡 | sema mémoire + docs |
| 669 | Un argument prêté à un appel disqualifie la boucle d'arène et le tableau de trame | 🔴 | sema mémoire |
| 671 | Un tableau d'arène dont les éléments se libèrent n'a pas de finaliseur | 🟡 | sema + codegen + runtime |
| 672 | L'enfant possédé d'un conteneur d'arène construit par un appel (non inliné) est forcé sur le tas | 🟡 | sema mémoire |
| 674 | Un petit objet rendu puis libéré par l'appelant passe par le tas | 🟡 | sema mémoire + codegen |
| 358 | Un tampon de cadre pèse sur la pile d'une fonction récursive | 🟢 | sema + codegen |
| 359 | La croissance de `ArrayList` clone le garde de sa copie dans chaque appel inliné | 🟡 | stdlib + sema |
| 360 | Les bornes de `main` dans `dijkstra_heap` survivent à `-O3` | 🟡 | sema bornes |
| 304 | À `-O1`, l'inliner duplique les bornes vives et rien ne les replie | 🟡 | pipeline LLVM |
| 213 | Le domaine ne sait pas énoncer un produit de deux champs | 🟡 | sema bornes |
| 212 | Pas de forme « un champ ≤ une constante » dans les invariants de classe | 🟡 | sema bornes |
| 528 | Les invariants de classe se vérifient en re-résolvant chaque méthode à chaque tour | 🟡 | sema bornes |
| 530 | Les faits de propriété sont reconstruits par chaque passe qui les lit | 🟡 | sema mémoire |
| 640 | Un stencil d'image garde une trappe par charge : l'indice est une variable portée (`at = at + 3`) ou `base + clamp(k)`, pas le compteur | 🔴 | sema bornes |
| 546 | `x as i32` sur un flottant borné juste avant par `min` / `max` reste un `fptosi.sat` | 🟡 | sema plages + codegen |
| 547 | Un petit helper qui prend un struct par valeur n'est pas inliné dans la boucle par pixel qui l'appelle deux fois | 🟡 | inliner |
| 565 | Un alias local d'un champ `Shared<T>` garde sa paire inc/dec atomique à chaque tour, alors que `self` tient l'objet | 🔴 | sema mémoire + codegen |
| 566 | La charge de longueur d'un tableau reste dans la boucle derrière la première garde | 🟢 | codegen bornes |
| 568 | À `-O0`, les gardes de bornes que sema a prouvées sont émises quand même | 🟢 | sema bornes + codegen |
| 569 | Un indice masqué ou affine en deux compteurs garde sa garde jusqu'à `-O3` | 🟡 | sema plages |
| 570 | `x.sqrt()` sur un `f32` passe par une fonction de la stdlib, sur un `f64` par l'intrinsèque | 🟢 | sema intrinsèques |
| 571 | Un flottant prouvé positif ne donne pas un indice positif une fois converti | 🟡 | sema plages |
| 574 | Une transcendante « vectorisée » retombe en appels libm scalaires : aucune bibliothèque mathématique vectorielle | 🔴 | runtime SIMD + codegen |
| 575 | Des opérations à une instruction n'ont pas de nom dans le langage : `fma`, `copysign`, `clamp`, rotations, comptage de bits | 🟡 | stdlib math + langage |
| 577 | `@float(fast)` n'active pas les estimations de réciproque : `x / sqrt(y)` reste une racine et une division | 🟡 | codegen attributs |
| 578 | `cbrt` est un appel libm scalaire qui bloque la vectorisation de sa boucle | 🟢 | stdlib math |
| 643 | Un indice `base + i` dont `base` ne bouge pas dans la boucle est pris pour un accès dispersé et reçoit le déroulage ×8 | 🟡 | sema boucles |
| 644 | Presque toutes les fonctions portent `inlinehint` : l'IR double à `-O2` par repli | 🟡 | sema inline |
| 6.8 | Le temps de build est le backend, et le backend est les bornes | 🔴 | sema bornes → codegen |
| 6.0 | Métadonnées LLVM bloquées côté moteur (`range`, `!range` enum) | 🔴 | kernel + codegen |
| 6.3 | `!dereferenceable` résiduel et `!alias.scope` / `!noalias` | 🔴 | codegen metadata |
| 6.2 | Sema → HIR : décisions encore dans codegen (`tbaa`, alignement) | 🟢 | sema/codegen |
| 119 | `Shared<T>` local à un fil paie le chemin partagé (élision d'allocation perdue) | 🟡 | sema tier + codegen |
| 271 | Compteurs atomiques dans du code confiné au fil | 🟡 | codegen |
| 217 | Cinq gardes de refcount par itération, non éliminables | 🟡 | codegen + runtime |
| 272 | Base de pointeur venue d'un `i64` : provenance perdue, `align 1` | 🟡 | codegen |
| 185 | Tâche sans arène qui mint quand même son `ArenaSlot` | 🟡 | runtime |
| 6.1 | Tier arène : promotion du graphe possédé à élargir | 🔴 | sema escape |
| 6.1b | Tier arène : code ABI mort et deux curseurs sur les mêmes octets | 🟢 | runtime |
| 6.11 | LTO inter-langage pour inliner le cache d'allocation | 🟡 | runtime + link |
| 6.4 | Opt. d'IR longue traîne : LSR, tableau sur pile, DSE, CSE, LICM, réduction | 🔴 | sema transforms |
| 5.8 | Suites des optimiseurs scalaires : TRE, LICM, CSE, peephole | 🟡 | sema transforms |
| 15.9 | Catalogue d'opportunités (audit sprint-02) | 🟡 | référence |
| 6.5 | Forme d'émission : agrégats, épilogue, `stamp_type_id`, payload d'enum, lifetime | 🟡 | codegen |
| 6.10 | Densité d'une hiérarchie de classes | 🟢 | layout |
| 186 | `build_by_trait` dérivé plusieurs fois par compilation | 🟢 | sema |
| 269 | Rien ne dit qu'une fonction ne s'exécute qu'une fois | 🟡 | sema |
| 125 | `Console::print*` : un appel natif par écriture, tampon non maîtrisé | 🔴 | runtime I/O |
| 145 | L'injecteur est un `Mutex<VecDeque>` unique | 🔴 | concurrence |
| 146 | Fin d'un job d'offload réveille tous les porteurs parqués | 🟡 | concurrence |
| 148 | Un `spawn` réparti suivi d'un `await` coûte bien plus que le local | 🔴 | concurrence |
| 149 | Le porteur qui boote ne court aucune des tâches qu'il lance | 🟡 | concurrence |
| 168 | Équipe lancée en rafale : tassement sur un petit nombre de fils | 🟡 | concurrence |
| 179 | Fin d'offload ne réveille pas un porteur parqué sur sa file d'événements | 🟡 | concurrence |
| 180 | Échéance de tâche non retirée quand la tâche repart avant elle | 🟡 | concurrence |
| 181 | `close()` diffuse l'abandon à tous les fils à boucle d'événements | 🟡 | réseau |
| 182 | `accept()` bloquant garde un ouvrier d'offload et sonde | 🟡 | réseau |
| 183 | Lecture/écriture bloquante prend toujours un ouvrier et une copie | 🟡 | réseau |
| 184 | Résolution de nom bornée coûte un ouvrier, un fil et un canal | 🟢 | réseau |
| 199 | Flux bloquant réveille son ouvrier à chaque tranche au repos | 🟡 | réseau |
| 187 | Taille du pool de porteurs ignore le quota `cpu.max` d'un cgroup | 🟡 | host |
| 208 | L'injecteur cherche la plus ancienne tâche d'un porteur en balayant | 🟡 | concurrence |
| 95 | Aucune mesure de dérive du tas dans la durée | 🟢 | mesure |
| 6.9 | Plancher d'un binaire : ce qui reste après le sevrage de `std` | 🟡 | runtime + link |

---

## Valeurs et bornes

### 306. `floorDiv` garde un `sdiv` suivi de sa correction de signe là où un `ashr` suffit 🟡

**Coût** 🟡 (chemin le plus chaud d'un programme de voxel, par accès).

**Le fait.** La division entière par le bas, écrite sans primitive
(`q = a / b; if (a - q * b < 0) { q--; }`), produit un `sdiv` par puissance de deux
suivi de sa correction, là où un `ashr` rend le même quotient. LLVM ne reconnaît pas
l'idiome « tronqué puis corrigé » : `sdiv`, `shl`, `sub`, `ashr 31`, `add` au lieu
d'un seul `ashr`.

**Ce qui est fait.** Le pendant `wrap` (`m = v - (v / s) * s; if (m < 0) { m += s; }`)
est borné à `[0, s - 1]` : `range` lit `x - (x / d) * d` comme `x % d`
(`range/remainder.rs`) et raffine l'environnement par la condition sur chaque branche
d'un `if` (`range/narrow.rs`). L'index d'anneau `wrap(cz) * 17 + wrap(cx)` vaut
`[0, 288]` et perd sa trappe quand `wrap` est dans le corps de l'appelant. Gardes :
`remainder_corrected_index_needs_no_trap.axle` contre
`remainder_uncorrected_index_keeps_trap.axle`, lus par `remainder_index_ir.rs`.

Le même bornage traverse un appel de méthode : `wrap` est une méthode de classe
appelée par une liaison (`view.wrap(z)`), et `eval` lit le résumé de retour de la
cible `Method`, que le producteur publie sans prémisse quand le corps borne son
résultat quel que soit l'argument (`range/callees.rs`, `shared/return_summary.rs`).
Gardes : `remainder_method_index_needs_no_trap.axle` contre
`remainder_method_unbounded_index_keeps_trap.axle`, lus par `return_summary_ir.rs`.
La lecture d'un paramètre réécrit par le corps ne sert plus sa graine d'entrée
(`param_copy_rewritten_return_keeps_trap.axle`). Sur voxel à `-O3`, les appels
`axle_panic_oob(i64 _, i64 289)` passent de 86 à 0. Une garde dont la longueur est un
en-tête de tableau de tas n'est pas une constante pour `maybe_elide` : elle tombe par
le `llvm.assume` posé sur l'argument d'un appel, que LLVM replie ensuite.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/bounds/range/` ;
`crates/2-sema/axle_sema/src/hir_passes/numeric/` (où vivrait la réécriture).

**Docs.** `.claude/docs/sema/analyses/value-range/range.md`,
`.claude/docs/codegen/optimization/const-div.md`.

**Fait manquant.**

1. Le `ashr`. L'idiome est un couple de déclarations (`let q = a / B`, puis
   `if (a - q * B < 0) { q-- }`) ; `abs_idiom` fournit le modèle d'une réécriture de
   couple, mais la table de pré-vérification tourne **avant** `inline_trivial`. Dans
   `floorDiv(self, a, b)` le diviseur est un paramètre : le littéral `16` n'existe
   qu'une fois la fonction inlinée dans l'appelant, où aucune réécriture ne repasse.
   Il faut soit une passe de forme après l'inlining (avec propagation de la
   constante), soit une primitive de surface (`floorDiv` / `floorMod`, décision de
   langage). Sans l'un des deux, pas de réécriture soutenable.

**Garde.** Pour le 1 : un échantillon `compile_pass` de `floorDiv` par 16 dont l'IR
final ne contient plus de `sdiv` (test d'IR sur le modèle de `float_div_ieee_ir.rs`).
Rouge aujourd'hui.

**Dépendances.** §6.8, §213.

---

### 304. À `-O1`, l'inliner duplique les bornes vives et rien ne les replie 🟡

**Coût** 🟡 (taille de code et nombre de trappes dupliquées, pas le temps d'exécution
direct).

**Le fait.** Les `llvm.assume` que sema émet pour une garde élidée ne sont
consommés par personne au niveau par défaut : la spec de `-O1`
(`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`) ne porte ni InstCombine,
ni CVP, ni GVN. L'inliner à modèle de coût duplique donc chaque garde restante dans
ses appelants. `-O2` en duplique moins, mais `-O3` en paie davantage qu'à `-O1`.
Le motif de comptage `^ *call void @axle_panic_oob` ne voit pas les
`tail call void @axle_panic_oob` que `-O2`/`-O3` posent : compter sans ancre.

**Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`
(`announce_arg_range`, émission des `assume`) ; `hir_codegen/optimization/intrinsics/assume.rs`
(l'helper `@llvm.assume`) ; la spec `-O1` est `OptLevel::pass_pipeline_spec` dans
`crates/3-codegen/axle_codegen/src/config.rs`, exécutée par
`axle_codegen_kernel/src/passes.rs`.

**Docs.** `.claude/docs/codegen/optimization/attrs-fn.md`,
`.claude/docs/codegen/optimization/const-div.md`.

**Repro.** Dans `voxel-axle` : `for O in 0 1 2 3; do axle build -O $O --emit=llvm
-o <scratch>/v.ll; grep -cE 'call void @axle_panic_oob' <scratch>/v.ll; done`,
sans ancre `^`.

**Fait manquant.** Les bornes que sema émet en `assume` auraient dû être prouvées
par sema (§6.8) ; à défaut, aucune passe du niveau par défaut ne les consomme.

**Ce qui bloque.** Le choix d'ajouter une passe de simplification au niveau par
défaut (décision de pipeline), ou la preuve côté sema (§6.8).

**Garde.** Un relevé de trappes par niveau sur un programme réel, tail calls
compris ; rouge si le total à `-O1` ou `-O3` se creuse devant celui de `-O2`.

**Observations secondaires non conclues.** `VkLayout_verify` (smalt) pèse
beaucoup plus que la fonction suivante en IR brut : forme du source ou gonflement
d'émission, non tranché. Un `diff` brut entre `-O1` et un niveau ≥ 2 est dominé par
la renumérotation des métadonnées `!tbaa` / `!prof` : le savoir évite une fausse
régression.

**Dépendances.** §6.8.

---

### 213. Le noyau de différences ne sait pas énoncer un invariant de produit 🟡

**Coût** 🟡 (une garde par accès sur un tampon 2D).

**Le fait.** `RenderTarget.depthAt` lit `depth[(y as i64) * self.w + x]` sous un
test explicite `x < w && y < h`. La borne disparaîtrait si le moteur tenait
`depth.length == w * h`, ce que font les deux seuls sites qui allouent le tampon.
Le domaine raisonne en différences et en égalités de longueur entre champs ; un
produit de deux champs n'y est pas une forme qu'il sait écrire.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/invariant/invariant_solve.rs`
(`field_edges`) ; repro source dans `smalt/src/render/soft/target.axle` (dépôt
externe).

**Docs.** `.claude/docs/sema/analyses/relational/invariants.md` (section « Class invariants »).

**Fait manquant.** Une forme produit dans le domaine, ou, moins ambitieux et
peut-être suffisant : faire de `length` un champ du tampon écrit à chaque
allocation, de sorte que la relation redevienne `len == champ`.

**Ce qui bloque.** Une décision de forme du domaine relationnel (sema).

**Garde.** Un test du domaine sur `len == w*h` sous `x < w && y < h`, plus un
échantillon dont l'IR perd la borne. Le palier `hir_analyses::field_len`
(`crates/6-tools/axle_cli/tests/integration/field_len_ir.rs`) tient déjà l'effectif
d'un champ-tableau ; il reste à établir s'il couvre le produit `w*h`.

**Dépendances.** §212, §306.

---

### 212. Le moteur d'invariants n'a pas de forme « un champ ≤ une constante » 🟡

**Coût** 🟡 (gardes de tableau à chaque accès par un champ de compte).

**Le fait.** Le palier d'invariants de classe dérive et vérifie des relations entre
deux champs (`len ≤ cap`, `cap == data.length`). Aucune forme ne représente un
champ borné par une **constante** (`lampCount ≤ MAX_POINT_LIGHTS`,
`lq` borné par `QUEUE_CAP`), alors que chaque site d'écriture garde ce champ.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/invariant/invariant.rs`
(`invariant_fields`, inférence) ; `invariant_solve.rs` (`field_edges`, à étendre
d'une moitié « un seul champ ≤ constante »).

**Docs.** `.claude/docs/sema/analyses/relational/invariants.md`. Le palier
`invariant/static_lengths.rs` couvre déjà le tableau à longueur déclarée
(`items : i32[8]`) ; le résidu est le champ-compte dont la borne est une constante
posée à chaque écriture.

**Repro.** Build Voxel `-O2` : deux sites `axle_panic_oob(…, 65536)` sur la pop
d'une file bornée ; des littéraux `8|16|32` dans `smalt` (`Scene.lightAt`, `addLight`).

**Fait manquant.** `champ ≤ constante` à tous les sites d'écriture, déjà garanti
par la garde de chaque écriture.

**Ce qui bloque.** Rien d'externe : l'extension de `field_edges`. Le plafond est un
littéral ou une constante de classe, pas un autre champ.

**Garde.** Un test unitaire sur la dérivation (un champ borné par une constante à
tous ses sites d'écriture produit la relation) ; un échantillon dont l'IR perd la
borne.

**Dépendances.** §213, §306.

---

### 6.8 Le temps de build est le backend LLVM, et le backend est les bounds-checks 🔴

**Coût** 🔴 (taille et temps de build ; les trappes sont sur le chemin chaud).

**Le fait.** Sur un programme réel, l'émission (`obj-emit` → backend) porte la
majorité du temps de build, le front-end environ un tiers, le linker une part
faible. Le module est gros pour une raison identifiable : une part majeure des
appels du programme sont des trappes `axle_panic_oob` ; chacune coûte un GEP
d'en-tête, un `load`, un `icmp`, un branchement et un bloc dédié. Aucune passe LLVM
ne se comporte mal : le coût suit le nombre d'instructions et de blocs.

**Pourquoi les bornes ne se déchargent pas.** Sur le cas idéal
(`for (i of 0..n) a[i]` sur `new i64[n]`) les passes `bounds_dom`,
`bounds_redundancy`, `range` en laissent une seule. Sur un vrai programme elles en
laissent des centaines, et `-O2` n'en retire qu'une fraction supplémentaire.

**La distribution (mécanisme).** `axle_why not:"bounds check"` dépose une
`Decision` par passe de bornes ; `Declined(Blocker)` nomme la prémisse manquante.
Le blocker dominant est `NoRecognisedLengthAccessor` : sema ne sait pas lire la
longueur du receveur. Les autres blockers (`NoUpperRelation`, `LoopContainsCall`,
`BoundNotLoopInvariant`, `ObligationNeverPosed`) désignent des prémisses distinctes.

**Quatre corrections à garder.**
1. Un refus est filé par passe et par obligation : six passes posent la question
   sur le même accès. Le nombre de refus surestime le nombre d'accès à traiter.
2. Les sites HIR sont moins nombreux que les trappes émises : un site inliné est
   émis une fois par copie.
3. Un seul chantier (la lecture de la longueur du receveur) couvre la grande
   majorité des sites refusés.
4. Un verdict sans nœud (`len_source`, « aucun local ne porte un compte connu »)
   se place par sa fonction ; `decision_json` imprime les deux localisateurs.

**Parallélisme (acquis).** L'émission est parallélisée au niveau HIR
(`ir-build`, `llvm-opt`, `obj-emit`) : le `Context` d'inkwell n'est pas `Send`.
`hir_analyses::inline_decision` estampe le poids d'une fonction, puisque le corps
HIR ne dit pas le coût de l'IR (l'expansion des callees `alwaysinline` décide). Le
binaire construit d'abord le module whole-program, lit les symboles survivants, et
ne partitionne que ceux-là. Deux globals sont de l'état (curseurs d'arène, clés de
hash) : `hir_codegen/state/shared_state.rs` les tient en un seul exemplaire.

**Acquis sur la longueur.** `field_len` (analyse `Optimise`) prouve qu'un champ dont
toute assignation alloue le même compte constant porte ce compte ; `bounds_dom`
clé sur le prédicat émis plutôt que sur la forme du receveur ; `range` lit
l'estampe au lieu de redériver la longueur (CONV-001).

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/bounds/` (passes de bornes,
`range`, `relational`, `loop_bounds_hoist`) ; `crates/2-sema/axle_sema/src/hir_analyses/dispatch/inline_decision.rs` ;
`crates/2-sema/axle_sema/src/hir_analyses/length/len_source.rs` (la longueur lue par
sema) ; `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/length.rs`
(`emit_bounds_trap`) ; `crates/6-tools/axle_cli/tests/integration/field_len_ir.rs`.

**Docs.** `.claude/docs/sema/analyses/` (bornes et `lowering-stamps.md`),
`.claude/docs/codegen/optimization/`.

**Fait manquant.** La longueur du receveur, lue par sema, pour les accès
`recv[i]` dont la longueur est un accesseur reconnu ; puis les invariants de classe
(§212) pour les champs de compte.

**Ce qui bloque.** `NoRecognisedLengthAccessor` : un accesseur de taille que
l'analyse ne reconnaît pas encore. `axle_matrix` n'accepte que `inline` / `file` :
il ne mesure pas un programme multi-crate, donc la comparaison HIR↔IR sur un vrai
programme n'est pas accessible.

**Garde.** Relevé `axle_why` par blocker sur le programme de référence ; rouge si
le blocker dominant ne baisse pas ; tests d'IR `field_len_ir.rs` et
`relational_*_ir.rs`.

**Dépendances.** §306, §212, §304, §6.9 (taille).

---

### 6.0 Métadonnées LLVM — les leviers bloqués côté moteur 🔴

**Coût** 🔴 (un intervalle perdu se paie à chaque appel).

**Le fait.** Deux faits que `axle_sema` prouve déjà n'ont aucun véhicule LLVM
atteignable depuis `axle_codegen`. Chacun est bloqué sur une primitive absente, pas
sur une preuve absente.

- **`range(iN lo, iN hi)` en attribut de paramètre de site d'appel (LLVM 19+).**
  C'est le seul véhicule sain pour un intervalle flow-sensible : porté par l'appel,
  donc il ne survit pas à un hoisting comme le ferait un `!range` sur un load. Le fait
  existe (`CallEffect::arg_range`) ; aujourd'hui il est annoncé par des `assume`
  (`expr::args::announce_arg_range`). **Bloqué** : c'est un attribut
  ConstantRange, que inkwell n'expose pas (`create_enum_attribute`,
  `create_type_attribute`, `create_string_attribute` seulement).
- **`!range` sur un tag d'énumération.** Un enum se charge comme le struct complet
  et le tag en sort par `extractvalue` ; LLVM n'accepte `!range` que sur un
  `load` / `call` / `invoke`. Il faudrait charger le tag par un `struct_gep` + `load`
  dédié.

**Volontairement non émis, et pourquoi.** `!alias.scope` / `!noalias` scopés et
`!llvm.loop.parallel_accesses` (pas d'analyse de disjonction ni de dépendance : une
assertion fausse est le pire miscompile du catalogue) ; `hot` (aucun écrivain) ;
`!callees` (exige un ensemble de callees prouvé complet).

**Où.** `crates/0-base/axle_hir/src/expr/call_effect.rs` (`CallEffect::arg_range`) ;
`crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs` ;
`crates/3-codegen/axle_codegen_kernel/` (primitive ConstantRange).

**Docs.** `.claude/docs/codegen/optimization/attrs-fn.md`,
`.claude/docs/codegen/optimization/metadata.md` (`!range`, section « Limits / Uncabled »).

**Fait manquant.** Pour `range` : rien côté sema (le fait existe). Pour
`!range` enum : aucun fait, une représentation.

**Ce qui bloque.** Une primitive d'attribut ConstantRange dans inkwell / llvm-sys
(côté kernel et llvm-sys) ; une forme de chargement du tag.

**Garde.** Un test d'IR par attribut (`range` sur l'argument d'un appel, `!range`
sur le tag) qui échoue sans l'émission.

**Dépendances.** §6.3, §6.5 (enum).

---

### 6.3 Métadonnées LLVM — `!dereferenceable` et portées de bruit 🔴

**Coût** 🔴 (charges de tableau dans les boucles).

**Le fait.** `!align` est posé sur chaque `typed_load` de valeur pointeur ;
`!dereferenceable` sur les chargements de champ de classe. Le résidu est le
chargement d'élément d'indexation de tableau et la déréférence de paramètre, qui
n'ont pas de `!dereferenceable`. Les portées `!alias.scope` / `!noalias` sur les
résultats distincts de `calloc` / `arena_alloc` permettraient de vectoriser une
boucle sur des tampons indépendants sans vérification à l'exécution.

**Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/metadata/`
(`dereferenceable_md.rs`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/mem/field.rs`
(`attach_dereferenceable`, chargements de champ) ; `…/metadata/tbaa/`.

**Docs.** `.claude/docs/codegen/optimization/metadata.md`.

**Fait manquant.** Pour `!dereferenceable` : la taille du pointé au site d'indexation
(sema la connaît par le compte). Pour les portées : un oracle d'alias par pointeur,
qui n'existe pas (provenance intra-fonction absente).

**Ce qui bloque.** Pour les portées : une assertion d'alias fausse est un
miscompile que `module.verify` ne voit pas. Le sous-ensemble `noalias` de retour
(propriété de possession) est livré ; la version scopée attend l'oracle.

**Garde.** Un test d'IR sur les charges d'indexation (`!dereferenceable` présent) ;
pour les portées, un échantillon de deux tampons dont la boucle vectorise.

**Dépendances.** §6.2, §272.

---

### 6.2 Sema → HIR : les décisions de forme restées dans codegen 🟢

**Coût** 🟢 (le résidu n'a pas de second écrivain aujourd'hui).

**Le fait.** Le contrat « sema décide, codegen transcrit » tient pour les faits
divergents (`nonnull`, vectorisation, `tail_position`). Les faits par callee
(`purity`, `termination`, `arena_usage`, `throws`) sont des tables de programme.
Le résidu — TBAA feuille, alignement de pointeur, plage Bool/Char — est une
fonction totale du type : rien ne diverge aujourd'hui. Le TBAA par champ de
structure est déjà codegen-local (`tbaa/plan.rs`), clé sur le module et le nom
déclaré, jamais sur `TypeId`.

**Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/metadata/tbaa/plan.rs`.

**Docs.** `.claude/docs/codegen/optimization/metadata.md` (section `!tbaa`, « Struct-path
fields ») ; `.claude/docs/sema/analyses/lowering-stamps.md`.

**Fait manquant.** Un fait d'aliasage stampé par sema, qui deviendrait la
condition de §6.3 (portées).

**Ce qui bloque.** §6.3 (oracle d'alias). Rien d'autre à faire tant que le résidu
est une fonction du type.

**Garde.** Le test de non-régression de l'unicité des nœuds TBAA par nom
(`check_no_local_id_in_metadata_label.sh`).

---

### 470. Un accès `get(i) ?? d` sur une collection garde sa borne depuis que `size()` est `i64` 🟡

**Coût** 🟡 (chaque lecture chaude d'un `ArrayList` / `HashMap` : la longueur lue, une comparaison, sa branche et le ternaire qu'elle ouvre).

**Le fait.** `h.get(0) ?? 0` sortait en `load ptr; load i64` — l'appel replié sur la lecture, sa borne prouvée par le domaine relationnel. Depuis que les positions et `size()` sont `i64`, le plafond lu à travers l'accesseur est `i64::MAX` et la preuve ne ferme plus : le module émet le champ `len`, la comparaison et les blocs `ifx.then` / `ifx.merge` d'un `??`.

Même source, deux compilateurs : v0.18.3 donne `dijkstra_heap` O1 376 / O2 424 (le plancher) et **aucun** bloc `ifx.then` ; HEAD donne 478 / 490 et **32** blocs. `sort_int` O1 passe de 306 à 329. Les trappes ne bougent pas (8 / 6 et 3 / 2) : c'est du code émis en trop, pas une preuve de correction perdue.

**Ce qui est fait.** `e18d09414` borne `size()` d'une classe stdlib par `STDLIB_CONTAINER_SIZE_MAX`, ce qui rouvre la porte produit `2*i+1` ; `sort_int` O2 est redescendu de 411 à 369. Les lectures d'indice simple (`get(0)`, `get(n)`, `get(smallest)`) restent gardées.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/bounds/` (repli de l'accesseur, relais relationnel) et son plafond de conteneur.

**Repro.** `tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` à `-O 1` : 32 `ifx.then`, 478 instructions ; le même fichier compilé par v0.18.3 en donne 0 et 376.

**Garde.** Les deux lignes du plancher IR (`ir_floor_table.rs`) portent les chiffres courants ; quand la preuve revient, le ratchet à 5 % force à les baisser.

**Sévérité** : 🟡 (le programme reste correct ; c'est du code en trop sur un chemin chaud).

## Audit IR : voxel et le corpus de benchmarks

Relevé du `.ll` de voxel à `-O0`…`-O3` puis des 49 benchmarks de `tests/bench/`
aux quatre niveaux (texte IR, `opt -passes='print<loops>'`, remarques de
`loop-vectorize`). Rien n'y est chronométré : ce sont des constats de forme, à
mesurer avant de payer. La méthode est l'entrée §307 de
[`tooling.md`](tooling.md). Chaque entrée dit ce qui retient la correction.

### 308. Un champ de `self` lu à travers un pointeur brut est rechargé à chaque itération 🔴

**Coût** 🔴 (voxel : la boucle par pixel de `Bloom.compositeRows` relit trois champs de `self` par itération).

**Le fait.** Un accès par pointeur brut (`Mem::`, `i64` converti en `ptr`) est
émis sans `!tbaa` et en `align 1` : c'est le remède du miscompile de punning
d'octets (`codegen/optimization/metadata.md` §« When an access may carry a tag »).
Tout store de cette forme dans une boucle peut donc aliaser n'importe quel load :
LLVM ne hisse plus les loads à adresse invariante et ne dérive plus les bornes de
tableau. À `-O3` sur voxel, les stores sans TBAA sont la majorité, une part
importante des boucles internes en porte un, et `CantIdentifyArrayBounds` revient
des dizaines de fois dans les remarques du vectoriseur.

**Où.** `hir_codegen/read/` (verdict `AliasTag`), `hir_analyses::layout::access_bytes`
(source du verdict), `.claude/docs/sema/analyses/lowering-stamps/abi.md` §`access_bytes`.

**Fait manquant.** Une preuve que le pointeur brut ne touche pas les champs de
`self` d'un objet vivant : soit une portée d'alias par tampon (`!alias.scope` /
`!noalias`, voir §6.3), soit le hissage côté sema d'un champ non écrit dans la
boucle (lu une fois avant elle).

**Le hissage sema ne tient pas seul.** Hisser un champ « non écrit dans la boucle »
n'est sain que si aucun store brut de la boucle ne peut l'atteindre ; or le verdict
d'un pointeur brut est `Reinterpreted`, donc la seule preuve possible est « la boucle
ne contient aucun store brut ». Une boucle sans store brut est déjà hissée par LLVM
(les loads gardent leur `!tbaa`) : la preuve ne se déclenche que là où elle ne sert
à rien, et jamais là où le coût existe. Le levier reste la portée d'alias par tampon.

**Ce qui bloque.** Le verdict « n'affirme rien » est la correction du punning ;
lui ajouter une portée d'alias demande de savoir que deux tampons sont disjoints,
ce que ni sema ni le langage ne disent. Ne jamais re-baliser un accès brut : l'échec
est un miscompile silencieux.

**Ce qui est établi sur le cas voxel.** Dans `Bloom.compositeRows`
(`src/engine/render/cpu/bloom.axle`), la base du store est `frame.pixels`, un `i64`
reçu dans un `BloomFrame` passé par valeur à un `spawn` ; il vient du tampon de
l'API de fenêtrage, pas d'une allocation du programme. Aucune provenance fraîche
n'est donc présente dans la fonction ni chez son appelant direct, et rien dans le
langage n'interdit que cet entier égale l'adresse d'un champ de `self`. Une portée
d'alias par tampon ne serait saine que pour un pointeur dont la sema voit
l'allocation (`new T[n]`, tableau local) jusqu'à l'accès, sans passage par un
`i64` stocké ou transmis ; ce chemin n'existe pas dans les boucles mesurées, où le
tampon traverse un champ ou un paramètre. Le levier réel est un type de pointeur
qui porte la provenance (§272), pas un fait de plus sur l'`i64`.

**Garde.** Un échantillon : boucle qui écrit via `ptr<i32>` dans un `i32[]` local
en lisant un champ de `self`, dont l'IR n'a qu'un load du champ, avant la boucle.
Le test de contraste de `raw_pointer_access_ir` doit rester rouge sans le remède
d'origine.

**Dépendances.** §272, §6.3, §6.8.

---

### 309. Une sortie vers `axle_panic_*` suffit à écarter une boucle du vectoriseur 🔴

**Coût** 🔴 (le plus gros écart entre « vectorisable par construction » et « vectorisé »).

**Le fait.** Une boucle `for … of` à indice vérifié garde une branche vers
`axle_panic_oob`. LLVM 21 refuse ces boucles : `TooManyUncountableEarlyExits`,
`UnsupportedUncountableLoop`, `EarlyExitNotLatchPredecessor`,
`PotentiallyFaultingEarlyExitLoop`. Sur voxel, près d'un tiers des boucles
internes ont une telle sortie et une douzaine seulement sont vectorisées. Dans le
corpus, des boucles courtes (`arraylist_intensive`, `sort_int`, `euler20/21/23/31`,
`int_format`, `strmap`, `dijkstra`) ne tiennent que par une garde.

**Où.** `hir_analyses/bounds/` (preuve), `hir_analyses/loops/loop_unroll/`
(décision de boucle), `hir_analyses/loops/loop_bounds_hoist/` (la précondition
hissée).

**Ce qui existe déjà.** `loop_bounds_hoist` hisse une garde devant la boucle : pour
un indice affine sur les compteurs d'une boucle comptée, il pose **une**
`HirBoundsPrecheck` dans le préambule et passe les gardes du corps à `Elided`
(`.claude/docs/sema/analyses/value-range.md` §« Complement »). Ce n'est pas du
versionnage : un précheck qui échoue trappe avant la boucle, il n'y a pas de
version de repli. Elle ne s'applique qu'à une boucle comptée dont les appels
utilisateur sont tous stables (voir plus bas), dont la borne et le tableau sont invariants (les refus sont journalisés
par `loop_declined` : `LoopContainsCall`, `BoundNotLoopInvariant`, …). La table
`ir_floor_table.rs` montre le résultat sur `euler31` (une seule trappe à `-O2`).

**Mesure sur `dijkstra_heap` (release `81948c6`, `-O3`).** La boucle de remontée de
`heap_push` porte deux paires `shl i64 %x, 32` / `ashr exact 29` par tour (parent et
courant), et `heap_pop` quatre. Avec le fait « indice dans `[0, 2^31)` » elles se
réduiraient à un `shl 3` ; c'est une instruction de plus par accès dans une boucle de
comparaisons dépendantes, et la cause la plus probable de l'écart restant avec Rust et
C++ sur ce bench.

**Recensement (voxel, `-O3`, `--emit=decisions`).** 392 verdicts de
`loop_bounds_hoist` avant le correctif des méthodes : 14 hissés, 342 refusés par
`LoopContainsCall` (« un appel qui peut libérer ou réallouer le tableau »), 23 par
`NoUpperRelation`, 8 par un appel du runtime de tâches, 2 par un constructeur, 2 par
`BoundNotLoopInvariant`. Dans les sources, 277 des 335 boucles `for … of` les plus
internes contiennent un appel : des fabriques d'agrégats (`ivec3`, `vec3`, `make`),
des accesseurs de tampon brut (`putWordOf`, `wordOf`, `floatOf`, `dwordAt`) et des
méthodes de classe (`worldGet`, `update`, `put`, `columnHeight`, `setVoxel`…). La
cause dominante est le refus par appel, pas la forme de la boucle ni la borne.

**Fait.** La porte jugeait un appel de méthode toujours mobile : une cible `Method`
n'a pas de `FunctionId` référençable, donc aucun tampon de pureté à lire. Une
méthode de classe se résout statiquement (pas de vtable) ; `scan.rs` la résout
désormais vers son corps et lit le même tampon qu'une fonction libre
(`ProgramFacts::callee_of`). Gardes : `loop_hoist_method_call.axle` contre
`loop_hoist_method_call_writes_keeps_guard.axle`, lus par
`loop_hoist_method_call_ir.rs`.

**Effet mesuré sur voxel avant le verdict d'appelé stable : aucun.** Après le
correctif des méthodes, 350 verdicts `LoopContainsCall` (14 hissés) et
`axle_panic_oob` reste à 784 à `-O3`. Les corps appelés ne sont pas plats :
`ChunkManager.columnHeight` a un `if` et appelle des méthodes de `RingView`, donc
le tampon de pureté le classe `Unknown`.

**Fait (verdict d'appelé stable).** Le tampon de pureté sert les attributs
`memory(...)` de LLVM et ne peut pas absorber un corps qui écrit ou qui peut
avorter ; la porte de la boucle a besoin d'une propriété plus faible. Elle la
dérive donc elle-même (`loops/loop_bounds_hoist/stable_callees.rs`, ni champ de
`PurityInfo`, ni bump de schéma, ni ligne de passe) : un appelé est stable s'il
retourne ou avorte (`will_return`), ne laisse sortir aucune exception, n'utilise
pas l'arène, passe le scan de région comme corps (ni libération, ni destructeur,
ni constructeur, ni écriture par pointeur, ni appel qui ne nomme pas un corps),
ne stocke que des scalaires dans un champ d'objet de classe ou un élément de
tableau, et n'appelle que des appelés stables (plus petit point fixe : un cycle
n'entre jamais). Les champs qu'il écrit, transitivement, rejoignent les écritures
de la boucle : une borne ou un indice qui les lit perd son invariance. L'argument
est dans `.claude/docs/sema/analyses/effects.md` (*Stable callees of a hoisted
loop*). Gardes : les tests unitaires de `stable_callees` et `callee_stores`,
`src/tests/loop_hoist_purity.rs`, la paire `loop_hoist_callee_stores.axle` /
`loop_hoist_method_call_writes_keeps_guard.axle` lue par
`loop_hoist_method_call_ir.rs`.

**Reste à faire.** (2) Un appelé qui contient une
boucle n'a pas `will_return` ; il faut une preuve de terminaison de la boucle
comptée. (3) Un stockage non scalaire (une structure, une chaîne) est refusé.
(4) Un accesseur de tampon brut (`Mem::putDword`) peut écrire dans l'en-tête d'un
tableau et reste refusé. (5) Les fabriques qui allouent (`new X()`) sont un
constructeur et restent refusées. Un versionnage ne vaut que pour un corps à
effets avant la trappe. Un assume ne retire pas la branche à `-O1` (§304) et, à
`-O3`, ne la retire que parfois (§317).

**Effet mesuré sur voxel (`-O3`, après le verdict d'appelé stable).** Les verdicts
de `loop_bounds_hoist` passent de 350 `LoopContainsCall` à 288, et de 14 boucles
hissées à 18 (`NoUpperRelation` : 23 → 40, `BoundNotLoopInvariant` : 2 → 6, des
refus qui prenaient jusque-là la place du premier). Les appels `axle_panic_oob`
passent de 784 à 694, dont une part vient de §306 (les 86 gardes contre `289`
disparaissent). Les plus fortes baisses : `TerrainGen.genVoxels` 29 → 0,
`Spawn.find` 20 → 6, `LightFlood.floodRemove` 13 → 1, `LightFlood.floodAdd`
18 → 7. Les trappes restantes se lisent dans le module : 90 contre `9469952`
(l'index voxel local) et 508 contre une longueur dynamique.

**Garde.** Un `compile_pass` de `for (i of 0..n) c[i] = a[i] + b[i]` sur tableaux
de longueur dynamique, dont l'IR `-O3` contient `<4 x i32>` et aucun
`axle_panic_oob` dans la boucle vectorielle ; à voir rouge aujourd'hui.

**Mesure (blockland, 2026-11-12).** `--emit decisions` à `-O 3` (compilateur de dev `cc52237`) sur
le jeu `games/blockland` de Ludax : `loop_bounds_hoist` rend 725 `HoistedPrecheck`, 1 280
`LoopContainsCall`, 692 `NoUpperRelation`, 52 `BoundNotLoopInvariant` ; `auto_vectorize` rend
60 `LoopInvariantVerified` contre 2 162 `LoopShapeNotVectorisable`. Dans les flous de l'affichage
(`pkBlurAcross`, `pkBlurDown` de `ludax/src/render/pathlight/pathlight_post.axle`), le corps par
pixel garde 15 trappes (cinq prises par trois canaux, l'abscisse de chaque prise passant par un
`clamp`) et aucune instruction vectorielle ; `pkFoldRows` en garde six. Ces corps n'ont aucun
appel : seules les gardes les tiennent hors du vectoriseur.

**Dépendances.** §304, §6.8, §306.

---

### 310. `default<O3>` n'est pas à point fixe : une seconde passe replie encore des gardes 🟡

**Coût** 🟡 (gardes d'indice et code mort restants sur quelques programmes ; le gain d'exécution d'une seconde passe n'est pas mesuré).

**Le fait.** Relancer `default<O3>` sur la sortie `-O3` fait encore bouger le
module. La part qui touchait la vectorisation est réglée : `-O3` ajoute désormais
`function(loop-vectorize,instcombine,simplifycfg)` à sa spec (`OptLevel::pass_pipeline_tail`,
`codegen/optimization/overview.md`). Reste la part « replier » :

| module `-O3` (corpus `tests/bench/` + voxel) | instructions | corps vectoriels | trappes `axle_panic_oob` |
|---|---|---|---|
| spec seule | 125 327 | 50 | 857 |
| + queue vectoriseur (livrée) | 126 093 (+0,6 %) | 87 | 855 |
| + seconde `default<O3>` entière | 130 389 (+4,0 %) | 86 | 863 |

Voxel seul (module brut `-O3`) : 102 099 instructions et 5 corps vectoriels pour la
spec seule ; 103 368 et 42 avec la queue ; 107 954 et 42 avec une seconde passe
entière, soit +5,7 % de taille et +49 % de temps de pipeline (la queue : +3 %).
Une queue de nettoyage plus large (`instcombine`, `indvars`, `simplifycfg` avant le
vectoriseur) ne vectorise rien de plus que la queue livrée.

**Ce qu'une seconde passe entière gagne et perd.** `dijkstra_heap` perd un cinquième
de ses instructions et deux trappes d'indice, `euler31` sa garde `ways[amount - coin]`,
`crew_fanout` un dixième ; mais `voxel`, `euler10` et `wake_hops` grossissent de 3 à
7 %, et le temps de pipeline augmente de moitié sur voxel. Aucune
queue courte ne retrouve les gardes sans la passe entière.

**Où.** `OptLevel::pass_pipeline_spec` / `pass_pipeline_tail`
(`crates/3-codegen/axle_codegen/src/config.rs`), exécuté par
`axle_codegen_kernel/src/passes.rs` (`PassPipeline::tail`).

**Fait manquant.** Le temps d'exécution (`axle bench`) de la queue livrée sur le
corpus, et de la seconde passe entière là où elle replie des gardes : sans lui, la
seconde passe n'est qu'un bouton de plus. Pour la reproduire sans code : émettre
`--emit=llvm-raw` à `-O3`, puis `opt -passes='default<O3>,default<O3>'`.

**Garde.** `rect_fill_revectorised_ir` (queue) ; le tableau ci-dessus pour la suite.

**Dépendances.** §6.8, §309.

---

### 312. `floorToInt() as i32` paie une conversion saturante 64 bits suivie d'une troncature 🟡

**Coût** 🟡 (chaque conversion de pixel : `fptosi.sat.i64` puis `trunc`).

**Le fait.** `floorToInt`, `truncToInt`, `ceilToInt` et `round` rendent `i64` et
passent par `llvm.fptosi.sat.i64` (`stdlib/numeric.md`). Sur voxel, presque tous
les `fptosi.sat.i64` sont aussitôt tronqués en `i32`. La saturation sur 64 bits
puis le rétrécissement empêchent aussi la vectorisation de plusieurs boucles de
pixels.

**Où.** `stdlib/numeric/math.axle` (`__floorToInt` & co), `hir_codegen/expr/casts`.

**Fait manquant.** Une forme `f64 → i32` directe. Ce n'est **pas** une identité :
saturer à 32 bits et tronquer la valeur saturée à 64 bits diffèrent hors de
`[-2^31, 2^31)`. Il faut une décision de langage : un `floorToInt32()` explicite,
ou un rétrécissement défini comme saturant.

**Ce qui bloque.** La sémantique actuelle est observable pour les magnitudes hors
`i32` ; changer le lowering sans la changer est un miscompile.

**Garde.** Un échantillon qui fixe la valeur de `1e12.floorToInt() as i32`, vert
avant et après la décision.

**Mesure (blockland, 2026-11-12).** Faute de plancher `f32 → i32`, Ludax l'écrit à la main, quatre
fois sous quatre noms (`mctFloor`, `mcfFloor`, `mcbFloor`, `lnFloor` :
`let i = v as i32; if ((i as f32) > v) { return i - 1; } return i;`). Chaque site donne
`fptosi.sat.i32.f32`, `sitofp`, `fcmp olt`, `sext`, `add` : trois à l'entrée de `McTracer.trace`,
trois par saut de boîte, trois dans `McBake.sample`, deux dans `SkyGrid.look`. La cible de base
(`x86-64-v2`) a `roundss` : un `llvm.floor` suivi d'un `fptosi` ferait deux instructions. La
variante 64 bits de cette entrée est sur le même chemin : `sinD`, `cosD` et `lightExp2` de Ludax
réduisent leur argument par `llvm.round.f64` puis `fptosi.sat.i64.f64` (64 `llvm.round.f64` et
95 `fptosi.sat.i64.f64` dans le module à `-O 3`).

**Dépendances.** §5.7 (`optimisations.md`).

---

### 315. L'indexation `i32` par un `i64` coûte `shl 32` / `ashr` avant le `gep` 🟢

**Coût** 🟢 (visible dans chaque `heap_push` / `heap_pop` de `dijkstra_heap`, et dans
16 sites de voxel).

**Le fait.** `h.get(i as i32)` avec `i: i64` rétrécit puis ré-étend l'indice. Sans
`nsw` sur le rétrécissement LLVM ne replie pas la paire. `width_stamp`
(`sema/analyses/relational/dataflow.md` §« Width stamping ») ne la prouve que pour
un indice relié à la taille du conteneur.

**Où.** `hir_codegen/expr/casts`, `relational::dataflow::width_stamp`,
`hir_analyses/bounds/range/carry.rs` (`narrowing_fit`).

**Ce qui existe déjà.** La moitié « intervalle » est faite : `range` écrit
`NarrowingFit::SignedValue` (raison `OperandIntervalFitsTarget`) sur tout
rétrécissement dont l'opérande tient dans la fenêtre de la cible, à chaque site où
il évalue le `Cast`, pas seulement aux sites de garde. L'écriture passe par la porte
`HirCastExpr::settle_value_fit` ; `width_stamp` ne fait que relever l'estampe par
`HirCastExpr::refine_width_fit`.

**Recensement (voxel, `-O3`, `shl i64 %x, 32` suivi de `ashr exact`).** Seize sites,
aucun prouvable avec ce que le domaine sait :

- neuf viennent d'un `fptosi.sat.i64` (`floorToInt()` & co, puis `as i32`) dans
  `drawSky`, `Selection.selEdge`, `plantTorch`, `runFrameCheck` : la troncature est
  réelle au-delà de `2^31` et le domaine d'intervalles n'a pas de flottants. C'est le
  sujet de §312, pas un manque d'intervalle ;
- quatre sont le quotient d'un `i64` par une constante (`runPhysicsCheck`), dont le
  dividende est `base + compteur` avec une `base` `i64` sans borne ;
- trois sont une somme `i64` (`scanShell`, `GpuBackend.draw`) dont un terme est un
  `i64` sans borne supérieure.

Dans `heap_push` / `heap_pop` les opérandes (`size`, `size - 1`, `i`, `l = 2*i + 1`)
sont de même des `i64` sans borne supérieure : `size` est un paramètre et `hsize` un
compteur de boucle que le domaine élargit à `+inf`. Rétrécir y tronque réellement
au-delà de `2^31`, donc un `nsw` serait faux.

**Fait manquant.** Une borne sur l'opérande : le rapport à `h.size()` (la relation
`size < h.size()` ne tient que dans une branche du `if` de `heap_push`), un plafond de
`size` venu des appelants (`nonneg_params` ne porte que le signe et une borne que le
site d'appel prouve), ou une borne sur la `base` des sommes de voxel.

**Ce qui bloque.** Une preuve que l'indice reste sous `2^31`, que ni `range` ni
`size_ctx` n'obtiennent sur ces fonctions. Ne pas stamper `SignedValue` sans elle.

**Garde.** `dijkstra_heap` à `-O3` : plus de `shl i64 %x, 32` dans `heap_push`.

---

### 316. Les agrégats passés par valeur multiplient les `extractvalue` et le bruit SLP 🟡

**Coût** 🟡 (rasteriseur de voxel : `rasterTriTex` reçoit cinq structures par valeur).

**Le fait.** Une structure passée par valeur arrive en paramètre agrégat de
première classe, et la fonction `internal fastcc` ne peut pas le recevoir autrement.
`rasterTriTex` prend six agrégats (`FrameBuf`, `RasterTri`, `MipAtlas`, `Gamma`,
`FogTable`, `Band`) : 52 `extractvalue` dans un corps de 711 lignes, dont SROA fait
des `.fca.N.extract`. Ce ne sont pas des instructions qui coûtent à l'exécution, ce
sont les scalaires que le prologue sépare, et que le SLP regroupe ensuite en
`insertelement` / `shufflevector`. `bilinearLin` rend un `{double,double,double}` et
n'est pas inliné dans la boucle de pixel.

**Où.** `hir_codegen/functions/declare.rs` (paramètres), `abi_resolver.rs`, §6.5.

**Fait manquant.** Un fait de sema « paramètre agrégat jamais écrit, et original
non modifié pendant l'appel », posé sur `HirParameter`, puis le passage par
pointeur `noalias readonly`. Rien de cela n'existe : `HirParameter` ne porte aucun
fait d'écriture, et l'établir demande une analyse interprocédurale (le callee peut
atteindre l'original par un champ, un `Shared`, un autre argument).

**Ce qui bloque.** `OwnershipKind::Borrowed` n'est pas « lecture seule » (la doc le
dit mais rien ne l'impose) : ne jamais stamper `readonly` depuis `Borrowed`. Un
paramètre agrégat est une copie ; le passer par pointeur n'est sain que si ni le
callee ne l'écrit, ni l'appelant ne modifie l'original pendant l'appel. Il faut donc
le fait de sema, puis un changement d'ABI sur chaque corps, chaque site d'appel
direct, chaque appel indirect (valeur de fonction, méthode de trait, thunk de
`spawn`, rappel FFI) : une fonction dont l'adresse est prise doit garder l'ancienne
convention. Rien de petit, donc rien d'engagé à moitié.

**Garde.** Un test d'IR : la fonction à cinq structures n'a plus d'`extractvalue`
dans son prologue.

**Mesure (blockland, 2026-11-12).** `-O 3`, compilateur de dev (`9dff274`). `McTracer.trace` rend
un `McHit` de seize champs dont un `Vec3` (`{ float, i32, i32, i32, i32, float, float, float,
i32, i32, i32, i32, float, i32, %T.Vec3, i1 }`) : 112 `insertvalue` dans son corps, 31
`extractvalue` chez `McPixelWorker.plain`, qui le range aussitôt dans un champ. `radianceOf`, qui
reçoit ce `McHit` et deux `Vec3` par valeur, porte 224 `extractvalue` et 225 `insertvalue` pour
1 585 lignes. `faceShare` passe le même `McHit` par valeur à `pointLight` à onze sites d'appel.
Aucun de ces appels n'est inliné. Ce que cela coûte en instructions machine (retour par mémoire
cachée, arguments sur la pile) n'a pas été mesuré ; le banc `hit_record` de la section du
2026-11-11 dit que le retour seul n'est pas un coût.

**Dépendances.** §6.5.

---

### 317. Du bruit d'IR que personne ne lit : `fadd contract x, 0.0`, `llvm.assume` à `-O3`, `vectorize.enable=false` à `-O1` 🟢

**Coût** 🟢 (taille du module et temps de pipeline ; aucun effet d'exécution relevé).

**Le fait.**
1. `fadd contract double %x, 0.0` reste : seul `contract` est posé, pas `nsz`, et `x + 0.0` ne se replie qu'avec `nsz`.
2. `llvm.assume` : 152 sites à `-O3` contre 10 à `-O2` sur voxel.
3. À `-O1`, de nombreuses boucles portent `llvm.loop.vectorize.enable=false` alors que la spec de `-O1` n'exécute pas le vectoriseur.

**Où.** `hir_codegen/optimization/metadata/` (drapeaux fast-math), `hir_codegen/expr/args.rs`
(`announce_arg_range`), `loop_unroll` (`NoVectorize`).

**Fait manquant.** (1) Trancher si `nsz` est sain pour la sémantique flottante
d'Axle (`-0.0 + 0.0` change de signe).

**Établi pour (2).** Axle n'émet pas ces `assume` : le module brut `-O3` ne porte que des
`assume` entiers (`idx.nonneg`, `idx.upper_bound`). Ce sont 144 `icmp ne ptr %x, null` + `llvm.assume` que SROA et
`mem2reg` fabriquent à partir de nos `!nonnull` sur des chargements de pointeurs
(`convertMetadataToAssumes`), puis que l'inliner et le déroulage dupliquent ; `-O2`
les consomme, `-O3` en garde. `assume_utility` ne s'applique qu'aux bornes entières
des arguments, donc ne peut pas les filtrer. Les retirer au prix de `!nonnull`
perdrait le fait qui sert aux gardes de nullité en aval : rien à faire côté Axle.

**Établi pour (3).** Une seule métadonnée `vectorize.enable=false` est partagée par
toutes les boucles concernées ; elle encode le verdict `NoVectorize` de sema. À `-O1`
elle est inerte, mais `--emit=llvm` / `--emit=bitcode` produit à `-O1` peut être
repassé dans un `opt` à `-O3`, qui doit la lire : la retirer du texte ne gagne que du
texte et fait perdre ce verdict. Laissé en place.

**Ce qui bloque.** (1) Une décision de langage sur le signe de zéro.

**Garde.** (1) Un échantillon qui fixe `(-0.0) + 0.0`.

**Mesure (blockland, 2026-11-12).** Pour (1), la ligne « aucun effet d'exécution relevé » ne tient
pas sur ce programme : 49 `fadd contract x, 0.0` dans le module à `-O 3` (`9dff274`), dont sept
dans le corps de la boucle par pixel de `McFrame.fill`, exécutés dès que le premier coin sert. Ils viennent de l'accumulateur
`var sum : Vec3 = Vec3::zero(); … sum = sum.plus(v.scale(w));` de `LumenSparse.blendNear` :
le premier coin additionne à zéro, sur la chaîne de dépendance du résultat. Un compilateur C sans
`-fno-signed-zeros` garde la même addition ; ce n'est donc un écart qu'avec la décision `nsz`.

**Dépendances.** §304.

---

### 319. `main` libère tout juste avant `__axle_exit(0)` 🟢

**Coût** 🟢 (`dijkstra_heap` : plusieurs dizaines de Mo rendus par `__dtor`, `free` et `huge_free` inutiles juste avant la sortie du processus).

**Le fait.** Le teardown de fin de `main` s'exécute alors que le processus va
sortir. Les destructeurs à effet de bord (fichier, socket) doivent tourner ; les
libérations pures (`free`, `munmap`) pas.

**Où.** `drop_insertion` (placement), `hir_passes/memory/`.

**Fait manquant.** Un stamp « libération pure : ne fait que rendre la mémoire » sur
le nœud de drop, lu par le teardown de fin de `main` pour l'omettre.

**Ce qui bloque.** Distinguer, depuis le `__dtor`, un destructeur sans effet d'un
destructeur avec effet, et ne pas casser le détecteur de fuites de `--alloc-stats`,
qui compte sur ces libérations.

**Ce qui est établi.** Les sorties de `main` (chute du corps et `return`) passent
toutes par `emit_valued_terminator` (`hir_codegen/exit/clean.rs`), qui appelle
`__axle_exit` : une libération de mémoire pure placée sur ces arêtes est morte. Le
chantier tient en quatre pièces, aucune petite : (1) un verdict de pureté par classe
(aucun `drop()` explicite dans la chaîne, champs possédés = tableaux, chaînes,
classes pures ; pas de `Shared<T>` ni `Weak<T>`), à stamper par une analyse sema ;
(2) un fait sur les nœuds de libération de `main` (`Free`, `FreeArray`, `StringFree`,
`DropArray`, `DropOwnedObject` de classe pure) en queue de bloc ou juste avant un
`Return`, écrit après la dernière passe qui réécrit des nœuds (ids stables) ; (3) la
lecture côté codegen, qui doit aussi lire l'option `--alloc-stats` pour garder les
libérations (les échantillons `ALLOC_BALANCED` comptent dessus) ; (4) un champ
sérialisable, donc un bump de `CURRENT_SCHEMA_VERSION`. Rien de cela n'est posé :
le chantier traverse sema, `axle_hir`, le codegen et l'option CLI, et ne se
vérifie que par compilation et exécution du corpus. Un `defer` entre deux
libérations coupe la queue contiguë : seule la queue après le dernier `defer` est
éligible.

**Garde.** Un test d'IR : le `main` d'un programme sans destructeur à effet n'a
plus de `free` avant `__axle_exit`.

**Dépendances.** §95.

---

### 322. Le TBAA donne la même feuille à un élément de tableau et à un champ de même type : le champ est rechargé après chaque store d'élément 🟡

**Coût** 🟡 (une charge de `len` par `ArrayList.add`, et le drapeau `nuw nsw` perdu sur le
`len + 1` ; invisible sur `arraylist_intensive` dont la boucle suit la latence du LCG, mais
la forme est celle de tout `list.add(…)` et de tout `compteur++` après un store d'élément).

**Le fait.** À `-O2`/`-O3`, la boucle d'`add` contient `store <élément>` puis
`load len` (`!tbaa` du champ) puis `add len, 1` sans `nuw nsw`. Le tag d'un élément est
`{axle_i64, axle_i64, 0}` ; celui du champ est `{ArrayList, axle_i64, 8}` : le type d'accès
est la même feuille, donc LLVM doit supposer que le store d'élément peut écraser `len`
(« containment », voulu pour qu'un champ reste aliasable avec un scalaire simple).
Le même IR brut repassé dans `opt -passes='default<O3>'` avec un type distinct
`axle_elem_i64` pour les éléments perd la charge et gagne `nuw nsw` ; un second
`default<O3>` sur le module actuel n'y change rien, ce n'est donc pas §310.

**Où.** `crates/0-base/axle_hir/src/ty/alias.rs` (`AliasClass`, `alias_class`) ;
`crates/3-codegen/axle_codegen/src/hir_codegen/optimization/metadata/tbaa/{class,tree}.rs`
(`leaf_label`, `attach_load`, `attach_store`, `attach_lane_access`,
`attach_byte_buffer_word`) ; `crates/0-base/axle_common/src/abi/llvm_md.rs` (les noms de
feuilles) ; `hir_codegen/ctx/llvm_helpers.rs` (`load_with`, `store_with`) ;
`mem/index/read.rs` et `assignment/{assign,inc_dec}.rs` (les sites d'élément) ;
`vector_builtins/memory.rs` et `builtins/word.rs`, qui doivent garder la même étiquette
qu'un `buf[i]`.

**Docs.** `.claude/docs/codegen/optimization/metadata.md` (« Struct-path fields » :
la feuille scalaire partagée y est présentée comme une propriété).

**Repro.** `--emit=llvm-raw -O 3` sur `arraylist_intensive`, puis
`opt -passes='default<O3>' -S` avant et après avoir remplacé le nœud `!{!"axle_i64", !root}`
du tag d'élément par un nœud `axle_elem_i64` (le `.ll` modifié se relit sans autre édition).

**Fait manquant.** Une feuille d'élément disjointe de la feuille des champs et des
scalaires nommés, pour les seuls accès `FromType` à un élément de tableau dynamique ; les
accès par pointeur brut restent sans tag, ce qui est ce qui rend la séparation saine.

**Ce qui bloque.** Une preuve de solidité : aucun chemin du langage ne doit atteindre un
champ par un élément typé (un `struct` en ligne dans un tableau garde le tag de champ ; un
élément d'un `T[N]` en ligne reste `Unknown`). Les gardes existantes
(`lane_access_alias_tag_ir`, `word_access_tbaa_ir`, `tbaa_tagless_class_ir`,
`raw_pointer_access_ir`) doivent rester vertes.

**Garde.** Un test d'IR qui compte les `load` de `len` dans la boucle d'`add` de
`arraylist_intensive` à `-O3` (zéro après le store), avec en contre-épreuve un tableau
atteint par `ptr<T>` qui conserve la recharge.

**Mesure (blockland, 2026-11-12).** `-O 3`, compilateur de dev (`9dff274`). Deux sites sur le
chemin du rayon et du pixel. Dans `McTracer.resolve`, `self.view.colTop[slot]` est lu, comparé,
puis relu juste après le store d'un champ `i32` de `self` :

```llvm
  %idx.load59 = load i32, ptr %idx58, align 4, !tbaa !29, !noundef !8
  …
  store i32 5, ptr %lv.f.1263, align 4, !tbaa !1947      ; self.cCls
  %idx.load74 = load i32, ptr %idx58, align 4, !tbaa !29, !noundef !8
```

Dans la boucle par pixel de `McFrame.fill`, qui écrit `self.sid[i]` (un `i32[]`), la borne
`self.w` est rechargée au pied de chaque tour, et `self.sparse.stride`, `gw`, `gh` et `w` en tête :
le diviseur des divisions entières du pixel (quatre `srem` et deux `sdiv` dans l'IR) n'est donc
jamais invariant, et celles qui ne dépendent que de la ligne ne sortent pas de la boucle interne. Les appels non inlinés de la même
boucle suffiraient à forcer ces recharges ; la part propre au TBAA n'a pas été isolée.

**Dépendances.** §6.2 (le TBAA y est déjà listé comme décision codegen résiduelle).

---

### 323. Le niveau par défaut, `-O1`, laisse 1,1× à 2,7× sur la table pour le code numérique 🟡

**Coût** 🟡 (décision de politique, pas un défaut de pass).

**Le fait.** Côté LLVM, le niveau par défaut n'exécute ni LICM, ni vectoriseur, ni
déroulage de boucle : `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg` (les
transformations HIR de sema tournent, elles, dès `-O1`). Sur le corpus, l'écart
`-O1` / `-O3` à l'exécution (médiane de cinq passes, `axle bench` sans `-O`) :
`euler1` 2,68×, `nucleotides` 1,76×, `licm_hoist` 1,72×, `euler14` 1,62×, `euler23` 1,28×,
`euler21` 1,25×, `euler31` 1,20×, `euler3`/`7`/`12`/`27` 1,13–1,14×, `shared_rc_micro` 1,12×.
Les benchs à tables de hachage et à chaînes sont à moins de 10 % (le travail est dans la
stdlib compilée et dans le HIR). Le surcoût de compilation de `-O3` sur `-O0` est de 6 à
15 ms sur un programme court et de 30 à 70 ms sur un programme de hachage.
Dans l'autre sens, `-O1` bat `-O3` sur `euler9` (6 %).

**Où.** `OptLevel::pass_pipeline_spec` (`crates/3-codegen/axle_codegen/src/config.rs`),
`.claude/docs/codegen/optimization/overview.md` (table des niveaux).

**Docs.** `docs/src/toolchain/cli.md` (§ `-O`).

**Fait manquant.** Une politique : `-O1` est le niveau de référence des gardes d'IR
(le guide d'optimisation et le CHANGELOG 0.8.6 le disent), mais rien ne dit ce que ce
choix coûte au code numérique d'un utilisateur. Trois pistes : défaut `-O2` (même spec que `-O3` sans la queue vectoriseur) ;
ajouter `licm` et `loop-rotate` à la spec `-O1` ; ou garder `-O1` et le dire en tête de
`docs/src/toolchain/cli.md`.

**Ce qui bloque.** Une décision, et la mesure du temps de compilation sur les gros
projets (smalt) avant de déplacer le défaut.

**Garde.** `axle bench` sur `euler1`, `nucleotides`, `licm_hoist` : le rapport
`-O1` / `-O3` publié ne dépasse pas le seuil choisi.

**Dépendances.** §304, §310.

---

### 324. `f64x8.fma` (et toute forme sans noyau runtime) devient huit appels `fma` de la libm à la cible de base 🟡

**Coût** 🟡 (`simd_sort` : ≈ 10 % ; une falaise sur un CPU sans FMA, où `fma` de la libm
est logiciel).

**Le fait.** `RuntimeKernel::of` ne couvre que `f32x4`, `f32x8`, `f64x2`, `f64x4`. Toute
autre forme, `f64x8` comprise, émet `llvm.fma.v8f64`. La cible par défaut est `x86-64-v2`,
sans FMA3 : `llc -O3` sur le module de `simd_sort` produit **huit `callq fma` par
chunk**, soit un million d'appels de libm pour 131 072 chunks. Avec
`--target-features +fma`, zéro appel et des `vfmadd` ; le temps passe de 9,8 à 8,9 ms ici
(l'écart est faible parce que ce CPU a le FMA). Le commentaire du bench dit « lowers inline as
`llvm.fma.v8f64`, single-rounded », ce qui est vrai de l'IR et faux de l'exécutable.

**Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/vector_builtins/runtime_kernel.rs`
(`RuntimeKernel::of`, `RuntimeKernel::for_fma`) et `…/fma.rs` (`lower_fma`, `emit_llvm_fma`) ;
`crates/4-runtime/axle_runtime/src/simd_dispatch/fma.rs` (`define_fma_shape!`).

**Docs.** `.claude/docs/simd/cpu-dispatch.md` (§ « FMA dispatch »),
`docs/src/vectorisation/simd-cpu-dispatch.md` (« Which shapes are dispatched »).

**Repro.** `axle build tests/bench/simd/simd_sort/simd_sort.axle -O 3 --emit=llvm`, puis
`llc -O3` sur le `.ll` : `grep -c "callq.*fma"`.

**Fait manquant.** Du code compilé pour la cible, sur la cible par défaut : seule la multiversion
de fonctions (§330) donne un `vfmadd` en ligne sans exiger une cible qui a FMA.

**Ce qui bloque.** §330. L'option « formes larges en deux appels du noyau `f64x4` » a été mesurée et
écartée (ci-dessous).

**Garde.** `simd_sort` avec `llc` sans `callq fma` sur la cible par défaut, une fois §330 livré.

**Dépendances.** §330.

**Mesure (écarte l'option des deux noyaux).** 50 millions de `f64x8.fma`, `-O3`, cible par défaut : 370 ms
(huit appels `fma` de la libm par pas, ≈ 0,9 ns chacun, car la libm de l'hôte utilise l'instruction
matérielle). Le même travail écrit en deux `f64x4.fma` par pas, c'est-à-dire deux appels du noyau dispatché,
prend 531 ms : un appel de trampoline coûte ≈ 5,3 ns (trois spills, un appel indirect, un rechargement).
Avec `--target-cpu x86-64-v3` la même boucle tient en 40 ms. La forme large via deux noyaux est donc plus
lente que l'état actuel et n'est pas appliquée. Le noyau de base est fusionné (§331 corrigé), ce qui garde
tout résultat identique d'un CPU à l'autre ; le gain n'est atteignable que par du code compilé pour la
cible, c'est-à-dire par la multiversion du §330.

---

### 325. `StringBuilder._reserve` ne se replie pas en `realloc` dans la stdlib livrée, contrairement à ce que dit sa source 🟢

**Coût** 🟢 (les doublements coûtent ≈ 2 ms sur 8 à `append`, mesuré en réservant tout le
tampon d'avance ; ce qu'un `realloc` en récupérerait dépend de l'allocateur et du tier, à
mesurer sur Linux).

**Le fait.** Le commentaire de `_reserve` affirme que `realloc_idiom` replie
`alloc; copy; free; publish` en un seul `realloc` et nomme sa garde
(`realloc_growth_published.axle`). Dans le module émis de `append`, `churn`, `int_format`
et `strmap_intensive`, il n'y a aucun `__axle_runtime_buffer_realloc` :
`StringBuilder__reserve$tail` contient un `malloc`, une boucle de copie vectorisée et un
`huge_free`. La même fonction recopiée dans un programme
utilisateur se replie (`buffer_realloc` présent). La garde n'exerce qu'un échantillon
utilisateur, jamais la stdlib livrée.

**Où.** `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`_reserve`) ;
`crates/5-stdlib/axle_stdlib/build.rs` (compilation du module) ;
`crates/2-sema/axle_sema/src/hir_passes/idioms/realloc_idiom/` ;
`crates/6-tools/axle_cli/tests/integration/realloc_idiom_ir.rs`.

**Docs.** `.claude/docs/sema/analyses/lowering-stamps/allocation.md` (§ `realloc_idiom`).

**Repro.** `axle build tests/bench/strings/append/append.axle -O 3 --emit=llvm` :
`grep -c buffer_realloc` rend 0.

**Fait manquant.** Savoir pourquoi la passe ne se déclenche pas à la construction de la
stdlib, qui ne passe pas les mêmes options (`is_stdlib_build`, `AnalyzeOptions::for_stdlib`).
Hypothèse à vérifier : le repli est refusé dans la stdlib pour la seule raison que la
réécriture destructive ne doit pas atteindre une compilation qui attend la forme entière ;
si c'est un choix, le commentaire doit le dire.

**Ce qui bloque.** La réponse à la question ci-dessus.

**Garde.** Un test d'IR sur `append.axle` : soit `buffer_realloc` présent, soit le
commentaire de `_reserve` corrigé et un test qui épingle l'absence.

**État de la copie.** La copie livrée est un `for` compté sur un tampon frais, que
`array_idioms` abaisse en un seul `memcpy` (épinglé par `string_builder_grow_ir`) au lieu
d'une boucle d'éléments gardée par un contrôle de chevauchement à l'exécution. Ce qui reste
ouvert est l'écart avec un `realloc` sous Linux, où glibc étend un gros bloc par `mremap`
sans copier ni retoucher de pages ; à mesurer sur la VM de bench.

**Instruction (relecture du code).** La question « pourquoi la passe ne se déclenche pas à
la construction de la stdlib » est tranchée. `branch_outline` (transformation d'après
vérification) passe avant la table d'analyses qui porte `realloc_idiom` ; il extrait la
croissance de `_reserve` dans `StringBuilder._reserve$tail`, une fonction **libre** ;
or `realloc_idiom` n'admet, à la construction de la stdlib, que les méthodes d'une classe
concrète (`body_stays_in_this_compilation`). La copie explicite est donc livrée. Le
commentaire de `_reserve` est corrigé et l'absence du repli est épinglée
par `string_builder_grow_ir`.

---

### 328. Une classe qui a une base paie toujours le `memset` pré-constructeur : un `throw` alloue par `calloc` 🟢

**Coût** 🟢 (`exception_chain` : 44 ms contre 33 ms pour Rust, 625 000 lancers sur dix
millions d'appels ; la part du `calloc` n'est pas isolée).

**Le fait.** Chaque exception a une base (`RuntimeException`), donc `ctor_inits_all` reste
`false` : l'analyse documente « class hierarchies (`base` set) stay `false` … a base class
would require the base ctor to be total too, which this pass does not track ».
`zero_init` en tire `requires_zero_init = true` (`ConstructorLeavesAFieldUnwritten`), et
l'allocation devient `malloc` + `memset 0`, que LLVM fusionne en `calloc(1, 16)`, alors que
`Odd(m)` ne fait que `super(m)` et que le constructeur de base écrit tous les champs. Le
même coût s'applique à toute classe dérivée allouée sur le tas, pas seulement aux
exceptions. Et l'objet d'exception est alloué sur le tas même quand le `catch` est dans
l'appelant direct, sans que rien d'autre ne le voie.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/memory/ctor_init.rs` (l. 68, le refus
`has_base`) ; `…/memory/zero_init.rs` ; `crates/3-codegen/axle_codegen/src/hir_codegen/read/class/policy.rs`
(`needs_zero_init`) ; `…/alloc/heap.rs` (`construct_into`) ; libération :
`crates/4-runtime/axle_runtime/src/exception/free.rs`.

**Docs.** `.claude/docs/sema/analyses/lowering-stamps/allocation.md` (§ `zero_init`),
`.claude/docs/codegen/lowering/exceptions.md` (« Catch-binding ownership »).

**Repro.** `axle build tests/bench/algorithms/exception_chain/exception_chain.axle -O 3
--emit=llvm` : `calloc(i64 1, i64 16)` dans `leaf`, suivi des stores des deux champs.

**Fait manquant.** (1) Une classe avec base est totale quand ses propres champs sont tous
écrits et que son appel `super(…)` atteint un constructeur de base lui-même total (la chaîne
se démontre de la base vers la classe) ; (2) un verdict « l'objet n'échappe pas au `catch`
de l'appelant direct », donc une allocation de pile.

**Ce qui bloque.** (1) Un `true` faux est le pire cas de ce fichier : un champ possédé non
écrit se retrouve détruit comme un pointeur vif (double-free). La preuve doit couvrir
`may_throw` de toute la chaîne et l'ordre d'écriture avant le premier `throw`. (2) L'objet
traverse `__axle_throw` et la table de classes ; il faut un verdict sema que le runtime n'a
pas.

**Garde.** `exception_chain` à `-O3` : plus de `calloc` dans `leaf` ; un `compile_pass`
dont une classe dérivée oublie un champ possédé dans la base garde son `memset`
(contre-épreuve de non-vacuité).

**Dépendances.** Aucune entrée ouverte.

---

## Allocation et propriété

### 119. Un `Shared<T>` qui ne franchit aucun fil paie quand même le chemin partagé 🟡

**Coût** 🟡 (allocation par itération dans une boucle locale).

**Le fait.** `share new Cell(i)` dont le `Shared<Cell>` ne quitte pas l'itération
et ne franchit aucun fil est abaissé sur l'allocateur partagé
(`axle_shared_alloc`, compteur à deux mots, paire inc/dec, libération à zéro).
`hir_analyses::memory::thread_locality` prouve déjà par classe qu'aucune instance
ne franchit un fil et en tire des compteurs non atomiques
(`RefcountAtomicity::Plain`) ; ce fait n'atteint pas le choix de l'allocateur.

**Ce que LLVM en fait, et pourquoi ça ne suffit pas.** À `-O3` le cache de classes
de taille est replié dans la boucle, mais l'allocation reste : l'allocateur partagé
est un `declare` opaque, choisi pour être appelable depuis plusieurs fils. Le coût
restant est l'élision d'allocation (le chemin possédé d'un `new T()` n'en paie
aucune) plus deux stores atomiques par instance.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/memory/thread_locality/stamp.rs`
(`atomicity_for`) ; `crates/0-base/axle_hir/src/expr/signedness.rs`
(`RefcountAtomicity`) ; le lowerer de `share new` côté codegen.

**Docs.** `.claude/docs/sema/analyses/lowering-stamps/layout-and-dispatch.md`
(section `thread_locality`), `.claude/docs/memory/tiers/shared-refcount.md`.

**Repro.** `tests/samples/compile_pass/optimize/shared_rc_thread_local_no_spawn.axle`
(lu par `crates/6-tools/axle_cli/tests/integration/thread_local_shared_rc.rs`) : la
boucle de l'IR final porte encore l'allocation et la libération.

**Fait manquant.** Un fait d'échappement inter-fils : ce `Shared<T>` atteint-il un
`spawn`, un `await`, un champ lu par un autre fil, ou sort-il de la fonction ?
`escape_promote` répond à une question voisine et est le bon endroit pour le
verdict.

**Ce qui bloque.** Rien d'externe. La correction n'est pas de changer d'allocateur
mais de **changer le tier** d'un `Shared<T>` local : un fait stampé que le
lowerer lit (CONV-001).

**Garde.** Le `compile_pass` ci-dessus, doublé d'un test d'IR : aucun
`axle_shared_alloc` dans un module où aucun `Shared<T>` ne franchit un fil.
`--alloc-stats` ne voit pas ce chemin (il instrumente le module utilisateur) : seule
la moitié IR rougit.

**Dépendances.** §271, §6.11, §217.

---

### 185. Une tâche qui n'alloue rien dans l'arène mint quand même son `ArenaSlot` 🟡

**Coût** 🟡 (une allocation par tâche, dans un programme sans arène).

**Le fait.** `slot_of` alloue un `Box<ArenaSlot>` à la première entrée de chaque
tâche, que le programme utilise l'arène ou non. Les deux sites
(`carrier/step.rs`, `task/side.rs`) passent son résultat à `switch_arena`. Il
faudrait une variante « minter au premier usage » : `current_or_mint` mint déjà
sans condition au premier switch, par un thread-local du porteur et non par la
tâche.

**Où.** `crates/4-runtime/axle_runtime/src/mem/arena/slot.rs` (`slot_of`,
`current_or_mint`) ; `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs`
(réexports) ; `concurrency/carrier/step.rs`, `concurrency/task/side.rs`.

**Docs.** `.claude/docs/memory/tiers/arena.md` (section « Where each slot lives »).

**Repro.** N `spawn` dans un programme dont aucune `HirFunction::uses_arena` n'est vraie ;
compter les allocations.

**Ce qui bloque.** `CURRENT` doit suivre le contexte d'une tâche dont le slot est
nul ; sinon `current_or_mint` rend le slot de la trame du porteur à une boucle
imbriquée dans la tâche (corruption). Il faut une variante keyée sur l'adresse du
champ de la tâche, à travers ces trois fichiers.

**Garde.** Les tests de bascule de `carrier/tests.rs` et un test de comptage sur
`slot_of`.

---

### 6.1 Tier arène — élargir la promotion du graphe possédé 🔴

**Coût** 🔴 (allocation de conteneurs possédés dans une boucle).

**Le fait.** Le cas dominant (conteneur inliné qui possède des enfants feuilles) est
promu par inlining de constructeur, sur la pile (`owned_stack`) comme dans l'arène
(`owned_arena`), sur le gate partagé `escape/owned_graph.rs`. Restent trois cas,
chacun à mesurer isolément avant de garder :
- **Transitivité.** Un enfant conteneur possédant est exclu par le gate
  `ctor_inline` (il refuse un enfant à destructeur, promu en arène il fuirait ses
  enfants). Inliner récursivement.
- **Branches conditionnelles.** Chaque branche `if` / `match` échappe la frame
  (`escape/arena`).
- **Éléments de conteneurs** dont le type est une classe sans destructeur.

**Hors périmètre, et pourquoi.** Une valeur qui échappe la frame ne peut jamais
être arène (le rewind la libère) : `toString()`, concat, tout retour. Les
collections natives sont des handles `i64` opaques à l'échappement (§3.1). Là où
la pile suffit, la pile gagne.

**Où.** `crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/` (le gate du
conteneur possédé, `ctor_inline`, est décrit dans
`.claude/docs/sema/transforms/escape-promote.md`).

**Docs.** `.claude/docs/memory/tiers/arena.md` (section « The owned object graph »),
`.claude/docs/memory/tiers/overview.md`.

**Fait manquant.** Pour la transitivité : le fait « l'enfant est lui-même possédé
et sans destructeur ». Pour les branches : un échappement par chemin.

**Ce qui bloque.** La preuve de fermeture d'un graphe (trop chère sans analyse
dédiée) ; l'échappement par branche n'a pas de consommateur aujourd'hui.

**Garde.** Un test d'IR par cas (conteneur imbriqué possédé libéré par le rewind).

**Dépendances.** §6.1b.

---

### 6.1b Tier arène — dette résiduelle 🟢

**Coût** 🟢 (code mort et piège armé, pas de chemin chaud).

- **`axle_arena_reset` (free-all) est du code ABI mort.** La constante
  `ARENA_RESET_TO_MARK` et la ré-export `axle_arena_reset` existent
  (`crates/0-base/axle_common/src/abi/symbol.rs`,
  `crates/4-runtime/axle_runtime/src/ffi/ffi.rs`) ; seuls les tests et un fuzz
  target l'appellent (`ARENA_RESET` documente que le codegen n'en émet aucun appel). Le retirer réordonne
  `InternalRole`, qui est le format bincode de `stdlib_meta.bin` : bump de
  `CURRENT_SCHEMA_VERSION` et régénération du blob. Hors du commit de sûreté.
- **Deux curseurs sur les mêmes octets.** `ArenaChunk::legacy_cursor` sert
  `axle_arena_allocate` ; le bump inline avance `@axle_arena_cursor` ;
  `axle_arena_alloc_slow` remet `legacy_cursor` à zéro en donnant un chunk au chemin
  inline. Mélanger les deux sur un même chunk aliase deux allocations.
  Inatteignable aujourd'hui (aucun site codegen n'appelle `axle_arena_allocate`) ;
  à traiter avec §3.2, qui veut exposer `axle_arena_allocate` au `.axle`.

**Où.** `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs` (tests
`legacy_allocate_and_reset_basic`).

**Docs.** `.claude/docs/memory/tiers/arena.md` (chemin legacy, `ARENA_RESET`).

**Garde.** Un test qui échoue si deux chemins touchent le même chunk, ou la
suppression de `axle_arena_reset` avec régénération du blob.

---

### 271. Des comptes de références atomiques dans du code qui ne sort jamais du thread 🟡

**Coût** 🟡 (chemins de vérification, pas le rendu chaud).

**Le fait.** Des `atomicrmw` et des `fence` subsistent dans les chemins de
vérification d'un programme qui lance un pool de tâches. `thread_locality` garde
les compteurs atomiques parce que sa preuve de confinement est par classe, non par
chemin.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/memory/thread_locality/`.

**Docs.** `.claude/docs/memory/tiers/shared-refcount.md`.

**Fait manquant.** Un confinement par chemin, ou une classe dont aucune instance ne
franchit un `spawn` alors que le programme en lance un.

**Ce qui bloque.** La preuve par classe ; le passage à une preuve par chemin est un
chantier d'analyse distinct.

**Garde.** Un échantillon dont une classe `Shared` ne franchit jamais un `spawn`, et
un test d'IR sur l'absence d'`atomicrmw` dans la fonction concernée.

**Dépendances.** §119.

---

### 217. Cinq branches de garde de refcount par itération, et pourquoi LLVM les garde 🟡

**Coût** 🟡 (le corps de boucle de l'allocation partagée).

**Le fait.** Le corps de boucle de `shared_rc_micro` porte deux vérifications de
débordement (une par inc fusionné) et trois `switch` de sous-débordement, chacun
avec un bras vers `axle_panic_msg`. Aucune n'est éliminable : `axle_shared_alloc`
est un appel opaque, donc LLVM ignore que le bloc rendu a `strong == 1`.

Ce n'est pas un défaut : les gardes sont justes, pondérées froides, et bon marché
devant l'allocation. C'est consigné parce que c'est la raison pour laquelle les
comptes restent improuvables, et parce qu'il borne ce que la paire éliminée peut rapporter .

**Où.** `crates/4-runtime/axle_runtime/src/mem/shared/shared_obj.rs` ;
`crates/3-codegen/axle_codegen/src/hir_codegen/` (lowering des inc/dec).

**Docs.** `.claude/docs/runtime/modules/memory.md` (section `Shared<T>`),
`.claude/docs/runtime/modules/native-ir-leaves.md`.

**Fait manquant.** Une métadonnée `!range` sur la valeur rendue par l'allocation,
ou une porte qui dise à LLVM le compte initial.

**Ce qui bloque.** `axle_shared_alloc` est délibérément hors du fold native-IR
(son `thread_local!` ne franchit pas la frontière, voir §6.11).

**Garde.** Compter les branches de garde par itération dans l'IR de `run`
(`shared_alloc_fold_keeps_noalias_ir.rs` tient les attributs des appels de cache).

**Dépendances.** §6.11, §119.

---

### 272. Une base de pointeur qui vient d'un `i64` perd la provenance, et ses accès sont `align 1` 🟡

**Coût** 🟡 (accès aux tampons bruts dans les boucles numériques).

**Le fait.** Un pointeur reconstruit par `inttoptr` depuis un entier est opaque à
l'analyse d'alias. `ptr_offset` ramène `(p as i64 + k) as ptr<T>` à un
`getelementptr inbounds`, visible à SCEV, mais la **base** vient toujours d'un
`i64` (API `Raw` / `Mem.addressOf` de smalt), donc deux tampons restent
indistinguables. Les accès bruts sont émis sans tag d'alias et en `align 1` : c'est
le correctif volontaire d'un miscompile de punning (`metadata.md`, « Guards for raw-pointer accesses »).

**Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/mem/` (`mem/` : le chemin
d'émission) ; la fusion `(p as i64 + k) as ptr<T>` est
`crates/2-sema/axle_sema/src/hir_passes/memory/ptr_offset.rs`, son garde IR
`crates/3-codegen/axle_codegen/tests/ptr_offset_ir.rs`.

**Docs.** `.claude/docs/codegen/optimization/metadata.md` (section « Guards for
raw-pointer accesses »).

**Fait manquant.** Une provenance de base (le tampon d'origine) portée jusqu'au
pointeur, ce que `i64` ne transporte pas.

**Ce qui bloque.** Le modèle `Raw` lui-même (surface stdlib) ; la correction de
l'`align 1` ne doit pas être défaite sans preuve de non-chevauchement.

**Ce qui est établi.** Une provenance déduite par sema ne couvre que le cas où
l'allocation et l'accès sont dans la même fonction sans `i64` intermédiaire stocké
ou passé ; les boucles de voxel reçoivent leur base par un champ ou un paramètre
`i64` (voir §308), hors de portée d'une telle preuve. Le chantier est donc un
changement de modèle (un pointeur typé qui porte son tampon d'origine à travers
champs et appels, avec émission `!alias.scope` par les portes du noyau
`axle_codegen_kernel`), pas une passe.

**Garde.** Un échantillon de deux tampons `Raw` dont une boucle lit l'un et écrit
l'autre, et un test d'IR sur l'absence d'`alias` ou de rechargement entre les deux.

**Dépendances.** §6.3.

---

### 6.11 Le LTO inter-langage : inliner le cache d'allocation dans le code utilisateur 🟡

Le cache d'allocation `Shared` reste un appel hors ligne dans le code utilisateur, et le gain du microbench est un plafond, pas un gain moyen.

**Le fait.** `axle_runtime/build.rs` porte `NATIVE_IR_LEAVES` : chaque entrée est un
fichier Rust compilé seul en IR, que `axle_codegen` replie dans le module utilisateur
en `available_externally`. C'est par fonction, sans couplage de version LLVM. Le gate
est `-O ≥ 2` (`runs_optimiser`), cible hôte et comptage d'allocations éteint
(`compiler/fold.rs::import_native_ir`) : à `-O1`, `-O0`, en croisé ou sous
`--alloc-stats`, les leaves restent des appels hors ligne.

La frontière : le cache thread-local de blocs ne peut pas être un leaf. Un
`thread_local!` de crate porte un symbole mangué avec le hash du crate, donc un leaf
compilé isolément en nommerait un autre que celui du staticlib lié. D'où deux
symboles `#[no_mangle]` `axle_shared_cache_{alloc,free}` et un appel hors ligne.

Le gain : un prototype manuel sur le microbench `Shared` saturé en allocation montre
un gain net avec LTO, à sortie identique. Sur un vrai programme (voxel),
`axle_shared_cache_*` n'apparaît pas parmi les symboles indéfinis : il n'alloue pas de
`Shared` sur ses chemins chauds. Le gain du microbench est donc un plafond.

Le motif : les appels restants les plus fréquents sont des trappes froides
(`axle_panic_oob`, `axle_panic_msg`, coût de taille §6.8) puis
`axle_string_pool_free`, `axle_has_exception`, `__axle_runtime_huge_free`. Les deux
premiers passent par `CACHE.with(…)` et `CURRENT_EXCEPTION.with(…)` : ce qui reste
chaud derrière la frontière l'est parce que c'est un cache ou un slot par thread, et
le `thread_local` interdit précisément d'en faire un leaf. `__axle_runtime_huge_free`
ne touche aucun TLS et pourrait être un leaf, mais son corps est trivial sous Windows
et le profil instrumenté pose ses crochets sur les fonctions Axle : un troc à
l'aveugle, à ne pas faire sans mesure qui le chiffre.

Ce qui est en place : `import_ir_as_available_externally`
(`crates/3-codegen/axle_codegen_kernel/src/link.rs`) plie un blob bitcode entier en
`available_externally`, globales comprises. Ce choix est délibéré : internaliser
donnerait au module utilisateur sa propre copie de l'état du runtime (et du
thread-local du cache), et deux caches sur un fil migrent silencieusement les blocs.
Le bitcode est délimité par sa longueur, aligné sur quatre octets : ne pas ajouter de
terminateur.

**Où.** `crates/4-runtime/axle_runtime/build.rs` (`NATIVE_IR_LEAVES`) ;
`crates/4-runtime/axle_runtime/src/mem/recycle/shared_cache.rs` (en-tête) ;
`crates/3-codegen/axle_codegen_kernel/src/link.rs`.

**Docs.** `.claude/docs/runtime/modules/native-ir-leaves.md`.

**Ce qui bloque.** Reste à construire : la source du bitcode (livrée à côté des
archives, dans la même compilation), son chargement depuis `AXLE_LIB_DIR`, et l'appel
dans `prepare_user_module`. Questions ouvertes : le coût de compilation de fusionner
l'IR de la stdlib dans chaque module à `-O ≥ 2`, et l'effet sur un vrai programme.
Outillage bloquant la deuxième mesure : `--emit bitcode` ne porte pas la stdlib Axle
fusionnée : un programme appelant `std::sys::process::argc` échoue au lien sur
`__axle_stdlib_process_argc`.

**Garde.** `shared_alloc_fold_keeps_noalias_ir.rs` (attributs des appels de cache) ;
le bench `tests/bench/memory/shared_rc_micro` avec sortie identique. Un cinquième
artefact livré sans le `.bc` compile, lie et tourne sans LTO, sans erreur :
`check_staticlib_set_is_complete.sh` tient quatre stems, pas cinq.

**Coût** 🟡 (alloc-bound seulement ; un plafond, pas un gain moyen).

**Dépendances.** §119, §217, §6.8, §6.9.

---

### 6.10 La densité d'une hiérarchie de classes est laissée sur la table 🟢

**Coût** 🟢 (rembourrage des objets, pas de temps).

**Le fait.** `field_layout` ne permute plus aucun des deux bouts d'une arête
d'héritage : une méthode de base adresse ses champs via la disposition de la base
et tourne sur une instance dérivée, donc deux permutations indépendantes plaçaient
un champ hérité à deux offsets (miscompile silencieux, corrigé). Le prix est le
rembourrage : toute classe d'une hiérarchie est disposée telle que déclarée.

**Piste.** Permuter les champs propres de la dérivée en épinglant le préfixe hérité
sur la disposition de la base. Cela demande que `slots_for` prenne un préfixe imposé
et que la base soit traitée avant ses dérivées (tri topologique sur `base`).

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/layout/field_layout/mod.rs` (remplit
`HirProgram::field_slots`) et `…/field_layout/slots.rs` (`slots_for`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/read/class/layout.rs` (seul lecteur de la
table, gardé par `error/msg/invariants/types.rs`).

**Garde.** `tests/samples/compile_pass/oop/inherited_field_write_survives_the_return.axle` :
la permutation ne doit pas réintroduire l'offset double ; le test unitaire
`test_run_leaves_both_ends_of_an_inheritance_edge_as_declared` tient le même invariant côté sema.

---

### 6.5 Forme d'émission : agrégats, épilogue, type-id, payload d'enum, marqueurs de durée de vie 🟡

**Coût** 🟡 (taille et forme du code ; le gain d'exécution est marginal).

Chaque point change la forme de l'IR émise, sans changement de comportement de surface.

- **Agrégats par `insertvalue`.** Les initialisations de tuple, struct et tableau
  de taille fixe émettent `alloca + memset + N stores`. Quand l'échappement prouve
  l'absence de fuite d'adresse, les lower en chaîne `insertvalue` (ou constante
  quand tout est littéral) pour que LLVM garde l'agrégat en registres.
  **Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/` (`mod.rs` : les littéraux de tuple et de tableau, alloca en entrée puis stores).
  **Fait manquant.** La preuve de non-échappement (sema, `escape`).
- **Épilogue unifié.** Un seul bloc `epilogue` au lieu d'un `ret` par chemin de
  sortie, en réutilisant `ctx/cleanup/steps`. Le thunk de `spawn`
  (`concurrency/thunk.rs`) contourne la chaîne délibérément : toute implémentation
  doit préserver cette échappatoire. Le déroulement (unwind) suit la même preuve et
  ne doit pas être tenté à part (les arêtes d'unwind dupliquées sont portées par
  `BranchProfile::ExceptionUnwind`). Le gain est la taille, pas le temps. Les trois
  contraintes sont dans `.claude/docs/codegen/lowering/exceptions.md`.
- **Type-id omis pour les classes jamais downcastées.** Ajouter
  `has_dynamic_dispatch: bool` à `HirTypeDef::Class`, estampé par un scan sema ;
  codegen élide le store du type-id à l'allocation quand il est faux. Le scan doit
  aussi effacer toute classe que la machinerie d'exception type-vérifie (`catch (e : T)`
  lit le type-id stocké) : il se fait avec le propriétaire de la dispatch
  d'exception, pas isolément. **Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs`
  (`stamp_type_id`, `construct_into`) ; `…/types/rtti_tag.rs`. **Docs.**
  `.claude/docs/codegen/types/type-mapping.md` (section `__type_id`).
- **Lecture du payload d'enum par spill + GEP au lieu de `extractvalue`.**
  `bind_enum_payload` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs`)
  spille l'enum entier dans un alloca, puis `struct_gep` + load pour chaque champ lié,
  alors que la valeur est déjà un agrégat SSA et que chaque indice est constant.
  `extractvalue` lit sans mémoire. Pas de nouveau fait sema, mais la
  réinterprétation de la storage est un invariant d'alignement (`max_align`) à garder.
  **Docs.** `.claude/docs/codegen/lowering/control-flow.md` (le `match` et `expr/match_enum.rs`).
- **Marqueurs `llvm.lifetime` sur les allocas que `mem2reg` promeut.** Au niveau
  `-O0` aucun n'est émis ; à `-O1` et au-delà, une paire `start`/`end` est posée sur
  chaque alloca d'entrée, y compris les scalaires promus, où elle est morte.
  `entry_slot` n'a pas la classe du slot en main : sauter ces slots demande que
  l'appelant passe la classe stampée. Marginal (à confirmer).
- **Une lecture de champ sur une struct passée par valeur copie la struct par lecture.**
  `field_read_base_ptr` (`crates/3-codegen/axle_codegen/src/hir_codegen/mem/field.rs`)
  passe par `as_ptr_or_spill` (`crates/3-codegen/axle_codegen/src/hir_codegen/state/spill.rs`),
  qui matérialise dans une alloca d'entrée toute valeur qui n'est pas déjà un pointeur :
  un paramètre de type `struct`, déjà logé dans son slot d'entrée, est donc relu en
  valeur puis recopié dans `recv.tmp`, une fois par champ lu. Compté dans l'IR brut à
  `-O3` : 76 temporaires dans `md5sum` (380 références), 172 dans `jpeg` (860), pour des
  structs de 16 à 120 octets. Le slot du paramètre existe déjà — `getelementptr` dedans.
  **Fait manquant.** Aucun fait sema : c'est la lecture qui doit préférer le slot au
  temporaire.
- **Un `let` de type valeur passe par une alloca et est relu à chaque usage.** La fdct
  de `tests/programs/jpeg` (`transformRowLineVector`) pose 32 allocas de `<16 x i32>`
  par appel, y stocke ses arguments puis recharge `pair` deux fois
  (`evenBytes` / `oddBytes`). Même famille : `addrs : i64[16]` dans `md5BatchInto`
  garde son alloca à `-O3`, 16 stores + 16 loads par groupe de seize messages, parce
  que la boucle de remplissage à index conditionnel empêche SROA — dérouler ses seize
  tours, de borne littérale, suffit. Une valeur SSA quand l'initialiseur est pur et que
  l'adresse n'est jamais prise retire l'aller-retour.
- **Positive divisor avec dividende possiblement négatif** (E-4, moitié diviseur).
  `positive_range` ne lit que les valeurs dans `nonneg_values`, que le moteur ne
  remplit que si le dividende est aussi prouvé non négatif (`mark_nonneg` couple les
  deux opérandes). Marquer le diviseur indépendamment dans `range/eval.rs` est
  l'extension saine.
  **Docs.** `.claude/docs/sema/analyses/value-range/div-guard.md`.

---

### 6.4 Opt. d'IR de longue traîne : LSR, tableau sur pile, DSE, CSE, LICM, réduction 🔴

Plusieurs formes d'optimisation de longue traîne ne sont pas établies par sema : les boucles de calcul restent scalaires et leurs temporaires restent en mémoire.

**Le fait.** Neuf chantiers, chacun avec son état :

- **Loop strength reduction à la sema.** Détecter `(loop_var * const) + invariant`.
  Gain attendu sur le calcul matriciel et les boucles de pas à `-O0`. Environ un jour
  de travail de sema.
- **Élargir la promotion de tableau sur pile.** Un `ArrayRepeat` à compte littéral est
  déjà matérialisé en agrégat de pile, sous `STACK_ARRAY_MAX_COUNT` (64) et
  `STACK_ARRAY_BYTES_THRESHOLD` (512), et seulement pour un remplissage sans effet de
  bord d'un slot non `headered`. Deux seuils indépendants.
- **Mem2reg côté sema.** Construction SSA par phi à l'en-tête de chaque boucle. C'est le
  goulot principal à `-O0`. Multi-jours.
- **Inlining non trivial.** Étendre `inline_trivial` aux corps de 2 à 3 instructions.
  Multi-jours.
- **Élimination de stores morts (DSE).** Supprimer les stores réécrits sans lecture
  intermédiaire, en préservant un RHS à effet de bord. Gain faible. Le DCE ne retire
  pas un store mort, et aucune passe DSE n'existe.
- **CSE au-delà du bloc.** Le CSE intra-bloc des arithmétiques pures est livré
  (`hir_passes/redundancy/cse`).
- **LICM au-delà des invariants de premier niveau.** Livrés : `let x = <invariant>`
  au niveau supérieur, sous-expression invariante extraite par un temporaire de
  préambule (`LocalMinter`), appel à une fonction prouvée pure (`memory(none)`) et non
  lançante (`hir_passes/loops/licm`).
- **Reconnaissance de réduction au-delà de `+`.** `auto_vectorize` reconnaît
  l'accumulateur additif (`reduce.rs`). Tout autre opérateur (`max`, `min`, produit,
  soustraction) laisse la boucle scalaire. Chaque opérateur demande sa graine
  d'identité et sa réduction horizontale. Gain : vectorisation débloquée sur ces
  boucles.
- **Élimination des paires refcount inc/dec.** Quand un local est prouvé unique
  possesseur (pas de lecture alias), la paire peut tomber. Gain faible.

**Où.** `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs` (tableau sur
pile) ; `crates/0-base/axle_common/src/limits.rs` (plafonds) ;
`crates/2-sema/axle_sema/src/hir_passes/redundancy/dce.rs` ;
`crates/2-sema/axle_sema/src/hir_passes/redundancy/cse` ;
`crates/2-sema/axle_sema/src/hir_passes/loops/licm` ;
`crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/reduce.rs`
(`ArithOp::Add` seul, l. 123).

**Docs.** `.claude/docs/memory/tiers/stack.md` (deux seuils indépendants) ;
`.claude/docs/sema/transforms/structural.md` (ligne 35 : aucune passe DSE) ;
`.claude/docs/sema/transforms/cse.md` ; `.claude/docs/sema/transforms/licm.md`.

**Ce qui bloque.** Pour le tableau sur pile : relever les plafonds vers
`STACK_ALLOC_BYTES_MAX` exige une preuve d'échappement que le site de lowering n'a pas,
car il décide avant `hir_passes::escape`. Pour le CSE : restent la lecture mémoire
derrière une table d'invalidation, et le CSE inter-blocs (GVN), qui demande la vivacité
aux frontières. Pour le LICM : restent `ForIn`, et l'invariance à travers les stores
pointeur, bloquée par le veto grossier `body_writes_memory` (aucune analyse d'alias).

**Coût** 🔴 (boucles de calcul ; certaines entrées sont multi-jours).

**Dépendances.** §119, §271.

---

### 5.8 Suites des optimiseurs scalaires : TRE, LICM, CSE, peephole 🟡

Les optimiseurs scalaires post-vérification (TRE, LICM, CSE, peephole) n'acceptent que leur cas de base : chacun est sûr par omission.

**Le fait.** Les optimiseurs post-vérification (`self_tail_call`, `licm`, `cse`, peephole) sont
livrés prudemment ; chacun laisse une arête « non branchée » documentée. Ce sont des
gains de débit, pas des lacunes de correction : chacun est sûr par omission.

- **TRE** : ne traite que l'auto-récursion directe avec des paramètres scalaires par
  valeur. Restent la récursion terminale mutuelle (demande un SCC du graphe
  d'appels), les appels récursifs non terminaux, et les paramètres non scalaires
  (demandent que le drop et le refcount par itération soient rejouables).
- **LICM** : voir §6.4 ; restent les invariants non scalaires (raisonnement sur
  l'ordre des drops) et l'invariance à travers les stores pointeur (alias).
- **CSE** : intra-bloc, arithmétique pure non piégeante. Restent le CSE à travers une
  jointure de flot (vivacité inter-blocs) et les candidats div/mod (demandent une
  analyse de position de piège).
- **Peephole** : les réductions `x % 1` et `c ? x : x` sont gardées par la pureté
  des feuilles littérales/locales. Reste à étendre l'oracle de pureté aux sous-arbres
  prouvés purs (appel à une fonction stampée `nofree`/`readnone`).

**Où.** `crates/2-sema/axle_sema/src/hir_passes/loops/self_tail_call/`,
`hir_passes/loops/licm/`, `hir_passes/redundancy/cse/`, `hir_passes/numeric/peephole.rs`.

**Docs.** `.claude/docs/sema/transforms/tail-call-tre.md`,
`.claude/docs/sema/transforms/licm.md`, `.claude/docs/sema/transforms/cse.md`.

**Coût** 🟡.

---

### 15.9 Catalogue d'opportunités de perf (audit sprint-02) 🟡

Une trentaine d'opportunités et d'attributs LLVM manquants n'ont pas de passe de suivi : leur longue traîne attend la reprise du niveau `-O0`.

**Le fait.** Source : l'audit de performance du sprint 02 (historique git) : une trentaine
d'opportunités et d'attributs LLVM manquants, classées par gain et coût. Les entrées
de tête sont déjà ici. La longue traîne (escape vers TBAA, heuristiques
de déroulage, inlining partiel, branchement guidé par profil) mérite une passe de
suivi quand le travail sur le niveau `-O0` reprend.

**Docs.** `.claude/docs/codegen/optimization/` (dossier présent, `overview.md` et
`attrs-fn.md` entre autres).

**Garde.** Aucune garde propre : l'entrée est un index.

**Coût** 🟡.

**Dépendances.** §6.3, §6.4.

---

## Temps de compilation côté sema

### 186. `build_by_trait` est dérivé trois fois par compilation 🟢

`build_by_trait` est re-dérivé à chaque appel, et trois sites le font par compilation.

**Le fait.** `hir_checks/concurrency/async_check.rs` (l. 67) et
`hir_analyses/effects/may_throw.rs` (l. 69) appellent chacun `build_by_trait`. Un
troisième site, `trait_dispatch_rows::run` (l. 36), refait la dérivation par paire
trait × classe (`build_table`, l. 53) et l'écrit dans `program.trait_dispatch_rows`.
La fonction `build_by_trait` re-dérive donc `build_table` à chaque appel : la doc dit
« re-keyed by **trait** », elle ne dit pas « une fois ».

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/dispatch/trait_dispatch_rows.rs`
(`build_by_trait` l. 83) ; `hir_checks/concurrency/async_check.rs` (l. 67) ;
`hir_analyses/effects/may_throw.rs` (l. 69).

**Docs.** `.claude/docs/sema/analyses/effects.md` (dérivation des `throws`),
`.claude/docs/sema/analyses/lowering-stamps/layout-and-dispatch.md` (table de dispatch).

**Ce qui bloque.** Le programme change entre les appels (transformations,
`trait_box_synth`, instanciation) ; une valeur partagée n'est sûre que si chaque passe
de l'intervalle laisse les tables de classes, de traits et de méthodes inchangées, ce
qui est une décision d'ordonnancement.

**Garde.** Un run `opt_floor_equivalence` et un test qui asserte
`build_by_trait(avant) == build_by_trait(après)` sur l'intervalle.

**Coût** 🟢 (temps de compilation, une fois par build).

---

### 528. Les invariants de classe se vérifient en re-résolvant chaque méthode à chaque tour 🟡

**Le fait.** Depuis que `reach` retire les corps que `main` n'atteint pas, `relational`
ne travaille plus que sur le programme. Il reste sa plus grosse phase : la dérivation des
invariants de classe, sur les classes réellement construites.

Mesure sur un gros programme (381 classes visitées, 215 vérifiées) :

| Étape | Temps | Appels |
|---|---|---|
| `verify` | ~200 ms | 435 tours |
| dont `solve_body` | ~180 ms | 1219 résolutions |
| `infer` | ~25 ms | 381 |

`verify` est un plus grand point fixe : à chaque tour, `solve_body` relance le flot de
données de chaque méthode qui réaffecte un champ, alors que seul l'ensemble supposé a
changé d'un tour à l'autre.

Le clonage du corps et la reconstruction du CFG ne pèsent presque rien (moins de 15 ms
au total). Le coût est le flot de données lui-même, et dans celui-ci la fermeture des
clés de champ à chaque nœud.

**Repro.** `axle build --verbose` dans un projet qui dépend d'un crate bibliothèque : lire la
ligne `relational`. Un `Instant` autour de `infer` et de `verify` dans `class_invariants`
donne le découpage.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/invariant/invariant.rs`
(`class_invariants`, `verify`), `.../invariant/invariant_solve.rs` (`solve_body`).

**Docs.** `.claude/docs/sema/analyses/` (bornes relationnelles),
`.claude/docs/sema/transforms/reach.md`.

**Pistes.**
1. Ne relancer à un tour que les méthodes dont l'ensemble supposé a perdu une arête
   qu'elles nomment : les autres rendent le même verdict.
2. Ne pas dériver pour une classe dont aucun terme candidat n'est une longueur de
   tableau : un invariant entre deux champs scalaires ne décharge un accès que par
   transitivité avec une longueur. À prouver avant de l'appliquer, sinon c'est une
   élision perdue.

**Essayé et retiré.** Interroger les méthodes une à une, en appliquant chaque retrait
tout de suite et sans redemander à une méthode qui a déjà répondu sous l'ensemble final :
`relational` gagne environ 9 %, mais le binaire d'un programme à trois crates change.
La vérification dépend donc de l'ordre des questions : elle n'est pas monotone en
l'ensemble supposé. Toute piste qui change cet ordre doit d'abord expliquer pourquoi.

**Garde.** `opt_floor_equivalence`, le corpus d'intégration et les planchers IR inchangés ;
les tests de `relational_class_invariant_stamp.rs`.

**Coût** 🟡 (de l'ordre de 15 % d'une compilation).

---

### 530. Les faits de propriété sont reconstruits par chaque passe qui les lit 🟡

**Le fait.** `OwnershipFacts::build` est un instantané de tout le programme. Presque
tout son coût est `store_away::build`, qui marche chaque corps pour savoir quel paramètre
est gardé. Une compilation en construit quinze, une par passe qui en a besoin.

Mesure sur un gros programme (9 449 fonctions) :

| Dérivation | Appels | Temps cumulé |
|---|---|---|
| `store_away::build` | 15 | ~230 ms |
| `returns_fresh::compute` | 3 | ~70 ms |
| graphe d'appels (`from_hir::build`) | 8 | ~60 ms |
| `suspending::derive` | 1 | ~20 ms |
| `EnumeratedCalls::build` | 4 | non mesuré |

| Passe | Où |
|---|---|
| vérification de propriété | `hir_checks/ownership/mod.rs` |
| `async_check` | `hir_checks/concurrency/async_check.rs` |
| échappement (deux fois) | `hir_passes/memory/escape/mod.rs` |
| chaînes possédées | `hir_analyses/memory/ffi_string_ownership/facts.rs`, `returns_owned_string.rs` |
| localité de fil | `hir_analyses/memory/thread_locality/run.rs`, `thread_result_release.rs` |
| partage d'objets, liants de charge utile, acquisition de chaînes | `hir_passes/memory/object_sharing/mod.rs`, `payload_binder_move.rs`, `string_acquire/driver.rs` |
| `synth_dtor`, `drop_insertion` | une fois chacune |

À l'intérieur d'une passe, l'instantané est partagé : `drop_insertion` et `synth_dtor`
n'en construisent plus qu'un. Ce qui reste est le partage **entre** passes.

Dans `drop_insertion`, le reste du temps est ailleurs : la préparation par fonction
(`Walker::for_function`, une vingtaine de marches du corps), `returns_fresh::compute`,
la marche de disqualification de `FieldPlan::build` et l'estampillage des nettoyages
de déroulement.

**Repro.** `axle build --verbose` sur un gros programme, puis un `Instant` autour de
chaque `OwnershipFacts::build`.

**Où.** `crates/2-sema/axle_hir_facts/src/ownership/retention.rs`
(`OwnershipFacts::build`), `crates/2-sema/axle_hir_facts/src/ownership/param/store_away.rs`.

**Docs.** `.claude/docs/sema/transforms/drop-insertion.md`.

**Ce qui bloque.** Un cache entre passes n'est correct que si chaque passe qui change ce
que l'instantané lit l'invalide, et il lit trois choses : les corps (`store_away`), les
signatures, et des estampilles de paramètre (`body_keep`, `container_move`).

Le cas simple ne rapporte presque rien : deux passes de vérification consécutives, qui
ne prennent le programme qu'en lecture, pourraient partager sans risque, mais presque
tous les lecteurs sont des passes qui réécrivent ou estampillent.

Il faut donc une invalidation par dépendance : chaque passe déclare ce qu'elle change
(corps, signatures, estampilles de paramètre), et l'instantané n'est refait que si une
de ses trois sources a bougé. Un instantané périmé se paie en fuite ou en double
libération.

**Deux pistes qui ne demandent pas de cache.**

1. `store_away` relit encore un corps une seconde fois dès qu'il lie un paramètre à un
   local. Un relevé en une marche (les liaisons et les stores comme des arêtes) suivi
   d'une propagation donnerait la même table sans second tour : c'est la forme que
   `nullability::body_reading` a prise.
2. `returns_fresh::compute` réévalue toutes les fonctions à chaque tour. Seuls les
   appelants d'une fonction dont le verdict a monté ont à être réévalués.

**Garde.** Le corpus compile-et-exécute et `opt_floor_equivalence` inchangés ; un test
qui, après chaque passe, compare l'instantané en cache à un instantané refait ; l'IR brut
identique octet pour octet sur les benchs et `compile_pass`.

**Coût** 🟡 (temps de compilation, de l'ordre de 20 % de sema).

---

### 646. Une dizaine de vérifications font chacune leur marche de tout le programme 🟢

**Le fait.** Dans la table des vérifications bloquantes, une dizaine de lignes ne font
presque rien d'autre que marcher chaque corps à la recherche d'une forme :
`impl_unsupported_call`, `shared_value_type`, `unsupported_features`,
`aggregate_equality`, `print_args`, `allocation_count`, `return_type`, `range_check`,
`shared_trait_destroy`, `own_arg_temps`. Chacune coûte une marche complète, et elles
coûtent toutes à peu près la même chose : le prix de la marche, pas celui de la règle.

**Repro.** `axle build --verbose` : les lignes citées sont au même temps à 20 % près.

**Fait manquant.** Une marche partagée : un visiteur qui porte plusieurs règles en
lecture seule et les appelle toutes sur chaque nœud. Le noyau ordonne déjà les lignes
`Verify` ; il lui manque de savoir en fusionner des consécutives.

**Où.** `crates/2-sema/axle_sema/src/hir_builder/pipeline/checks_schedule.rs`,
`crates/2-sema/axle_sema_kernel/src/pass/`.

**Garde.** Les échantillons `compile_fail` de chaque règle, et l'ordre des diagnostics
inchangé (ils sont triés en sortie).

**Coût** 🟢 (quelques pour cent de sema).

---

### 647. Trois marches écrites à la main à côté d'une porte partagée 🟢

**Le fait.** Plusieurs passes refont, chacune avec son visiteur, une lecture qu'une autre
possède déjà. Chaque copie est une marche de plus du programme, et une règle qui peut
diverger.

| Lecture | Copies | Porte à garder |
|---|---|---|
| les fonctions nommées comme valeur | `enumerated_calls::functions_used_as_values`, `memory::address_taken`, `reach::references` | une seule lecture, que les trois filtrent |
| les appels directs groupés par appelé | `nonneg_params::CallSites`, `interproc_fault::collect_call_sites`, `nullability::body_reading` | une table d'appels dans `axle_hir_facts::call` |
| les paramètres réécrits, plus les captures par emprunt | `bounds::range::collect::collect_rewritten_params` | `HirBlock::binding_writes`, une fois que `HirExprKind::write` sait classer une capture par emprunt |

Le dernier cas tient à un trou : `CaptureMode::Borrow` existe, aucune passe ne le
produit, et `HirExprKind::write` ne le compte pas comme une écriture. Le jour où un
abaissement le produit, tous les lecteurs de `binding_writes` le manquent.

**Repro.** Lire les trois fichiers de chaque ligne : même visiteur, même condition.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/shared/enumerated_calls.rs`,
`crates/2-sema/axle_sema/src/hir_analyses/memory/address_taken.rs`,
`crates/2-sema/axle_sema/src/hir_passes/reach/references.rs`,
`crates/2-sema/axle_sema/src/hir_analyses/arithmetic/nonneg_params/call_sites.rs`,
`crates/0-base/axle_hir/src/expr/writes.rs`.

**Garde.** L'IR brut identique sur les benchs et `compile_pass` ; pour la capture par
emprunt, un test de `writes.rs` qui la classe.

**Coût** 🟢 (quelques marches par compilation ; surtout un risque de divergence).

---

## Appels, inlining et attributs

### 269. Rien ne dit qu'une fonction ne s'exécute qu'une fois 🟡

Un constructeur de singleton ou une fonction de démarrage, qui ne tourne qu'une fois, est replié en corps énormes par un `alwaysinline` forcé.

**Le fait.** Des constructeurs de singleton et des fonctions de démarrage ne tournent
qu'une fois. Un `alwaysinline` forcé à tous les niveaux les replie en corps énormes
(boucles de sondage de fichiers déroulées). Depuis, le coût est tenu par le modèle
de coût de LLVM, qui ne sait pas non plus qu'un constructeur de singleton tourne une
fois.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/dispatch/inline_decision.rs` (le
seul canal de fréquence est `f.heat == Heat::Cold`, l. 103 et 181, posé par l'annotation
`@heat(cold)` de la source : aucun fait « appelée une fois » n'est calculé).

**Docs.** `.claude/docs/sema/analyses/tail-call-inline.md`.

**Fait manquant.** Un fait « appelée une fois » calculé depuis `main` et les
constructeurs de singleton. Un indice de fréquence (`cold` / `optsize` sur le point
d'entrée et ce que seul lui appelle) est un fait que sema pourrait établir (graphe
d'appels depuis `main`, hors boucle) et que rien n'établit.

**Ce qui bloque.** Une décision de la passe d'inlining qui consomme le fait.

**Garde.** Mesure de taille d'IR et de binaire d'un programme de référence à `-O2`,
avant et après ; un test d'IR sur un constructeur appelé une fois qui porte
l'attribut.

**Coût** 🟡 (taille et compilation de code de démarrage ou de rendu).

**Dépendances.** aucune.

---

## Concurrence et ordonnancement

### 145. L'injecteur est un `Mutex<VecDeque>` unique, pris par chaque `spawn` de trame 🔴

Tout `spawn` réparti traverse un verrou unique, sans plafond mesuré à ce jour.

**Le fait.** `injector::publish` et `take` prennent un verrou unique (`Injector::queues`,
un `Mutex<Queues>`) sur une file unique : c'est le point de passage de tout `spawn`
réparti, traversé deux fois par tâche (publication du propriétaire, prise du preneur).
Une longueur `queued` lue sans verrou évite le verrou quand la file est vide. Le
verrou est correct, sa fenêtre est courte, et le réveil ciblé
(`carrier::load::wake_a_taker`) empêche un porteur de tourner à vide.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/mod.rs` ;
`concurrency/carrier/load.rs` (`wake_a_taker`).

**Docs.** `.claude/docs/runtime/modules/concurrency.md` (section « The injector »,
l. 663 ; le lot de réveil est `carrier/load.rs`).

**Fait manquant.** Le porteur qui publie ne sait pas quel pair prendra, donc il n'a
personne à qui donner le bloc sans rendez-vous commun. Une mesure de scalabilité
(`tests/bench/concurrency/fan_out_scaling`) n'a pas montré de plafond dû au verrou : la
courbe suit le nombre d'ouvriers. L'entrée reste donc théorique.

**Ce qui bloque.** Le remède : un injecteur par porteur cible (le propriétaire tire un
pair et écrit dans sa file), ce qui suppose un compteur de profondeur par porteur et une
politique de choix ; ou une file à verrou tournant par seau.

**Garde.** `tests/bench/concurrency/fan_out_scaling` à `AXLE_CARRIERS` = 4 et 8, avec un
plancher sur le rapport ; une courbe plate doit rougir. `spawn_burst` reste vert.

**Coût** 🔴 (chaque `spawn` réparti) — mais théorique à ce jour.

**Dépendances.** §208, §149.

---

### 146. La fin d'un job d'offload coroutine réveille tous les porteurs parqués sur sa condvar 🟡

Chaque fin de job coroutine réveille tous les porteurs parqués sur la condvar d'offload.

**Le fait.** `offload/pool.rs` signale la fin d'un job coroutine
(`Completion::Broadcast`) par `notify_all()` sur un `Condvar` process-global, et
`Pool::has_pending` lit un `in_flight` global : deux faits partagés par tous les
porteurs parqués. Un job `Completion::Kick` ne réveille que la boîte du porteur qui
l'a soumis et n'entre pas dans `in_flight`.

Rien n'est faux : c'est le même partage que §139, vu par le coût. Élargir le pool
sans toucher au `notify_all` déplace le coût.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs`
(`Completion`, `has_pending`) ; `concurrency/coro/offload/mod.rs`.

**Docs.** `.claude/docs/runtime/modules/concurrency.md` (« One pool, two submit doors »).

**Ce qui bloque.** Le remède : une file par ouvrier (work-stealing) et un compteur par
seau, donc plus de réveil de masse : le même remède que §145.

**Garde.** Un test de `concurrency/coro/tests.rs` qui parque plusieurs porteurs sur
l'attente d'offload, termine un seul job `Broadcast` et compte les réveils : un seul
porteur repart. À mesurer : le banc de concurrence avec `OFFLOAD_POOL_SIZE` balayé en
même temps que `AXLE_CARRIERS`.

**Coût** 🟡 (réveil de masse à chaque job terminé d'un client coroutine).

**Dépendances.** §139, §145.

---

### 148. Un `spawn` réparti suivi d'un `await` coûte nettement plus que le même aller-retour local 🔴

Un `spawn` réparti suivi d'un `await` coûte nettement plus que le même aller-retour local, et le surcoût est dans le temps système.

**Le fait.** Une seule tâche en vol à la fois, corps de trois opérations : au porteur
seul (local, sans franchissement) l'exécution est de l'ordre de la microseconde par
aller-retour ; dès qu'un pair existe, le coût bascule vers le temps système, c'est le
noyau qui est appelé, pas le programme qui calcule. Ce n'est pas une régression de
`AXLE_CARRIERS` : le `spawn` d'une trame partait déjà chez un pair.

Le mécanisme : deux réveils croisés par aller-retour : la trame publie le bloc, se
parke sur le handle ; un pair est réveillé sur l'injecteur, prend le bloc, l'exécute,
poste le résultat dans l'inbox du propriétaire, puis se rendort, et le propriétaire
doit être réveillé à son tour. Quatre objets de synchronisation pour trois additions.

Mesure (50 000 allers-retours, poste à 24 CPU, `-O3`) : ≈ 284 ns par aller-retour à
`AXLE_CARRIERS=1`, ≈ 550 ns à deux porteurs, ≈ 1 000 ns au défaut — un facteur 3,5 entre
le local et le réparti.

Piste déjà en place : un `await` sur un bloc qu'aucun pair n'a pris reprend ce bloc
(`distribute/loan.rs::take_back`, l. 161) et l'exécute sur le porteur de l'attendant :
le fait « le propriétaire va se parker » est donc partiellement établi au point de
l'`await`. Reste le cas où un pair a déjà pris le bloc, et le réveil croisé qui s'en suit.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/` ;
`concurrency/distribute/loan.rs` ; `concurrency/task/side.rs` ; `concurrency/wait/drive.rs`.

**Docs.** `.claude/docs/runtime/modules/concurrency.md`.

**Repro.** `AXLE_CARRIERS=1 ./target/debug/axle bench
tests/bench/concurrency/spawn_await_throughput/spawn_await_throughput.axle`
contre le même sans la variable ; l'écart est dans la colonne `system`.

**Fait manquant.** Le fait manquant n'est pas « qui possède le handle » mais « la
trame appelante va-t-elle se parker dessus ». `spawn` et `await` sont deux nœuds HIR
séparés et rien ne les apparie.

**Ce qui bloque.** Le remède : garder local l'aller-retour quand la trame appelante va se
parker sur le handle, ce qui suppose le fait ci-dessus. Piste sans ce fait : un `await`
sur un handle dont le bloc est encore dans l'injecteur le retire au lieu de se parker
(course avec `take` à trancher, mais supprime le réveil du pair).

**Garde.** `spawn_await_throughput` avec un plafond sur le rapport entre le défaut et
`AXLE_CARRIERS=1`, et une colonne `system` qui ne domine plus ; le banc à
`AXLE_CARRIERS=1` inchangé.

**Coût** 🔴 (chemin de rendez-vous `spawn`/`await` d'une trame).

**Dépendances.** §145, §180.

---

### 149. Le porteur qui boote ne court aucune des tâches qu'il lance 🟡

Le porteur qui boote ne court aucune des tâches qu'il lance, et le palier « N−1 ouvriers » n'est plus établi.

**Le fait.** `injector::takeable` refuse au propriétaire sa propre tâche, ce qui rend
vraie la migration « au plus une fois, et seulement avant d'avoir tourné ». Le
porteur 0 possède tout ce que `main` lance, donc il n'en prend aucune et attend. Un
pool de N porteurs est un pool de N−1 ouvriers.

À remesurer : le propriétaire reprend désormais une tâche qu'aucun pair n'a prise
après `RECLAIM_AFTER` (`injector/route.rs::reclaim`, `carrier/load.rs::a_peer_may_take`). Une
tâche qui n'a pas tourné ne lie aucun fil, donc la reprise ne touche pas la garantie
qui tient `TASKS` sans verrou ; l'interdit est le vol d'une tâche **parquée**. Le
palier « deux porteurs = un ouvrier » n'est donc plus établi.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/route.rs`
(`reclaimable`, `own_reclaim_in`) ; `concurrency/carrier/registry.rs` (`carrier_count`,
l. 114).

**Docs.** `.claude/docs/runtime/modules/concurrency.md` (« `take` skips a task this
carrier owns »).

**Repro.** `for n in 1 2 4 8 11 12; do AXLE_CARRIERS=$n ./target/debug/axle bench
tests/bench/concurrency/fan_out_scaling/fan_out_scaling.axle; done`.

**Ce qui bloque.** Si le palier subsiste, le remède est de retirer le porteur 0 du
décompte. Mesuré sur ce banc seulement : sa trame `main` ne fait que lancer et attendre,
ce qui maximise l'inactivité du porteur 0 ; une trame qui travaille ne le paie pas.

**Garde.** `fan_out_scaling` à `AXLE_CARRIERS=2` avec un rapport au porteur seul
strictement au-dessus de 1 (le palier doit rougir) ; les tests de reprise de
`distribute/injector/` toujours verts
(`test_reclaimable_waits_out_the_grace_and_names_the_owner_only`).

**Coût** 🟡 (parallélisme d'une équipe de tâches).

**Dépendances.** §145, §168, §187.

---

### 168. Une équipe de tâches lancée en rafale se tasse, depuis la réservation des porteurs 🟡

Une équipe persistante lancée en rafale se tasse sur un petit nombre de fils, depuis la réservation des porteurs.

**Le fait.** Portée : une équipe persistante lancée par `spawn` en rafale, dont les N
tâches se parquent aussitôt. Une rafale suivie d'`await` se répartit correctement.
Régression introduite par la réservation des porteurs (`CarrierPhase::Claimed`,
`AtomicPhase::claim`, le relais de `take_from`) : avant elle, toute l'équipe
atteignait le nombre complet de fils.

Mesure (mécanisme) : avec un pool au défaut, l'équipe n'atteint souvent qu'une partie
des fils ; la passe chargée se dégrade. À nombre de porteurs égal à ouvriers + 1, le
tassement est déterministe. Le fan-out vide baisse quand il y a plusieurs ouvriers par
porteur : ce n'est pas un gain, c'est le symptôme.

L'expérience qui localise : une attente active entre deux `spawn` de l'équipe supprime
le tassement dès que les publications sont plus espacées que le temps d'un réveil de
porteur. Le tassement est donc une course pendant la rafale de lancement.

Ce que le code prévoit : `carrier/deference.rs`, `carrier/load.rs`,
`distribute/injector/` : un porteur `Claimed` attire la déférence, `take_from`
défère quand un pair tient moins de tâches. La mesure dit que ce n'est pas ce qui se
passe ; la lecture seule ne suffit pas.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/carrier/` (`deference.rs`,
`load.rs`) ; `concurrency/distribute/injector/route.rs` (`take_from`, `pass_on_claim`).

**Docs.** `.claude/docs/runtime/modules/concurrency.md`.

**Repro.** `crew_fanout task 0` sous le banc `tests/bench/concurrency/crew_fanout`
(ligne « workers on N/11 OS threads ») ; `AXLE_CARRIERS=12 ./crew_fanout check`
échoue aujourd'hui.

**Ce qui bloque.** Pistes : 1. Une réservation effacée par la sortie d'attente — *appliquée* : appelée
en production depuis `carrier/load.rs` (l. 75, `row.phase.stop_waiting()`, méthode
`AtomicPhase::stop_waiting` de `carrier/deference.rs`, l. 156). 2. Un `held` arrivé trop
tard — *appliquée* : `carrier/load.rs::note_taken` (l. 29), appelée depuis les trois
prises de `distribute/injector/route.rs` (l. 103, 129, 170), donc sous le verrou de la
file. 3. `Starting` au démarrage du pool : à exclure en relançant après un premier
fan-out. Piste 3 non vérifiée (aucune mesure dans ce passage).

**Garde.** `crates/6-tools/axle_cli/tests/task_crew_spread.rs` court le corpus sous
le watchdog ; l'assertion de placement exact n'est armée que sous
`AXLE_ASSERT_TASK_PLACEMENT`, non posée en CI : la fermeture de l'entrée est le jour
où cette variable tourne en CI. Critère de fin : `crew_fanout check` vert au défaut et
à `AXLE_CARRIERS=12`, sans écart entre les `spawn` ; `spawn_burst check` toujours vert ;
voxel au niveau d'avant.

**Coût** 🟡 (équipe persistante lancée en rafale serrée ; pas les fork/join de trame).

**Dépendances.** §149, §208.

---

### 179. La fin d'un job d'offload ne réveille pas un porteur parqué sur sa file d'événements 🟡

Une tâche qui attend un job d'offload repart avec un retard pouvant atteindre `MAX_PARK` quand son porteur a un descripteur armé.

**Le fait.** Une tâche qui attend un job d'offload est réveillée par le regard de
chaque tour (`TaskTable::wake_due`), pas par l'ouvrier. Quand le porteur n'a rien
d'armé, il attend sur la condvar d'offload (`ParkDoor::OffloadCompletion`) et la fin
du job le réveille. Quand il a un descripteur armé, il attend sur la file d'événements,
que la condvar ne notifie pas : la tâche repart avec un retard pouvant atteindre
`MAX_PARK`.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/task/table_wake.rs` ;
`concurrency/coro/offload/` ; `concurrency/coro/idle_park.rs` (`park_idle`, `ParkDoor`).

**Docs.** `.claude/docs/runtime/modules/concurrency.md`,
`.claude/docs/concurrency/io-reactor.md`.

**Repro.** Une tâche qui `await dnsResolveAsync("localhost")` sur un porteur qui garde
un socket armé sans trafic ; mesurer l'écart entre la fin du job et la reprise.

**Ce qui bloque.** Un réveil poussé à la fin du job demande un message de boîte neuf
transporté avec le job ; `post_wake(handle)` réveille la tâche nommée, pas ceux qui la
surveillent. Il ne peut que s'ajouter au regard de chaque tour, qui reste nécessaire
contre la course publication-avant-inscription (`wake_when_settled`).

**Garde.** Un test de porteur avec un descripteur armé et un offload rapide : le
réveil doit tomber sous `MAX_PARK`.

**Coût** 🟡 (latence de reprise d'une tâche qui attend un job court).

**Dépendances.** §146, §182.

---

### 180. Une échéance de tâche n'est pas retirée quand la tâche repart avant elle 🟡

Une échéance de tâche survit au réveil par sa dépendance et rebascule la tâche plus tard, là où elle est parquée.

**Le fait.** `task_deadlines` n'a de retrait que par `wake_due` (`task/table_wake.rs`) ;
`park_until` (le `.timeout(ms)` d'une tâche) et le bras tâche de `wait_until_deadline`
posent `TaskTable::wake_at(deadline, me)` à chaque tour et n'enlèvent jamais l'entrée
quand le handle réveille la tâche d'abord. L'entrée restante réveille plus tard la
tâche là où elle est parquée à ce moment-là. Les boucles d'attente revérifient leur
prédicat : c'est une bascule perdue, jamais une mauvaise réponse.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/task/side.rs` (`park_until`) ;
`concurrency/task/table_wake.rs` (`wake_at`) ;
`concurrency/wait/drive.rs` (`wait_until_deadline`).

**Docs.** `.claude/docs/concurrency/handle-space.md` (section `park`).

**Repro.** Une tâche fait `f.timeout(10000)` sur un futur rapide, puis se parque sur un
canal ; dix secondes plus tard elle est basculée une fois sans rien à lire.

**Ce qui bloque.** Retirer l'entrée de `task_deadlines` au réveil par la dépendance, ou
la garder sous une clé qui identifie l'attente, pas la tâche.

**Garde.** Un test de `task/table_wake.rs` : une tâche réveillée par sa dépendance
n'est plus dans `task_deadlines`.

**Coût** 🟡 (basculement parasite d'une tâche dans une autre attente ; `run_step` le
compte comme progrès).

**Dépendances.** §148.

---

### 208. L'injecteur cherche la plus ancienne tâche d'un porteur en balayant la file 🟡

Chaque parcage du porteur balaie toute la file de l'injecteur sous son verrou : O(N²) sur une rafale que les pairs ne prennent pas.

**Le fait.** Trois regards de `concurrency/distribute/injector/route.rs` parcourent la
file entière sous son verrou : `reclaim`, `own_reclaim_in` (l'échéance la plus proche
parmi les siennes, à chaque parcage), et le balayage d'un `take` dont les entrées sont
au fond. Le compteur par propriétaire (`Queues::owned`) rend exacte la sortie rapide
« ce porteur n'a rien ici », mais pas le cas où il a des entrées derrière celles des
autres : le balayage reste linéaire.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/route.rs`
(`own_reclaim_in`, `reclaimable`).

**Docs.** `.claude/docs/runtime/modules/concurrency.md`.

**Ce qui bloque.** Le remède : une file par propriétaire : le pair qui prend n'a qu'à
choisir une file non vide, coût borné par le nombre de porteurs. Même forme que §145 ;
les deux coûts se règlent ensemble.

**Garde.** Un test qui pousse N tâches d'un porteur derrière celles d'un autre et
asserte que `own_reclaim_in` ne touche qu'un nombre borné d'entrées (sur le modèle de
`test_churn_without_a_release_keeps_the_queue_bounded` dans `wait/list.rs`).

**Coût** 🟡 (chaque parcage du porteur ; O(N²) sur une rafale que les pairs ne prennent pas).

**Dépendances.** §145, §149.

---

### 125. `Console::print*` paie un aller-retour natif par appel, et la moitié numérique ne flushe pas comme la moitié chaîne 🔴

Chaque `Console::print` franchit la frontière native, et les deux moitiés (chaîne et numérique) ne flushent pas de la même façon.

**Le fait.** Les écritures de `axle/console.axle` (`puts`, `fputs`, `fflush`) sont des
appels natifs bloquants, un par `Console::print`. La moitié surface passe par deux
chemins : `Console::println("x")` résout vers le `static fn` (franchit la frontière) ;
`Console::println(42)` (et `i64`, `f64`, `bool`) passe par le builtin de codegen qui
émet un appel direct à `axle_printf_*`. Les deux bloquent le porteur par deux chemins
d'émission que rien ne réunit.

Le coût est attribué à l'envers : le chemin numérique flushe à chaque appel
(`write_stream` fait `fwrite` puis `fflush` sur stdout) ; le chemin chaîne se repose sur
le tampon de libc, sans dimensionnement que le programme nomme. Le débit dépend d'un
réglage non écrit.

**Où.** `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/print/` (`lower.rs`,
`stream.rs` ; builtin numérique) ; `crates/4-runtime/axle_runtime/axle/console.axle` ;
`crates/4-runtime/axle_runtime/src/ffi/printf.rs` (`write_stream` : `fwrite` puis
`fflush` pour stdout, sur tout appel `axle_printf_*`).

**Docs.** `.claude/docs/runtime/console.md` (section « Surface », l. 55).

**Repro.** `Console::println(42)` en boucle dans une tâche pendant qu'une tâche sœur
incrémente un compteur, puis le même avec `Console::println("x")` ; le comptage des
appels natifs distingue les deux chemins.

**Ce qui bloque.** Le remède : une écriture tamponnée pour les deux chemins : un
`axle_print_flush` appelé quand le tampon se vide, plutôt qu'un appel natif par appel.
Builtin et `static fn` doivent atterrir sur le même mécanisme.

**Garde.** Un test d'IR sur `Console::println(42)` et `Console::println("x")` exigeant
le même appel tamponné (ni `axle_printf_*` direct, ni `libc_puts`) ; un test de
`ffi/printf.rs` qui compte les `fflush`.

**Coût** 🔴 (appel de débogage le plus fréquent du langage).

---

### 199. Une lecture ou une écriture de flux bloquant réveille son ouvrier à chaque tranche au repos 🟡

Une connexion inactive immobilise un ouvrier d'offload qui se réveille par tranches, sur chaque flux bloquant.

**Le fait.** Pour qu'un `close()` atteigne une lecture ou écriture bloquante sur toutes
les plateformes, le worker attend la disponibilité par tranches de `POLL_SLICE_MILLIS`
(`BlockingWait`, `native/net/sys/blocking_wait.rs`) au lieu d'un `recv` / `send` qui dort
dans le noyau. Une connexion inactive immobilise donc un ouvrier qui se réveille
périodiquement : même coût que §182, étendu à chaque flux bloquant.

**Où.** `crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs` (`POLL_SLICE_MILLIS`) ;
`native/net/sys/blocking_wait.rs`.

**Docs.** `.claude/docs/stdlib/net.md` (section « Blocking calls leave the carrier »).

**Ce qui bloque.** Le remède est ce que ferme §182 : une disponibilité attendue par le
réacteur depuis le natif, réveillée par l'abandon du socket. La porte publique du
runtime pour attendre un handle depuis Rust est absente (§182).

**Garde.** Un sample qui laisse une connexion inactive et lit le nombre de réveils de
l'ouvrier pendant l'attente (même porte de lecture que §139).

**Coût** 🟡 (un ouvrier d'offload immobilisé par connexion inactive).

**Dépendances.** §182, §183.

---

### 182. Un `ServerSocket.accept()` bloquant garde un ouvrier d'offload et se réveille par tranches 🟡

Un `accept` synchrone immobilise un ouvrier d'offload pendant toute l'attente d'un client.

**Le fait.** L'`accept` synchrone part sur un ouvrier d'offload qui attend la
disponibilité par tranches de `POLL_SLICE_MILLIS` (`native/net/sys/mod.rs`). Un serveur
qui attend un client tient un ouvrier pendant toute l'attente. C'est aussi ce qui rend
le plafond de §139 atteignable.

**Où.** `crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs` (`POLL_SLICE_MILLIS`).

**Docs.** `.claude/docs/stdlib/net.md`.

**Ce qui bloque.** Le remède : `accept` comme futur du réacteur, attendu depuis le natif.
Aucune porte publique du runtime pour attendre un handle depuis Rust
(`carrier::axle_await` est interne au crate).

**Garde.** Un sample `accept` qui lit l'occupation du pool pendant l'attente.

**Coût** 🟡 (un serveur qui attend un client immobilise un ouvrier).

**Dépendances.** §139, §199.

---

### 183. Une lecture ou une écriture sur un socket en mode bloquant prend toujours un ouvrier, un `Vec` et une copie 🟡

Une lecture ou écriture sur socket bloquant prend toujours un ouvrier, un tampon et une copie, même quand les octets sont déjà là.

**Le fait.** Un socket non bloquant tente d'abord sur place (`native/net/stream.rs`) ;
un socket resté en mode bloquant passe à chaque appel par un ouvrier d'offload, un
tampon alloué et une copie vers le tampon de l'appelant.

**Où.** `crates/5-stdlib/axle_stdlib/native/net/stream.rs`.

**Docs.** `.claude/docs/stdlib/net.md`.

**Ce qui bloque.** Un essai sur place demande un `recv` / `send` non bloquant par appel
dans le seam (`MSG_DONTWAIT` ; sur Windows, `FIONREAD` ou un passage temporaire en
non bloquant). La copie reste tant qu'une tâche démontée en pleine attente peut libérer
le tampon de l'appelant sous l'ouvrier.

**Garde.** Un compteur d'appels d'offload par lecture, à zéro pour une lecture qui trouve
déjà ses octets.

**Coût** 🟡.

**Dépendances.** §199.

---

### 184. Une résolution de nom bornée coûte un ouvrier, un fil détaché et un canal 🟢

Une résolution de nom bornée coûte un ouvrier, un fil détaché, un canal et une allocation par recherche.

**Le fait.** `timeout::resolve_with_timeout` (`native/net/timeout.rs`) borne une
résolution en la confiant à un fil détaché attendu depuis un ouvrier avec un canal à un
coup : deux fils et une allocation par recherche.

**Où.** `crates/5-stdlib/axle_stdlib/native/net/timeout.rs`.

**Docs.** `.claude/docs/stdlib/net.md` (section « std/net/dns »).

**Ce qui bloque.** Un transfert runtime avec échéance (un job d'offload abandonnable à
l'échéance) rendrait le fil détaché inutile.

**Garde.** Un compteur de fils créés par `dnsResolve` sur un banc de recherches.

**Coût** 🟢 (une résolution DNS avec délai).

---

### 181. Un `close()` diffuse l'abandon à tous les fils qui ont une boucle d'événements 🟡

Un `close()` concurrent diffuse l'abandon à tous les fils à boucle d'événements, faute de savoir quel porteur a armé l'opération.

**Le fait.** Quand `close()` trouve le descripteur partagé par une opération en vol, il
poste le socket à la boîte de chaque fil enregistré et réveille chaque réacteur
(`concurrency/coro/io_abandon.rs`), faute de savoir quel porteur l'a armé. La purge de la
dernière libération (`purge_retired`) passe par les mêmes boîtes.

**Où.** `crates/4-runtime/axle_runtime/src/concurrency/coro/io_abandon.rs` ;
`crates/5-stdlib/axle_stdlib/native/net/sys/sock.rs` (`Sock::abandon`).

**Docs.** `.claude/docs/concurrency/io-reactor.md` (section « A close from another thread »).

**Ce qui bloque.** Le remède : un enregistrement par socket du porteur qui l'a armé, côté
réacteur, pour ne poster qu'à lui. Voir aussi §188 (index socket → clés, à côté de celui
du réacteur).

**Garde.** Un compteur de réveils de réacteur par `close()`, lu par un test du contrat
`io_poller`.

**Coût** 🟡 (une diffusion par `close()` concerné ; croît avec le nombre de porteurs).

---

### 187. La taille du pool de porteurs ignore le quota CPU d'un cgroup 🟡

Le pool de porteurs dimensionne sur l'affinité du processus et ignore le quota `cpu.max` d'un cgroup.

**Le fait.** `host/cpu_count.rs` lit l'affinité du processus (`sched_getaffinity`,
`GetProcessAffinityMask`) mais pas `cpu.max`. Dans un conteneur dont le quota est
inférieur aux CPU visibles, le pool démarre plus de porteurs que le quota n'en fait
tourner. Le plafond `MAX_CARRIER_COUNT` existe ; la règle de taille n'a pas de quota.

**Où.** `crates/4-runtime/axle_runtime/src/host/cpu_count.rs` ;
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs` (`carrier_count`,
seul lecteur du compte).

**Docs.** `.claude/docs/runtime/modules/concurrency.md`.

**Ce qui bloque.** Lire `cpu.max` depuis un module du runtime sans `std` à cet endroit :
il faut une lecture de fichier sans `std` dans le seam hôte.

**Garde.** Un test unitaire de l'analyse de `cpu.max` (`max 100000`, `200000 100000`),
et la règle qui prend le minimum.

**Coût** 🟡 (conteneurs à quota ; les porteurs se disputent les tranches).

---

## Mémoire, mesure et binaire

### 95. Aucune mesure de dérive du tas dans la durée 🟢

Aucune mesure de dérive du tas dans la durée n'existe : seul un pic sur une course courte est lu.

**Le fait.** Le slot `#[global_allocator]` est pris par `global_alloc::LibcAlloc`, pour
qu'il n'y ait qu'un allocateur pour tout le processus (un bloc qui traverse la frontière
FFI entre deux allocateurs est un free mal apparié). Les recycleurs (`string_cache`,
`shared_cache`) changent la fréquence des appels à libc sans changer l'allocateur.
Rien dans l'arbre n'enregistre le RSS dans la durée : `tests/http_server/` lit un pic
sur une course courte, et un pic n'est pas une dérive.

**Où.** `crates/4-runtime/axle_runtime/src/mem/heap/global_alloc.rs` (`LibcAlloc`,
installé par `#[global_allocator]` dans `src/lib.rs`, l. 86).

**Ce qui bloque.** Contrainte : toute réponse garde un seul allocateur pour le processus :
poser jemalloc dans `#[global_allocator]` laisse le `malloc` émis par codegen sur libc et
rouvre le free mal apparié.

**Garde (à créer).** `crates/4-runtime/axle_runtime/tests/allocator_stability.rs` : une
charge à distribution stable, RSS échantillonné dans la durée, plafond de dérive
(le fichier n'existe pas dans l'arbre).

**Coût** 🟢 (à mesurer ; pas de chemin chaud connu).

---

### 6.9 Le plancher d'un binaire : ce qui reste après le sevrage de `std` 🟡

Le plancher d'un binaire tient à quelques arêtes vers `std` : rien ne bouge avant la dernière.

**Le fait.** Le plancher est tenu par `panic = "immediate-abort"` sur les quatre
archives, qui retire le rapport de panique de `std`. La mesure se fait par **objet** et
non par archive : `axle_stdlib` embarque `polling`, `ring`, `rustls` et `axle_reactor`,
dont les arêtes vers `std` ne sont pas les siennes. Rien ne bouge avant la dernière
arête : un correctif qui en retire quelques-unes se mesure sur la liste, pas sur la taille.

État par objet, **périmé au 20 novembre 2026** : il disait « `axle_runtime` a zéro arête vers
`std`, `axle_stdlib` aussi ». Le relevé `nm -u` des archives de `target/release` en trouve
(`std::thread::local::panic_access_error`, `std::panicking::panic_count`, et plus de cent arêtes
vers `core::panicking` / `alloc::raw_vec`). Et le plancher des archives ordinaires a une racine
qui n'est pas une arête de notre code : les `.eh_frame` de `std` / `core` / `alloc` gardent
`rust_eh_personality`, qui ramène le rapporteur de panique. Mesures, bissection et plan :
`runtime-conversion.md` §757.
`axle_reactor`, `polling`, `axle_tls` / `rustls` portent les arêtes restantes. Le cliquet
`std-in-runtime-leaf` tient le runtime, sans allowlist ; il viendra sur la stdlib quand
la liste tombera.

Arêtes restantes côté `axle_runtime` : `alloc::{handle_alloc_error,
raw_vec::handle_error, RawVec::grow_one}`, atteint depuis toute croissance de
`Vec` / `String` / `HashMap`. Fermer demande des conteneurs `no_std` faillibles,
concentrés dans `concurrency/`. Et `alloc::sync::Arc::drop_slow`, réellement partagé
entre threads (`OffloadSlot`, `Pool`, `os_thread::Payload`).

Contrainte vivante : le `thread_local!` `const` sans destructeur (`TASKS` et
consorts) est en stockage eager et son accesseur est infaillible. L'arête
`std::thread::local::panic_access_error` se rouvre si le `R` d'un `LocalKey::with` porte
une niche que l'optimiseur ne peut pas décharger. Sortie retenue : `Option<R>` à
l'accesseur.

Le reactor écrit à la main n'est pas un levier de taille : le retirer des archives
laisse le binaire identique, son code est déjà jeté par `/OPT:REF`. Un epoll/IOCP
`no_std` à la main est un prérequis lointain du `no_std`, jamais une réponse à la taille.

**Où.** `tools/build-libs.sh` ; `tools/perf/std_edges.sh` ;
`crates/7-dev/axle_internal_lint/src/passes/no_std_in_runtime_leaf.rs`.

**Docs.** `.claude/docs/runtime/tree.md` (section « The `no_std` seam », l. 75).

**Repro.** Reconstruire `-p axle_runtime` seul rend toute preuve par mutation
silencieusement inopérante : le lien résout tout depuis `axle_stdlib.lib`, qui embarque
sa propre copie de l'objet runtime. Le minimum est `-p axle_runtime -p axle_stdlib`.

**Ce qui bloque.** Trois raisons de rester en Rust, sans lien avec la plateforme :
- L'UTF-16 de Windows : `env` et `argv` gardent une couture Rust, Axle ne marshalle pas l'UTF-16.
- L'agrégat de disposition C (`posix_spawn_file_actions_t`, `STARTUPINFOW`) : Axle ne
  peut pas construire `char *const argv[]` ; c'est ce qui épingle le spawn en Rust.
- L'état global mutable : le seuil de niveau de `system/log.rs`. Le langage n'a pas de
  global écrivable (entrée ouverte de `features.md`).

Deux côtés runtime signalés et non comblés : `register_io` n'a pas de spelling C-ABI
(donc l'async de `net/` reste en Rust), et un `Future` calculé sur un worker d'offload
ne peut pas produire sa valeur en Axle.

`os_env` n'est pas la couture d'`env` : la couture est bornée à des noms ASCII lus
avant qu'un second fil existe (`setenv` libère la chaîne qu'un lecteur tient ;
`axle_internal_lint` `env-read-is-not-primed` tient la précondition). La surface
`getProperty` / `setProperty` est arbitraire et porte un écrivain : elle demande sa
propre couture, avec verrou ou modèle d'instantané documenté. Décision de conception.

**Garde.** `check_staticlib_set_is_complete.sh` et le cliquet `std-in-runtime-leaf`.
Seams vérifiés seulement à la compilation : `concurrency/sync/platform/unix.rs`,
`ffi/fs_shims/`, `ffi/os_env.rs` : `check_platform_cross.sh` fait un `cargo check`, pas
une exécution. Le repli unix-non-Linux n'est atteint par aucun gate.

**Coût** 🟡 (taille de binaire ; le temps d'exécution n'est pas en cause).

---

---

---

### 356. `huge_calloc` peuple de force une mapping que `calloc` laisserait paresseuse 🟡

**Coût** 🟡 (visible sur une VM, où chaque violation de table de pages imbriquée coûte cher).

**Le fait.** `__axle_runtime_huge_alloc` et `__axle_runtime_huge_calloc` appliquent la
même chaîne d'indices (`MADV_HUGEPAGE`, puis `MADV_POPULATE_WRITE`, puis un préchargement
manuel). Pour `huge_calloc`, cela écrit d'avance les pages que le noyau aurait fournies à
zéro à la première écriture : une table de 64 Mio dont on n'écrit qu'une part paie 64 Mio
de pages et de RSS, là où le `calloc` de libc (ou le `vec![0; n]` de Rust) ne paie que ce
qui est touché.

**Où.** `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs` (`mmap_aligned`) et
`crates/4-runtime/axle_runtime/src/mem/heap/huge_pages.rs` (`apply_huge_hints`).

**Docs.** `.claude/docs/memory/tiers/huge-alloc.md`.

**Ce qui bloque.** Une mesure sur la machine de bench (Debian, KVM, THP en `madvise`) : le
choix actuel a été fait pour des programmes qui remplissent toute la table, et rien ici ne
tourne hors de WSL, dont le noyau et la mémoire ne sont pas ceux de la VM. Repro à
mesurer : `gather_sweep` (remplit tout) et un programme qui alloue 64 Mio avec `calloc` et
n'en touche que 1 Mio, avec et sans `MADV_POPULATE_WRITE`, par `perf stat -e
page-faults,task-clock`.

**Garde.** À écrire — le bench Linux ci-dessus, avant de toucher à la politique.

**Dépendances.** Aucune.

---

### 358. Un tampon de cadre pèse sur la pile d'une fonction récursive 🟢

**Coût** 🟢 (aucune régression de correction tant que la récursion reste peu profonde).

**Le fait.** Un `new T[k]` confiné à son cadre prend jusqu'à `STACK_ALLOC_BYTES_MAX`
(32 Kio) de pile par activation de la fonction, là où le bloc de tas n'en prenait aucune.
Une fonction récursive qui tient un tel tampon consomme cette pile à chaque niveau ; sur un
fil dont la pile est petite (une tâche sur pile poolée), la profondeur admissible baisse.
Le plafond est celui que `T[N]` accepte déjà, mais un `malloc` écrit par l'auteur annonçait
un bloc de tas.

**Où.** `crates/2-sema/axle_sema/src/hir_passes/memory/escape/frame_confinement.rs`
(`stamp_frame_confinement`), `crates/0-base/axle_hir/src/expr/new_array.rs`
(`HirNewArray::frame_region_bytes`), `crates/0-base/axle_common/src/limits.rs`
(`STACK_ALLOC_BYTES_MAX`).

**Docs.** `.claude/docs/memory/tiers/dynamic-arrays.md` §« The frame-resident buffer ».

**Ce qui bloque.** Un plafond propre à ce cas, plus bas que celui des tableaux, ou un
refus dans une fonction qui s'appelle elle-même, demande une mesure de la profondeur
réelle des programmes et un fait « cette fonction est récursive » que sema calcule déjà
pour `self_tail_call`.

**Garde.** À écrire — un sample récursif de profondeur 10 000 dont le cadre tient un
tampon de 32 Kio, qui doit rester vert.

**Dépendances.** Aucune.

### 359. La croissance de `ArrayList` clone le garde de sa copie dans chaque appel inliné 🟡

**Coût** 🟡 (un piège de bornes de plus par site inliné ; aucun effet sur la correction).

**Le fait.** `ArrayList.__growTo` copie `self.len` éléments dans un tampon de `newCap`
éléments ; `array_idioms` en fait un `memcpy` précédé d'un garde de plage (`bulk.shorter`)
parce que nul fait ne borne `len` par `newCap`. Depuis que la croissance est inlinée dans
`add` et `reserve`, ce garde existe dans chaque site inliné : `sort_int` O1 porte 3 pièges
au lieu de 2, et `graph_bfs_hashset` en porte 7 à O2 contre 6 à O1 (LLVM inline `add` en
plusieurs sites).

À `-O3` le module de `dijkstra_heap` pèse 791 lignes contre 664 à `-O2` et porte 8
pièges contre 6 : la même duplication, un site de plus.

**Où.** `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (`__growTo`),
`crates/6-tools/axle_cli/tests/integration/ir_floor_table.rs`.

**Docs.** `.claude/docs/stdlib/collections.md` §« Where growth lives ».

**Repro.** `axle build tests/bench/graphs/graph_bfs_hashset/graph_bfs_hashset.axle
--emit=llvm -O 2`, compter `@axle_panic_oob`.

**Ce qui bloque.** Un fait « `len <= cap` » stampé sur les champs de la liste, ou une
croissance écrite en `realloc`.

**Garde.** `test_bench_ir_traps_never_grow_from_o1_to_o2` : retirer l'exemption de
`graph_bfs_hashset` une fois le garde disparu.

**Dépendances.** Aucune entrée ouverte.

### 360. Les bornes de `main` dans `dijkstra_heap` survivent à `-O3` 🟡

**Coût** 🟡 (six pièges `axle_panic_oob` restent dans la passe de construction du graphe,
hors des boucles du tas).

**Le fait.** `off[u + 1]`, `adj[slot]`, `wgt[slot]` et `dist[node]` portent un garde de
borne alors que `u` et `v` sont des restes `% N` d'un entier non signé (`urem i32 …
500000` dans l'IR) et que les tableaux ont une taille constante. Le domaine d'intervalles
connaît `[0, N)` pour le reste, mais ne relie pas `N` à la taille du tableau
(`i32[500001]`) quand `N` est une variable locale initialisée à une constante.
`slot = off[u] + cursor[u]` n'est borné par aucun fait : c'est une somme de deux
lectures.

**Où.** `hir_analyses/bounds/range` (propagation d'une constante locale vers la taille
d'un tableau), `hir_analyses/bounds/relational` (le lien `slot < M`).

**Docs.** `.claude/docs/sema/analyses/value-range.md`.

**Repro.** `axle build tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle --emit=llvm
-O 3 -o out.ll`, compter `@axle_panic_oob` dans `main`.

**Ce qui bloque.** `slot` demande l'invariant CSR (`off` croissant, `off[u] + cursor[u] <
off[u + 1] <= M`), qu'aucun domaine n'exprime ; les gardes sur `u` demandent seulement
que `N` soit propagé comme constante dans la taille.

**Garde.** `dijkstra_heap` dans `ir_floor_table.rs` : le plancher de pièges baisse.

**Dépendances.** §315, §273.

### 368. Un trait appliqué ou générique garde son `switch` par site 🟡

Le dispatcher partagé couvre un trait **non appliqué** : `shared_trait_call`
synthétise une fonction par `(trait, méthode)` et les sites l'appellent, donc le
`switch` n'est émis qu'une fois. Restent deux formes, et un coût de forme :

- **Trait appliqué** (`Source<i32>`) et **trait générique employé nu** : le
  dispatcher devrait être clé par les arguments, car la signature de chaque bras
  dépend de l'instanciation ; ces sites gardent le `switch` inline, à l'appel
  comme à la libération.
- **Le `switch` lui-même** : une fois par couple, il compare le tag à un
  implémenteur à la fois. Sur un trait à une centaine de classes (`Widget`), un
  appel indirect par une table dense remplacerait ces comparaisons et leur code,
  au-delà d'un seuil (`axle_common::limits`).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/dispatch/shared_trait_call.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs`.

**Docs** : `.claude/docs/codegen/pipeline/dispatch/routing.md` (« One switch per
`(trait, method)`, not per site »).

**Garde** : à écrire — un test d'IR qui compte les labels `trait.case` d'une
méthode appelée sur un trait appliqué (le `switch` doit rester unique par
couple) et la taille du module sur netaudit ; un trait appliqué qui repasserait
toutes ses méthodes en `switch` inline doit se lire dans `--emit=llvm`.

**Coût** 🟡 (taille du module et temps de backend).

**Dépendances** : §6.8.

## Preuves et contexte

*Relevé du 2026-10-24, sur `target/debug/axle.exe` reconstruit après la refonte de
sema et de codegen. Les chemins et identifiants de chaque entrée ont été relus contre
l'arbre ; une mesure de temps ou de taille citée plus haut est un relevé daté, non
rejoué ici, sauf ligne contraire du tableau « Rejoué ».*

### Rejoué sur l'IR ou sur la spec

| id | Commande | Résultat |
|---|---|---|
| `§323`, `§304` | `OptLevel::pass_pipeline_spec` (`config.rs:218`) | `-O1` = `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg` ; test `pass_pipeline_spec_canonicalises_at_o1` présent |
| `§310` | `OptLevel::pass_pipeline_tail` (`config.rs:237`) | `-O3` seul porte `REVECTORISE_TAIL` |
| `§324` | `axle build tests/bench/simd/simd_sort/simd_sort.axle -O 3 --emit=llvm` | `llvm.fma.v8f64` présent (2 occurrences) : la forme large reste un `fma` générique |
| `§325` | `axle build tests/bench/strings/append/append.axle -O 3 --emit=llvm` | 0 occurrence de `buffer_realloc` |
| `§328` | `axle build tests/bench/algorithms/exception_chain/exception_chain.axle -O 3 --emit=llvm` | `tail call … @calloc(i64 1, i64 16)` dans `leaf` |

### Verdict par entrée

Le verdict « confirmé dans le code » veut dire : le mécanisme décrit est lisible à
l'endroit cité, les identifiants existent, et la garde nommée existe.

| id | Verdict | Preuve |
|---|---|---|
| `§306` | ouvert | `range/remainder.rs`, `range/narrow.rs`, `range/callees.rs` présents ; les quatre échantillons `remainder_*` et leurs lecteurs `remainder_index_ir.rs`, `return_summary_ir.rs` existent ; `abs_idiom` est dans `hir_passes/numeric/` ; aucune réécriture `ashr` de `floorDiv`. |
| `§304` | ouvert | `announce_arg_range` (`expr/args.rs:141`) émet les `assume` ; la spec `-O1` n'a ni InstCombine, ni CVP, ni GVN. |
| `§212`, `§213` | ouverts | `field_edges` (`invariant_solve.rs:123`) interroge « chaque paire ordonnée de termes de champ » : ni constante, ni produit. `invariant/static_lengths.rs` couvre le tableau à longueur déclarée. |
| `§6.8` | ouvert | Les blockers `NoRecognisedLengthAccessor`, `NoUpperRelation`, `LoopContainsCall`, `BoundNotLoopInvariant`, `ObligationNeverPosed` existent (`bounds_redundancy/miss.rs`, `bounds_dom/sig.rs`, `range/place.rs`) ; `length/len_source.rs` et `length/field_len/` présents. |
| `§6.0` | ouvert | `range` et `!range` manquent : les sources d'inkwell 0.10.0 ne contiennent aucun attribut `ConstantRange`. |
| `§6.3` | ouvert | `optimization/metadata/dereferenceable_md.rs` ; `mem/field.rs::attach_dereferenceable`. |
| `§6.2` | ouvert | `metadata/tbaa/plan.rs` ; `AliasTag::of` lit le verdict `AccessBytes` de sema (`tbaa/tree.rs:338`). |
| `§308` | ouvert | `AccessBytes::Reinterpreted => AliasTag::None` (`tbaa/tree.rs`) ; `access_bytes` est dans `hir_analyses/layout/access_bytes.rs` ; `projected_from` renvoie `Reinterpreted` pour un récepteur pointeur brut. |
| `§309` | ouvert, rétréci | `loop_bounds_hoist/stable_callees.rs`, `callee_stores.rs`, `run.rs::callee_of` ; échantillons `loop_hoist_method_call*.axle`, `loop_hoist_callee_stores.axle` et `loop_hoist_method_call_ir.rs` présents. Les cinq restes de la fiche tiennent. |
| `§312` | ouvert | `float_to_int` (`expr/casts.rs:204`) émet `llvm.fptosi.sat.iN.fM` pour `floorToInt`, `truncToInt`, `ceilToInt`, `round`. |
| `§315` | ouvert | `carry.rs::narrowing_fit` n'écrit `SignedValue` que si l'intervalle tient dans la fenêtre de la cible (`test_narrowing_fit_withdraws_its_own_stale_verdict`). |
| `§316` | ouvert | Les paramètres agrégats arrivent en valeur de première classe (`functions/declare.rs`) ; `HirParameter` ne porte aucun fait d'écriture. |
| `§317` | ouvert | `FpMode::Contract` ne pose que `contract` (`intrinsics/fast_math.rs:15-28`, doc de `flags_for`). |
| `§319` | ouvert | Aucun stamp « libération pure » dans `axle_hir` ; `emit_valued_terminator` (`exit/clean.rs`) est l'unique sortie de `main`. |
| `§322` | ouvert | `field_tag` : « le milieu est la feuille scalaire du champ, donc l'accès peut encore aliaser un accès scalaire du même type » (`tbaa/tree.rs:161-187`). |
| `§324` | ouvert | `RuntimeKernel::of` (`vector_builtins/runtime_kernel.rs:28`) couvre quatre formes ; `lower_fma` appelle `RuntimeKernel::for_fma` (`fma.rs:72`). Mesure ci-dessus. |
| `§325` | ouvert | Mesure ci-dessus ; `realloc_idiom/mod.rs:120` : `!program.is_stdlib_build \|\| body_stays_in_this_compilation(...)`. |
| `§328` | ouvert | `ctor_init.rs:68` refuse `has_base` ; `read::class::needs_zero_init` (`policy.rs:37`) ; mesure ci-dessus. |
| `§330` | ouvert | `simd_dispatch/cpu_features.rs` ne choisit que les noyaux explicites (`CpuLevel { Baseline, V2, V3, V4 }`) ; aucune multiversion de fonction. |
| `§119` | ouvert | `RefcountAtomicity` (`axle_hir/src/expr/signedness.rs:158`) est lu pour les compteurs, pas pour le choix de l'allocateur ; échantillons `shared_rc_thread_local_no_spawn.axle` et `_spawn_escapes.axle`. |
| `§185` | ouvert | `current_or_mint` mint « inconditionnellement au premier switch » (`mem/arena/slot.rs:191-205`) ; `slot_of` l. 217. |
| `§6.1` | ouvert | `escape/owned_graph.rs` (gate partagé par `owned_stack` et `owned_arena`) : un enfant à destructeur bloque la promotion (`test_non_leaf_child_blocks_promotion`, `test_child_with_a_destructor_keeps_the_heap_and_the_finalizer`). |
| `§672` | ouvert | `escape/owned_arena.rs` : seul un conteneur inliné (`CtorDisposition::InlinedAtSite`) est admis ; `test_unspliced_container_registers_its_destructor_and_keeps_its_child_on_the_heap`. |
| `§6.1b` | ouvert | `ARENA_RESET_TO_MARK` cité par le codegen, `axle_arena_reset` sans appel ; `legacy_cursor` dans `mem/arena/chunk.rs:55`, remis à zéro par `bump.rs:209,283`. |
| `§271` | ouvert | Preuve par classe (`thread_locality/`). |
| `§217` | ouvert | `shared_alloc_fold_keeps_noalias_ir.rs` existe ; `axle_shared_alloc` reste hors du fold. |
| `§272` | ouvert | `hir_passes/memory/ptr_offset.rs` et `axle_codegen/tests/ptr_offset_ir.rs` présents. |
| `§6.11` | ouvert, gate corrigé | Le fold natif est gardé par `-O ≥ 2` (`runs_optimiser`), cible hôte et comptage d'allocations éteint (`compiler/fold.rs:71-75`) ; `import_ir_as_available_externally` (`axle_codegen_kernel/src/link.rs:114`). |
| `§6.4` | ouvert | `limits.rs:205,210` : `STACK_ARRAY_MAX_COUNT = 64`, `STACK_ARRAY_BYTES_THRESHOLD = 512` ; `reduce.rs` ne reconnaît que `Add` ; `structural.md:35` : aucune passe DSE. |
| `§5.8` | ouvert | `self_tail_call/`, `licm/`, `redundancy/cse/`, `numeric/peephole.rs` présents. |
| `§15.9` | ouvert | Index sans garde, comme dit. |
| `§6.5` | ouvert | `construct_into` (`alloc/heap.rs:153`), `stamp_type_id` (l. 265), `bind_enum_payload` (`expr/match_enum.rs:71`), `entry_slot` (`alloc/stack.rs:27`). |
| `§6.10` | ouvert | `slots_for` (`field_layout/slots.rs:123`) ; test `test_run_leaves_both_ends_of_an_inheritance_edge_as_declared` ; échantillon `inherited_field_write_survives_the_return.axle`. |
| `§186` | ouvert | `build_by_trait` : deux appelants (`async_check.rs:67`, `may_throw.rs:69`) ; `trait_dispatch_rows::run` (l. 36) refait `build_table` (l. 53). Aucun cache. |
| `§269` | ouvert | `inline_decision.rs:103,181` : le seul canal de fréquence est `Heat::Cold`. |
| `§125` | ouvert | `write_stream` fait `fwrite` puis `fflush` pour stdout (`ffi/printf.rs:251-272`) ; `console.axle` lie `puts`, `fputs`, `fflush`. |
| `§145` | ouvert | `Injector { queues: Mutex<Queues>, queued: AtomicUsize }` (`injector/mod.rs:190-198`). |
| `§146` | ouvert | `Completion::Broadcast` → `notify_all` ; `Pool::has_pending` lit `in_flight` (`offload/pool.rs:53-96,236`). |
| `§148` | ouvert | `loan.rs::take_back` (l. 161) ; mesures non rejouées. |
| `§149` | ouvert | `route.rs::reclaimable` (l. 135), `own_reclaim_in` (l. 243), `carrier_count` (`registry.rs:114`) ; test `test_reclaimable_waits_out_the_grace_and_names_the_owner_only`. |
| `§168` | ouvert | `AtomicPhase::stop_waiting` (`deference.rs:156`), `note_taken` (`load.rs:29`) ; `task_crew_spread.rs`. |
| `§179` | ouvert | `table_wake.rs`, `idle_park.rs`, `offload/` présents. |
| `§180` | ouvert | `TaskTable::wake_at` ne fait que `push` dans `task_deadlines` (`table_wake.rs:25-28`) ; `park_until` (`side.rs:141`). |
| `§181` | ouvert | `io_abandon.rs` : le `close()` poste à chaque boîte de fil. |
| `§182`, `§199` | ouverts | `POLL_SLICE_MILLIS = 50` (`net/sys/mod.rs:179`) ; `BlockingWait` (`sys/blocking_wait.rs`). |
| `§183`, `§184` | ouverts | `net/stream.rs`, `net/timeout.rs` présents. |
| `§187` | ouvert | `host/cpu_count.rs:158` : « A cgroup's CPU bandwidth quota is not read ». |
| `§208` | ouvert | `route.rs::own_reclaim_in` (l. 243), `reclaimable_in` (l. 278). |
| `§95` | ouvert | `#[global_allocator]` (`lib.rs:86`) ; `tests/allocator_stability.rs` n'existe pas, comme dit. |
| `§6.9` | ouvert | `tools/build-libs.sh`, `tools/perf/std_edges.sh`, `no_std_in_runtime_leaf.rs` présents. |
| `§356` | ouvert | `__axle_runtime_huge_calloc` → `mmap_aligned(total, true)` → `apply_huge_hints` (`huge_pages.rs:34`), qui enchaîne `MADV_HUGEPAGE`, `MADV_POPULATE_WRITE`, préchargement manuel. |
| `§358` | ouvert | `HirNewArray::frame_region_bytes` (`axle_hir/src/expr/new_array.rs:24`) ; `stamp_frame_confinement`. |
| `§359` | ouvert | `__growTo` (`arraylist.axle:138`) ; budget `graph_bfs_hashset` : 6 pièges à `-O1`, 7 à `-O2` (`ir_floor_table.rs:54`). |
| `§360` | ouvert | `dijkstra_heap` dans `ir_floor_table.rs` ; mesure non rejouée. |
| `§361` | ouvert | `trait_dispatch::lower` (`expr/trait_dispatch.rs:43`) construit un `TagSwitch` par site ; mesure non rejouée. |

### Contexte des déplacements

| Avant | Maintenant |
|---|---|
| `hir_codegen/builtins/print.rs` | `hir_codegen/builtins/print/` (`lower.rs`, `stream.rs`, `coerce.rs`) |
| `axle_codegen/src/labels.rs` | `axle_codegen/src/labels/` (une famille par fichier ; `LL_HASH_SEED_LO` dans `labels/aggregates.rs`) |
| `has_runtime_kernel`, `fma_needs_runtime_kernel` | `RuntimeKernel::of`, `RuntimeKernel::for_fma` (`vector_builtins/runtime_kernel.rs`) |
| `import_bitcode_as_available_externally` | `import_ir_as_available_externally` (`axle_codegen_kernel/src/link.rs`) |
| `apply_huge_hints` dans `memory.rs` | `mem/heap/huge_pages.rs` |
| `field_layout/mod.rs::slots_for` | `field_layout/slots.rs::slots_for` |
| `HirCastExpr::set_narrowing_fit` (public) | portes `settle_value_fit` (`range`) et `refine_width_fit` (`width_stamp`) |

La ligne d'index de `§326` n'avait plus de section : elle a été retirée.

## Stdlib — algorithmes et surface

### 395 — `ArrayList.removeAt` réalloue tout le tampon à chaque suppression

Chaque `removeAt` fait `new T[self.cap]` (zéro-initialisation de tout le
tampon) + copie des `len` éléments + abandon de l'ancien tampon. Une boucle de
suppression pendant parcours paie n allocations et n copies — O(n²) là où un
shift gauche en place est O(n) au total. Le commentaire justifie la copie par
le risque de double-déblocage du dernier élément, mais le remède in-place
existe déjà dans la même stdlib : `HashMap.remove` / `HashSet.remove` décalent
la responsabilité au slot avec `unsafe { releaseSlot(self.keys, slot) }`. Un
shift gauche + `releaseSlot(self.data, self.len - 1)` sur le slot vacé donne la
même unicité de référence sans allocation.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (`removeAt`).

**Docs** : `.claude/docs/stdlib/collections.md`.

**Repro** : 100 000 éléments, `while (list.size() > 0) { list.removeAt(0); }` —
100 000 allocations de `cap` slots au lieu d'un seul tampon.

**Coût** : 🟡 occasionnel (la suppression en masse est le cas d'usage du
filtre).

**Dépendances** : le pattern `releaseSlot` est déjà consommé en Axle pur dans
les deux autres collections — aucune retouche sema attendue, à confirmer en
écrivant le shift.

---

### 396 — `indexOf` / `lastIndexOf` sont des scans naïfs O(n·m), et `charAt(i)` est O(n)

`__byteIndexOf`, `__stringLastIndexOf`, `contains` et `replace` scanment octet
par octet sans heuristique de saut : le pire cas (`s = "aaa…b"`, `sub =
"aaab"`) est O(n·m). Et `__charByteIndex` re-marche la chaîne depuis l'octet 0
pour localiser le i-ème caractère : une boucle de `charAt(i)` est O(n²). Le
runtime expose déjà un décompte de préfixe O(1) par appel ; il manque un
équivalent « curseur » côté surface pour les parcours de caractères.

**Où** : `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`__byteIndexOf`, `__stringLastIndexOf`, `__charByteIndex`).

**Docs** : `.claude/docs/stdlib/text.md`.

**Coût** : 🟡 occasionnel (les corpus de tests sont petits ; le coût apparaît
sur les textes longs).

**Dépendances** : une table de sauts (bad-character) est écrivable en Axle pur
(un `i32[]` de 256) ; le curseur de parcours demande une décision de surface
(une classe `CharCursor`, ou un index brut déjà renvoyé par une méthode
existante).

---

## Audit : le rendu logiciel de Ludax (2026-11-11)

Relevé en optimisant le traceur et l'affichage du jeu `games/blockland` de Ludax
(`ludax`), avec `axle 0.20.0` (la release du PATH, `-O 3
--codegen-units 1`). Chaque entrée a son banc dans `tests/bench/game_numerics/`, en quatre langages
à sortie identique.

> **À reconfirmer :** l'IR citée est celle de la release 0.20.0 ; aucune de ces entrées n'a été
> relue sur le compilateur de dev.

Temps des cinq bancs ajoutés ce jour-là (meilleur de 5, ms, Ryzen 9 9900X) :

| Banc | Axle | C | C++ | Rust | Axle / C |
|---|---|---|---|---|---|
| `display_compose` | 561 | 410 | 405 | 595 | 1,37 |
| `sparse_fill` | 353 | 279 | 278 | 373 | 1,27 |
| `gap_dda` | 796 | 740 | 742 | 791 | 1,08 |
| `shaft_march` | 643 | 682 | 681 | 695 | 0,94 |
| `hit_record` | 441 | 495 | 495 | 496 | 0,89 |

Ce que la table dit : là où Axle perd, Rust perd autant (les deux vérifient leurs indices) ; le
retour par valeur d'un enregistrement de 72 octets (`hit_record`) n'est **pas** un coût, Axle y est
devant.

### 640. Un stencil d'image garde une trappe par charge quand l'indice n'est pas le compteur 🔴

**Coût** 🔴 (la boucle d'affichage de Ludax : 21 charges par pixel, 921 600 pixels, chaque image).

**Le fait.** `LumenPost.composeWords` (`ludax/src/render/pathlight/pathlight_post.axle`) lit, par
pixel, quinze flottants de l'image (`hdr[at]`, `hdr[at ± 3]`, `hdr[at ± row]`, et leurs deux
voisins de canal) et six du niveau de bloom (`lv1[rowA + k]`, `lv1[rowB + k]`). `at` est une
variable portée (`at = at + 3` en fin de tour), `row`, `rowA`, `rowB` sont invariants de la boucle
interne, `k` vaut `clamp((x >> 1) + 1, hw) * 3`. Aucun de ces indices n'est le compteur `x` : chacun
garde son `icmp ult` + `br` vers `axle_panic_oob`. L'ancienne forme, un helper bilinéaire
(`pkAcross`), en montrait douze à la suite dans son IR, une par charge, toutes contre la même
longueur invariante.

**Mesure.** `tests/bench/game_numerics/display_compose` : 561 ms contre 405 ms en C (1,37×), 595 ms
en Rust. `sparse_fill` (interpolation à quatre coins, mêmes indices calculés) : 353 contre 279.
`bicubic_sample` et `probe_trilinear` sont de la même famille.

**Fait manquant.** (1) Reconnaître une variable d'induction écrite à la main (`at = at0 + 3 * x`)
comme affine sur le compteur, pour que `loop_bounds_hoist` (§309) pose sa précondition sur
`at ± c` ; (2) borner `base + clamp(e, n) * c` par `base + (n - 1) * c` sans regarder `e` ; (3)
regrouper les gardes d'un même tableau dans un même tour en une seule sur le plus grand indice.

(2) est livré pour la forme que le langage écrit : `e.min(hi).max(lo)` (ou l'ordre inverse) sur
`i32` / `i64` porte un fait d'extremum sur l'appel, que l'analyse de plages et le relationnel
lisent. L'indice est alors borné par `hi` dès qu'une garde dominante relie `hi` à la longueur
(`relational_min_bound_covered.axle`, lu par `relational_bound_ir.rs`). Reste pour (2) : un
`clamp` écrit comme helper utilisateur (le `clamp(e, hw)` de Ludax) ne porte pas le fait tant
qu'il n'est pas écrit en `min` / `max`, et un `min` / `max` d'un corps stdlib embarqué non plus
(le fait n'est pas sérialisé dans les métadonnées).

**Ce qui bloque.** (1) demande une analyse des récurrences (la variable est assignée, pas déclarée
par la boucle) ; (3) change l'indice rapporté par la trappe, donc le message.

**Garde.** Un test d'IR sur `display_compose.axle` : la boucle interne n'a plus d'appel à
`axle_panic_oob`.

**Mesure (blockland, 2026-11-12).** Relu sur le compilateur de dev (`0.20.0-dev`, `cc52237` puis
`9dff274`, `-O 3 --codegen-units 1`) ; la réserve « à reconfirmer » de l'en-tête de section tombe
pour cette entrée. `composeWords` : 34 gardes à `-O0` comme dans l'IR brut `-O3` (sema n'en retire
aucune), 26 dans le corps de la boucle interne après le pipeline. `SkyGrid.look` : 24 charges,
24 gardes à `-O0`, dans l'IR brut et après le pipeline. Corps de la boucle par pixel de
`McFrame.fill` : 104 gardes, dont 40 dans `LumenSparse.blendNear` replié (par coin : `keys[g]`,
puis trois sur `place`, trois sur `light`, trois sur `fog`). `McTracer.trace` : 12 gardes en
propre, 41 après inlining, 37 dans la boucle de marche ; un pas dans une section en cache en paie
trois (`gaps[base + i]`, `cache[base + i]`, `kinds[s]`), et `McTracer.resolve`, appelé à chaque
section traversée, sept sur sept tableaux (quatre indexés par le même `slot`, trois par le même
`at`). `McAtlas.texel` : sept, dont quatre sur `texRect[r]`, `[r + 1]`, `[r + 2]`, `[r + 3]`.

La forme dominante est le triplet d'un `Vec3` rangé à plat : `a[3g]`, `a[3g + 1]`, `a[3g + 2]`,
trois gardes contre la même longueur. Les indices portent déjà `mul nuw nsw` et `add nuw nsw` ;
LLVM ne les replie pas parce qu'elles sont émises dans l'ordre croissant, où aucune garde ne
domine une garde qui l'implique. Expérience (`9dff274`, `-O 3`) : la même lecture écrite dans
l'ordre décroissant (`a[3g + 2]` d'abord), après une garde qui borne `g` par zéro, garde **une**
trappe au lieu de trois. Le point (3) du fait manquant se réduit donc, pour un bloc de lectures
sans effet entre elles, à un ordre d'émission : la garde du plus grand indice en premier. Sans
borne inférieure sur `g` (un `i64` quelconque), l'ordre ne suffit pas : `3g + 2 < len` n'exclut
pas `3g` négatif aux yeux de LLVM.

**Dépendances.** §309, §6.8, §566.

### 546. `x as i32` sur un flottant borné reste un `fptosi.sat` 🟡

**Coût** 🟡 (sept conversions par pixel dans l'affichage, trois par pas dans un parcours de rayon).

**Le fait.** `(min(max(x, 0.0), 1.0) * 65536.0 + 0.5) as i32` émet `llvm.fptosi.sat.i32.f32` : la
conversion, une comparaison non ordonnée et une sélection pour le NaN et le dépassement, alors que
l'opérande est dans `[0,5 ; 65536,5]` par construction. Le plancher écrit à la main
(`let i = v as i32; if ((i as f32) > v) { i - 1 }`) paie la même chose avant sa propre
comparaison. `§312` décrit la variante 64 bits de `floorToInt()` ; `optimisations.md` note que
`fptosi.sat` n'est pas rabaissé en `fptosi` « quand l'opérande est borné » sans dire qui le borne.

**Fait manquant.** Une plage flottante sur le résultat de `min` / `max` / `saturate` / `clamp` à
bornes constantes, propagée par `*` et `+` de constantes, qui autorise `fptosi` nu.

**Garde.** Un test d'IR : `(saturate(x) * 255.0 + 0.5) as i32` ne contient pas `fptosi.sat`.

**Mesure (blockland, 2026-11-12).** Relu sur le compilateur de dev (`9dff274`, `-O 3`). Le module
ne contient aucun `fptosi` nu : 123 `fptosi.sat.i32.f32`, 181 `fptosi.sat.i32.f64`,
95 `fptosi.sat.i64.f64`, 12 `fptosi.sat.i64.f32`. Par pixel affiché, `composeWords` en garde
quatre (l'indice de la table de ton, borné par `max(…, 0.0)` et un seuil, et les trois indices
de `pkWordIndex`, bornés par `min(max(x, 0.0), 1.0)`). Par rayon, `McTracer.trace` en porte dix :
trois à l'entrée, trois dans le saut de boîte de la boucle de marche (le plancher écrit à la main,
voir §312), quatre dans la boucle des éléments de modèle ; `McAtlas.texel` deux
(`(u / 16 * w) as i32`, borné ensuite par deux comparaisons). Par pixel tramé, `LumenRng.next` paie un `fptosi.sat.i64.f64`
suivi d'un `sitofp` pour la partie fractionnaire d'un `f64` qui vaut
`(u >>> 11) * 2^-53 + frame * pas`, donc positif et petit par construction : deux fois par pixel
dans `fill`, quatre dans `trace`.

**Dépendances.** §312.

### 547. Un helper à struct par valeur n'est pas inliné dans la boucle par pixel 🟡

**Coût** 🟡 (deux appels par pixel).

**Le fait.** `pkAcross(buf : f32[], w : i32, rows : PostRows, u : f32) : Vec3` (trois champs dans
`PostRows`, corps d'une quarantaine de lignes, douze charges) était appelé deux fois par pixel
depuis `composeWords` et restait un `call fastcc` dans l'IR `-O 3` : l'agrégat `%T.PostRows`
passait par valeur, le résultat `{ float, float, float }` revenait par `extractvalue`. La boucle
réécrite sans le helper (colonnes portées le long de la ligne) est passée de 39 ms à 17 ms par
image avec les autres changements du même lot ; la part de l'appel n'a pas été isolée.

**Fait manquant.** Le coût d'inlining d'un corps dominé par des gardes de bornes est gonflé par ces
gardes (§6.8) : un helper de douze charges « pèse » plus de vingt-quatre blocs. Soit le coût ignore
les blocs de trappe, soit une annotation dit au site que la boucle est chaude.

**Garde.** Un test d'IR sur un helper bilinéaire appelé deux fois dans une boucle : pas de `call`
dans la boucle à `-O 3`.

**Mesure (blockland, 2026-11-12).** Relu sur le compilateur de dev (`9dff274`, `-O 3
--codegen-units 1`). Restent des `call fastcc` dans des boucles chaudes : `McTracer.resolve`
(262 lignes d'IR dont sept blocs de trappe, aucun agrégat en paramètre) est appelé depuis la
boucle de marche de `McTracer.trace` à chaque section traversée, donc presque à chaque tour d'un
rayon de ciel, et rend ses six résultats par des champs de `self` que l'appelant relit aussitôt
(cinq `load` après l'appel) ; `McAtlas.texel` (139 lignes, sept blocs de trappe) a trois sites
dans `trace` ; `pkBilinear` (douze blocs de trappe) reste un appel dans deux boucles de
l'affichage (le chemin général, pas `composeWords`) ; `McFrame.waterBlend` (19 blocs de trappe)
reçoit un `SparseCorners` de douze champs par valeur, deux fois par pixel non plan. Le cas de
`resolve` montre que le struct par valeur n'est pas nécessaire au refus : un corps de cinquante
lignes de source, sans agrégat, reste un appel.

> **À reconfirmer :** la raison que donne l'inliner de LLVM pour `resolve` et `texel` (coût au
> seuil, ou taille de l'appelant) n'a pas été lue dans ses remarques.

Le langage a déjà la moitié « annotation » du fait manquant : `@inline(always)`
(`.claude/docs/language/declarations.md`), que le journal de sema propose lui-même
(« mark the function `inline` to ask anyway »). Ludax ne l'écrit nulle part ; son effet sur ces
quatre fonctions n'a pas été essayé. Ce qui reste propre à cette entrée est le coût gonflé par
les blocs de trappe.

**Dépendances.** §316, §6.8.

## Empreinte mémoire du compilateur

### §561 — Un `Statement` de l'AST pèse 384 octets et un `ExpressionKind` 112 : chaque nœud paie sa plus grosse variante 🟡

**Le fait.** Les nœuds de l'AST sont des énumérations dont les variantes sont stockées en
ligne. Un `Statement` a la taille de sa variante la plus large, un `ExpressionKind` aussi,
et tous les nœuds — un `break`, un littéral — paient ce maximum. Sur un projet de trois
crates, le parse est le premier poste de mémoire avant sema, et l'arbre reste alloué
jusqu'à la fin de l'analyse.

**Repro.** `mem::size_of::<Statement>()` et `mem::size_of::<ExpressionKind>()` dans un test
de `axle_ast` ; `axle build --verbose` sur un projet à dépendances, lignes `parse`.

**Où.** `crates/0-base/axle_ast/src/statement.rs` (`StatementKind`),
`crates/0-base/axle_ast/src/expression/mod.rs` (`ExpressionKind`).

**Pistes.**
1. Mettre derrière un `Box` le payload des variantes larges et rares (`TryCatch`, `ForLoop`,
   `Match`, `Lambda`, `New`), pour que le nœud courant tombe à la taille d'un pointeur plus
   son étiquette.
2. Mesurer la variante dominante avant de choisir : une variante large et fréquente se
   découpe, elle ne se boxe pas.

**Garde.** `test_expression_node_stays_within_its_size_ceiling` existe pour `Expression` ;
le même plafond pour `Statement`, abaissé par le changement. Les tests du parseur et du
formateur inchangés.

**Coût** 🟡 (mémoire seulement ; le parse lui-même est court).

---

### §562 — Chaque unité de codegen ajoute une trentaine de Mo au pic d'un build 🟡

**Le fait.** Un build découpé lance une unité par cœur disponible. Chaque unité a son
contexte LLVM, son module et sa copie des corps de la stdlib qu'elle atteint. Mesuré sur un
jeu à trois crates : une unité, 365 Mo de pic et 5,1 s ; deux, 378 Mo et 4,2 s ; quatre,
440 Mo et 3,5 s ; huit, 578 Mo et 2,9 s. Le temps suit le nombre d'unités, la mémoire aussi.

**Repro.** `axle build --verbose --codegen-units N` pour N dans 1, 2, 4, 8 : lire la ligne
`emit+link` et `total`.

**Où.** `crates/3-codegen/axle_codegen/src/units.rs` (`unit_count_for`),
`crates/3-codegen/axle_codegen/src/compiler/emit.rs` (`emit_split_binary`).

**Docs.** `.claude/docs/codegen/binary/codegen-units.md` (« The stdlib merge is paid per
unit »).

**Pistes.**
1. Un réglage de manifeste ou une variable qui borne les unités sur une machine à peu de
   mémoire ; le défaut actuel choisit le temps.
2. Réduire le coût fixe d'une unité : savoir ce qui, des trente Mo, est le module replié de
   la stdlib et ce qui est l'état du backend, avant de toucher à quoi que ce soit.

**Garde.** Le corpus exécuté à plusieurs nombres d'unités (balayage `--ignored`).

**Coût** 🟡 (un arbitrage, pas un défaut : à décider par l'utilisateur).

---

## Audit IR : blockland, boucle de rendu (2026-11-12)

Lecture de l'IR LLVM que le compilateur produit pour le jeu `games/blockland` de Ludax
(`ludax`), fonction par fonction, sur les boucles qui portent
l'image : le parcours de rayon (`McTracer.trace`, `resolve`, `McAtlas.texel`), le remplissage par
pixel (`McFrame.fill` et `trace`, repliés dans `McFrame.runRange`), les ouvriers
(`McPixelWorker.*`), la lumière cuite (`McBake.sample`), l'affichage (`LumenPost.composeWords`) et
le ciel (`SkyGrid.look`). Rien n'y est chronométré : ce sont des constats de forme, comptés dans
l'IR.

**Compilateur.** `axle 0.20.0-dev (cc52237)` pour la première émission (`target/debug/axle.exe`),
puis `axle 0.20.0-dev (9dff274)` après une reconstruction du compilateur en cours de séance : les
comptes ci-dessous ont été relus sur la seconde. La release `axle 0.20.0` du PATH donne les mêmes
formes pour tout ce qui est cité (mêmes 41 trappes dans `McTracer.trace`, mêmes 5 `atomicrmw` dans
`McBake.sample`, même taille de `McLight.copyNibble`).

**Commandes**, depuis `games/blockland` :

```sh
axle build -O 3 --codegen-units 1 --emit llvm     -o o3.ll     # 59 Mo, 21 à 27 s
axle build -O 3 --codegen-units 1 --emit llvm-raw -o o3raw.ll  # 13 Mo, 8 s
axle build -O 0 --codegen-units 1 --emit llvm     -o o0.ll     # 15 Mo, 4 s
axle build -O 3 --codegen-units 1 --emit decisions -o o3.decisions
```

puis `llvm-extract --func=…` et `opt -passes='print<loops>'` (LLVM 21) pour compter par boucle.

**Le module en chiffres.** Appels à `axle_panic_oob` : 3 663 à `-O0`, 3 179 dans l'IR brut `-O3`
(sema en retire 13 %), 5 212 après le pipeline (l'inlining les recopie). 485 fonctions survivent à
`-O3`. Aucun `fptosi` nu dans le module : 123 `fptosi.sat.i32.f32`, 181 `fptosi.sat.i32.f64`,
95 `fptosi.sat.i64.f64`. Aucune garde de division flottante. Aucun compte de références dans le
parcours de rayon ni dans la boucle par pixel elle-même.

**Classement par coût estimé.** (1) §565, la paire atomique d'un alias `Shared` dans la lumière
cuite : seize opérations verrouillées par échantillon sur un mot que douze fils écrivent. (2) La
mesure ajoutée à `optimisations.md` §2.3 : `unroll.count 8` posé à chaque niveau d'un nid de
quatre boucles fait de `McLight.copyNibble` (17 lignes de source) 1,5 Mo de code, 46 % du texte
du programme. (3) Les mesures ajoutées à §640 : 104 gardes dans le corps de la boucle par pixel,
dont 85 sont un membre d'un triplet `a[3g]`, `a[3g + 1]`, `a[3g + 2]`. (4) Les mesures ajoutées
à §546 et §312 (conversions saturantes), §547 et §316 (appels et agrégats), §322 (recharges de
champs `i32`). (5) §566, la charge de longueur qui reste dans la boucle.

### 565. Un alias local d'un champ `Shared<T>` garde sa paire inc/dec atomique à chaque tour, alors que `self` tient l'objet 🔴

**Coût** 🔴 (lumière cuite du jeu : huit paires par échantillon, sur un compteur que tous les fils
de rendu écrivent ; non chronométré).

**Le fait.** `McBake.cellAt` (`ludax/games/blockland/src/render/render_bake.axle`) commence par
`let v : Shared<McView> = self.view;` puis lit cinq champs de `v`. La méthode est `self` (pas
`mut self`), ne stocke `v` nulle part et ne le passe à aucun appel qui le retienne. Inlinée dans
la boucle à huit tours de `McBake.sample`, elle donne par tour :

```llvm
  %f.load.i = load ptr, ptr %0, align 8, !tbaa !19, !align !96, !noundef !8
  %rc.inc.null.i = icmp eq ptr %f.load.i, null
  br i1 %rc.inc.null.i, label %rc.inc.cont.i, label %rc.inc.do.i
rc.inc.do.i:
  %rc.strong.gep.i = getelementptr inbounds i8, ptr %f.load.i, i64 -16
  %rc.inc.i = atomicrmw add ptr %rc.strong.gep.i, i32 1 monotonic, align 4
  %rc.inc.ovf.i = icmp eq i32 %rc.inc.i, -1
  br i1 %rc.inc.ovf.i, label %rc.inc.ovf.panic.i, label %rc.inc.do.rc.inc.cont_crit_edge.i
rc.inc.do.rc.inc.cont_crit_edge.i:
  %f.load1.pre.i = load ptr, ptr %0, align 8, !tbaa !19      ; le champ est relu après l'inc
  …
  %rc.dec.i = atomicrmw sub ptr %rc.strong.gep27.i, i32 1 release, align 4
  %rc.dec.at_most_last.i = icmp ult i32 %rc.dec.i, 2
```

soit un `atomicrmw add` et un `atomicrmw sub` (quatre sites de sortie), un test de nullité, un test
de débordement, un test « dernier détenteur », un test de sous-débordement, et le chemin de
destruction (`McView::__dtor`, `axle_shared_cache_free`) replié dans la boucle. Seize opérations
verrouillées par appel de `sample`. Le mot compté est à `-16` du pointeur d'objet, donc à moins de
64 octets de ses premiers champs : chaque fil qui lit `view.colCx`, `view.colCz`, `view.colLive`
(à `+24`, `+32`, `+40`, lus par `McTracer.resolve` à chaque section traversée) partage
vraisemblablement la ligne de cache que la paire écrit.

> **À reconfirmer :** l'alignement du bloc partagé, donc si le compteur et les premiers champs
> sont sur la même ligne de cache ; et la fréquence réelle de `sample` par image (il est appelé par
> point de face recalculé, une ou neuf fois par face, pas par pixel).

La forme directe (`self.view.colLive[slot]`, sans local) ne prend aucun compte : `McTracer.resolve`,
qui lit les mêmes champs par `self.view.…`, n'a pas un seul `atomicrmw`. `McBakeKernel.runRange`
porte deux `atomicrmw` dans une boucle de profondeur 4 ; `render_bake.axle` écrit le même alias
dans six méthodes, mais laquelle s'y replie n'a pas été remontée.

**Repro.** Deux fils, une classe atteinte par les deux, une méthode `self` :

```axle
class Bake {
    pub view : Shared<View>;
    pub fn cellAt(self, x : i32) : i32 {
        let v : Shared<View> = self.view;
        if (x >= v.side) { return -1; }
        return v.cells[x];
    }
}
```

appelée dans une boucle de `worker(bake : Bake, n : i32)` lancé par `Thread::run` et par `main`.
`-O 3 --emit llvm` : trois `atomicrmw` dans la boucle de `worker`. Avec
`if (x >= self.view.side) { return -1; } return self.view.cells[x];` : aucun. Avec l'alias lu une
seule fois (`let v = self.view; return v.cells[x];`) : deux, alors que `features.md` §508 dit que
`refcount_pair_is_net_zero` retire la paire d'un alias lu exactement une fois.

**Fait manquant.** « La place source de l'alias est stable pendant la vie de l'alias » : `self`
non `mut`, champ que la portée ne réassigne pas, aucun appel qui reçoive `self` en `mut`. Sous ce
fait l'alias est un emprunt et ne compte pas. C'est le fait local que §508 a déjà décidé pour le
côté site d'appel d'un paramètre `Shared` (« argument stable pendant l'appel : un local, un
paramètre ou `self` »).

**Ce qui bloque.** La règle actuelle compte les lectures de l'alias au lieu de prouver la
stabilité de sa source, et le journal `--emit decisions` ne porte aucun verdict sur cette paire
(§567) : on ne lit pas pourquoi elle reste. Un autre fil peut réassigner le champ pendant la vie
de l'alias ; la forme directe a exactement la même exposition et le compilateur l'émet déjà sans
compte, donc l'alias n'a pas à être plus prudent qu'elle, mais l'argument est à écrire avant de
retirer la paire.

**Garde.** Le repro en `compile_pass`, lu par un test d'IR : aucun `atomicrmw` dans la boucle de
`worker`. En contre-épreuve, le même corps où le champ est réassigné entre l'alias et sa dernière
lecture garde sa paire.

**Dépendances.** `features.md` §508, §6.4 (qui note cette élimination « gain faible »), §271, §217.

### 566. La charge de longueur d'un tableau reste dans la boucle derrière la première garde 🟢

**Coût** 🟢 (une charge par garde, fondue dans la comparaison ; non mesuré).

**Le fait.** Une garde d'indice compare à `load i64, ptr %arr - 8`, sans `!invariant.load` : l'en-tête
est écrit après l'allocation, et la marque laissait LLVM propager le zéro de `calloc` sur ses
écritures. Quand le tableau est invariant dans la boucle, cette charge ne sort de la boucle que
si elle s'exécute à coup sûr à chaque tour, et tout store qu'LLVM ne prouve pas disjoint la
recharge. Or toute garde qui la précède dans le corps est une sortie (`br` vers
`axle_panic_oob`), et le pointeur de données n'est pas `dereferenceable` à `-8` : LICM ne peut ni
la prouver exécutée, ni la spéculer. Dans la boucle interne de `LumenPost.composeWords`, où les
cinq tableaux sont des locaux liés avant la boucle, la longueur de `hdr` est hissée (son premier
accès ouvre le corps) et celles de `lv1`, `tone`, `grain`, `out` et `word` sont rechargées à chaque
pixel. Dans la boucle de marche de `McTracer.trace`, trois par pas (`gaps`, `cache`, `kinds`, tous
trois des locaux liés avant la boucle) :

```llvm
if.then524:
  %add539 = add i64 %base.1, %sext538
  %idx.len542 = load i64, ptr %idx.len.gep541, align 8, !range !17
  %idx.bounds.cmp543.not = icmp ult i64 %add539, %idx.len542
  br i1 %idx.bounds.cmp543.not, label %idx.bounds.ok545, label %idx.bounds.panic544, !prof !18
```

Dans le corps de la boucle par pixel de `McFrame.fill` : 35 charges de longueur pour 104 gardes.

**Fait manquant.** La longueur d'un tableau tenu par un local ou un paramètre est une valeur de
la liaison : la charger une fois là où la liaison domine la boucle, et comparer à cette valeur.

**Ce qui bloque.** L'en-tête vit à un décalage négatif du pointeur de données, ce que
`dereferenceable` n'exprime pas ; et la charge anticipée lit l'en-tête d'un tableau auquel la
boucle n'accédera peut-être jamais.

> **À reconfirmer :** qu'un tableau nul soit une valeur légale d'un local de type `T[]` (les
> charges de champ de tableau portent `!noundef` sans `!nonnull`) ; si oui, la charge anticipée
> demande une preuve de non-nullité.

**Garde.** Un test d'IR : une boucle qui lit deux tableaux locaux par des indices calculés n'a
aucun `load` d'en-tête dans son corps.

**Dépendances.** §640, §6.3.

## Audit IR : le groupe `game_numerics` à `-O0`, `-O1` et `-O3` (2026-11-12)

Lecture de l'IR LLVM des dix-neuf bancs de `tests/bench/game_numerics/`, émise par le compilateur
de dev (`0.21.0-dev`, branche `fixeThings`, `--emit=llvm --codegen-units 1`, cible par défaut
`x86-64-v2`) aux trois niveaux, plus l'IR brute de `-O3` (`--emit=llvm-raw`) pour séparer ce que
sema retire de ce que LLVM retire. Aucun temps n'a été pris dans cette passe : les comptes sont
des comptes d'instructions et de sites.

Sites d'appel à `axle_panic_oob` (une garde de bornes qui a survécu) :

| Banc | `-O0` | brut `-O3` | `-O1` | `-O3` |
|---|---|---|---|---|
| `astar_grid` | 45 | 16 | 13 | 10 |
| `bicubic_sample` | 2 | 1 | 8 | 0 |
| `display_compose` | 43 | 34 | 34 | 15 |
| `gap_dda` | 29 | 18 | 19 | 13 |
| `ggx_brdf` | 14 | 10 | 9 | 0 |
| `nbody_f64` | 39 | 0 | 0 | 0 |
| `particles_grid` | 64 | 12 | 9 | 6 |
| `pcg_montecarlo` | 1 | 1 | 1 | 0 |
| `probe_trilinear` | 9 | 8 | 8 | 8 |
| `sh9_irradiance` | 23 | 9 | 9 | 9 |
| `shaft_march` | 10 | 9 | 8 | 5 |
| `sparse_fill` | 36 | 31 | 27 | 5 |
| `tonemap_srgb` | 5 | 0 | 0 | 0 |
| `voxel_dda` | 2 | 1 | 1 | 1 |
| **total** | **322** | **150** | **146** | **72** |

`fbm_noise`, `hit_record`, `mat4_chain`, `quat_slerp` et `trig_poly` n'indexent aucun tableau dans
leur boucle : zéro garde à tous les niveaux.

Ce que la table dit : sema retire 172 gardes sur 322, `-O0` ne profite d'aucune (§568), le
pipeline `-O1` n'en retire presque aucune de plus (quatre), et `-O3` en retire encore 78 que sema
aurait pu prouver (§569).

**Ce que l'audit confirme, sans entrée nouvelle.**

- **§640, gardes d'un stencil.** `gap_dda` : `boxSum` lit huit éléments d'une table de préfixes
  par des indices `(y * 129 + z) * 129 + x` ; la boucle déroulée par quatre porte 32 gardes et
  32 `sext`, une par charge. `sh9_irradiance` : `shBasis` écrit `b[0]` à `b[8]` dans un `f32[]`
  reçu en paramètre, neuf gardes dans l'ordre croissant, donc aucune n'en domine une autre.
  `shaft_march` : les quatre préconditions hissées d'un bloc déroulé comparent le même compteur à
  720, 718, 716 puis 714, de la plus lâche à la plus stricte ; la dernière seule suffirait.
- **§546, `fptosi.sat`.** Aucun `fptosi` nu dans les 19 modules : 29 `fptosi.sat.i32.f32`,
  61 `fptosi.sat.i64.f32` et 6 `fptosi.sat.i64.f64` à `-O3`. `particles_grid` en porte 72 dans un
  seul bloc (la somme de contrôle déroulée par huit, neuf conversions par particule) ; cette
  boucle reste scalaire. Le plancher écrit à la main (`ifloor`) coûte cinq instructions par appel
  (`fptosi.sat`, `sitofp`, `fcmp`, `sext`, `add`) dans `fbm_noise`, `trig_poly`, `bicubic_sample`.
- **§547, helpers non inlinés.** À `-O3` restent quatre appels dans des boucles chaudes :
  `trilinear` (`probe_trilinear`, trois appels par tour avec les mêmes sept arguments sauf le
  canal, huit charges et trois gardes chacun), `shBasis` (`sh9_irradiance`, deux sites),
  `pickOpen` (`astar_grid`), `Walker.walk` (`gap_dda`). Aucun ne prend d'agrégat par valeur. À
  `-O1` s'y ajoutent `row4` (`bicubic_sample`, quatre appels), `M4.mul` (`mat4_chain`, trois),
  `Quat.nlerp` (`quat_slerp`, trois), `Frame.kin` (`sparse_fill`, quatre) et `Tracer.plain`
  (`hit_record`, deux).
- **§309, sortie de trappe et vectoriseur.** Les boucles par pixel qui gardent une trappe
  restent scalaires : `display_compose` (15 branches de trappe dans la boucle interne),
  `particles_grid` (20), `voxel_dda` (8), `astar_grid` (10).
- **§315, indice `i32`.** Un indice `i32` calculé est étendu par `sext` avant chaque `gep` :
  42 dans `gap_dda` à `-O3`, 20 dans `particles_grid`, 14 dans `astar_grid`. Après une garde
  réussie l'indice est positif, mais le `sext` est calculé avant la branche parce que la trappe
  le prend en argument.
- **§317, drapeaux flottants.** Les 1 928 opérations flottantes des modules `-O3` portent
  `contract` et rien d'autre. Aucune ne devient un `fmuladd` : la cible de base n'a pas de FMA
  (§330). Les réductions flottantes (`sum += amp * noise` dans `fbm_noise`, l'accumulation
  par paire de `nbody_f64`) restent scalaires, ce qui est la sémantique voulue.
- **§330, cible de base.** Tout le code vectoriel est en 128 bits (`<4 x float>`,
  `<2 x double>`, `<2 x i64>`). `shaft_march` construit ses vecteurs à partir de 264 charges
  scalaires et 264 `insertelement` (pas de `gather` à ce niveau) : le module passe de 431
  instructions à `-O1` à 1 523 à `-O3`.

**À parité, rien à corriger côté compilateur.** `fbm_noise`, `trig_poly`, `pcg_montecarlo`,
`hit_record`, `mat4_chain` et `quat_slerp` sont entièrement inlinés dans `main` à `-O3`, sans
garde ni appel ; ce qui y reste scalaire l'est par la sémantique flottante.

### 568. À `-O0`, les gardes de bornes que sema a prouvées sont émises quand même 🟢

**Coût** 🟢 (les builds de développement ; aucun effet à `-O1` et au-delà).

**Le fait.** `nbody_f64` indexe dix tableaux de 1 024 éléments par des compteurs `for (i of 0..N)`
avec `N = 1024`. Le journal de sema dit `range applied(StaticRangeBelowLength)` pour les 39
accès, et l'IR brute de `-O3` ne contient aucune garde. L'IR de `-O0` en contient 39 :
`icmp uge i64 %zext, 1024` puis une branche vers `axle_panic_oob`, pour un indice que la boucle
borne à la ligne précédente. Sur le groupe, 172 des 322 gardes de `-O0` sont dans ce cas
(`particles_grid` 64 contre 12, `astar_grid` 45 contre 16, `tonemap_srgb` 5 contre 0).

> **À reconfirmer :** le relevé ne dit pas si les analyses de bornes ne tournent pas à `-O0` ou
> si le verdict est calculé et ignoré à l'émission.

**Fait manquant.** Le verdict d'une garde prouvée par un intervalle statique est une preuve, pas
une optimisation : l'accès ne peut pas sortir du tableau, à aucun niveau.

**Ce qui bloque.** Si les analyses sont rangées `Optimise`, les faire tourner à `-O0` allonge le
build de développement ; il faut mesurer ce que coûte la seule passe `range`.

**Garde.** Un test d'IR : `nbody_f64.axle` à `-O0` ne contient aucun appel à `axle_panic_oob`.

### 569. Un indice masqué ou affine en deux compteurs garde sa garde jusqu'à `-O3` 🟡

**Coût** 🟡 (78 gardes sur le groupe, payées à `-O1` et dans tout build où le pipeline ne
duplique pas la boucle).

**Le fait.** `ggx_brdf` garde dix gardes dans l'IR brute, neuf à `-O1`, zéro à `-O3`. Les trois
formes :

```axle
vecs[i * 9 + m * 3 + 2]          // i dans 0..SETS, m dans 0..3, vecs de longueur SETS * 9
vecs[s * 9 + 8]                  // s = i & 4095
rough[((i >> 12) & 15) as i32]   // rough de longueur 16
```

Les trois sont des intervalles à bornes constantes : un produit et une somme de compteurs bornés,
un masque. LLVM les prouve à `-O3`, donc l'information est dans le programme ; sema ne la suit
pas, et `-O1` ne la retrouve pas. Même écart sur `sparse_fill` (31 gardes brutes, 27 à `-O1`,
5 à `-O3`), `display_compose` (34, 34, 15) et `particles_grid` (12, 9, 6).

**Fait manquant.** L'intervalle d'un `x & c` (`[0, c]` pour `c` positif), et celui d'une
combinaison affine de plusieurs compteurs de boucle à bornes constantes, propagés jusqu'à
l'indice.

**Garde.** Un test d'IR : `ggx_brdf.axle` en IR brute (`--emit=llvm-raw`) ne contient aucun appel
à `axle_panic_oob`.

**Dépendances.** §640, §309.

### 570. `x.sqrt()` sur un `f32` passe par une fonction de la stdlib, sur un `f64` par l'intrinsèque 🟢

**Coût** 🟢 (un appel par racine à `-O0` ; à `-O1` et au-delà l'inliner le replie).

**Le fait.** À `-O0`, onze bancs appellent `__axle_stdlib_math___f32Sqrt` (17 sites sur le
groupe : `display_compose` 3, `tonemap_srgb` 3, `ggx_brdf` 2, `quat_slerp` 2, `sh9_irradiance` 2,
`sparse_fill` 2, et un dans `particles_grid`, `shaft_march`, `voxel_dda`), une fonction dont le
corps est `llvm.sqrt.f32`. `nbody_f64` et `pcg_montecarlo`, qui prennent la racine d'un `f64`,
appellent `llvm.sqrt.f64` directement. Deux abaissements pour une même méthode selon la largeur.

**Fait manquant.** L'abaissement en intrinsèque de `sqrt` pour `f32`, là où il existe pour `f64`.

**Garde.** Un test d'IR : un programme qui appelle `x.sqrt()` sur un `f32` à `-O0` contient
`llvm.sqrt.f32` et aucun appel à `__axle_stdlib_math___f32Sqrt`.

### 571. Un flottant prouvé positif ne donne pas un indice positif une fois converti 🟡

**Coût** 🟡 (`probe_trilinear` : trois gardes par appel de `trilinear`, neuf par échantillon,
quarante millions d'échantillons).

**Le fait.** `x = unit(h) * 47.0` avec `unit(h) = ((h >> 8) as f32) * 2^-24` est positif par
construction : l'IR le dit elle-même (`uitofp nneg`). `cell(x)` le convertit et le borne par le
haut, et l'IR `-O3` annote le résultat `range(i32 -2147483648, 47)` : la borne haute est connue,
la borne basse ne l'est pas. Les huit gardes de `probe_trilinear` survivent à tous les niveaux
(8 en IR brute, 8 à `-O1`, 8 à `-O3`) alors que l'indice `((iz * 48 + iy) * 48 + ix) * 3` est dans
`[0, 331 775]`.

**Fait manquant.** Le signe d'un flottant (une conversion d'un entier non signé, un produit par
une constante positive, un `max(x, 0.0)`) reporté sur le résultat de `as i32`. C'est le même
domaine d'intervalles flottants que §546, lu par les bornes au lieu de la conversion.

**Garde.** Un test d'IR : `probe_trilinear.axle` à `-O3` ne contient aucun appel à
`axle_panic_oob`.

**Dépendances.** §546, §640.

### Ce que la surface mathématique devient (même audit, 2026-11-12)

Les bancs de `game_numerics` écrivent leurs transcendantes à la main (c'est leur règle), donc
ils ne montrent pas ce que `x.sin()` coûte. Relevé à part : 54 programmes sonde, un par méthode
de `std::numeric::math` et par largeur (`f32`, `f64`), chacun appliquant la méthode à un tableau
de 4 096 éléments dans une boucle, compilés à `-O 3 --codegen-units 1` sur la cible par défaut,
IR et assembleur lus.

| Famille | `f64` | `f32` |
|---|---|---|
| `sqrt`, `abs`, `floor`, `ceil`, `trunc` | intrinsèque, vectorisé (`<2 x double>`) | intrinsèque, vectorisé (`<4 x float>`, `sqrtps`) |
| `min`, `max`, `sign` | `fcmp` + `select`, vectorisé | idem |
| `sin` `cos` `tan` `asin` `acos` `atan` `sinh` `cosh` `tanh` `exp` `ln` `log2` `log10` `pow` | `llvm.<op>.v2f64`, puis deux appels libm par vecteur | `llvm.<op>.v4f64` : quatre appels `sinf` par vecteur depuis que les méthodes `f32` lient la routine simple précision |
| `cbrt` | appel `cbrt`, boucle scalaire | appel `cbrt` double, boucle scalaire |
| `round`, `floorToInt`, `ceilToInt`, `truncToInt` | `fptosi.sat.i64.f64`, boucle scalaire | `fpext` puis `fptosi.sat.i64.f64`, boucle scalaire |

Ce qui marche déjà : LLVM reconnaît les symboles libm et les transforme en intrinsèques, et les
cinq opérations exactes (`sqrt`, `fabs`, `floor`, `ceil`, `trunc`) donnent une instruction par
vecteur aux deux largeurs. Tout le reste est ci-dessous.

### 574. Une transcendante « vectorisée » retombe en appels libm scalaires : aucune bibliothèque mathématique vectorielle 🔴

**Coût** 🔴 (toute boucle de trigonométrie, d'exponentielle ou de logarithme : le vectoriseur
dit oui, la machine exécute un appel par voie, plus les extractions et insertions).

**Le fait.** La sonde `a[i].sin()` sur un `f64[]` produit `llvm.sin.v2f64` dans une boucle marquée
vectorisée. L'assembleur de cette boucle contient quatre `call sin` (deux vecteurs par tour,
deux voies chacun) : faute de routine vectorielle, le générateur de code défait le vecteur,
appelle la libm scalaire voie par voie et le refait. Même constat pour les quatorze méthodes
transcendantes. Le gain de la vectorisation est nul et son coût réel (les `insertelement` et
`extractelement`, les registres sauvés autour des appels) est payé.

**Fait manquant.** Des noyaux vectoriels pour `sin`, `cos`, `tan`, `exp`, `ln`, `log2`, `pow`,
`atan` (quatre voies `f32`, deux voies `f64`, et les variantes larges que le dispatch CPU du
runtime choisit déjà pour ses noyaux SIMD), et leur déclaration à LLVM comme variantes
vectorielles des fonctions scalaires, pour que le vectoriseur appelle le noyau au lieu de
fabriquer un vecteur qu'il défera. `tests/bench/game_numerics/trig_poly` contient déjà les
polynômes (Cephes, réduction de Cody-Waite) écrits en Axle.

**Ce qui existe.** Le chemin complet pour `sin` et `cos` sur quatre voies `f32`
(`.claude/docs/simd/cpu-dispatch.md`, « How a loop reaches a kernel ») : sema estampille
l'appel de méthode, codegen appelle la routine avec la liste de ses noyaux dans une fonction
`@float(fast)`, le compilateur replie les noyaux dans le module, le vectoriseur de LLVM les
appelle et la queue du pipeline les fond dans la boucle. Gardes :
`test_fast_f32_sine_loop_holds_the_vector_kernel_inline` et son témoin dans
`crates/6-tools/axle_cli/tests/codegen_emission_guards.rs`, et
`tests/samples/compile_pass/simd/float_fast_vector_sine.axle`.

**Ce qui reste.**

- **Dès `-O1`, par la réécriture sema.** Le chemin ci-dessus dépend du vectoriseur de LLVM,
  donc de `-O2`. La passe `hir_passes::loops::auto_vectorize` doit accepter `a[i].sin()`
  comme feuille de `d[i] = <expr>` (fonction `@float(fast)`, nombre de voies plafonné à celles
  qu'un noyau couvre), l'émettre comme opération vectorielle du HIR, et codegen la transcrire
  en appel direct du noyau. Le repli des noyaux (`Compiler::vector_kernels`) est aujourd'hui
  conditionné à `runs_optimiser` : à ouvrir à `-O1`, où `always-inline` est déjà dans le
  pipeline. Garde : la même boucle, lue à `-O1`, contient l'arithmétique vectorielle.
- **Le reste de la famille** : `tan`, `asin`, `acos`, `atan`, `exp`, `ln`, `log2`, `log10`,
  `pow`, `sinh`, `cosh`, `tanh`, `cbrt`. Une ligne dans `axle_hir::VectorMath` et un noyau
  dans `vmath.rs` chacun.
- **Les autres formes** : deux voies `f64`, puis huit voies `f32` et quatre voies `f64` sur
  une cible AVX2 (le lowerer filtre déjà les voies par `SimdCapabilities::max_lane_bits`).
- **Un appel direct à `libm::sinf`** ne reçoit pas de noyau : l'estampille est posée à la
  résolution de la méthode, pas sur la liaison.
- **Hors `@float(fast)`** rien ne change : la précision d'un noyau n'est pas celle de la libm,
  et une boucle calculerait ses tours vectoriels et son reste scalaire à deux arrondis.

**Dépendances.** §330, §324.

### 575. Des opérations à une instruction n'ont pas de nom dans le langage : `fma`, `copysign`, `clamp`, rotations, comptage de bits 🟡

**Coût** 🟡 (ce qu'un programme écrit à la main à la place : des comparaisons, des boucles de
décalage, une multiplication et une addition séparées).

**Le fait.** La table des méthodes de primitives
(`crates/0-base/axle_hir/src/tables/primitive_methods.rs`) offre, pour les nombres : `sqrt`,
`cbrt`, `pow`, `exp`, les logarithmes, la trigonométrie, `floor`, `ceil`, `trunc`, `round`,
les trois conversions `…ToInt`, `abs`, `sign`, `min`, `max`, et les prédicats `isNaN`,
`isFinite`, `isInfinite`. Elle n'a pas :

| Manque | Intrinsèque LLVM | Instruction x86 |
|---|---|---|
| `a.mulAdd(b, c)` / `fma` | `llvm.fmuladd`, `llvm.fma` | `vfmadd` (niveau v3) |
| `x.copySign(y)` | `llvm.copysign` | `andps` / `orps` |
| `x.clamp(lo, hi)`, `saturate` | `llvm.maxnum` + `llvm.minnum` | `maxss` + `minss` |
| `x.fract()`, `x.mod(y)` | `llvm.floor`, `frem` | `roundss` + `subss` |
| `x.powi(n)` | `llvm.powi` | des multiplications |
| `x.exp2()`, `hypot` en méthode | `llvm.exp2` | |
| `n.countOnes()` | `llvm.ctpop` | `popcnt` |
| `n.leadingZeros()`, `trailingZeros()` | `llvm.ctlz`, `llvm.cttz` | `lzcnt`, `tzcnt` |
| `n.rotateLeft(k)`, `rotateRight(k)` | `llvm.fshl`, `llvm.fshr` | `rol`, `ror` |
| `n.byteSwap()` | `llvm.bswap` | `bswap` |
| `a.addSaturating(b)`, `subSaturating` | `llvm.sadd.sat`, `llvm.uadd.sat` | `paddsw` en vecteur |

Les bancs le montrent en creux : `minf`, `maxf`, `clampi`, `lerp`, `ifloor` y sont des fonctions
utilisateur, et `ifloor` coûte cinq instructions là où `x.floor()` suivi d'une conversion en
coûte deux. LLVM reconnaît parfois l'idiome (15 `llvm.umin`, 12 `llvm.smax`, 10 `llvm.abs`,
4 `llvm.ctpop` apparaissent à `-O3`), pas toujours, et jamais à `-O0`.

**Fait manquant.** Les méthodes, abaissées en intrinsèques par la table de sema
(`IntrinsicLowering`), avec une plage sur le résultat de `clamp` / `saturate` (ce que demande
§546).

**Garde.** Un test d'IR par méthode : l'intrinsèque attendue est dans le module, à `-O0` compris.

**Dépendances.** §546, §570.

### 577. `@float(fast)` n'active pas les estimations de réciproque : `x / sqrt(y)` reste une racine et une division 🟡

**Coût** 🟡 (la normalisation d'un vecteur ou d'un quaternion, par élément).

**Le fait.** Une fonction annotée `@float(fast)` reçoit bien les drapeaux `fast` (une réduction
`s = s + a[i] * a[i]` y est vectorisée, ce qu'elle n'est pas sous `contract`). Mais
`b[i] = a[i] / (a[i] * a[i] + 1.0).sqrt()` garde `llvm.sqrt.f32` suivi d'un `fdiv fast` : la
fonction ne porte pas l'attribut `reciprocal-estimates`, sans lequel LLVM n'emploie ni
`rsqrtps` ni `rcpps` avec leur pas de Newton, même quand les drapeaux l'y autorisent.

Second écart dans la même boucle : l'appel porte `contract`, pas `fast`
(`tail call contract float @llvm.sqrt.f32`). La méthode vient de la stdlib, compilée sous
`contract`, et garde ses drapeaux une fois repliée dans un appelant `fast`. La boucle de
normalisation n'est d'ailleurs pas vectorisée (trois `llvm.sqrt.f32` scalaires).

**Fait manquant.** (1) L'attribut de fonction qui autorise les estimations (racine inverse et
division, scalaire et vectoriel) sur une fonction `@float(fast)` ; (2) les drapeaux de
l'appelant sur une méthode mathématique abaissée en intrinsèque, au lieu de ceux du module qui
la définit.

**Ce qui bloque.** L'estimation suivie d'un pas de Newton n'est pas correctement arrondie ; c'est
exactement ce que `@float(fast)` annonce, mais il faut le dire dans sa page.

**Garde.** Un test d'assembleur : la boucle de normalisation sous `@float(fast)` contient
`rsqrtps` et aucun `sqrtps` ni `divps`.

**Dépendances.** §317.

### 578. `cbrt` est un appel libm scalaire qui bloque la vectorisation de sa boucle 🟢

**Coût** 🟢 (rare en pratique ; le coût est celui de la boucle entière qui reste scalaire).

**Le fait.** La sonde `a[i].cbrt()` garde un `call cbrt` (ou `cbrtf`) dans une boucle scalaire
aux deux largeurs. LLVM n'a pas d'intrinsèque pour
la racine cubique, donc rien ne la vectorise. `math::sinCos` reste deux appels (`sin` puis
`cos`), ce que `optimisations.md` 5.7 note déjà.

**Fait manquant.** Un noyau `cbrt` (scalaire et vectoriel) dans la famille de §574, et
`llvm.sincos` pour la paire.

**Garde.** Un test d'IR : la boucle de `a[i].cbrt()` est vectorisée.

**Dépendances.** §574.

---

### 643. Un indice `base + i` dont `base` ne bouge pas dans la boucle est pris pour un accès dispersé 🟡

**Coût** 🟡 (taille de code et temps de compilation ; aucune erreur de résultat).

**Le fait.** `axle_hir_facts::place::index::classify` répond `Scattered` pour tout local
qui n'est pas le compteur. Un local déclaré avant la boucle et jamais écrit dedans ne
bouge pourtant pas : `level[row + lx]` avec `row` calculé au-dessus est un parcours
séquentiel. La boucle reçoit `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` alors que rien n'est
dispersé.

```axle
let row : i32 = base * 16;
for (lx of 0..16) {
    out[cell + lx] = level[row + lx];
}
```

**Repro.** `axle build f.axle -O1 --emit=llvm-raw` : la boucle porte
`llvm.loop.unroll.count`, `i32 8`.

**Fait manquant.** L'ensemble des locaux que le corps écrit ou déclare. Un local hors de
cet ensemble est `Invariant`. `hir_passes/loops/licm/invariance.rs` (`LoopDeps`) et
`hir_analyses/arithmetic/loop_invariant_divisor.rs` (`assigned_locals`) calculent déjà
cet ensemble, chacun pour soi.

**Où.** `crates/2-sema/axle_hir_facts/src/place/index.rs`, lu par
`hir_analyses/loops/loop_unroll/random_access.rs` et
`hir_passes/loops/gather_prefetch/recognise.rs`.

**Garde.** Un test d'IR à côté de `gather_unroll_boost_ir.rs` : une boucle `base + i`
ne porte pas le facteur, et la boucle d'histogramme le garde.

---

### 644. Presque toutes les fonctions portent `inlinehint` : l'IR double à `-O2` par repli 🟡

**Coût** 🟡 (temps de `llvm-opt` et d'`obj-emit`, taille du binaire).

**Le fait.** Sur un gros programme, 2149 fonctions sur 2529 portent `inlinehint` dans
l'IR brut. Le seuil `INLINE_HINT_STMT_THRESHOLD` (taille étendue d'au plus 32
instructions) couvre la quasi-totalité des fonctions, donc l'indication ne distingue
plus rien : elle relève le seuil de l'inliner de LLVM partout.

| | Fonctions | Instructions |
|---|---|---|
| IR brut | 2529 | ~179 000 |
| IR après `-O2` | 529 | ~203 000 |

Les plus gros corps après repli sont des constructeurs et des routines de démarrage de
4 000 à 8 000 instructions.

**Repro.** `axle build -O2 --emit=llvm-raw` puis compter les `attributes` qui portent
`inlinehint` ; `--emit=llvm` et trier les fonctions par nombre d'instructions.

**Fait manquant.** Une indication réservée aux corps qui gagnent à être repliés (petits,
ou appelés d'un seul site), et rien sur les autres. À mesurer sur les benchs avant de
changer le seuil : le repli est aussi ce qui fait disparaître les accesseurs.

**Où.** `crates/2-sema/axle_sema/src/hir_analyses/dispatch/inline_decision.rs`,
`axle_common::limits::INLINE_HINT_STMT_THRESHOLD`.

**Docs.** `.claude/docs/sema/analyses/tail-call-inline.md`.

**Garde.** Les planchers de `ir_floor_table.rs` et les temps d'exécution des benchs.

## §668 à §672 — L'arène dès qu'elle est sûre

Un jeu entier (`ludax/games/blockland`) n'émet aucune allocation d'arène à `-O1` ni à
`-O3`. La conception, les règles à relâcher, celles à garder et la preuve de chaque phase
sont dans [`audit/proposals/memory/arena-placement.md`](../audit/proposals/memory/arena-placement.md).

| id | Phase | Garde |
|---|---|---|
| `§668` | base : un local d'arène ne reçoit aucune libération ; une fermeture qui capture un local d'arène le fait fuir ; dérives de doc | test sema de la libération, échantillon de la capture |
| `§669` | la position d'appel qui prête (`OwnershipFacts::lends_arg`) ne disqualifie ni une boucle d'arène, ni un tableau de trame | tests `loop_arena_scope` et `frame_confinement`, chacun avec son contrôle qui garde |
| `§671` | un finaliseur par tableau d'arène dont les éléments se libèrent ; il copie le parcours de libération des éléments (case écrasée, `dyn Trait[]`), et `element_reclaim` / `reclaim_proof` refusent un tampon d'arène | échantillon qui compte les `drop()` des éléments |
| `§672` | un conteneur d'arène construit par un appel de constructeur (ni inliné ni à enfants feuilles) garde ses enfants possédés dans l'arène ; le cas inliné est fait (`escape/owned_arena.rs`) | test `escape/owned_arena`, échantillon équilibré |

**Coût** : 🔴 sur tout code qui alloue des temporaires dans une boucle.

## §674 — Un petit objet rendu puis libéré par l'appelant passe par le tas

`McWorld.update` (`ludax/games/blockland`) rend un `McStreamReport` frais que l'appelant lit puis
libère : un `malloc` et un `free` par image. Ce n'est pas de l'arène, la valeur sort de la
fonction qui la crée ; c'est un placement dans la trame de l'appelant (case de retour, `sret`).

**Garde** : un test IR où l'appel n'émet ni `malloc` ni `free` pour le résultat, et un échantillon
équilibré.

**Coût** : 🟡 par appel dans une boucle d'image.

## §798 à §803 — Ce que la lecture HIR/IR de blockland a laissé après l'élargissement de `factory_inline`

Relevé sur `ludax/games/blockland` à `-O0`, `-O1` et `-O3`. Chaque ligne a son essai de reproduction
et la garde qui la tiendrait ; aucune n'est corrigée.

| id | Sujet | Reproduction | Garde |
|---|---|---|---|
| `§798` | `-O1` n'exécute pas `default<O1>` : `OptLevel::pass_pipeline_spec` (`axle_codegen/src/config.rs`) est une liste de six passes (`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`) sans passe de boucle ni `instcombine` après l'inlining. La paire `malloc` / `free` d'une usine appelée en boucle y survit, que `opt -passes='default<O1>'` retire. Le spec sert d'instrument de mesure aux gardes de sema : l'élargir, ou le remplacer, redéfinit ce qu'elles prouvent. | une boucle `let g = factory.at(x, y, z)` dont l'objet ne s'échappe pas, construite à `-O1` : un `call @malloc` reste | un plancher IR `-O1` sans `call @malloc` pour cette boucle, relu après chaque changement du spec |
| `§799` | Les chargements de l'en-tête de longueur d'un tableau (`idx.len`, `mem/index/length.rs`) ne portent aucun `!tbaa` : le chargement tagué ne peut pas être déplacé au-dessus des écritures d'éléments, et l'optimiseur versionne la boucle à l'exécution (`vector.memcheck`). Chaque écriture de l'en-tête (`new_array`, `resize`, la copie du `realloc`) doit recevoir le même tag, sinon le tag est un miscompile. | une boucle d'écriture `u16[]` qui relit sa longueur : un bloc `vector.memcheck` au `-O3` | un test IR sans `vector.memcheck` sur cette boucle, plus un échantillon qui agrandit un tableau et relit l'en-tête |
| `§800` | Toute libération d'un tableau dynamique passe par `__axle_runtime_huge_free` (`alloc/array_free.rs`, `free_dynamic_array_buffer`), parce qu'un tampon peut migrer vers un mapping par `__axle_runtime_buffer_realloc`. Un local indexé seulement, jamais ré-lié ni agrandi, ne change pas de palier et appellerait `free`. À confirmer d'abord qu'aucun `new T[n]` à compte non constant ne prend `HugeAlloc` à l'exécution. | `new i8[n]` libéré en fin de portée : `call @__axle_runtime_huge_free` | un test sur `classify_constant_libc_buffer` pour le compte dynamique avec `index_only`, et un échantillon qui agrandit le tampon et garde la voie par type |
| `§801` | La preuve `unzeroed_alloc` atteint-elle `DataText.fromBytes` (`new i8[n]` rempli par `raw[i] = b.get(from + i) as i8`) ? La valeur de remplissage est un appel et un cast. Non vérifié. | `for (i of 0..n) raw[i] = g(i) as i8;` après `new i8[n]` : le `calloc` garde-t-il son zéro ? | un test `unzeroed_alloc` sur ce remplissage |
| `§802` | Un appel dont le résultat n'est pas lié par un `let` (`f(..).m()`, un argument, un receveur) n'est pas ouvert par `factory_inline` : il faut un temporaire où poser l'objet, et l'ordre d'évaluation des autres opérandes de l'instruction doit être prouvé. | `let n = Maker::fresh(3).v;` : l'appel reste | un test sema où l'appel devient un `StackAlloc` lié à un temporaire |
| `§803` | `McWorld.update` rend un rapport que `settle` écarte : une usine ne s'ouvre pas (corps de dix-neuf instructions, objet passé `mut` à trois appels). Il faut un emplacement de retour fourni par l'appelant : un stamp `returns_into_slot` sur la fonction (seul échappement du local possédé : `return local`, autres emplois prêtés), l'appelant alloue en `StackAlloc` et passe l'adresse en paramètre caché, `return local` devient un stockage. L'ABI change dans la `FunctionSig` stampée. À vérifier : qu'aucun appel du corps ne lève, sinon l'emplacement se libère sur l'arête d'exception. Prolonge `§674`. | `let _ = world.update(..)` en boucle : un `malloc(160)` par appel | un test IR sans `malloc` pour le résultat et un échantillon équilibré (`--alloc-stats`) |

## §804 à §817 — Ce que la lecture IR des benchs a laissé

Relevé sur les 68 benchs de `tests/bench/` à `-O0`, `-O1` et `-O3`, avec l'inventaire `--emit=checks` de
chacun. Chaque ligne a sa reproduction et la garde qui la tiendrait ; aucune n'est corrigée.

| id | Sujet | Reproduction | Garde |
|---|---|---|---|
| `§804` | La valeur d'un élément n'a pas d'intervalle à la lecture : un tableau local dont chaque écriture range une valeur bornée (`adj[k] = seed % N`, `iters[i] = n` avec `n ≤ 50`) est relu comme ⊤, et l'accès indexé par cette lecture garde sa borne. Il faut un résumé du contenu par tableau non aliasé (union des valeurs rangées, plus `0` s'il est remis à zéro). | `dijkstra_heap` `dist[v]`, `word_freq_topk`, `lru_cache`, `euler23` `reachable[sum]`, `mandelbrot` `hist[iters[idx]]` : chacun dans `## kept` de son `.checks` | l'entrée disparaît de l'inventaire du bench ; un test `range` sur un tableau rempli de `x & 3` puis relu en index |
| `§805` | Un fait de l'appelant n'atteint pas l'appelé quand il n'est ni une longueur ni un littéral passé en argument : la garde `x - n >= 0 && x + n <= 127` qui précède `boxSum` (l'index est un produit `(y * 129 + z) * 129 + x`, hors de la forme affine), la précondition `a.length >= n` de `sortInPlace`. Les gardes ne tombent qu'après inlining au `-O3`. | `gap_dda` `boxSum` (8), `wake_hops` `sortInPlace` : chacun dans `## kept` de son `.checks` | les entrées de ces fonctions quittent `## kept` ; un test d'interprocédural par forme |
| `§806` | Les tableaux portés par un champ n'ont pas de longueur relue : `self.data` de `StringBuilder` garde un check par chiffre écrit alors que `_reserve(20)` garantit la place (`text.axle` `_writeI64`), et les accès `self.states[i]` de `strmap_intensive` ne posent aucune obligation (`ObligationNeverPosed`). | `int_format` (garde par chiffre au `-O3`) ; `strmap_intensive.checks` : `0 kept` alors que l'IR `-O1` garde 4 traps | un postcondition de `_reserve` lue par `relational` ; l'inventaire compte aussi les gardes de copie (voir `§816`) |
| `§807` | Relations perdues par `relational` : un compteur borné par la garde de sa propre écriture (`na ≤ 26000` dans `euler23`), `left ≤ right` d'une fenêtre glissante, un fait porté par un `let inner : bool = y > 0 && y < H - 1` relu dans une condition, une borne de boucle portée par la sortie `break` (`voxel_dda`). | `euler23` `abundant[a]` (1e8 tours), `sliding_window_distinct` `data[left]`, `display_compose` (12 lectures par pixel), `voxel_dda` `grid[...]` | chaque entrée quitte `## kept` ; un test `relational` par forme |
| `§808` | `srem` reste au `-O1` sur un dividende masqué `& 0x7fffffff`, que le masque rend non négatif. Il faut un stamp de signe sur `ArithBinary` lu par `ops::arith`. | `arraylist_intensive` (3 `srem` au `-O1`) | un test IR `-O1` : `urem` à la place de `srem` |
| `§809` | `-O1` n'ouvre pas les petites fonctions `fastcc` appelées plusieurs fois dans une boucle chaude (`trilinear`, `shBasis`, `Quat.nlerp`) ; leurs gardes et l'appel par valeur restent. Lié à `§798`. | `probe_trilinear` (8 gardes par appel, 6 appels par échantillon), `quat_slerp` | un plancher IR `-O1` sans `call` vers ces fonctions |
| `§810` | `unzeroed_alloc` garde le zéro d'un tampon écrit par un remplissage conditionnel (`iters`), par la table `Entry` fusionnée du rehash de `HashMap` (l'attribut `unzeroed` perdu), par `adj` / `wgt` de `dijkstra_heap`. | `mandelbrot` (51,8 Mo), `hashmap_int` (rehash), `dijkstra_heap` | un test `unzeroed_alloc` par forme et le `memset` / `calloc` absent de l'IR `-O1` |
| `§811` | `HashSet<i64>.add` n'est pas ouvert (`BodyTooLarge`, 47 instructions) dans les boucles chaudes ; `hashStringSeeded` est appelé deux fois par tour pour la même clé (`getOrDefault` puis `put`), son attribut `memory(argmem: read)` empêchant le CSE à travers les écritures. | `set_jaccard` (3 M appels), `graph_bfs_hashset`, `word_freq_topk` | un plancher IR sans `call` vers `add` dans la boucle ; un hash par tour |
| `§812` | `HashMap.put` clone la clé empruntée avant de sonder, et la voie d'écrasement libère la copie aussitôt : une allocation et une copie par `put` sur une clé déjà présente. | `word_freq_topk` (2,8 M écrasements sur 3 M `put`), `hashmap_string` | `--alloc-stats` : allocations égales aux insertions, pas aux appels |
| `§816` | Les gardes des corps précompilés de la stdlib n'entrent pas dans `--emit=checks` : sema ne voit pas ces corps, qui arrivent par le bitcode embarqué, et leurs traps apparaissent dans l'IR de l'appelant après inlining. Les gardes hors `Index` du programme (copie, copie en bloc, precheck, accès mot) y figurent déjà. | `strmap_intensive` : plancher `-O1` de 5 traps, inventaire `0 kept, 0 other guards` ; 4 traps dans `main` viennent de `StringBuilder.appendI32`, le cinquième est `_reserve$tail` | l'inventaire nomme les gardes de la stdlib qu'un bench atteint, et le total rejoint le plancher IR |
| `§817` | Un index prouvé par `relational` ne porte pas les drapeaux d'exactitude qu'un index couvert par un precheck reçoit : `a[i + 1]` dans `for (i of 0..n)` émet `add nuw nsw` quand la boucle a son precheck, et `add` nu quand la longueur et `n` traversent l'appel et prouvent l'accès sans precheck. Le stamp d'exactitude ne lit que la couverture du precheck. | `loop_hoist_index_operand_signs.axle` avec des comptes littéraux au site d'appel (`shifted(a, 15)`) : `%add = add i32 %loop.i.load, 1` au `-O1` brut | `index_exactness_ir` sur une variante dont les comptes sont des littéraux |

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §884 — The ICF section partitioning is gated on Linux, while the `--icf` flag is passed on every non-macOS ELF 🟢

`--icf=safe` (and `--gc-sections`) is emitted for every non-macOS ELF target (`crates/3-codegen/axle_codegen/src/binary/linker/argv.rs`), but the `.text.<name>` section partitioning that ICF and `--gc-sections` need runs only when `effective_target().is_linux()` (`crates/3-codegen/axle_codegen/src/compiler/pipeline.rs:131`). On a non-Linux ELF (FreeBSD, for instance) the user's monomorphised functions stay in one merged `.text`, so ICF folds only what the precompiled stdlib/runtime archives already put in their own sections.

Repro: build a program that instantiates one generic twice for two element types with the same body shape, cross-compile to a non-Linux ELF target, and compare the symbol count with the Linux build.

MISSING FACT: the partitioning is safe on any ELF (it touches functions, never the TLS globals; `post_link.rs` `apply_section_partitioning`), so the gate should be `is_unix() && !is_macos()` (the same set as the flag), or the flag should be restricted to Linux. Either alignment closes the gap.

**Guard**: a link-argv and partitioning test for a non-Linux ELF target, asserting that a per-function section exists whenever `--icf` is passed.
**Where**: `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs` (partitioning gate, `apply_section_partitioning` call), `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs` (`--icf=safe`, `--gc-sections`), `crates/3-codegen/axle_codegen/src/post_link.rs`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_ICF_2026-07-13.md` (S3 gate mismatch) and `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (the same gate, for `--gc-sections`).

### §885 — Read-only constants are not partitioned, so dead stdlib constants survive `--gc-sections` 🟡

`apply_section_partitioning` (`crates/3-codegen/axle_codegen/src/post_link.rs`, `apply_section_partitioning`) gives each defined function its own `.text.<name>` section but leaves every global in the aggregated `.rodata`/`.data`/`.bss`. `--gc-sections` works at section granularity, so an unreferenced constant (a lookup table, a literal of a migrated stdlib module) that shares its `.rodata` with a live constant survives. Partitioning the data by name is not done because a thread-local global (`axle_arena_cursor`, `SHF_TLS`) merged into `.data` with incompatible flags breaks the link (`post_link.rs`, the comment at the partitioning, and its test `post_link.rs` lines 209-244).

Repro: link a program that calls no function of a stdlib module with a constant table; the table is still present in `.rodata` of the executable.

MISSING FACT: partitioning only the read-only, non-thread-local globals (`is_constant()` and not TLS) into `.rodata.<name>`; `.data`, `.bss` and every TLS global stay as they are. Read-only constants never carry `SHF_TLS`, so the hazard does not reach them.

**Guard**: a `post_link` test that a non-TLS constant is placed in `.rodata.<name>` while the TLS cursor stays out of it; a link test that the unreferenced stdlib table is absent from the executable's sections.
**Where**: `crates/3-codegen/axle_codegen/src/post_link.rs` (`apply_section_partitioning`, its test module).
**Size**: M
**Source**: `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (S2 "no data-section").

### §886 — `main` keeps default visibility, so it is exported in `.dynsym` 🟢

`main` is excluded from internalisation (`post_link.rs`, `internalize_post_link`, and `is_program_entry` in `crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs`), which is correct because the C runtime start-up resolves it. But nothing sets its visibility: no `set_visibility` call exists in `crates/3-codegen`, so the entry point stays in the executable's dynamic symbol table, where only the local `crt` refers to it.

Repro: `readelf --dyn-syms` on a linked executable lists `main`.

MISSING FACT: a `Hidden` visibility on the entry point (`GlobalValue::set_visibility`), which keeps it `External` for the `crt` relocation while removing the dynamic export.

**Guard**: a link test that the executable's `.dynsym` does not contain `main`, and that the object still defines it for the `crt`.
**Where**: `crates/3-codegen/axle_codegen/src/post_link.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs` (`is_program_entry`).
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_SYMBOL_VISIBILITY_2026-07-13.md` (S3).

### §887 — The Rust staticlibs rely on rustc's default function and data sections 🟢

The dead native kernels of `axle_runtime`/`axle_stdlib` (refcount, arena, string) are collected by `--gc-sections` only if rustc emits one section per function and per datum for these crates. Neither `.cargo/config.toml` (only the alias and the `x86_64-pc-windows-msvc` rustflags) nor the root `Cargo.toml` profiles (`lto`, `codegen-units`, `opt-level`) pin `-C function-sections=yes` or `-C data-sections=yes`. A future default change would make the dead native code uncollectable without any signal.

MISSING FACT: the flags pinned explicitly for the four staticlib builds (`.cargo/config.toml` or `RUSTFLAGS` of `crates/4-runtime/axle_runtime` and `crates/5-stdlib/axle_stdlib`), or the dependency documented in the codegen doc.

**Guard**: a watchdog (`tools/watchdogs/check_*.sh`) that fails when a staticlib build loses `function-sections`, with a fixture that omits the flag and must be rejected.
**Where**: `.cargo/config.toml`, `Cargo.toml` (profiles), `crates/4-runtime/axle_runtime/Cargo.toml` (`crate-type`).
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (S3 native dependence).

### §888 — No observability for what `--gc-sections` removes 🟢

Nothing lets an auditor see which sections the linker drops: there is no switch that adds `-Wl,--print-gc-sections`, while the environment sentinel `AXLE_DEBUG_INFO` (`crates/3-codegen/axle_codegen/src/binary/linker/flags.rs`, read by `crates/3-codegen/axle_codegen/src/binary/linker.rs`) already switches link options for debugging. Without it, a size gain is measured only by diffing binary sizes.

MISSING FACT: an environment sentinel (for example `AXLE_PRINT_GC_SECTIONS`) that adds `-Wl,--print-gc-sections` to the link argv, off by default.

**Guard**: an argv unit test that the sentinel adds the flag and that the default argv is unchanged.
**Where**: `crates/3-codegen/axle_codegen/src/binary/linker/flags.rs`, `crates/3-codegen/axle_codegen/src/binary/linker.rs`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (S4 observability).

### §891 — A `match` arm carries no branch weight, so its cold arms are laid out as likely 🟡

`match_expr` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs`) emits each arm's test as a plain `cond_br` (`cond_br(matches, on_match_bb, next_bb)`, and a second one for a guard), and the file does not import `branch_weights`. An `if` already gets `UserColdArm` from the `cold_if_arms` set that sema stamps (`crates/3-codegen/axle_codegen/src/hir_codegen/stmt/if_stmt.rs`); no stamp reaches a `match` arm, because `cold_if_arms` is keyed on `if` statement ids. A `match` with a dominant arm and rare error arms (token dispatch, an enum with an error variant) therefore lays out each test as 50/50.

Repro: a `match tok { Number => …, Identifier => …, Error => throw … }` in a loop; `axle build --emit=llvm` shows no `!prof` on the `cond_br` of the `Error` arm.

MISSING FACT: a sema bit "this arm is cold" (an arm that throws, or calls a `cold` function on every path), keyed by the arm rather than by the `if` statement id, which codegen reads to call `attach(UserColdArm)`. As a stop-gap, a non-exhaustive guard arm is cold by construction.

**Guard**: an IR test that a `match` arm which throws carries `!prof` with the cold weight, and that a non-cold arm carries none.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs`, `crates/3-codegen/axle_codegen/src/optimization/metadata/branch_weights.rs` (`BranchProfile::UserColdArm`), `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/if_stmt.rs` (the pattern to copy), `crates/2-sema/axle_sema` (the stamp, beside `cold_if_arms`).
**Size**: M
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_BRANCH_WEIGHTS_2026-07-13.md` (S2).

### §892 — The refcount null-skip branch is not weighted 🟢

`emit_refcount_inc_ptr` and its decrement twin (`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/refcount/mod.rs`) emit `cond_br(is_null, cont_bb, do_bb)` for a `MaybeNull` pointer without a `NullCheck` profile; the field read (`mem/field.rs`) and the control-flow narrowing (`expr/control.rs`) already attach the same predicate with `attach_flipped(NullCheck)`. Shared pointers that are not proven non-null therefore keep an equiprobable skip branch on their hot clone and drop path.

MISSING FACT: none: the predicate and the helper exist. The change is one `attach_flipped(cg.context, br, NullCheck)` on each of the two branches.

**Guard**: an IR test that the refcount null-skip carries the `NullCheck` profile, and that a `NonNull` pointer still emits no branch.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/refcount/mod.rs` (`emit_refcount_inc_ptr`, the decrement), `crates/3-codegen/axle_codegen/src/optimization/metadata/branch_weights.rs`.
**Size**: S
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_BRANCH_WEIGHTS_2026-07-13.md` (S3 refcount).

### §893 — The `switch` of the enum drop and of the trait dispatch carries no weight (deferred) 🟢

The two `switch` instructions that LLVM receives (`stmt/drop_enum.rs` and `expr/trait_dispatch.rs`) carry no profile, and `branch_weights` has no helper for a `switch`. A default block that is almost always unreachable, or an enum whose first variant dominates, lays out the rare cases as likely. Weighting them needs a per-variant frequency that sema does not compute yet.

**Guard**: an IR test of the weighted `switch` once a frequency fact exists.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/drop_enum.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs`, `crates/3-codegen/axle_codegen/src/optimization/metadata/branch_weights.rs`.
**Size**: M
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_BRANCH_WEIGHTS_2026-07-13.md` (S3 switch, deferred).

### §894 — A `tail` call is not a guarantee: mutual tail recursion grows the stack on every backend level 🟠

Direct calls in tail position are marked `tail` from the sema stamp (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs`, `set_tail_call(true)` when `effect.tail_position` is `Tail`). LLVM honours the `tail` marker only for sibling calls (same prototype and types); a call between functions of different signatures (mutual recursion `f`→`g`→`f` with distinct arities) keeps its frame at every level. `musttail` appears only in a comment in the same file ("the strict `musttail` form is left for a later pass that can verify ABI match"), and the middle-end `tailcallelim` is not in the `-O0`/`-O1` pipeline (`crates/3-codegen/axle_codegen/src/config.rs`, `OptLevel::pass_pipeline_spec`).

Repro: `fn even(n : i64) : bool { if n == 0 { return true; } return odd(n - 1); }` with `odd` the mirror; at depth 10^7 the program overflows its stack under `-O0`/`-O1`, and the audit states that it passes at `-O2`, which was not re-run here (to be confirmed by running it).

MISSING FACT: a sema fact "the callee's ABI is compatible with the caller's for `musttail`" (same return and argument types and calling convention), which codegen reads to emit `musttail` (or enables `tailcallopt` on the target machine for the internal functions that are already `fastcc`).

**Guard**: a `compile_pass` sample whose mutual recursion runs at depth 10^7 at `-O0` and `-O1` (exits with the expected value, no stack overflow); an IR test that a `musttail` call is emitted for a compatible pair and that an incompatible pair is refused.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs` (the `tail` marking), `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/call_conv.rs` (`fastcc`), `crates/3-codegen/axle_codegen/src/config.rs` (pass spec), `crates/2-sema/axle_sema/src/hir_analyses/call_effects.rs` (the new fact).
**Size**: L
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_TAILCALL_2026-07-13.md` (S2 `musttail`, S3 `tailcallelim`). Adjacent: perf §5.8 covers the HIR-side self/mutual TRE, a different mechanism.

### §895 — Indirect calls in tail position are never marked `tail` 🟢

`lower_indirect_call` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs`) reads the call's `CallEffect` only for the argument proofs and the post-call unwind check; the call site it builds never consults `tail_position`, whereas the direct path sets `tail`. A call through a function value or a closure in tail position therefore always keeps its frame, even when it is a sibling call LLVM could eliminate. The fact already exists on the node, so the change is pure application parity with the direct path.

MISSING FACT: none (the `tail_position` stamp exists); the change reads it on the indirect path and calls `set_tail_call(true)` on the indirect call site.

**Guard**: an IR test that a tail-position closure call carries `tail` and that a non-tail one does not.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs` (`lower_indirect_call`, the direct path for comparison).
**Size**: S
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_TAILCALL_2026-07-13.md` (S2 indirect calls).

### §930 — Inline: a purity gate on the arguments of a substituted call 🟡

The HIR inliner (`inline_trivial`) splices a callee's single return expression only when every argument is a pure arithmetic leaf. The open part is the finer gate: a read-only argument that is used once could be substituted without a temporary, which the current check refuses. The gain is sema-upstream only, because LLVM's `AlwaysInliner` already inlines the small bodies from `-O1`, so the benefit lies in making the inlined form visible to `licm`, `cse` and `peephole_cleanup`.

There is no wrong result to reproduce. The repro is a measurement: a getter-heavy loop built with `--emit=llvm` and `axle bench`, before and after the change. The change must be measured before it is kept.

**Guard**: an `inline_trivial` unit test asserting that a read-only, single-use argument is substituted, next to the existing negative half `test_inline_trivial_struct_reader_with_impure_argument_keeps_its_call`, which must stay green.

**Where**: `crates/2-sema/axle_sema/src/hir_passes/dispatch/inline_trivial/mod.rs` (`try_inline_call`, the argument check); `crates/2-sema/axle_sema/src/hir_analyses/dispatch/inline_decision.rs`.

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_INLINE_TRE_2026-07-10.md` (finding P2-c).

### §931 — Auto-vectorisation: strided and gather accesses need a gather vector op 🟠

Loops whose accesses are strided (`samples[16 * position + lane]`) or indirect (an index array) are refused by `auto_vectorize`, because `VectorOp` has no gather, and `build_vec` has no arm for a non-unit stride. The refusal is correct; the missing piece is the operation, not the legality.

Repro: a loop reading `a[idx[i]]` (or `a[16 * i]`) and summing into an integer accumulator stays scalar under `axle build --emit=llvm`, while the same loop over `a[i]` is vectorised.

**Guard**: an IR test in `axle_cli` (or a sema test of `auto_vectorize`) asserting the gather loop vectorises once the op exists, and an `axle_sema` test asserting the index-bounds precondition is still required on the index vector.

**Where**: `crates/0-base/axle_hir/src/expr/vector_op.rs` (`VectorOp`); `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/` (`build_vec`, `legality.rs`); the codegen lowering of `VectorOp` under `crates/3-codegen/axle_codegen/src/hir_codegen/`.

**Size**: L

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_AUTOVEC_2026-07-10.md` (finding P3-b).

### §932 — Auto-vectorisation: widening lane-wise conversions need a conversion vector op 🟠

A map whose lanes change width (`i8` to `i32`, `f32` to `f64`) is refused by `auto_vectorize`, since no `VectorOp` converts lanes. Refusing is correct; the operation is missing.

Repro: `for (i of 0..n) out[i] = src[i] as i32;` over an `i8` array stays scalar under `--emit=llvm`.

**Guard**: an IR test asserting the widening map vectorises once the conversion exists, and a legality test asserting the lane count follows `select_lanes` for the widened element.

**Where**: `crates/0-base/axle_hir/src/expr/vector_op.rs`; `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/` (`build_vec`, `legality::select_lanes`); the codegen lowering under `crates/3-codegen/axle_codegen/src/hir_codegen/`.

**Size**: L

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_AUTOVEC_2026-07-10.md` (finding P3-c).

### §933 — Array fill: the `ArrayFill` statement has no `lower_mode`, so every fill lowers the same way 🟢

`HirArrayCopyStmt` carries `lower_mode: ArrayBulkMode` (the choice between the runtime intrinsic and an inline form), but `HirArrayFillStmt` does not. Every `ArrayFill` therefore lowers through the same codegen path, and a fill cannot ask for the inline `memset` form that a small constant count would prefer.

Repro: a constant-count fill (`for (i of 0..16) buf[i] = 0;` over a byte array) emits the same call to the runtime `memset` as a runtime-count fill; no inline form is available to choose.

**Guard**: a sema test asserting `HirArrayFillStmt` carries the mode chosen by `pick_bulk_mode` as it does for `HirArrayCopyStmt`, and an IR test asserting the constant-count fill lowers inline.

**Where**: `crates/0-base/axle_hir/src/stmt/payloads/arrays.rs` (`HirArrayFillStmt`); `crates/2-sema/axle_sema/src/hir_passes/idioms/array_idioms/recognise.rs` (`pick_bulk_mode`); `crates/3-codegen/axle_codegen/src/hir_codegen/loops/idiom.rs` (the fill lowering).

**Size**: S

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ARRAY_IDIOMS_2026-07-10.md` (finding P3-b).

### §934 — Array copy: a parameter-to-parameter copy is never `memcpy`, because the alias map does not read the `noalias` fact 🟡

`array_idioms` emits `memcpy` only on a proven non-overlap. Two array parameters are classified `Origin::Unknown` in `AliasMap`, so `provably_distinct` returns `false` and the copy stays a loop, even when both parameters carry the `noalias` fact that sema stamps on parameters (`binding.rs:126-150`). The guard is right; the read is missing.

Repro: `fn f(dst : i32[], src : i32[], n : i32) { for (i of 0..n) dst[i] = src[i]; }` keeps the element loop under `--emit=llvm`; a call site that proves distinct buffers does not change this.

**Guard**: a sema test of `array_idioms` asserting that two parameters carrying the `noalias` fact are provably distinct and yield `ArrayCopy`; the existing `ArrayCopy`-refusal test for two possibly aliased parameters must stay green.

**Where**: `crates/2-sema/axle_sema/src/hir_passes/idioms/array_idioms/alias.rs` (`Origin`, `AliasMap`, `provably_distinct`); the parameter fact in `crates/0-base/axle_hir/src/program/model/binding.rs`.

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ARRAY_IDIOMS_2026-07-10.md` (finding P1-c).

### §935 — Allocation tiers: an arena allocation whose container is stack-promotable never reaches the stack 🟠

The stack collector (`EscapeCollector`) marks every value entering an aggregate as escaping, with no tracking of the container's lifetime. The arena walker (`FrameWalker`) tracks it through `held_by_alloc` and `held_by_local`. The stack pass runs before the arena pass, so an allocation owned by a stack-promotable container is placed at best in the arena. A literal merge of the two escape fixpoints was refused (NO-GO in `.claude/ideas/alloc-routing-f2-unify-design.md`); the bounded alternative keeps the two fixpoints and generalises `owned_stack` to read `held_by_alloc` read-only.

Repro: a container built in a frame and holding a `new Child(...)` that is not returned: the child stays on the arena tier, where the same child owned by a stack-promotable inlined container should be a stack slot.

**Guard**: a sema test in `escape/` asserting that an owned child of an inlined stack container is promoted to the stack, and the existing test that keeps the child of an escaping container on the heap must stay green.

**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/escape/owned_stack.rs`; `crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/frame_escape/walker.rs` (`held_by_alloc`, read-only); `crates/2-sema/axle_sema/src/hir_passes/memory/escape/mod.rs` (the stage order).

**Size**: L

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` (finding F2).

### §936 — Allocation tiers: `ArrayRepeat` with a non-byte-replicable fill cannot take the stack path 🟡

The stack path of an array repeat only emits a `memset`, so a fill whose value is not byte-replicable (an `i32` filled with `42`) keeps the heap tier. Sema can stamp `StackAlloca` on such a fill only once the array lowering can fill another way; the guard `byte_replicable_fill_byte` exists so that sema and codegen agree on it.

Repro: `let a = i32[16]` filled with `42` through a repeat literal stays on the heap under `axle build --alloc-stats`, while the same count filled with `0` is a stack slot.

**Guard**: a sema test asserting the non-byte-replicable repeat is routed to the stack once the lowering exists, and the existing test that refuses the stack for a non-byte-replicable value must stay green until then.

**Where**: `crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/strategy.rs` (`byte_replicable_fill_byte`, `decide_new_array`); `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/repeat.rs`.

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` (finding F6).

### §937 — Allocation tiers: the arena pass skips lambda bodies because their capture set is opaque 🟡

A lambda is an opaque value: its body lives outside the frame, so any value that may be captured must stay on the heap. Promoting an allocation captured by a lambda needs a real capture analysis of the lambda body (`HirLambda`), which does not exist today; the arena pass therefore refuses every lambda-captured allocation.

Repro: `let p = new Point(1, 2); let f = |x| p.x + x;` keeps `p` on the heap under `--alloc-stats`, although `p` never leaves the frame.

**Guard**: a sema test that promotes `p` once the capture analysis exists, and the existing test that keeps a value captured by an escaping closure on the heap must stay green.

**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/` (the walker and its capture handling); `crates/0-base/axle_hir/src/program/model/lambda.rs` (the lambda body).

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` (finding F8).

### §938 — Trait dispatch: a `switch` over the receiver's type tag where a per-trait vtable array would do 🟢

Trait dispatch is a `switch` on the `__type_id` word of the receiver, emitted once per `(trait, method)` in the synthesised dispatcher. The rows it switches on (`HirProgram::trait_dispatch_rows`) already carry the concrete function per `(trait, class)` and method. A constant global `[fn-ptr × M]` per `(trait, class)` would replace the comparisons; the gain is bounded (the cost grows with implementers × methods, not with call sites). The tag is a sparse 32-bit FNV hash, so a tag-indexed array has no size: the keying must be chosen first (a probe, or a vtable pointer in the object header, which is an ABI change). The plan is in `.claude/audit/proposals/codegen/trait-global-vtables.md` (commit A emits the globals unused, commit B switches the dispatcher to them).

Repro: none needed for correctness; a measurement is the first step: a method call through a trait with many implementers in a hot loop, `--emit=llvm` before and after commit B.

**Guard**: `crates/6-tools/axle_cli/tests/integration/trait_dispatch_poll_ir.rs` (the IR-text guard on this path) and the samples `tests/samples/compile_pass/generics/dyn_trait_dispatch.axle` and `dyn_trait_array_dispatch.axle`, which keep their exit codes; an unknown tag and a null slot must still take the `axle_panic_msg` abort.

**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs`; a new `crates/3-codegen/axle_codegen/src/hir_codegen/vtables.rs`; the rows of `crates/2-sema/axle_sema/src/hir_analyses/dispatch/trait_dispatch_rows.rs`.

**Size**: M

**Source**: `.claude/audit/proposals/codegen/trait-global-vtables.md`.

### §939 — For-of over a nullable range is rejected by a shape test that peels nothing 🟢

`check_for_of_iterable` matches the iterable's type against `HirType::Range` directly, so a `Nullable<Range<T>>` iterable is refused with `for_of_non_range_iterable` (E0517), while the other checks peel `Nullable` first. The fix peels the wrapper with `HirType::peel_nullable()`, but only if the null case is proven unreachable downstream: if the range is not null-checked independently, the reject must stay. This is the lowest-priority hardening of its plan.

Repro: `let r : Range<i32>? = …; for (i of r) { … }` is refused with E0517 although the null-narrowing rules would let the body run.

**Guard**: a sema test beside `for_of_range_iterable_is_silent` (`hir_checks/types/range_check.rs`) with a `Nullable(Range(I32))` iterable asserting the chosen behaviour, and a `compile_fail` sample that keeps the reject when no narrowing proof exists.

**Where**: `crates/2-sema/axle_sema/src/hir_checks/types/range_check.rs` (`check_for_of_iterable`); `crates/0-base/axle_hir/src/ty/peel.rs` (`peel_nullable`).

**Size**: S

**Source**: `.claude/audit/proposals/codegen/coverage-gap-hardening.md` (item B2).

### §940 — Array element storage: a debug-only guard that the storage type agrees with the HIR mapping 🟢

`narrow_to_hir` and `widen_to_storage` special-case only `Bool` and pass every other type through, assuming the element storage type equals the natural HIR mapping. This holds today (`Char` is stored as `i32`), but a future narrowing (for example `Char` to `i16`) would corrupt array element reads and writes silently. A `debug_assert!` in the non-`Bool` branch, comparing `array_elem_storage_type(target)` with `map(target)`, turns that into a loud failure in debug builds and tests, at no cost in release.

Repro: change the storage of one element type in `array_elem_storage_type` without the HIR mapping: no test fails today, and the element reads are corrupted.

**Guard**: a debug test that makes the assertion fire for a deliberately mismatched storage type, red until the assertion is written.

**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/types/array_storage.rs` (`narrow_to_hir`, `widen_to_storage`); `crates/3-codegen/axle_codegen/src/hir_codegen/types/table.rs` (`array_elem_storage_type`).

**Size**: S

**Source**: `.claude/audit/proposals/codegen/coverage-gap-hardening.md` (item B3).

### §953 — Arena chunks have a fixed 64 KiB size: a scope above it makes a cascade of chunk allocations 🟡

Every arena chunk is `CHUNK_SIZE = 64 KiB`, so a scope whose live data exceeds that makes one slow-path round and one system allocation per 64 KiB, with no geometric growth. The number of allocation calls is linear in the scope's working set, where a doubling chunk size would make it logarithmic. The tail left unused at each chunk join is also abandoned (up to nearly 64 KiB), which compounds the cost. The obstacle is in the runtime: `axle_arena_mark` does not encode the active chunk's size, and `CHUNK_SIZE` is written into `*out_end` in the slow path and in `reset_to_mark`.

Repro: a loop building a request-scoped graph of about 512 KiB of small objects in an arena scope, timed under `axle bench` with the allocation counter (`--alloc-stats`): the number of chunk allocations grows with the size rather than with its logarithm.

**Guard**: the existing arena tests (`mem/arena/tests/chunks.rs`, `marks.rs`) and `test_reset_to_mark_writes_offset_end_not_address` (`mem/arena/mod.rs`) stay green; a new test that a chunk allocated after the first one has the doubled size, and that a mark taken on a large chunk resets to the right end.

**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/bump.rs` (`axle_arena_alloc_slow`); `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs` (`axle_arena_mark`, `reset_to_mark`); `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs`.

**Size**: M

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_ARENA_GROWTH_2026-07-13.md` (finding S2, and the join-tail lever of S3).

### §954 — The arena freelist keeps at most 8 chunks: a loop over a larger scope re-allocates the excess every iteration 🟢

`MAX_FREELIST_CHUNKS = 8` protects against an unbounded freelist (an anti-leak choice documented in the runtime). A scope with more than 512 KiB live that is reset in a tight loop therefore returns the excess chunks to the system and re-allocates them at the next iteration. The cap could be adaptive: a high-water mark of the recent peak, with a higher absolute ceiling, so that a stable scope recycles its whole working set without pinning a one-off peak.

Repro: a loop `arena { … 700 KiB … } reset` run under `axle bench`: the chunk allocations per iteration are about the excess over 8 chunks, not zero.

**Guard**: a runtime test asserting that after a reset the freelist holds the peak of the last iteration up to the ceiling, and that a single large peak does not stay pinned beyond it.

**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs` (`MAX_FREELIST_CHUNKS`); `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs` (`axle_arena_reset`, `axle_arena_reset_to_mark`).

**Size**: S

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_ARENA_GROWTH_2026-07-13.md` (finding S3, freelist cap).

### §955 — The arena aligns every object to 16 bytes: a per-type alignment needs a sema fact, which does not exist 🟢

`ALIGN = 16` is applied to every arena allocation, so a one-byte object consumes sixteen bytes of cursor. A per-type alignment (`align_of<T>`) would be the clean fix, but the alignment of each object must be stamped on the HIR and read by codegen to emit the right mask; today the mask is a constant in the inlined fast path. Cost and benefit are unfavourable for the common case, which is why this is a lead, not a fix.

Repro: a scope allocating a flood of `{tag: i8}` nodes: each node occupies 16 bytes of the chunk; the same scope with a 1-byte alignment would fit sixteen times as many nodes per chunk.

**Guard**: the existing `abi_align_matches` test pins the runtime constant to `axle_common::abi::symbol::ARENA_ALIGN` and must stay green until the sema fact replaces it; a sema test asserting the stamp once it exists.

**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs` (`ALIGN`, `align_up`); `crates/0-base/axle_hir/src/` (the alignment stamp to add); the codegen mask in `crates/3-codegen/axle_codegen/src/hir_codegen/`.

**Size**: M

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_ARENA_GROWTH_2026-07-13.md` (finding S3, `ALIGN = 16`).

### §956 — `synchronized` re-entrance pays the registry round trip; the lock word should live in the object 🟡

The runtime `synchronized` found by the mutex sheet (2026-07-13) takes the key's shard lock and an `Arc` clone before it tests re-entrance, so a recursive `synchronized` call pays a shared lock for a thread-local operation, and an uncontended lock costs about five or six atomics where a bare futex costs one. The sheet proposes the lock word stored in the object (a fact the sema stamps and codegen reads), or a thread-local cache of the last monitor held. The sheet's file and symbols moved; the cost has not been re-measured on the current implementation (`concurrency/synchronized.rs`, `concurrency/sync/primitives/mutex.rs`).

Repro: a recursive function whose body is `synchronized (m) { … recurse … }`, run under `axle bench` with a depth of about 10^6 calls: the time per level is the cost of the registry round trip, to be compared with an unsynchronised version.

**Guard**: a benchmark gate on the recursive case (no regression on `RawMutex`); a runtime test that re-entrance keeps its counters and evicts at the last unlock.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs`; `crates/4-runtime/axle_runtime/src/concurrency/sync/primitives/mutex.rs`; the lock-word fact would be a sema stamp under `crates/2-sema/axle_sema/src/hir_analyses/`.

**Size**: M (measure first; L if the lock word moves into the object)

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_MUTEX_2026-07-13.md` (S2, S3, S4). The sheet's design is not re-verified; see its status note.

### §957 — `StringBuilder`: a float and a boolean go through throw-away strings, and there is no capacity constructor 🟡

Four costs of the Axle-written `StringBuilder` (`crates/5-stdlib/axle_stdlib/axle/text/text.axle`). `appendF64` builds a complete string with `__f64ToString` and then copies its bytes into the buffer; `appendBool` materialises `"true"` / `"false"` as strings (two allocations) to copy four or five constant bytes; the only constructor allocates 16 bytes, so a build of known size goes through every doubling (the copy cost is about twice the final size); `appendChar` calls `_reserve(1)` once per UTF-8 byte. The first and the third are the largest: a native shim that formats the float in place (`__writeF64Into`, one copy, no allocation) and a public capacity constructor fix them without changing any observable result.

Repro: `var sb = new StringBuilder(); for (i of 0..1000000) sb.appendF64(i as f64 * 0.5);` under `--alloc-stats`: about one allocation per iteration from `__f64ToString` plus the two copies; the same loop with `appendI64` allocates nothing in the builder.

**Guard**: a test on `appendF64` and `appendBool` that the allocation counter does not move during the append (the `alloc_balanced` sweep stays balanced); the existing `realloc_growth_published.axle` sample stays green after the constructor change.

**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`appendF64`, `appendBool`, `appendChar`, `_reserve`, the constructor); `crates/4-runtime/axle_runtime/src/` and `crates/5-stdlib/axle_stdlib/native/text/text.rs` (the `__writeF64Into` shim, beside `__f64ToString`).

**Size**: S (for `appendBool`, `appendChar`, constructor); M (for the `__writeF64Into` shim)

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_STRING_BUILDER_2026-07-13.md` (S2 and the three S3/S4 items).

### §958 — The map's growth check runs before the key probe, so an overwrite at the load threshold grows the table for nothing 🟡

`put` in `axle/collections/hashmap.axle` tests the load factor and rehashes before it probes for the key. A `put` of an existing key is an overwrite, which adds no entry, yet at the 7/8 threshold it triggers a rehash that doubles or quadruples the table (×4 below `FAST_GROWTH_LIMIT`). A workload that rewrites the same keys in a full table (counters, `map[k] = f(map[k])`) pays an O(capacity) rehash per crossing for an operation that should be an in-place store. The fix probes for the overwrite first and runs the growth check only on the real insertion path, re-probing after a rehash if one happened.

Repro: a map filled to the threshold, then a loop `m.put(k, m.getOrDefault(k, 0) + 1)` over existing keys: the capacity grows once at the threshold although `len` never changes.

**Guard**: a test that a put of an existing key at the threshold leaves `cap` and the allocation count unchanged; the existing tombstone test of the map stays green.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (`put`, the growth block before the probe loop).

**Size**: S

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_HASHMAP_2026-07-13.md` (finding S2 overwrite).

### §959 — A new `HashMap` allocates three arrays at construction, even when it stays empty 🟢

The constructor of `axle/collections/hashmap.axle` allocates the metabytes, the keys and the values at once and splats the sentinels, so every empty or single-entry map (transient maps, maps of maps, a map per loop iteration) pays three `malloc` and the init loop. The usual remedy is a lazy first allocation (capacity zero, a branch on zero in the hot accessors, the first `put` performing the initial rehash), with `clear()` made consistent with that state.

Repro: `for (i of 0..1000000) { var m = new HashMap<i64,i64>(); }` under `--alloc-stats`: three allocations per iteration, none of which is ever filled.

**Guard**: a test that `new HashMap()` followed by no insertion performs no allocation, and that the first insertion performs exactly the initial one.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (constructor, `clear`, the accessors' zero branch).

**Size**: S

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_HASHMAP_2026-07-13.md` (finding S3, eager construction).

### §960 — The SIMD probe loop is copied in seven methods of the map; a shared helper is blocked by a memory-ownership rule 🟢

The probe loop is written out in `put`, `__insertRaw`, `containsKey`, `get`, `getOrDefault`, `__locate` and `remove`. An improvement to the probe must be applied seven times, and a divergence is a silent bug. A helper `__probe(key) : i64` would be the form, but a method that calls a helper leaks a key buffer per call under the rule of `hir_analyses/memory/ffi_string_ownership/`, which is why the copies exist.

Repro: none; the cost is the copies themselves.

**Guard**: lift the constraint on the `ffi_string_ownership` side first; then a test that every accessor returns the same slot for the same key through the helper.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (the seven sites); `crates/2-sema/axle_sema/src/hir_analyses/memory/ffi_string_ownership/` (the constraint).

**Size**: M

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_HASHMAP_2026-07-13.md` (finding S4).

### §973 — Design targets without a measurement: per-task memory ceiling, carrier local queues 🟢

- **Memory ceiling**: 40 MB for 10,000 tasks is a target, not measured. Repro to measure: 10,000 `spawn`ed tasks parked on one `Semaphore`, resident memory read at steady state.
- **Scheduler**: a per-carrier local queue with work stealing and wake-to-waker placement (spec §15.2) is not found; the shipped injector queue with peer takes is in `axle_runtime/src/concurrency/distribute/injector/`.
- **Guard**: a bench under `crates/6-tools/axle_bench` with the memory figure.
- **Where**: `crates/4-runtime/axle_runtime/src/concurrency/distribute/`.
- **Size**: M.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §15.2, §18 c.

### §985 — A read-only struct parameter is passed by value, with no inferred address-passing 🟡

A struct parameter that the function only reads, never writes or stores, is passed as an aggregate. The address-passing that the ABI could use is not inferred, so a big struct is copied at every call. The only written ways out today are `mut` (which allows writes) or a `class`.

MISSING FACT: a stamp "read-only and not stored" on the parameter, read by the parameter ABI.

**Guard**: an IR floor sample whose parameter is a pointer, and the same output with the sample run.
**Where**: `crates/2-sema/axle_sema/src/hir_analyses/abi/` (`param_abi_attrs.rs`, `param_ref_attrs.rs`).
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§5, §7 item 4)
