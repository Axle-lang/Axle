# Refactor & maintenance 🔧

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette technique iso-comportement. Aucun changement de surface observable.*

---

### 10. Maintenance refactors

#### 10.1 Oversize files (> 400 LoC) — split needed

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/io/io.axle`                 | 1044 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Not caught by `check_file_lengths.sh` (it scans only `.rs`); soft/judgment item. |

(Track new oversize as they appear.)

#### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `slot.rs`, `spill.rs`,
  `array_storage.rs`, `termination.rs`, `exit.rs` under a
  `lowering_helpers/` sub-dir, or rattach to natural family.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

#### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (21 pub fields, `hir_builder/ctx/lower_ctx.rs`)
  further into `ProgramCtx` + `ExprCtx<'f>`. `FunctionCtx` already
  carries the per-function half (the `fn_ctx` field); the cluster
  breakdown and why it cannot be done inside `lower_ctx.rs` alone are
  in [`reference.md`](reference.md) (LowerCtx audit S2).

#### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~150 `cg.state` /
  `self.state` access sites).

#### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

#### 10.6 DRY helpers

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes.

- **`bottom_up_rewriter!` declarative macro** (B1). The sema rewriters
  (≈40 files reach for `walk_hir_expr_mut`) duplicate the
  walk + try-rewrite glue. One macro generates the visitor + recursion.
- **`CurrentFnTrackingVisitor`** (B4). `axle_lsp`'s `goto.rs` and
  `references.rs` each maintain a `current_fn: Option<FunctionId>`
  ad-hoc. Lift to a shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  (`hir_codegen/slot.rs`) through a common trait if a third slot kind
  (e.g. captured / phi-backed) is ever added.

#### 10.7 Naming + visibility opportunistic cleanups

Two low-priority residuals, opportunistic pickup :

- **The 14 remaining `pub fn` in `hir_builder/`**, all in
  `hir_builder/mod.rs` (the `AnalyzeOptions` builder plus
  `build_hir_with_opts` / `build_hir_recovering_with_opts` /
  `build_workspace_with_opts`). The three `build_*` are reached only
  through `axle_sema::lib.rs`'s wrappers, so they can drop to
  `pub(crate)`; the `AnalyzeOptions` presets are consumed by the CLI,
  the LSP and `axle_stdlib/build.rs` and stay `pub`. A caller-audit
  must confirm each flip. S4 priority.
- **Doc-comments cross-crate audit** — `axle_common::abi::fn_name`
  alone carries dozens of `pub const` with no `///` (a trailing `//`
  comment instead). A line-by-line sweep is needed to size the gap.
  S3, sprint séparé.

#### 10.8 Runtime — SSOT mémoire

Résidu de l'audit de responsabilité côté `axle_runtime` : rien d'actif, mais
quatre endroits où la même décision est prise plusieurs fois.

- **Le tier d'allocation est déduit, pas porté.** `mem/memory.rs`
  `__axle_runtime_huge_free` retrouve le tier depuis l'alignement du pointeur.
  Ce **n'est pas un bug** — vérifié : glibc rend `base + 16` pour un chunk
  mmap'é (en-tête de chunk), donc jamais 2 MiB-aligné. Ce qui reste est une
  **dépendance non écrite au layout de glibc** (musl / jemalloc pourraient
  rendre un pointeur aligné). Un bit de tier dans l'en-tête fermerait la
  question, comme `STRING_STATIC_LEN_TAG` le fait déjà pour les chaînes.
- **Trois arrondis à la puissance de deux, deux disciplines d'overflow** :
  `mem/arena.rs::align_up` (plain `+`, borné par `CHUNK_SIZE` — argumenté en
  commentaire), `mem/block_cache.rs::class_bytes` et
  `mem/memory.rs::round_up_to_huge` (saturants tous les deux). Un helper commun
  paramétré par la discipline retirerait le risque qu'une quatrième copie
  choisisse au hasard.
