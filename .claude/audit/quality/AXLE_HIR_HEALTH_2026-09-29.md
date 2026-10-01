# La santé du HIR — revue interne du 2026-09-29

> Revue **interne** : elle vient de la lecture de `crates/0-base/axle_hir/`,
> `crates/2-sema/axle_hir_facts/`, `axle_sema::hir_builder`, `axle_sema::hir_passes`,
> `axle_sema::hir_analyses` et des **lecteurs** `axle_codegen::hir_codegen/read/` (+ tout
> consommateur aval d'un champ HIR). Elle n'est pas une review « vue depuis un projet » ;
> elle ne suit donc pas la règle du corpus externe, mais la colonne **Statut** joue le même
> rôle : chaque constat est re-dérivé de la source, jamais d'un document de process.
>
> Périmètre de vérification : `axle_hir/src/**`, `axle_hir_facts/src/**`, `axle_sema/src/**`,
> `axle_codegen/src/hir_codegen/**`, `axle_codegen/src/hir_codegen/read/**`.
> Aucun `cargo` n'a été lancé : chaque constat est une lecture, avec le chemin et la ligne.

---

## 1. Diagnostic d'ensemble

Le HIR porte aujourd'hui **trois régimes de fait**, et c'est leur coexistence — pas l'un
d'eux — qui est le problème.

1. **Le bon régime**, majoritaire : un verdict estampillé **sur le nœud**
   (`axle_hir::verdict::*`, `Stamped<T>`), écrit par une passe unique, lu par un seul
   lecteur. Exemples sains vérifiés : `PointerNullability` (écrit uniquement par
   `hir_builder`/`hir_passes`, jamais appelé depuis codegen — la surface
   `of_operand`/`reads_out_of_a_container` est déclarée dans `axle_hir`, donc le lint
   `hir-fact-call-in-codegen` tient la porte) ; `DivFacts` (lu par `ops::div_guard::plan`) ;
   `HirAllocStrategy` (lu par `aggregates::array::repeat`, transcription stricte) ;
   `CallEffect::{tail_position, preserves_caller_locals, buffer_bytes, arg_range}` (tous lus).
2. **Le régime de la migration à moitié faite** : le fait existe **à la fois** sur le nœud
   (le bon porteur, écrit par la bonne passe) **et** dans une table program-level keyée par
   `HirNodeId` (le mauvais porteur, encore lu par codegen). Le lecteur n'a pas été repointé.
3. **Le régime du mort** : un verdict total est déclaré, exporté, testé, cité par la doc
   comme *le* porteur — et **aucun écrivain, aucun lecteur de production**. Le fait réel vit
   ailleurs, sous une forme éclatée.

Le HIR est donc sain dans son **principe** et malade dans son **inventaire** : il ne manque
pas de faits, il en a en double et en trop. La bonne passe, partout, est **soustractive** :
repointer un lecteur sur le champ qui existe déjà, puis supprimer la table ; ou supprimer un
verdict que personne n'adopte et cesser de le présenter comme vivant. Aucune ligne de cette
revue ne demande une fonctionnalité nouvelle.

Comptage : sur les **12 verdicts totaux** de `axle_hir::verdict`, **5 familles complètes**
(`array`, `async_result`, `vector`, `range::RangeEnd`, plus le champ `fault` de `call`) sont
non consommées. Sur les tables keyées par nœud restantes, **1** (`call_site_unwind_cleanups`)
a un doublon sur le nœud déjà écrit mais non lu, et **2** (`div_guard_safe`,
`loop_invariant_divisors`) sont des doublons morts d'un champ de nœud déjà lu.

---

## 2. Catalogue des constats

Schéma : `[ID] · Sévérité · Statut · Localisation · Le fait · Aujourd'hui · Conséquence ·
Correctif`.

### Champs manquants / faits non consommés (en tête, comme demandé)

---

**[HIR-01] · S2 · VÉRIFIÉ**

- **Localisation** : `crates/0-base/axle_hir/src/expr/call_effect.rs:120`
  (`pub fault: Stamped<CallFaultDisposition>`), écrit par
  `crates/2-sema/axle_sema/src/hir_analyses/relational/fault_stamp.rs:119`
  (`(e.id, c.effect.fault())`).
- **Le fait** : *« la faute conditionnelle de ce callee est-elle vivante ici — et
  pourquoi : pas de faute du tout, désarmée par un garde dominant, désarmée par une
  relation, ou possible ? »* (`CallFaultDisposition`, 4 états).
- **Aujourd'hui** : le verdict est **écrit** mais `emits_fault_path()` n'a **aucun
  appelant** (seul `verdict/call.rs` le teste) et `CallEffect::fault()` n'est lu que par
  `axle_hir/src/decision/fields.rs:84` (un dump de debug). Codegen ne consulte jamais le
  champ : `post_call_check.rs` émet le poll dès que `callee_may_throw`, sans lire `fault`.
- **Conséquence** : toute l'analyse relationnelle de désarmement de faute produit une
  valeur que personne ne lit. Ce n'est pas un bug de correction (le défaut `MayFault` est
  conservateur) : c'est une optimisation **silencieusement morte**, indétectable en IR.