- **Trois caches thread-local divergents** — `mem/arena.rs`
  (`MAX_FREELIST_CHUNKS = 8`), `mem/block_cache.rs` (`DEPTH_CAP = 64`, servant
  `shared_cache`), `mem/frame_pool.rs` (`BUCKET_CAP = 1024`), avec des
  politiques cross-thread différentes (`frame_pool` se désactive dès qu'un
  thread est spawné, le cache de blocs laisse n'importe quel thread recycler).
  Un `BoundedFreeList` commun rendrait la politique explicite par site au lieu
  d'implicite.
- **La classe de taille de `shared_alloc` est recalculée à l'exécution**
  (`mem/block_cache.rs::class_bytes` / `class_index`) alors que `sizeof(T)` est
  une constante LLVM au site d'appel (`alloc/heap.rs`). Les deux sont déjà des
  `const fn` ; ce qui manque est de porter la formule dans
  `axle_common::limits`, la seule table que codegen puisse lire, pour la plier
  au site d'appel.

---

#### 6.6 Other open codegen items

- **`a + b + c` is not flattened, so it keeps the O(N²) path.** The variadic
  O(N) lowering (`axle_string_concat_n`) fires on a *flat* `StringConcat` of ≥ 3
  parts — the wide-interpolation shape. A left-folded chain of binary `+` is
  split by `materialize_temps` into nested 2-part concats, so it still pays the
  prefix recopy. Closing it is a sema-side flattening of the `+`-chain into one
  flat `StringConcat`.
- `inkwell::types::BasicTypeEnum::ScalableVectorType` match arms
  — silent dependency on ARM SVE LLVM types. Wait for inkwell to
  gate behind a feature, or add an
  `unimplemented_unreachable_branch!` macro.
- 32-bit hosts unsupported. The `u64` cache keys mitigate the
  immediate issue; full 32-bit support needs a target sweep.
- Spawn ctor thunk (`concurrency/thunk.rs::emit_ctor_alloc_call`)
  still hand-rolls the `malloc + zero-init + ctor call` sequence
  that `alloc/heap.rs::lower_alloc` owns for the non-spawn `new T()`
  path. The RTTI-tag stamp is already shared (`cg.stamp_tag`) and the
  `malloc` goes through `cg.emit_struct_malloc`, but the zero-init /
  ctor-call steps are duplicated. Full unification is
  gated on decoupling `lower_alloc`'s pipeline from its HIR-arg
  source (the thunk already holds unpacked LLVM values, not HIR).

#### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `malloc_array` (`mem/malloc_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`hir_builder/tables/mod.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.
- `runtime_attrs::CATALOG` keys its attributes by **symbol name**, which reads
  like the name-derived-fact landmine but is not one: it describes the frozen
  runtime library and libc, not a per-program fact, so no sema pass can
  disagree with "`malloc` returns noalias". Its hand-copied golden matrix is
  debt, not a risk — do not re-open it as a CONV-001 violation.

---

#### 15.7 LSP handler taxonomy (optional)

`axle_lsp` keeps its handlers as flat top-level modules. The optional
step is foldering each dispatcher handler into `handlers/{hover,
completion, goto_def, code_action, …}.rs` with a stable internal
contract, so the Salsa layer (§7) can plug in per-handler.

Deliberately deferred, and the reason is the trade, not the priority:
the reorg touches every one of the crate's top-level modules (`lib.rs`'s
`pub mod` list plus every `crate::hover::` / `crate::completion::` / …
call site) for a directory rename with no behavioural payoff — no
`tools/watchdogs/check_*.sh` flags the flat layout, and CONV-017 (≤450
production lines) is satisfied everywhere in the crate. Blind,
uncompilable churn across that many files is a worse trade than leaving
it queued for whoever wires the Salsa per-handler plug-in point (§7):
that work touches the same files anyway and is the natural moment to
fold them.

#### 15.8 Sema↔codegen contract P0 violations

The metadata half of this chantier is down to one item: scoped
`!alias.scope` / `!noalias` (§6.3, A-2), which needs an intra-fn
aliasing analysis before it can stamp an `AliasScope` on the access
nodes.