- **Correctif** : décider le champ, une fois. Soit codegen le consomme là où il décide
  d'émettre le poll (le `plan` de `post_call_check`, à côté de `callee_may_throw`) ; soit
  on supprime `CallFaultDisposition`, le champ `site.fault`, la passe `fault_stamp` et le
  dump. Ne pas laisser un fait estampillé sans consommateur.

---

**[HIR-02] · S2 · VÉRIFIÉ**

- **Localisation** : `crates/0-base/axle_hir/src/verdict/array.rs:129`
  (`ArrayFreePlan::ReclaimedByFrame`), vs les nœuds réels
  `crates/0-base/axle_hir/src/stmt/mod.rs` (`DropArray`), `expr/mod.rs` (`FreeArray`).
- **Le fait** : *« ce buffer **n'est pas** libéré ici, délibérément : il a été promu sur la
  frame ou dans une arène et sera récupéré avec elle. »*
- **Aujourd'hui** : l'état n'est représenté par rien. Il n'existe que comme **absence** du
  nœud `DropArray`/`FreeArray` à cet endroit. La doc de `ReclaimedByFrame` dit exactement
  ce qu'elle devait permettre : *« Making this explicit is what lets a later pass read "this
  buffer is not freed, deliberately" off the node instead of having to prove the absence of
  a release statement somewhere else. »* L'enum qui porte cet état n'est lu par personne.
- **Conséquence** : un consommateur en aval (drop_insertion, escape/arena, un futur
  vérificateur) doit **re-prouver une absence** au lieu de lire un fait. C'est précisément la
  classe de fait que le HIR doit porter et que sema sait déjà.