A codegen-wide sweep of the contract (CONV-001…004) finds
`axle_codegen` free of HIR-shape fact re-derivation: no
`fn(&HirExpr | &HirStmt | &HirBlock) -> bool/Option/int/String`
predicate exists, and every consumed fact (index/range signedness,
bounds policy, tail-position, slot class, refcount atomicity,
`static_buf_count`, zero-init, may-throw, return-unit-ness) reads a
sema-stamped field. Two contract follow-ups remain, each blocked on a
stamp sema does not yet emit — both cross-crate, not codegen-local:

- **`Borrows` refcount skip** (`alloc/refcount/mod.rs`
  `refcount_inc`/`refcount_dec`): the "skip the net-zero count bump"
  decision reads the sema-stamped `param_is_borrows`, but keys it on
  `if let HirExprKind::Param(pid) = &inner.kind` — an emission-shape
  choice gated on the operand's `.kind`. Contract-pure fix: stamp the
  net-zero skip on the `RefcountInc`/`RefcountDec` HIR node (axle_hir +
  sema `refcount_balance`) so codegen reads a bool and drops the `.kind`
  unpack. Note this `if let` form is invisible to
  `check_no_kind_match_outside_dispatcher.sh`, whose pattern matches
  only `match &x.kind` / `matches!(&x.kind`, never
  `if let … = &x.kind` — a mechanical-enforcement gap: a future
  fact-deriving `if let … = &e.kind` would evade the gate. Hardening the
  gate to the `if let` form (with fixtures, per §"a gate is tested or it
  is decoration") + whitelisting this legit variant-unpacker is the
  tooling-side companion.
- **RTTI class-descendant closure**: `x is Class` computes the accept
  set in codegen (`expr/rtti.rs::collect_descendants` / `reaches`,
  walking `cg.indices.class_bases`), while the sibling `x is Trait` path
  reads sema's stamped `trait_impl_closure`. Asymmetric — the
  class-descendant closure could be sema-stamped for parity. Low
  priority: it traverses a resolved inheritance index, not HIR expr
  shape.

### 22.4. Deux descentes HIR→CFG ne sont pas passées sur `cfg::descent` 🟢

`axle_hir_facts::cfg::descent` porte la descente structurée partagée, et deux passes
la pilotent : `drop_insertion::local_cfg` et
`loop_bounds_hoist::every_iteration`. Deux autres pilotent encore le
`StructuredBuilder` du kernel elles-mêmes —
`hir_analyses::bounds_redundancy::scan` et `hir_analyses::relational::cfg` — et
elles **divergent déjà** : ni l'une ni l'autre ne modélise `throw`, `try`,
`do`/`while` ou un `for` à la C, et la relationnelle fait traverser douze
statements de nettoyage inchangés. Trois lectures du même langage.

**Ce qui les retient n'est pas le même obstacle**, et ce n'est pas non plus le
câblage. Vérifié dans les deux fichiers :

- **`bounds_redundancy::scan` est bien en deux temps.** Il parcourt le corps
  deux fois — un parcours qui *enregistre* chaque accès indexé, un qui
  *estampille* la `BoundsCheckPolicy` de ceux que la dominance a élus — et
  apparie les deux par **numéro de séquence**, en s'appuyant sur le fait que le
  n-ième accès du second parcours est le n-ième du premier. `descend` ne rend
  qu'un `BuiltCfg` sur un corps **immuable** : il n'a pas de seconde phase
  mutable, et la donner en dupliquant l'ordre d'évaluation dans un jumeau
  `DescendMut` recrée la divergence qu'on retire. Il faut un seul ordre décrit
  une fois, consommé dans les deux sens.

- **`relational::cfg` n'est *pas* en deux temps** — son propre `//!` le dit :
  « the payload is assembled first and the builder mints the node for it, so no
  id is ever computed here », il n'y a pas de seconde liste à tenir en phase. Ce
  qui le retient est le **vocabulaire de `Part`** : la relationnelle a besoin de
  nœuds d'hypothèse *polarisés* (`if (i < n)` prouve `i < n` dans une branche et
  `i ≥ n` dans l'autre, cf. `cfg::wire::assume_payload(cond, truth)`), et
  `cfg::descent` frappe `guard_true`, `guard_false`, `exit_join` et les jonctions
  de branche toutes sous le même `Part::Synthetic` opaque. Un consommateur ne
  peut pas distinguer « l'arme vraie de cette condition » d'« une jonction ».
  L'ouvrir demande une variante qui nomme la garde et sa polarité (`Part::Guard
  { cond, truth }`), ce qui est une extension petite et bien définie — et c'est
  le prérequis réel de cette migration-là.

Et le faire « à comportement identique » veut dire garder leur jeu de refus tel
quel via `Descend::admits` — l'élargir changerait quelles fonctions reçoivent
une réponse, dans une passe d'élision de bornes, ce qui se décide avec ses
propres mesures et pas en effet de bord d'un partage. La garde de cette mesure
existe : `bounds_redundancy_ir.rs` et `relational_bound_ir.rs` côté intégration,
qui doivent rendre le **même** nombre de gardes élidées avant et après.

## §31. `int_eval` dérive un fait partagé depuis `hir_builder` 🟢

`hir_builder/int_eval/` (456 l.) plie une expression littérale en `i64` sous une
politique de débordement, et `hir_passes/const_fold` la lit précisément pour que
« les mêmes règles de débordement / division par zéro qui pilotent le contrôle
de débordement d'un `let` décident aussi ce qui est plié » — une exigence de
réponse unique, énoncée en prose et tenue par le seul `use`.

Il ne descend pas dans `axle_hir_facts` tel quel : la politique de débordement
*est* une décision, et le critère (2) de ce crate la refuse. Ce qui descendrait
est la partie qui n'en est pas une — le pliage lui-même — la politique restant
un paramètre du site appelant. À trancher avant de bouger quoi que ce soit.

## §32. `HirProgram` porte 39 tables annexes 🟡

52 champs publics, dont 39 collections, dont **10 clées par `HirNodeId`** —
portant notamment un `Interval` et trois `Dbc`, c'est-à-dire de l'état de
domaine abstrait sur le crate de contrat.

`axle_hir::verdict` argumente contre exactement cette forme : « a side table
keyed by `HirNodeId` does not travel with a cloned subtree — the clone gets
fresh ids the table has no entry for (the fact is lost) while the old id may be
reissued to an unrelated node (the fact is transplanted onto it) ». Le crate
héberge l'argument et le contre-exemple.

Scinder `HirProgram` / `HirFacts` ne règle rien : ce sont les mêmes tables avec
les mêmes clés, donc le même danger, et seul le nom de la responsabilité change.
Le travail utile est **table par table**, une question chacune : pourquoi ce
fait n'est-il pas un champ sur le nœud ? La réponse est parfois bonne (codegen a
besoin d'une recherche à l'échelle du programme, `call_site_unwind_cleanups`),
parfois non. Les dix ne se traitent pas ensemble.

## §35. Une dérivation à l'échelle du programme est refaite jusqu'à neuf fois 🟢

`axle_hir_facts::ownership::retention::OwnershipFacts::build` parcourt tout le
programme (résolution d'appel, table de propriété par paramètre, plus la
saturation interprocédurale de `param::store_away`) et est reconstruite à **9**
sites de production, dont deux dans `escape` seul (`escape/mod.rs:109` et
`:124`). `axle_hir::query::indices::TypeIndices::compute` l'est **5** fois
(`zero_init.rs:32`, `exception_check.rs:55`, `no_constructor.rs:24`,
`drop_insertion/mod.rs:305`, `collectors.rs:895`).

Ce n'est pas une divergence — c'est la même réponse recalculée, donc le coût
est du temps de compilation et rien d'autre. La forme du correctif n'est pas
un cache : c'est une place où le fait vit une fois pour la durée d'un run.
`OwnershipFacts` est le cas dur, et pour une raison énoncée
(ledger S3-001) : il garde un snapshot autonome parce qu'il survit à un emprunt
mutable du programme.

## §40 — Un registre vivant ne traverse pas deux passes

`field_reclaim` et `drop_insertion` libèrent toutes deux de la mémoire atteinte
par un champ. Chacune a **son** registre, construit par fonction, donc les deux
espaces de backing sont disjoints : un `claim` de l'une ne peut pas répondre
`Held` à l'autre.

**Ce qui est fermé.** Les deux passes partagent désormais le *vocabulaire de
place* (`axle_hir_facts::place::receiver` — `PlaceRoot`,
`projection_field_key`, `lvalue_field_key`), donc elles ne peuvent plus diverger
sur ce qu'est un receveur. Et `field_reclaim` modélise le store comme un
`rebind` : une place porte une **suite de générations**, un store termine celle
qu'il déplace et commence la suivante, et la dernière est remise au teardown par
`withhold(HeldByTeardown)` en fin de parcours. La répartition entre les deux
producteurs est donc un fait que le registre porte, par génération.

**Ce qui reste.** Le plafond *entre* les deux. Il demande un registre unique,
vivant pendant les deux parcours — donc soit une passe unique, soit un état qui
survit entre deux rangs de la table, là où chaque passe prend aujourd'hui
`&mut HirProgram` et ne transmet rien.

**Deux corrections à la formulation d'origine de cette entrée :**

1. *Partager `Withheld` / `ReleasePlan` n'est pas souhaitable.* `ReleaseLedger`
   est générique sur `R` et `P` précisément pour que chaque producteur garde son
   vocabulaire : les motifs de `drop_insertion` (`MovedOut`, `CallerOwned`, …)
   et ceux de `field_reclaim` (`NotEligible`, `ValueReadsField`, …) répondent à
   des questions différentes. Ce qui devait être partagé, c'est la **clé**, et
   ça l'est.
2. *Amorcer le registre de `drop_insertion` avec les dépôts de `field_reclaim`
   ferait fuir.* Un `withhold` est collant et porte sur la place ; le teardown
   se verrait alors refuser la libération de la valeur **finale**. Ce n'est
   correct que sous une identité par valeur, c'est-à-dire sous le `rebind`
   ci-dessus, et donc sous un parcours unique et ordonné.

**Risque.** Réécriture d'une passe mémoire. Branche à soi, `--alloc-stats` sur
tout le corpus des deux côtés.

---

## §80. Un type LLVM est minté au site de lowering, pas demandé au mapper 🟡

`hir_codegen/types.rs::HirTypeMapper` est la porte `HirType` → `BasicTypeEnum`
— elle porte le cache des layouts nommés, les classes-handle (`i32` de
registre), les `T | null` tagués, les traits sans layout propre. Elle n'est pas
la seule à produire des types LLVM.

Comptés sur `axle_codegen/src` :

| forme | sites |
|---|---|
| `context.iN_type()` / `bool_type()` / `ptr_type()` | 269 |
| `.fn_type(…)` — une signature construite sur place | 125 |
| `.struct_type(…)` | 12 |

**Ce n'est pas une violation de CONV-001**, et il faut le dire pour que
l'entrée ne soit pas relue comme telle : CONV-001 admet explicitement qu'un
`&HirType` est une donnée que codegen lit pour choisir ses types LLVM. Le coût
est ailleurs — une signature assemblée à la main peut nommer une largeur et en
construire une autre, ce qui n'est signalé qu'au `module.verify()`, loin du
site. `builtins/bits.rs` a livré exactement cette forme.

**Ce qui est désormais tenu** : les 38 symboles que `abi::runtime_fn` catalogue.
`declare_runtime` construit la signature depuis la ligne du tableau au lieu de
la recevoir du site. Le garde entre sites qui existait déjà ne voyait pas ce
cas-là : il compare une déclaration à ce que le *premier* site avait demandé,
donc tous les sites d'accord entre eux et tous en désaccord avec le runtime
passaient. Reste ouvert ce que le tableau ne couvre pas — les intrinsèques LLVM
et les symboles SIMD par forme, qui n'ont pas de ligne et n'en veulent pas.

**Ce qui le bloque** : rien de conceptuel, mais le périmètre n'est pas un seul
geste. Les 269 `iN_type()` ne sont pas tous la même chose — certains sont la
traduction d'un `HirType` (à faire passer par le mapper), d'autres sont la
largeur *de l'ABI runtime* (`i64` de slot, `i32` de compteur de refcount, `i1`
de prédicat), qui ne vient d'aucun `HirType` et n'a rien à faire dans le mapper.
Trier les deux est le travail ; poser une porte avant de l'avoir fait
déplacerait simplement le problème.

**Et la question à ne pas confondre avec celle-là** : faire parler le kernel en
`HirType` est refusé par R-09, et pas pour la forme. `axle_codegen_kernel` vaut
ce qu'il vaut parce que ses tests montent un module LLVM jouet en dix lignes ;
s'il nommait `HirType`, tester une région de blocs demanderait de fabriquer du
HIR, et un bug du φ se cacherait derrière un bug de la politique sema.

---

## §83. Vingt-quatre `load` / `store` gardent leur type restaté 🟢

Le résidu après les portes `Addr` et les chargements typés. Le compte est passé
de **97 bruts / 43 typés** à **24 / 114** dans la production de `axle_codegen` ;
ce qui reste
n'est pas de l'oubli, c'est trois familles dont chacune bute sur autre chose.

| famille | sites | ce qui bloque |
|---|---|---|
| le pointeur vient du HIR (`deref`, `await` de la boîte de résultat, receveur d'index) | ~6 | le type est `type_mapper.map(&expr.ty)` — il n'existe pas avant le site, donc il n'y a rien à faire porter à l'adresse en amont. `Addr::assume` y serait honnête et sans gain. |
| l'adresse est un objet runtime dont le layout est une convention ABI (champ message d'une exception, tag d'un receveur de trait, en-tête de capacité d'un tableau) | ~8 | l'offset et la largeur vivent dans `axle_common::abi` / `limits`, pas dans un type LLVM. La bonne forme est une porte par objet — comme `shared_strong_field` pour l'en-tête `Shared<T>` — pas un `Addr` posé au site. |
| `store` d'un `const_zero()` agrégat (memset structurel) | ~4 | l'adresse sort d'un `malloc` brut ; il n'y a pas d'allocation typée à qui demander. |

**Pourquoi ce n'est pas urgent** : ces sites restatent un type que le site
*possède* déjà, calculé une ligne au-dessus — là où les 71 sites corrigés
restataient un type déclaré ailleurs, parfois soixante lignes plus haut. C'est
la distance qui fait le risque, pas la répétition.


---

## §88. L'ordre des `use` ne vaut que sur les fichiers que la branche a touchés 🟢

Un fichier lit ses imports en trois groupes — `std`, les crates externes
(`axle_codegen_kernel`, `inkwell`, …), puis `crate::` / `super::` — séparés par
une ligne vide, ce qui laisse rustfmt trier chaque groupe et rend visible d'où
vient un nom. La règle est écrite (G-6) et appliquée aux ~150 fichiers de la
campagne des portes du kernel.

Le reste de `crates/` est encore en un seul bloc trié alphabétiquement, où
`crate::error` précède `axle_codegen_kernel::` sans que ce soit une décision.

**Ce qui le bloque** : rien, sinon la taille — le geste est mécanique et
vérifiable (`cargo fmt` puis `clippy`), mais il touche presque tous les fichiers
du dépôt et noierait n'importe quel diff avec lequel il voyagerait. Il vaut son
propre commit, et rien d'autre dedans.

**Le piège à connaître** : un fichier de test porte des fixtures Rust dans des
`r#"…"#`, dont les lignes commencent en colonne 0 par `use`. Un script qui
balaie tout le fichier réécrit la fixture — et une fixture de
`axle_internal_lint/tests/passes.rs` compte précisément ses lignes `use`. Ne
traiter que le premier bloc d'imports après l'en-tête.

---

## §89. Les 135 largeurs restantes de `hir_codegen` attendent un fait, pas une porte 🟢

`hir_codegen` demande encore 135 fois une largeur au `Context` du porteur :
`cg.context.i64_type()` et ses frères. La tentation est d'ajouter
`FnBuilder::i64_type()` et de balayer. **C'est mesuré, et ça ne paie pas** : le
balayage a été écrit puis annulé, et il rallongeait le code.

La raison est que la largeur y sert deux choses, et une seule est un fait :

| usage | ce que ça vaut |
|---|---|
| minter une constante (`const_exact(i64_ty, n)`) | `const_exact_of(IntKind::I64, n)` supprime la liaison — sauf que dans la majorité des fichiers la liaison survit pour autre chose, et l'appel s'allonge d'un import |
| nourrir un `fn_type`, un `load`, un `ptr_to_int`, un `array_type_of` | le site a besoin d'un type LLVM, et le demander au builder plutôt qu'au contexte est un renommage |

Ce qui paie est ailleurs, et le compteur de références l'a montré : une largeur
qui est un **fait d'ABI énoncé deux fois**. Elle est désormais nommée une seule
fois (`limits::SHARED_COUNT_KIND`), l'offset du champ suivant en dérive, le
kernel construit le type LLVM depuis elle et le site de lowering le lit sur
l'`Addr`. Reste la même forme ailleurs : **l'id de classe d'exception est `i32`
à cinq sites** (`exceptions/{dispatch,throw,try_layout,post_call_check}.rs`),
et sa largeur est un contrat avec `axle_register_exception_class` côté runtime,
pas un type LLVM choisi au site.

**Ce qui le bloque** : rien de conceptuel. Le geste est celui du refcount —
nommer le `IntKind` là où le contrat vit (`axle_common`), le faire lire par la
porte qui construit l'adresse, et laisser le site lire la largeur sur ce qu'il
reçoit. Ce qui manque est la porte : l'id de classe n'a pas d'accesseur kernel
équivalent à `shared_strong_field`, donc il n'y a encore rien qui porte la
largeur jusqu'au site.

**Le garde qui existe déjà** : `inkwell-does-not-grow` ne compte pas ces
sites — `cg.context.i64_type()` ne nomme pas `inkwell`. Une réduction ici ne se
verra donc pas dans son plafond, et c'est la bonne raison de ne pas la mesurer
avec.
---

## §90. `resolve_runtime` est une seconde table nom → symbole 🟡

`abi::runtime_fn` porte `axle_name → llvm_symbol` sur chaque ligne, et
`AbiResolver::resolve_runtime` porte le même couple une seconde fois, en `match`
de vingt-et-une branches — `fn_name::FREE => symbol::FREE`, et ainsi de suite.
Les deux répondent à la même question et rien ne les compare : une ligne dont
l'`axle_name` change laisse le `match` répondre l'ancien symbole, et le site
appelle alors un symbole que la table ne décrit plus.

Ce n'est pas un pur doublon, et c'est ce qui l'a laissé vivre : `resolve_runtime`
répond aussi pour `EXIT` / `SLEEP` / `NOW`, dont le symbole est *mangle* depuis
un chemin de module (`stdlib_symbol::mangle(mod_path::SYSTEM, …)`) et n'est donc
pas une constante qu'une ligne peut porter.

**Repro** : renommer `fn_name::HUGE_FREE` en gardant la ligne du catalogue à
jour ; `cargo test --workspace` reste vert, et `resolve_runtime` continue de
répondre par son `match`.

**Ce qui le bloque** : rien de conceptuel. Le geste est de faire lire la table à
`resolve_runtime` pour les noms qu'elle porte, et de ne garder le `match` que
pour la famille *mangled*. Le garde qui scelle la classe est un test qui balaie
les lignes du catalogue et exige que `resolve_runtime` réponde le `llvm_symbol`
de chacune — il faut l'écrire d'abord, et le voir rouge sur un `match` désaccordé.