- **Correctif** : aucun champ neuf. Adopter `ArrayFreePlan` comme porteur de `DropArray`
  (voir [HIR-06] ; `ReclaimedByFrame` devient l'état explicite de la promotion frame/arène).

---

### Faits à double porteur (migration à moitié faite)

---

**[HIR-03] · S2 · VÉRIFIÉ**

- **Localisation** : le nœud —
  `crates/0-base/axle_hir/src/expr/unwind_edge.rs` (`UnwindEdge`), champ `unwind` sur
  `HirAllocation`/`HirArenaAllocation` (`expr/payloads.rs:123`, `:143`) et sur
  `HirAwait`/`HirAwaitTimeout` (`:680`, `:708`) ; la table —
  `crates/0-base/axle_hir/src/program/mod.rs:497`
  (`pub call_site_unwind_cleanups: HashMap<HirNodeId, Vec<HirStmt>>`).
- **Le(s) écritain(s)** : la même passe (`hir_passes::drop_insertion`) écrit **les deux** —
  `driver.rs:241` `unwind::set_node_unwind_cleanups(expr, stmts)` **et** `driver.rs:209`
  `program.call_site_unwind_cleanups = unwind_stamps`.
- **Le fait** : *« quels propres-locaux vivants à ce site la sortie exceptionnelle doit-elle
  rejouer, dans l'ordre LIFO ? »*
- **Aujourd'hui** : codegen lit la **table** pour les allocations et les awaits
  (`alloc/heap.rs:299`, `concurrency/await_op.rs:70,178,210`,
  `concurrency/spawn.rs:123`, tous via `read::program::unwind_cleanups(cg, id)`) et lit le
  **nœud** pour les appels (`calls.rs:161,231` via `effect.unwind_cleanups()`).
- **Conséquence** : exactement celle que la doc des deux porteurs énonce.
  `read/program.rs:69-80` : *« An entry keyed that way does not follow a cloned subtree:
  `inline_trivial` and generic instantiation renumber what they copy, so a copied allocation
  or await loses its cleanups and every owned local live in the frame leaks on that unwind
  edge. A `Call` node reads its own `CallEffect` instead and is immune. »* Le porteur sain
  existe et **est écrit** ; le lecteur ne l'utilise pas. Fuite sur le chemin jetant d'une
  allocation/await inlinée ou monomorphisée.
- **Correctif** : repointer les **5** sites codegen sur le champ du nœud qu'ils tiennent déjà
  (`a.unwind.cleanups()` / `aw.unwind.cleanups()`), puis retirer
  `call_site_unwind_cleanups` du **contrat** codegen (le garder, s'il sert encore de
  brouillon, comme détail interne de `drop_insertion`/`async_lowering`, hors de toute surface
  lue par codegen). Coût réel : `async_lowering/segments.rs` utilise la table comme zone de
  re-keyage pendant la segmentation et devra passer par `node_unwind_cleanups_mut`.

---

**[HIR-04] · S2 · VÉRIFIÉ**

- **Localisation** : la table —
  `crates/0-base/axle_hir/src/program/mod.rs:317` (`div_guard_safe: HashSet<HirNodeId>`),
  `:328` (`loop_invariant_divisors: HashSet<HirNodeId>`) ; le nœud —
  `crates/0-base/axle_hir/src/expr/payloads.rs:201` (`div: Option<Box<DivFacts>>`).
- **Écrivains** : `hir_analyses/div_guard.rs:53-54` (`div_facts::stamp_proven_positive`
  **et** `program.div_guard_safe = safe`),
  `hir_analyses/positive_range.rs:78-79` (`div_facts::refine` **et**
  `program.div_guard_safe.extend`),
  `hir_analyses/loop_invariant_divisor.rs:64` (+ le `refine` du nœud).
- **Le fait** : *« ce `Div`/`Mod` signé a-t-il encore besoin de son garde UB (diviseur
  prouvé ≥ 1 / invariant de boucle) ? »*
- **Aujourd'hui** : codegen lit **le nœud** —
  `crates/3-codegen/axle_codegen/src/hir_codegen/ops/div_guard.rs:62-68`
  (`plan(b: &HirArithBinary)` → `b.div_facts().guard`). Recherche exhaustive dans
  `crates/3-codegen` : **zéro** occurrence de `div_guard_safe` ou `loop_invariant_divisors`.
  Les deux ensembles ne sont écrits, invalidés (`stamp/invalidation.rs:98-99`), hachés
  (`program/fingerprint.rs:108,181`) et testés que par le HIR et sema.
- **Conséquence** : deux porteurs pour un fait, dont un (la table) est un pur canal de
  dérive : rien ne force l'ensemble et le champ à rester d'accord, et un désaccord ne se voit
  qu'en IR. Pire, la doc ment sur le lecteur —
  `positive_range.rs:37` : *« The codegen read is unchanged: `arith.rs` already tests
  `div_guard_safe.contains(node_id)` »* — c'est **faux**, `ops/arith.rs` ne lit que
  `DivFacts`. C'est ce paragraphe qui justifie de garder la table ; il la justifie à tort.
- **Correctif** : supprimer `HirProgram::div_guard_safe` et `loop_invariant_divisors`, leurs
  sites d'écriture, d'invalidation et de fingerprint. Le nœud porte déjà l'answer, lu par le
  seul lecteur. Corriger la doc de `positive_range.rs` dans le même commit.

---

### Verdicts totaux déclarés mais non adoptés (mort en place)

---

**[HIR-05] · S3 · VÉRIFIÉ**

- **Localisation** : `crates/0-base/axle_hir/src/verdict/array.rs` —
  `ArrayInitPlan` (`:19`), `ArrayHeader` (`:38`), `ArrayFill` (`:63`).
- **Le fait** : *« ce buffer : quel tier, préfixe `[capacity|length]` ou non, contenu initial
  produit comment (boucle / non-initialisé / memset b / zéro-rempli par l'allocateur /
  zéro-rempli pour teardown) ? »*
- **Aujourd'hui** : écrivain = aucun ; lecteur de production = aucun (seuls les re-exports
  `verdict/mod.rs:63`, `lib.rs:148` et ses propres tests). Le fait réel vit **éclaté** sur le
  nœud : `HirExprKind::ArrayRepeat { uninit_ok: bool, strategy: HirAllocStrategy,
  fill_byte: Option<u8>, headered: bool }` (`expr/mod.rs:253`), que codegen lit via deux
  « portes » (`repeat.rs:42` `InitialContent::from_uninit_ok`, `:66`
  `BufferLayout::from_headered`). La doc de `ArrayInitPlan` décrit pourtant le défaut que
  l'éclatement reproduit : *« keeping them as independent flags makes contradictory states
  representable — "leave it uninitialised" and "fill it with this byte" are both expressible
  at once, and nothing rejects the combination. »* Avec `uninit_ok` **et** `fill_byte`, cette
  combinaison contradictoire est exactement ce que porte le nœud.
- **Conséquence** : deux représentations d'une décision, dont l'une (l'enum) est du code mort
  qui se compile sans bruit (un `pub` inutilisé n'est pas `dead_code`) ; et un état
  contradictoire (`uninit_ok == true` **et** `fill_byte == Some(..)`) reste représentable et
  non rejeté.
- **Correctif** : remplacer sur `ArrayRepeat` les trois champs par `ArrayInitPlan`
  (`tier`/`header`/`fill`). Les deux portes `from_uninit_ok`/`from_headered` disparaissent,
  chaque `match` devient total, et un état contradictoire n'est plus constructible
  (CONV-003 travaille pour nous).

---

**[HIR-06] · S3 · VÉRIFIÉ**

- **Localisation** : `verdict/array.rs:110` (`ArrayFreePlan`) ; nœud réel
  `crates/0-base/axle_hir/src/stmt/mod.rs` (`DropArray { ptr, has_header: bool,
  free_size: Option<u64> }`), `FreeArray { ptr, element_cleanup }`.
- **Le fait** : *« comment ce buffer est-il libéré : base plate/préfixée, via libc, unmap
  huge, ou pas libéré du tout ? »*
- **Aujourd'hui** : écrivain = aucun ; lecteur codegen = la version éclatée
  (`has_header: bool` + `free_size: Option<u64>`), pas l'enum. `free_size: Option<u64>` est un
  encodage sentinelle (`None` = « pas huge ») là où `ArrayFreePlan` nomme les **cinq** cas
  réels, y compris `ReclaimedByFrame` que le nœud ne peut pas exprimer (voir [HIR-02]).
- **Conséquence** : le couple (base, appel de libération) est *une* décision — offsetter une
  base sans préfixe corrompt le tas, ne pas offsetter une base préfixée fuit le préfixe —
  mais le nœud la porte comme deux champs indépendants, et `Option<u64>` comme sentinelle
  (CONV-015/016).
- **Correctif** : `DropArray` (et `FreeArray`) portent `ArrayFreePlan` ; l'offset de base et
  la taille d'unmap deviennent `base_steps_over_header()`/`unmap_size()` au lieu d'être
  dérivés à l'émission.

---

**[HIR-07] · S3 · VÉRIFIÉ**

- **Localisation** : `verdict/range.rs:73` (`RangeEnd`, variantes `Exclusive`/`Inclusive`,
  `includes_upper()`), vs `crates/0-base/axle_hir/src/expr/payloads.rs:275`
  (`HirRangeBinary { inclusive: bool, .. }`).
- **Le fait** : *« la borne supérieure d'un range `lo..hi` / `lo..=hi` est-elle produite ? »*
- **Aujourd'hui** : `RangeEnd` n'a **aucun** usage de production (seuls sa définition,
  `verdict/mod.rs:70`, `lib.rs:150`, ses tests). Tous les lecteurs testent le `bool` brut :
  `codegen/loops/range/compare.rs:71` (`if cmp.inclusive`), `loops/idiom.rs:171`,
  `hir_analyses/trip_count.rs:129`, `hir_analyses/range/interp.rs:414`,
  `hir_builder/stmt/loops.rs:219,242`, `array_idioms/recognise.rs:308,346,378`,
  `uninit_alloc/detect.rs:77`, `ahf/loops/counted.rs:69`…
- **Conséquence** : le module `verdict/range.rs` dit lui-même *« A two-variant type rather
  than a positional `bool` (CONV-015) »* — et le HIR porte le `bool` que la règle interdit,
  à ~18 sites. Un `bool` positionnel en dit moins que l'enum dont l'`impl` nomme la question.
- **Correctif** : `HirRangeBinary.inclusive: bool` → `end: RangeEnd` ; les lecteurs deviennent
  `r.end.includes_upper()`. `#[serde(default)]` = `Exclusive`, la forme déjà dominante.

---

**[HIR-08] · S3 · VÉRIFIÉ**

- **Localisation** : `verdict/async_result.rs:30` (`AsyncResultDrop`), vs le porteur réel
  `crates/0-base/axle_hir/src/program/async_drop.rs` (`AsyncFrameDrop` + `AsyncDropKind`,
  champ `HirFunction::async_frame_drops`).
- **Le fait** : *« qu'est-ce que la frame coroutine doit à son slot résultat quand la frame
  meurt non consommée ? »*
- **Aujourd'hui** : `AsyncResultDrop` n'a aucun usage de production (définition + re-exports
  `verdict/mod.rs:64`, `lib.rs:149` + tests). Le fait est porté, écrit et lu par
  `AsyncFrameDrop`/`AsyncDropKind` (`async_lowering/frame.rs`, `release_nulling.rs`,
  codegen `coro_create.rs:95`, runtime `coro/types.rs`).
- **Conséquence** : deux modélisations du même sujet ; celle de `verdict/` est un fantôme que
  la doc présente comme un porteur vivant.
- **Correctif** : supprimer `AsyncResultDrop` — le porteur vivant existe et est complet.

---

**[HIR-09] · S3 · VÉRIFIÉ**

- **Localisation** : `verdict/vector.rs:24` (`VectorDispatch`).
- **Le fait** : *« une op vectorielle se dispatche-t-elle en intrinsèque LLVM, en instruction
  native, ou en kernel runtime ? »*
- **Aujourd'hui** : aucun usage de production (définition + `verdict/mod.rs:71`, `lib.rs:151`
  + tests). Le dispatch vectoriel est décidé ailleurs (`vector_builtins`, le catalogue runtime).
- **Conséquence** : verdict mort ; la doc de `lowering-stamps.md` (voir [HIR-10]) le laisse
  croire vivant.
- **Correctif** : supprimer, ou adopter si `vector_builtins` doit un jour lire un verdict
  total. En l'état : suppression.

---

### Dérive documentaire (même cause, surface `.md`)

---

**[HIR-10] · S3 · VÉRIFIÉ**

- **Localisation** : `.claude/docs/sema/analyses/lowering-stamps.md:33-51` (la section
  « On the node » liste `array`, `async_result`, `vector` parmi les familles portées),
  `crates/2-sema/axle_hir_facts/README.md:25,198` (cite `ArrayFreePlan` comme **l'exemple**
  du verdict porté).
- **Le fait** : la doc présente comme vivants des porteurs dont cinq familles entières
  ([HIR-05], [HIR-06], [HIR-07], [HIR-08], [HIR-09]) n'ont ni écrivain ni lecteur, et dont
  [HIR-04] donne un lecteur codegen faux.
- **Conséquence** : c'est la dérive exacte que CONV-035/036 interdisent — une page qui ment
  envoie un lecteur à une conclusion fausse tenue avec confiance ; elle a en plus servi à
  justifier de garder la table morte de [HIR-04].
- **Correctif** : dans le même commit que les correctifs ci-dessus, retirer ces familles de
  la liste « portées » ou les marquer explicitement non adoptées ; corriger
  `positive_range.rs` (doc de module) et `read/program.rs` (dès que [HIR-03] est fait).

---

### Nits (S4)

---

**[HIR-11] · S4 · VÉRIFIÉ** — `HirArenaAllocation.strategy: HirAllocStrategy` est
*« Always `ArenaBump` »* (`expr/payloads.rs:133-135`). La redondance est **documentée et
voulue** (« so codegen reads every allocation variant the same way ») : proposer un
paramètre typé serait contredire une décision assumée. À laisser, sauf si le lecteur commun
disparaît.

**[HIR-12] · S4 · VÉRIFIÉ** — `HirStmtKind::DropOwnedObject.nullable: bool` (à côté du
verdict `PointerNullability` qui porte exactement cette question) ; de même
`HirThrowStmt.value_owned: bool`, `HirCatchClause.binding_owned: bool`. Bools nommés,
lisibles ; candidats à un alignement sur `PointerNullability` seulement si un lecteur commun
apparaît. Non prioritaire.

---

## 3. Table obligatoire des propositions

| # | Carrier | Nom proposé | Type | Écrivain UNIQUE (passe) | Fenêtre | Point de gel | Lecteurs | Ce que ça retire au codegen | Coût |
|---|---|---|---|---|---|---|---|---|---|
| P1 | `HirArithBinary` (existe déjà) | — (suppression) | — | — | — | — | — | rien à l'émission ; supprime 2 tables, leurs invalidations et leur fingerprint | `program/mod.rs` (−2 champs), `stamp/invalidation.rs`, `program/fingerprint.rs`, `div_guard.rs`, `positive_range.rs`, `loop_invariant_divisor.rs` ; tests |
| P2 | `HirAllocation` / `HirArenaAllocation` / `HirAwait` / `HirAwaitTimeout` (`unwind` existe déjà) | — (repointer) | `UnwindEdge` | `hir_passes::drop_insertion` (déjà) | après drop_insertion, avant codegen | n/a (champ copié avec le nœud) | les **5** sites codegen | supprime la dépendance codegen à une table keyée (`read::program::unwind_cleanups`) → immunité au clone (fin de la fuite sur inlining/monomorphisation) | 5 fichiers codegen ; `read/program.rs` (retrait) ; `async_lowering/segments.rs` (re-keyage via `node_unwind_cleanups_mut`) |
| P3 | `HirRangeBinary` | `end` | `RangeEnd` | `hir_builder` (lowering du range) | à la construction, figé | n/a (champ) | `loops/range/{lower,compare}`, `loops/idiom`, `trip_count`, `range/interp`, `array_idioms`, `ahf/loops/counted`, `builder/stmt/loops` | supprime `r.inclusive` comme `bool` dénudé → `r.end.includes_upper()` | ~18 sites mécaniques ; `#[serde(default)]` = `Exclusive` |
| P4 | `HirExprKind::ArrayRepeat` | `plan: ArrayInitPlan` (remplace `uninit_ok`, `strategy`, `fill_byte`, `headered`) | `ArrayInitPlan` | `hir_analyses::alloc_routing` (+`uninit_alloc`) | après alloc_routing, avant codegen | n/a (champ) | `aggregates/array/repeat.rs` | supprime les deux portes `from_uninit_ok`/`from_headered` et rend l'état contradictoire (`uninit_ok ∧ fill_byte`) non constructible ; CONV-003 casse chaque `match` | `expr/mod.rs`, `alloc_routing/mod.rs`, `uninit_alloc`, visitors, dump, `repeat.rs`, tests |
| P5 | `HirStmtKind::DropArray` / `FreeArray` | `plan: ArrayFreePlan` (remplace `has_header`, `free_size`) | `ArrayFreePlan` | `hir_passes::drop_insertion` | après drop_insertion | n/a (champ) | `alloc/free.rs` | supprime l'encodage sentinelle `Option<u64>` et le couple base/appel séparé ; rend `ReclaimedByFrame` explicite ([HIR-02]) | `stmt/mod.rs`, `drop_insertion/*`, `alloc/free.rs`, visitors, dump |
| P6 | `CallEffect.site` | — (décider) | `CallFaultDisposition` (existe) | `hir_analyses::relational::fault_stamp` (déjà) | après relational, avant codegen | n/a (champ, `#[serde(skip)]`) | **aucun aujourd'hui** → soit `post_call_check`, soit suppression | soit codegen saute le poll d'un call désarmé, soit on supprime le champ, la passe et le dump | 1 fichier codegen (adoption) **ou** ~6 fichiers sema/hir (suppression) |
| P7 | `verdict::async_result` | — (suppression) | — | — | — | — | — | rien (mort) | `verdict/async_result.rs`, `verdict/mod.rs`, `lib.rs` |
| P8 | `verdict::vector` | — (suppression) | — | — | — | — | — | rien (mort) | `verdict/vector.rs`, `verdict/mod.rs`, `lib.rs` |
| P9 | `.claude/docs/sema/analyses/lowering-stamps.md`, `axle_hir_facts/README.md` | — (corriger) | — | — | — | — | rôle SSOT | — | 2 pages, même commit que P1–P8 |

Aucune ligne n'a deux écrivains. Les suppressions (P1, P7, P8) n'en ont aucun, ce qui est
le constat.

**Impact corpus/tests.** Aucune de ces propositions ne change le *langage* : aucune ne touche
`tests/samples/{compile_pass,compile_fail,pending_features}` ni la surface syntaxique.
`invariants.rs` est concerné par P2 : deux tests
(`crates/2-sema/axle_sema/tests/invariants.rs:251-322`, `:612-639`) assertent le stamp dans
`call_site_unwind_cleanups` ; ils doivent asserter le stamp **sur le nœud** (`a.unwind`), ce
qui est plus fort (le clone le porte). P1/P7/P8 retirent des champs du fingerprint
(`program/fingerprint.rs`) : des tests de fingerprint changent en conséquence.
`--emit=hir` : P3 change la ligne d'un range (`..`/`..=` reste, seul le type du champ
change) ; P4/P5 changent la forme imprimée d'un `ArrayRepeat`/`DropArray` (plan nommé au lieu
de bools) — `pretty/hir_dump` doit suivre.

**serde / `stdlib_meta.bin`.** P3, P4, P5 touchent des structs sérialisés
(`HirRangeBinary`, `HirArithBinary` voisin, `HirArrayFillStmt` ; `ArrayRepeat` est un variant
inline non sérialisé comme objet à part). `HirRangeBinary` suit déjà la convention
`#[serde(default)]` de ses voisins — `RangeEnd::Exclusive` préserve exactement le sens des
blobs existants. Aucun nouveau champ n'est ajouté sur un type sérialisé sans `default`.

---

## 4. Top 10 classé par rapport bénéfice/coût

| Rang | Constat | Bénéfice | Coût | Ratio |
|---|---|---|---|---|
| 1 | **P1 / [HIR-04]** supprimer `div_guard_safe` + `loop_invariant_divisors` | supprime 2 canaux de dérive sur un fait lu autre part ; supprime de l'invalidation, du fingerprint et une doc fausse | faible : suppressions + doc | ★★★★★ |
| 2 | **P2 / [HIR-03]** repointer les 5 lecteurs codegen sur `UnwindEdge` | fin d'une fuite documentée sur `inline_trivial`/monomorphisation ; supprime une table du contrat codegen | moyen : 5 sites + `async_lowering/segments.rs` | ★★★★★ |
| 3 | **P9 / [HIR-10]** corriger la doc des porteurs | rend le SSOT vrai ; la page a servi à garder une table morte | très faible | ★★★★★ |
| 4 | **P7/P8 / [HIR-08, HIR-09]** supprimer `AsyncResultDrop`, `VectorDispatch` | retire du code mort que la doc présente comme vivant | très faible | ★★★★☆ |
| 5 | **P6 / [HIR-01]** décider `CallFaultDisposition` | lève une optimisation morte (ou du code mort) ; un fait estampillé doit avoir un lecteur | moyen (adoption) ou faible (suppression) | ★★★★☆ |
| 6 | **P5 / [HIR-06, HIR-02]** `ArrayFreePlan` sur `DropArray`/`FreeArray` | supprime la sentinelle `Option<u64>` ; rend `ReclaimedByFrame` lisible au lieu de re-prouvé par absence | moyen | ★★★★☆ |
| 7 | **P3 / [HIR-07]** `RangeEnd` sur `HirRangeBinary` | supprime un `bool` positionnel à ~18 sites (CONV-015) | moyen, mécanique | ★★★☆☆ |
| 8 | **P4 / [HIR-05]** `ArrayInitPlan` sur `ArrayRepeat` | supprime deux portes et un état contradictoire constructible | moyen | ★★★☆☆ |
| 9 | **P1/P7/P8 retour** vérifier zéro lecteur restant | empêche la reconstruction d'une table par une passe suivante | faible (grep + lint) | ★★★☆☆ |
| 10 | **P11 / [HIR-12]** aligner `DropOwnedObject.nullable` sur `PointerNullability` | cohérence d'un champ bool avec un verdict qui porte la même question | faible | ★★☆☆☆ |

`[HIR-11]` n'est pas classé : la redondance est documentée et voulue.

---

## 5. Ce qui n'a **pas** été conclu (honnêteté de périmètre)

- Le contenu de `axle_sema::hir_builder` n'a été audité qu'aux points de contact prouvés par
  grep ; une perte d'information AST→HIR sans trace dans un porteur existant n'est pas
  exposée ici. Ce n'est pas un « rien à signaler », c'est un « non couvert ».
- Aucun jugement sur la *justesse* des analyses (relational, escape, range) : seulement sur
  la consommation de leurs sorties.
- Aucun `cargo` lancé (contrainte de l'agent). Chaque constat est une lecture de source ;
  les « zéro lecteur » sont des recherches exhaustives dans `crates/`.
