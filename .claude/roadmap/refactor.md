# Refactor & maintenance 🔧

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette technique iso-comportement. Aucun changement de surface observable.*

---

### 10. Maintenance refactors

#### 10.1 Oversize files (> 450 LoC) — split needed

The cap is `axle_internal_lint` `file-too-long`'s (CONV-017), which scans only
`.rs`; a `.axle` file over the cap is invisible to the rule, so the ones taken up
here are read off the stdlib by hand. The demo programs under `tests/programs/`
also exceed the cap and are not listed: they are sample sources, not shipped
surface.

Repro for the whole table: `for f in $(find crates/5-stdlib/axle_stdlib/axle -name '*.axle'); do n=$(wc -l < "$f"); [ "$n" -gt 450 ] && echo "$n $f"; done | sort -rn`.

A verdict of **one subject** means the file reads as a single responsibility the
cap misprices; a verdict naming a seam is a CONV-018 split, and is soft
(judgement, not a rule the lint can hold).

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/text/text.axle`             | 1397 | One subject: the free functions over the primitive `string` its module doc names. Its single class, `StringBuilder` (a mutable byte buffer, the last third), is where a seam would be if one were wanted; the free functions are not. |
| `axle_stdlib/axle/io/io.axle`                 | 1161 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Soft/judgment item. |
| `axle_stdlib/axle/text/json.axle`             | 842 | CONV-018 split along the two surfaces its own module doc names: validation (`jsonValidate` + the recursive-descent parse) and the stringification helpers (escape / quote / primitive converters). Soft/judgment item. |
| `axle_stdlib/axle/collections/hashmap.axle`   | 694 | One subject: one pure-Axle SwissTable `HashMap<K, V>`; the private `__*` helpers are its own internals. |
| `axle_stdlib/axle/numeric/math.axle`          | 637 | > **À reconfirmer :** fichier absent de la table précédente ; recommandation à lire sur le fichier. |
| `axle_stdlib/axle/net/net.axle`               | 600 | One subject: the TCP transport (`Wire`, `Socket`, `ServerSocket`, `InetAddress`) plus the two stream adapters, whose whole job is to carry `std/io`'s method shapes exactly so conformance stays a one-word change — adapters beside the socket that mints them. |
| `axle_stdlib/axle/collections/arraylist.axle` | 691 | One subject: one `ArrayList<T>`; the `__introsort*` / `__radixSort` family is the private sort backend of the same buffer. |
| `axle_stdlib/axle/text/boxing.axle`           | 692 | One subject: the radix (binary / hex / octal) surface the primitive-method table has no row for, plus the two static-utility facades (`Float`, `Char`) it likewise does not admit. |
| `axle_stdlib/axle/io/path.axle`               | 572 | One subject: `Path` and the lexical helpers it is built from; the ISO C stdio bindings are a confinement inside it, not a second subject. |
| `axle_stdlib/axle/concurrent/concurrent.axle` | 657 | CONV-018 split along the five groups its section banners name (async, locks & conditions, channels, atomics, synchronization aids): 11 classes + 2 traits in one file. Soft/judgment item. |
| `axle_stdlib/axle/time/datetime.axle`         | 508 | One subject: UTC calendar time over `i64` millis, with `LocalDateTime` as its single class. |
| `axle_stdlib/axle/text/version.axle`          | 489 | One subject: SemVer 2.0.0 parse / validate / compare — free functions over one grammar, no class. |
| `axle_stdlib/axle/text/url.axle`              | 455 | One subject: RFC 3986 percent-encoding plus best-effort component decomposition — free functions, no class. |
| `axle_stdlib/axle/net/httpcall.axle`          | 451 | One subject: one request built and sent, with `HttpRequest` as its single class. |

**Où** : les fichiers `.axle` du tableau, sous `crates/5-stdlib/axle_stdlib/axle/`.
**Docs** : `.claude/docs/stdlib/io.md` (surface `std/io`) ; `.claude/docs/stdlib/` pour le reste.
**Proposition** : `io/io.axle` et `text/json.axle` se découpent le long des surfaces que leur
doc de module nomme (CONV-018) ; `concurrent/concurrent.axle` le long de ses cinq bandeaux ;
les autres restent un sujet unique, mais leur taille est à relire, pas à corriger.
**Preuve** : `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` (forme des métadonnées figée) et
`cargo test -p axle_cli --test integration` restent verts ; `cargo build -p axle_stdlib` sans
symbole orphelin.
**Ce qui bloque** : le seuil est un jugement (la règle `file-too-long` ne lit pas les `.axle`) ;
chaque découpe change les chemins de `use` des utilisateurs de `std/io` et `std/concurrent`.
**Taille** : M pour `io` et `concurrent`, S pour `json`, à relire pour le reste.
**Dépendances** : `docs/` (surface `std/io`) si les chemins publics changent.

#### 10.2 Folder re-clustering proposed

Résidu ouvert : `axle_codegen/src/hir_codegen/ctx/` porte `cleanup/` (le
dispatcher `Cleanup` et l'ordre partagé des chaînes de sortie propre et de
déroulement) et `cleanup_chain.rs` (332 lignes, les méthodes de vidage sur
`ProgramCodegen`). Ce sont un **mécanisme**, pas un carrier : leur famille
naturelle est `exit/`, où vit déjà la chaîne de sortie de corps. Ce qui les
retient est la portée : leurs lecteurs sont `runtime/synchronized.rs` et
`exceptions/{throw,unwind,post_call_check}.rs`. Repro :
`git grep -ln 'cleanup_chain\|ctx::cleanup' -- crates/3-codegen/axle_codegen/src`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cleanup/{dispatch,mod,steps}.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cleanup_chain.rs` ;
lecteurs `crates/3-codegen/axle_codegen/src/hir_codegen/runtime/synchronized.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/{throw,unwind,post_call_check}.rs`.
**Docs** : `.claude/docs/codegen/` (page de sortie de corps) > **À reconfirmer :** page exacte.
**Proposition** : déplacer le mécanisme de sortie propre vers `exit/` ; `ctx/` ne
garde que les carriers. Les lecteurs importent alors la chaîne depuis `exit/`.
**Preuve** : `cargo test -p axle_cli --test integration` (corpus compile-et-exécute,
tripwire double-free) reste vert ; le repro `git grep` ci-dessus ne rend plus `ctx::cleanup`.
**Ce qui bloque** : la portée des lecteurs (trois modules hors `ctx/`), pas la forme du dossier.
**Taille** : S.
**Dépendances** : aucune.

#### 10.4 Visibility refactor

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/program_codegen.rs:200`
(`ProgramCodegen::state`, `pub(crate)`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/emit_state.rs`
(champs `EmitState` `pub(crate)`, autour de la ligne 427).
**Docs** : `.claude/docs/codegen/` (carriers `ProgramCodegen` / `EmitState`).
**Proposition** : rendre les champs privés et passer par des méthodes sur le
carrier (CONV-010), une par famille d'accès.
**Preuve** : `cargo test -p axle_cli --test integration` reste vert ; le repro
ci-dessous donne le même compte avant et après la migration.
**Ce qui bloque** : l'invasivité — les accès sont nombreux et répartis sur toute
`axle_codegen/src`. Repro : `git grep -c 'cg\.state\|self\.state' -- crates/3-codegen/axle_codegen/src`.
**Taille** : L (mécanique, large).
**Dépendances** : aucune.

#### 10.5 Pipeline build vs CLI duplication

Le préfixe `lex / parse / sema::analyze_with_opts` est copié plus de deux fois :
`crates/6-tools/axle_cli/src/pipeline/mod.rs` (`analyze_capturing`, qui passe par
`tokenize_with_source`), `crates/5-stdlib/axle_stdlib/build.rs` (`axle_lexer::tokenize`),
et les appelants de `axle_runtime/build.rs`, `axle_mcp` et `axle_lsp`. Extraire le
préfixe dans un crate `axle_frontend` dédupliquerait, mais un script de build ne
peut pas dépendre de `axle_cli` : le crate neuf reste la seule voie.
Reconsidérer si la duplication produit une divergence ; aujourd'hui tous les chemins
appellent `analyze_with_opts` directement.

**Où** : voir ci-dessus.
**Docs** : `.claude/docs/overview/` (pipeline) > **À reconfirmer :** page exacte.
**Proposition** : un seul point d'entrée front-end (`lex → parse → analyze`) fourni
par un crate de la couche basse, appelé par tous les consommateurs.
**Preuve** : `cargo test -p axle_cli --test integration` ; `cargo build -p axle_stdlib`
produit le même jeu de bitcode qu'avant.
**Ce qui bloque** : le crate neuf (build scripts vs `axle_cli`), et la couche à choisir.
**Taille** : M.
**Dépendances** : aucune.

#### 10.6 DRY helpers

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes.

- **Walk + try-rewrite glue des réécrivains de sema.** Le macro
  `bottom_up_rewriter!` n'existe pas ; la duplication, elle, reste : 55 fichiers de
  `crates/2-sema` appellent `walk_hir_expr_mut` (repro :
  `git grep -l walk_hir_expr_mut -- crates/2-sema | wc -l`). `BlockReacher` existe
  déjà dans `crates/0-base/axle_hir/src/visitor/rewrite.rs`. Un helper unique
  (macro ou fonction sur `walk_hir_expr_mut`) génère le visiteur et la récursion.
- **Contexte « fonction courante » recopié dans le LSP.** `crates/6-tools/axle_lsp/src/goto.rs`
  (`Finder`) et `crates/6-tools/axle_lsp/src/references.rs` (`CursorClassifier`,
  `Collector`) portent chacun un `current_fn: Option<FunctionId>` ad hoc. Un visiteur
  de base commun le porte une fois.
- **`Slot<'ctx>` trait** (C1), low priority. `LocalSlot` / `ParamSlot`
  (`crates/3-codegen/axle_codegen/src/hir_codegen/state/slot.rs`) restent deux enums.
  À faire seulement si un troisième genre de slot (capturé, adossé à un phi) apparaît.
- **`#[allow(clippy::too_many_arguments)]` — quatre sites restants.**
  `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/path/scoped_call.rs`
  (`scoped_path_call`), `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/plan.rs`
  (`plan_for_class`), `crates/2-sema/axle_sema_kernel/src/dataflow/forward.rs`,
  `crates/6-tools/axle_lsp/src/code_actions_gen.rs` (`type_member_actions`). Chaque
  liste plate attend un `XxxPlan` / `XxxSpec` / `XxxLayout` (CONV-014) : le gain
  n'est pas en lignes, c'est l'inversion rendue impossible. Repro :
  `grep -rn "too_many_arguments" crates/2-sema crates/3-codegen crates/6-tools`.

**Docs** : `.claude/docs/sema/` (passes de réécriture) > **À reconfirmer :** page exacte.
**Proposition** : un seul helper de réécriture bottom-up et un seul visiteur « fonction
courante » ; les quatre listes plates reçoivent leur struct de groupe.
**Preuve** : `cargo test --workspace` vert (dont `axle_internal_lint`) ; les tests
d'IR du corpus `axle_cli --test integration` restent verts, car la réécriture ne doit
rien changer à la sortie.
**Ce qui bloque** : rien de conceptuel ; le volume de fichiers touchés. Chaque site
est une refactorisation à part.
**Taille** : M (réécriture) / S (too_many_arguments).
**Dépendances** : aucune.

#### 10.7 Naming + visibility opportunistic cleanups

Two low-priority residuals, opportunistic pickup :

- **Trois `pub fn` libres de `hir_builder`** — `build_hir_with_opts`,
  `build_hir_recovering_with_opts`, `build_workspace_with_opts`, définies dans
  `crates/2-sema/axle_sema/src/hir_builder/api.rs` (l.296, 351, 375) et
  ré-exportées par `hir_builder/mod.rs:51` (`pub use api::{...}`). Elles ne reçoivent
  que les wrappers de `crates/2-sema/axle_sema/src/lib.rs` (l.54, 67, 78).
  `hir_builder` est déjà `pub(crate)` (`lib.rs:20`) : le passage à `pub(crate)` est
  cosmétique. Le builder `AnalyzeOptions` reste `pub` (consommé par la CLI, le LSP,
  `axle_stdlib/build.rs`).
  **Preuve** : `cargo test --workspace` ; un audit des appelants avant de baisser la visibilité.
  **Taille** : S. **Dépendances** : aucune.
- **Documentation des `pub const` cross-crate** — `crates/0-base/axle_common/src/abi/fn_name.rs`
  porte la plupart de ses `pub const` sans `///` (un `//` de fin de ligne à la place).
  Un balayage ligne à ligne est nécessaire pour mesurer l'écart. Priorité S3, chantier séparé.
  **Preuve** : `axle_doccheck` (`cargo test --workspace`) reste vert.
  **Taille** : M. **Dépendances** : aucune.

#### 10.8 Runtime — SSOT mémoire

Résidu de l'audit de responsabilité côté `axle_runtime` : trois endroits où la
même décision est prise plusieurs fois.

**Où** : `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs` (`align_up` l.120,
`MAX_FREELIST_CHUNKS = 8` l.38), `crates/4-runtime/axle_runtime/src/mem/recycle/block_cache.rs`
(`class_bytes` l.183, `DEPTH_CAP = 64` l.69), `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs`
(`round_up_to_huge` l.176), `crates/4-runtime/axle_runtime/src/concurrency/frame_pool.rs`
(`BUCKET_CAP = 1024` l.58) ; côté codegen, `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs`.
**Docs** : `.claude/docs/runtime/` (mémoire, recycleurs) ; `.claude/docs/memory/tiers/overview.md`.

- **Deux disciplines d'overflow pour l'arrondi à la puissance de deux.**
  `align_up` (addition nue, bornée par `CHUNK_SIZE`), `class_bytes` et
  `round_up_to_huge` (saturants). Un helper commun paramétré par la discipline
  retire le risque qu'une quatrième copie choisisse au hasard.
- **Trois plafonds de caches thread-local** pour une même politique (chaque thread
  recycle dans son cache, borné) : `MAX_FREELIST_CHUNKS`, `DEPTH_CAP`, `BUCKET_CAP`.
  Un `BoundedFreeList` commun rendrait la politique explicite par site.
- **Classe de taille de `shared_alloc` recalculée à l'exécution** (`class_bytes` /
  `class_index`) alors que `sizeof(T)` est une constante LLVM au site d'appel. Les
  deux sont déjà `const fn` ; reste à porter la formule dans `axle_common::limits`
  pour que le site d'appel la plie.

**Preuve** : `cargo test -p axle_cli --test integration` (tripwire double-free) et les
tests unitaires `mem/` du runtime, rouges sans le fix si une discipline diverge.
**Ce qui bloque** : rien d'architectural ; le choix de la discipline par site reste à trancher.
**Taille** : S (arrondi), M (cache commun), S (classe de taille).
**Dépendances** : aucune.

---

#### 6.6 Other open codegen items

**Où** : `crates/3-codegen/axle_codegen_kernel/src/builder/{call_args,consts,downcast,instruction,type_family}.rs`
(`ScalableVector`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/{alloc/arena_alloc.rs,builtins/strings.rs,builtins/string_clone.rs,loops/idiom.rs}`
(`byte_gep` hors preuve) ; `crates/3-codegen/axle_codegen/src/hir_codegen/{mod.rs,expr/mod.rs,expr/leaves/mod.rs,stmt/mod.rs,alloc/mod.rs,runtime/mod.rs}`
(`allow(unused_imports)`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/mem/new_array.rs` (`// SAFETY:`).
**Docs** : `.claude/docs/codegen/` (builder kernel, `byte_gep`) > **À reconfirmer :** pages exactes.
**Proposition** : chaque sous-item ci-dessous se ferme par son propre geste (voir ligne par ligne).
**Preuve** : `cargo clippy --workspace --all-targets -- -D warnings` (allow inutiles) ;
`cargo test -p axle_cli --test integration` vert.
**Ce qui bloque** : voir chaque sous-item.
**Taille** : S à M selon le sous-item.
**Dépendances** : aucune.

- `BasicTypeEnum::ScalableVectorType` / `BasicValueEnum::ScalableVectorValue` :
  des bras de `match` qui dépendent silencieusement des types LLVM SVE. Ils vivent
  dans le kernel, seul crate qui nomme encore les enums d'inkwell. Repro :
  `grep -rn ScalableVector crates/3-codegen/axle_codegen_kernel/src`. Bloqué tant
  qu'inkwell ne gate pas ces variantes derrière une feature ; alternative, un
  `unimplemented_unreachable_branch!`.
- **`byte_gep` reste la porte `unsafe` brute** alors que chaque GEP d'élément porte
  une preuve (`IndexProof`). Six sites ouvrent `unsafe { cg.ir().byte_gep(...) }`,
  chacun avec son `// SAFETY:` concret. Ce qui manque est un mécanisme qui rend
  l'affirmation vérifiable. Fermer exige d'étendre `bounds` du kernel à un offset
  d'octet : un changement de design, pas un nettoyage. Garde future : le lint de
  forme `raw-cond-br-outside-region`, appliqué à `byte_gep`.
- **`#[allow(unused_imports)]` sur six fichiers de câblage.** Le motif est expliqué
  une fois, à `hir_codegen/expr/mod.rs:36-38`, et nulle part ailleurs. Pointer les
  cinq autres vers cette explication, et vérifier que chaque symbole ré-exporté a
  encore un consommateur enfant.
- **Triage des `as usize` non fait.** L'essentiel est `Id.0 as usize` (bénin). Deux
  classes à trier : un `len()` ou un compte réduit à un type plus petit (`try_from`,
  ou une justification nommant la borne de `axle_common::limits`), et un littéral
  réduit sous 64 bits (passer par `int_eval` `fits`). Le 32 bits se ferme en
  déclarant le 64 bits seul, avec le même `compile_error!` que `axle_runtime`
  (`exception/native_throw.rs`). Repro : `grep -rn " as usize" crates/2-sema crates/3-codegen`.
- **Aucun gate ne tient « un `unsafe` = un `// SAFETY:` ».** Tous les `unsafe` de
  `crates/3-codegen` en portent un aujourd'hui, mais rien ne le garantit. Remède : une
  passe `axle_internal_lint` sur l'arbre syntaxique (pas un `check_*.sh`), avec les
  fixtures rouge/vert de `tests/passes.rs`. Et nommer la constante de `axle_common::limits`
  qui rend le produit `count × sizeof` non débordant, dans les deux `// SAFETY:` de
  `mem/new_array.rs`.
- 32 bits non supporté : les clés de cache `u64` atténuent le problème immédiat ;
  un support complet demande un balayage des cibles.
- **Thunk de `spawn` (`concurrency/thunk.rs::emit_ctor_alloc_call`)** refait à la main
  la séquence `malloc + zero-init + appel de constructeur` que `alloc/heap.rs::lower_alloc`
  possède pour `new T()`. La pose de l'étiquette RTTI est déjà partagée (`cg.stamp_tag`)
  et le `malloc` passe par `cg.emit_struct_malloc`. Reste les étapes zero-init et ctor.
  **Ce qui bloque** : découpler `lower_alloc` de sa source d'arguments HIR (le thunk
  détient des valeurs LLVM déjà dépliées, pas du HIR).
#### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`crates/3-codegen/axle_codegen/src/hir_codegen/loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `new_array` (`crates/3-codegen/axle_codegen/src/hir_codegen/mem/new_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`crates/3-codegen/axle_codegen/src/binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`crates/2-sema/axle_sema/src/hir_builder/tables/names.rs:85`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.
- `runtime_attrs::CATALOG` (`crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/plan.rs`)
  keys its attributes by **symbol name**, which reads like the name-derived-fact landmine but is not one: it describes the frozen
  runtime library and libc, not a per-program fact, so no sema pass can
  disagree with "`malloc` returns noalias". Its hand-copied golden matrix is
  debt, not a risk — do not re-open it as a CONV-001 violation.

**Où** : les chemins ci-dessus.
**Docs** : `.claude/docs/codegen/binary/linker.md` (timeout, « Limits / Uncabled ») ;
`.claude/docs/sema/lowering/type-resolution.md` (`IdTable`).
**Proposition** : chaque sous-item est une dérogation documentée. Le ledger ne le rouvre
que si le blocage nommé disparaît (voir ligne par ligne). > **À reconfirmer :** `IdTable::freeze`
et `runtime_attrs::CATALOG` ne portent aucun blocage actif ; s'ils ne sont pas des travaux
ouverts, les deux puces partent.
**Preuve** : `catalog_matches_golden_attribute_matrix_exactly` (plan.rs) reste vert pour
le matrice dorée ; `assert!` de `IdTable` testé par la suite `axle_sema`.
**Ce qui bloque** : `is_same_buffer` attend la réécriture d'ownership ; `new_array` attend
un drapeau opt-in ; le timeout de lien attend une dépendance `wait-timeout` ou un pipe+thread.
**Taille** : S (chaque sous-item pris seul).
**Dépendances** : réécriture d'ownership (pour `is_same_buffer`).

---

#### 15.7 LSP handler taxonomy (optional)

**À déplacer :** `tooling.md` (le chantier LSP y est déjà tenu, voir `§7` et `lsp-roadmap.md` P0).

**Où** : `crates/6-tools/axle_lsp/src/lib.rs` (liste des `pub mod` plats), modules
`goto.rs`, `references.rs`, `rename`, `diagnostics`, `requests` ; dossiers déjà faits :
`crates/6-tools/axle_lsp/src/completion/`, `hover/`, `inlay_hints/`, `signature_help/`,
`semantic_tokens/`, `code_actions/`.
**Docs** : `.claude/docs/lsp/tree.md`.
**Proposition** : replier les handlers plats restants (une trentaine de modules) dans
des dossiers par handler, avec une interface interne stable pour le point d'accroche Salsa.
**Preuve** : `cargo test --workspace` vert (dont les tests `axle_lsp`) ; aucune
régression de hover ou de goto dans le corpus LSP.
**Ce qui bloque** : la décision Salsa (chantier LSP) ; le repli seul ne rapporte rien
et touche chaque module de premier niveau.
**Taille** : M.
**Dépendances** : décision Salsa (LSP).

`axle_lsp` keeps its handlers as flat top-level modules. The optional
step is foldering each dispatcher handler into `handlers/{hover,
completion, goto_def, code_action, …}.rs` with a stable internal
contract, so the Salsa layer can plug in per-handler.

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

- **`Borrows` refcount skip** (`alloc/refcount/inc.rs` + `dec.rs`
  `refcount_inc`/`refcount_dec`): the "skip the net-zero count bump"
  decision reads the sema-stamped `param_is_borrows`, but keys it on
  `if let HirExprKind::Param(pid) = &inner.kind` — an emission-shape
  choice gated on the operand's `.kind`. Contract-pure fix: stamp the
  net-zero skip on the `RefcountInc`/`RefcountDec` HIR node (axle_hir +
  sema `refcount_balance`) so codegen reads a bool and drops the `.kind`
  unpack. Note this `if let` form is invisible to the lint rule
  `kind-match-outside-dispatcher` (CONV-002), which asks its question on
  the variants being matched but only ever from `ExprMatch` and from a
  `matches!` invocation — an `if let HirExprKind::… = &e.kind` is a third
  spelling of the same decision and is not visited. A future
  fact-deriving `if let … = &e.kind` would therefore evade the gate.
  Hardening the rule to that form, with the reject/accept pair its
  `tests/passes.rs` cases already carry, and whitelisting this one
  legitimate variant-unpacker, is the tooling-side companion.
- **A residual `TypeParam` reaches codegen as a mute `i8`.**
  `hir_codegen/types/table.rs:234` maps `HirType::TypeParam(_)` to
  `IntBits::B8`, where the sibling `Error` arm one line below returns
  `internal_err`. The comment justifies it ("a generic *template* body…
  emitted into the bitcode and never called"), but nothing gates the
  "never called" claim: a residual `TypeParam` in a body codegen does emit
  miscompiles with no diagnostic. Decide — a typed refusal, or a check that
  pins the template-body claim. The `Debug`-keyed monomorphisation key
  (`hir_builder/ctx/generics.rs:49`, injective only because `HirType`'s
  derived `Debug` happens to be) is the adjacent half, already recorded in
  `§0.05` as disproportionate to make structural.
- **`HirCallTarget::TraitMethod` carries a bare `u32`.**
  `crates/0-base/axle_hir/src/expr/call_target.rs:36` — `method_index: u32` indexes
  `HirTypeDef::Trait.methods`. CONV-016 wants a newtype; no neighbour can
  be swapped for it today, so this is low value, but a second bare index of
  the same shape would be silently interchangeable. Fold into whoever
  touches the dispatch target next.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/refcount/inc.rs` et `dec.rs`
(`if let HirExprKind::Param(pid) = &inner.kind`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/types/table.rs:234` ;
`crates/0-base/axle_hir/src/expr/call_target.rs:36` ; lint `crates/7-dev/axle_internal_lint/src/passes/kind_match_outside_dispatcher.rs`
(ne visite que les bras `match` et `matches!`).
**Docs** : `.claude/docs/codegen/` (refcount, type mapping) ; `.claude/docs/codegen/` `type-mapping.md` > **À reconfirmer :** chemin exact.
**Audit de référence** : `.claude/audit/contract/CONTRACT_GENERIC_MONO_KEY_2026-07-13.md`
(F2, S2 latent), `.claude/audit/contract/CONTRACT_METHOD_VTABLE_DISPATCH_2026-07-13.md` (F2, S3).
**Proposition** : (1) stamper le saut de l'incrément net-zéro sur le nœud
`RefcountInc` / `RefcountDec` (sema `refcount_balance`), pour que codegen lise un booléen ;
(2) étendre le lint à la forme `if let HirExprKind::… = &e.kind` avec une paire rouge/verte ;
(3) un refus typé pour un `TypeParam` résiduel, ou un contrôle qui fixe l'affirmation
« jamais appelé » ; (4) un newtype pour `method_index`.
**Preuve** : fixtures rouge/verte de `tests/passes.rs` (lint) ; `cargo test -p axle_cli --test integration`
reste vert ; un test rouge sans le refus du `TypeParam` (corps de template émis).
**Ce qui bloque** : (1) un stamp que sema n'émet pas encore (inter-crate) ; (3) la décision
refus ou contrôle ; (4) aucun voisin ne peut être échangé aujourd'hui.
**Taille** : M (1, 3), S (2, 4).
**Dépendances** : sema `refcount_balance` pour (1).

### 22.4. Deux descentes HIR→CFG ne sont pas passées sur `cfg::descent` 🟢

`axle_hir_facts::cfg::descent` porte la descente structurée partagée, et deux passes
la pilotent : `drop_insertion::local_cfg` et
`loop_bounds_hoist::unconditional` (fn `unconditional_accesses` ; `every_iteration`
n'est qu'un nom de test). Deux autres pilotent encore le `StructuredBuilder` du
kernel elles-mêmes — `hir_analyses::bounds_redundancy::scan` et
`hir_analyses::relational::cfg`, exactement deux, aucune troisième — et elles
**divergent déjà** : trois lectures du même langage qui ne s'accordent ni sur
leur couverture ni sur leur structure.

- Divergence de couverture : `scan` modélise `ForOf` (comme un `while` sur
  l'itérable, `scan.rs:274-277`), la relationnelle non (elle tombe dans son arm
  par défaut, `stmt.rs:151`). La relationnelle modélise `throw` en terminateur
  (`graph/cfg/stmt.rs:54-59`) ; treize statements de nettoyage (`stmt.rs:135-147`),
  `ReclaimSlot` traité à part dans la spine de la place (`stmt.rs:123-127`).
- **`relational::cfg` *est* en deux temps**, et c'est le point qui change tout :
  `build_units` marche la passe sur un **clone** du corps
  (`relational/dataflow/units.rs:70-71`), puis la phase 4 — « the only mutable
  walk, and the only place the real body is touched » (`relational/mod.rs:229`)
  — re-marche le **corps réel** (`mod.rs:243-244`), et les deux sont appariés par
  le **même** compteur `access_ix`, remis à zéro à chaque marche, avec le
  commentaire « The counter advances in both phases so the numbering stays
  aligned » (`graph/cfg/expr.rs:103-125`). Le `//!` que l'entrée citait parle de
  l'absence d'une liste *parallèle au graphe*, pas de l'absence d'une seconde
  *marche* : la phase que l'entrée croyait propre à `scan` est **commune aux
  deux**.

**Ce qui les retient, dans l'ordre où ça bloque :**

1. **L'obstacle partagé — la seconde marche mutable appariée par numéro
   d'accès.** Les deux parcourent le corps deux fois : une marche qui
   *enregistre* chaque accès indexé, une qui *estampille* la
   `BoundsCheckPolicy` de ceux que l'analyse a élus, appariées par le fait que
   le n-ième accès du second parcours est le n-ième du premier. `descend` ne
   rend qu'un `BuiltCfg` sur un corps **immuable** : il n'a pas de seconde phase
   mutable, et la donner en dupliquant l'ordre d'évaluation dans un jumeau
   `DescendMut` recrée la divergence qu'on retire. Il faut un seul ordre décrit
   une fois, consommé dans les deux sens — **et ce mécanisme n'existe pas
   aujourd'hui**.
2. **L'obstacle propre à `relational` — le vocabulaire de `Part`.** La
   relationnelle a besoin de nœuds d'hypothèse *polarisés* (`if (i < n)` prouve
   `i < n` dans une branche et `i ≥ n` dans l'autre, cf.
   `graph/cfg/wire::assume_payload(cond, truth)`), et `cfg::descent` frappe
   `guard_true`, `guard_false`, `exit_join` et les jonctions de branche toutes
   sous le même `Part::Synthetic` opaque (`descent.rs:250-266, 380`). Un
   consommateur ne peut pas distinguer « l'arme vraie de cette condition »
   d'« une jonction ». L'ouvrir demande une variante qui nomme la garde et sa
   polarité (`Part::Guard { cond, truth }`), et elle doit couvrir aussi le cas
   `if`, où `descent` ne mint **aucun** nœud synthétique parce que les bras
   *sont* le nœud-condition (`descent.rs:241-246`). C'est une extension petite
   et bien définie — le prérequis réel de cette migration-là.

**Une troisième divergence, de structure et non de couverture** : `descent`
joint un `if` par `close_branch`, qui mint un nœud-jonction
(`descent.rs:250-254`), tandis que `scan` et `relational` joignent par
`Frontier::union` **sans nœud**, faisant du *prochain* nœud la jonction
(`scan.rs:268`, `stmt.rs:78`). Les trois lectures sont valides ; aucune n'est un
défaut, mais un partage doit trancher laquelle la porte commune adopte.

**Ce n'est pas un défaut de correction, et il faut le dire pour que la ligne ne
soit pas relue comme telle** : les deux passes sont des analyses *must* qui
**bail** sur tout ce qu'elles ne modélisent pas (`scan.rs:292-295`,
`stmt.rs:151-154`), et *bail* vaut garde conservée. Leurs sorties
(`BoundsCheckPolicy`) sont indépendantes — aucune ne consomme le graphe de
l'autre — donc trois graphes différents pour le même HIR ne peuvent pas produire
un résultat faux : chacun est interne à sa passe et chacune est conservatrice. Le
coût est la **duplication** et le risque qu'une quatrième lecture apparaisse, pas
un miscompile.

Et le faire « à comportement identique » veut dire garder leur jeu de refus tel
quel via `Descend::admits` — l'élargir changerait quelles fonctions reçoivent
une réponse, dans une passe d'élision de bornes, ce qui se décide avec ses
propres mesures et pas en effet de bord d'un partage. La garde de cette mesure
existe : `bounds_redundancy_ir.rs` et `relational_bound_ir.rs` côté intégration,
qui doivent rendre le **même** nombre de gardes élidées avant et après.

**Préalable nommé, non instruit** : `relational::width_stamp::stamp(program, …)`
(`relational/mod.rs:205`) mute le programme **entre** la marche sur clone et la
marche sur le corps réel. Si cette mutation réordonnait un jour un accès indexé,
l'appariement par `access_ix` désignerait le mauvais accès — un miscompile dans
l'analyse, silencieux. Aucun défaut observé ni repro à ce jour ; à lire le jour
où cette passe touche la structure des `Index`.

**Où** : `crates/2-sema/axle_hir_facts/src/cfg/descent.rs` (`plan()` l.251-260,
`Part::Synthetic` pour `guard_true` / `guard_false` / `exit_join`) ;
drivers `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/reclaim/local_cfg.rs`
et `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/unconditional.rs` ;
mains propres `crates/2-sema/axle_sema/src/hir_analyses/bounds/bounds_redundancy/scan.rs`
(`new_build` l.111), `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/graph/cfg.rs`
(`new_build` l.137), `.../relational/dataflow/units.rs` (`build_units`, clone du corps),
`.../relational/run.rs` (stamp), `.../relational/graph/cfg/wire.rs` (`assume_payload`) ;
noyau `crates/2-sema/axle_sema_kernel/src/relational`.
**Docs** : `.claude/docs/sema/analyses/` (bornes, relationnel) > **À reconfirmer :** pages exactes.
**Proposition** : un seul ordre de descente décrit une fois, consommé dans les deux
sens (enregistrement puis estampillage) ; `descent` reçoit une variante `Part::Guard { cond, truth }`
avant que `relational` migre.
**Preuve** : `crates/6-tools/axle_cli/tests/integration/bounds_redundancy_ir.rs` et
`relational_bound_ir.rs` rendent le **même** nombre de gardes élidées avant et après.
**Ce qui bloque** : (1) la seconde marche mutable appariée par numéro d'accès n'existe pas
dans `descend` ; (2) le vocabulaire `Part` ne distingue pas garde et jonction.
Préalable non instruit : `relational::width_stamp::stamp` (`relational/mod.rs`) mute le
programme entre la marche sur clone et la marche sur le corps réel ; à lire le jour où
cette passe touche la structure des `Index`.
**Taille** : L.
**Dépendances** : aucune ; la migration de `relational` dépend de la variante `Part::Guard`.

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

**Où** : `crates/2-sema/axle_sema/src/hir_builder/int_eval/{mod,limits}.rs` (pliage) ;
consommateur `crates/2-sema/axle_sema/src/hir_passes/numeric/const_fold.rs` (`use crate::hir_builder::int_eval`) ;
deux autres pliages : `hir_builder/type_def/enum_.rs` (`eval_const_int`, largeur i64/i128 documentée
différente) et `hir_builder/expr/binary/arith.rs` (`eval_const_arith`) > **À reconfirmer :** ces deux chemins.
**Docs** : `.claude/docs/sema/lowering/` (résolution de types, constantes) > **À reconfirmer :** page exacte.
**Proposition** : extraire le seul pliage vers un crate L0 ; la politique de débordement reste
paramètre du site appelant (critère 2 de `axle_hir_facts` la refuse comme décision).
**Preuve** : `crates/2-sema/axle_sema/tests/invariants.rs` et les tests de `int_eval` ; les
littéraux pliés restent identiques sur le corpus `tests/samples/compile_pass`.
**Ce qui bloque** : la politique de débordement est une décision, donc elle ne descend pas avec le pliage.
**Taille** : S.
**Dépendances** : aucune.

## §32. `HirProgram` porte des tables annexes 🟡

52 champs publics, dont 45 collections, dont **10 clées par `HirNodeId`** —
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

**Où** : `crates/0-base/axle_hir/src/program/mod.rs` (struct `HirProgram`, l.64) ;
`crates/0-base/axle_hir/src/program/fingerprint.rs` (`hash_side_tables` énumère les champs) ;
`crates/0-base/axle_hir/src/build/id_refresh.rs` (`NodeIdRemap`, pont).
**Docs** : `.claude/docs/overview/` > **À reconfirmer :** page exacte (verdict `axle_hir`).
**Proposition** : une décision par table : champ sur le nœud, ou table justifiée
(recherche à l'échelle du programme). Quatre tables clées par `HirNodeId` sont écrites
deux fois (`nonneg_values`, `assume_suppressed`, `discharged_faults`, `call_site_unwind_cleanups`)
— à traiter avec `tooling.md` §16.6.
**Preuve** : `hash_side_tables` (fingerprint) doit couvrir chaque table ajoutée ou retirée ;
`crates/2-sema/axle_sema/tests/invariants.rs` reste vert.
**Ce qui bloque** : la question par table, pas un geste unique ; un découpage
`HirProgram` / `HirFacts` ne change que le nom.
**Taille** : L (une table à la fois : S chacune).
**Dépendances** : `tooling.md` §16.6 (doublons d'écriture).

## §35. Une dérivation à l'échelle du programme est refaite jusqu'à neuf fois 🟢

`axle_hir_facts::ownership::retention::OwnershipFacts::build` parcourt tout le
programme (résolution d'appel, table de propriété par paramètre, plus la
saturation interprocédurale de `param::store_away`). Sa reconstruction par étape
lectrice est **intentionnelle** : l'en-tête de `crates/2-sema/axle_hir_facts/src/ownership/retention.rs`
dit « one build per reader … rewrites leave a stale table ». Ce qui reste à refaire
est `TypeIndices::compute` (voir les sites ci-dessous), et `escape/mod.rs`
(`stamp_escapes`, `promote_stack_allocations`) qui construit deux fois entre étapes.

Ce n'est pas une divergence — c'est la même réponse recalculée, donc le coût
est du temps de compilation et rien d'autre. La forme du correctif n'est pas
un cache : c'est une place où le fait vit une fois pour la durée d'un run.
`OwnershipFacts` est le cas dur, et pour une raison énoncée : il garde un
snapshot autonome parce qu'il survit à un emprunt mutable du programme.

**Où** : `TypeIndices::compute` recalculé à `crates/2-sema/axle_sema/src/hir_analyses/memory/zero_init.rs`
(l.38), `crates/2-sema/axle_sema/src/hir_checks/ctor_field_init/no_constructor.rs` (l.24),
`crates/2-sema/axle_sema/src/hir_checks/exceptions/exception_check.rs` (l.69),
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/driver.rs` (l.72),
`.../drop_insertion/moved_out.rs` (l.541), `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/program_codegen.rs` (l.394) ;
`escape/mod.rs` (`crates/2-sema/axle_sema/src/hir_passes/memory/escape/mod.rs`, `stamp_escapes`, `promote_stack_allocations`).
> **À reconfirmer :** numéros de ligne à relire ; `handover/entry.rs` et `call/resolve.rs` (DtorIndex) non re-vérifiés.
**Docs** : `.claude/docs/sema/analyses/` (escape, ownership) > **À reconfirmer :** page exacte.
**Proposition** : une table d'index par run, posée une fois et lue par les étapes ; la
seule forme qui marche est une place où le fait vit pour la durée d'un run.
**Preuve** : `cargo test -p axle_cli --test integration` (corpus teardown) reste vert ;
les sorties de `escape` identiques avant et après.
**Ce qui bloque** : `TypeIndices<'hir>` emprunte le programme, donc il n'est pas stockable
sur `HirProgram` ; `OwnershipFacts` garde un snapshot autonome (il survit à un emprunt mutable).
**Taille** : M.
**Dépendances** : aucune.

## §80. Un type LLVM est minté au site de lowering, pas demandé au mapper 🟡

`crates/3-codegen/axle_codegen/src/hir_codegen/types/mod.rs` (`HirTypeMapper`, avec `types/table.rs`) est la porte `HirType` → `BasicTypeEnum`
— elle porte le cache des layouts nommés, les classes-handle (`i32` de
registre), les `T | null` tagués, les traits sans layout propre. Elle n'est pas
la seule à produire des types LLVM.

> **À reconfirmer :** les effectifs du tableau ci-dessous ont bougé ; relancer le repro avant de s'y fier.

Repro : `for p in '.int_type(' '.int_type_of(' '.bool_type()' '.pointer_type(' '.fn_type(' '.fn_type_void('; do printf '%s %s\n' "$(git grep -o -F "$p" -- crates/3-codegen/axle_codegen/src | wc -l)" "$p"; done`.

| forme | sites | ce qu'elle porte |
|---|---|---|
| `.int_type(` | 1 | une largeur de stockage choisie sur place |
| `.int_type_of(` | 5 | une largeur d'ABI — slot d'en-tête de tableau, id de classe d'exception, tag RTTI, compte de refcount |
| `.bool_type()` | 8 | le `i1` d'un prédicat |
| `.pointer_type()` | 40 | le pointeur opaque, qui ne vient d'aucun `HirType` |
| `.fn_type(` | 37 | une signature assemblée sur place |
| `.fn_type_void(` | 36 | la même, sans retour |

Les formes brutes d'inkwell ne sont plus appelées à ce niveau : ni `iN_type()`,
ni `ptr_type(`, ni `struct_type(`, ni `float_type(`, ni `void_type()`, et
`array_type` passe par le mapper (`types.rs::HirTypeMapper::array_type`). Le
seul `i64_type()` restant du crate est dans un commentaire.

**Ce n'est pas une violation de CONV-001**, et il faut le dire pour que
l'entrée ne soit pas relue comme telle : CONV-001 admet explicitement qu'un
`&HirType` est une donnée que codegen lit pour choisir ses types LLVM. Le coût
est ailleurs — une signature assemblée à la main peut nommer une largeur et en
construire une autre, ce qui n'est signalé qu'au `module.verify()`, loin du
site. Le cas `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/bits.rs` est clos
(`BitIntrinsicRow::of` est un match total, couvert par `test_every_registered_row…`).

**Ce qui est désormais tenu** : les en-têtes d'objet runtime, et la table
`abi::runtime_fn` (`crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs`) catalogue (repro :
`git grep -c -F 'RuntimeFnDef {' -- crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs`). Un en-tête de tableau, de chaîne ou de
`Shared<T>` se lit par une porte du kernel qui prend son offset *et* sa largeur
au même bloc de `axle_common::limits`, donc aucun site ne peut plus atteindre la
bonne fente à la mauvaise largeur. Le tag `__type_id` suit la même règle par des
portes côté codegen (`rtti_tag`), le kernel ne pouvant pas décider quelle fente
le porte sans nommer une famille de classes — ce que R-09 lui refuse.
`declare_runtime` construit la signature depuis la ligne du tableau au lieu de
la recevoir du site. Le garde entre sites qui existait déjà ne voyait pas ce
cas-là : il compare une déclaration à ce que le *premier* site avait demandé,
donc tous les sites d'accord entre eux et tous en désaccord avec le runtime
passaient. Reste ouvert ce que le tableau ne couvre pas — les intrinsèques LLVM
et les symboles SIMD par forme, qui n'ont pas de ligne et n'en veulent pas.

**Ce qui le bloque** : rien de conceptuel, mais le périmètre n'est pas un seul
geste. Ces appels ne sont pas tous la même chose — la largeur *de l'ABI
runtime* (`i64` de slot, `i32` de compteur de refcount, `i1` de prédicat, `ptr`
opaque, et les `*_KIND` que `int_type_of` prend en argument) ne vient d'aucun
`HirType` et n'a rien à faire dans le mapper, alors qu'un site qui munit la
représentation d'un `HirType` devrait passer par lui. Séparer les deux est le
travail ; poser une porte avant de l'avoir fait déplacerait simplement le
problème.

**Et la question à ne pas confondre avec celle-là** : faire parler le kernel en
`HirType` est refusé par R-09, et pas pour la forme. `axle_codegen_kernel` vaut
ce qu'il vaut parce que ses tests montent un module LLVM jouet en dix lignes ;
s'il nommait `HirType`, tester une région de blocs demanderait de fabriquer du
HIR, et un bug du φ se cacherait derrière un bug de la politique sema.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/types/mod.rs` et `types/table.rs` ;
`crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs` ;
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/runtime_decl.rs` (construction de la signature depuis la ligne du tableau).
**Docs** : `.claude/docs/codegen/` (type mapping, runtime interface) > **À reconfirmer :** pages exactes.
**Proposition** : séparer, dans le mapper, les largeurs qui viennent d'un `HirType`
(passent par lui) des largeurs d'ABI runtime (`i64` de slot, `i32` de refcount, `i1`, `ptr`
opaque, `*_KIND`) qui passent par les portes du kernel. Les intrinsèques LLVM et les symboles
SIMD par forme restent hors tableau.
**Preuve** : `cargo test -p axle_cli --test integration` vert ; le garde entre sites
(déclaration comparée au runtime, pas au premier site) reste rouge sans le fix.
**Ce qui bloque** : le périmètre n'est pas un seul geste. Poser une porte avant la séparation
déplacerait le problème. R-09 interdit au kernel de parler en `HirType`.
**Taille** : M.
**Dépendances** : aucune.

## §0.05 — Adoptions déférées et résidus des campagnes front-end 🟢

**Adoptions déférées** (iso-sémantiques quand faites, gain faible) :
`LocalMinter` (`crates/2-sema/axle_sema/src/hir_passes/temp_local.rs`, existe ; reste à
reconfirmer l'adoption par drop_insertion / materialize_temps) ;
`snapshot_then_stamp` (6 analyses, garantie d'emprunt) ; le seed / write-back
de `LowerCtx` (emprunt + double compteur) ; `stamp_each_function` ; le
collecteur owned-string-decl near-dup (leak-critical) ; côté codegen,
`thunk_counter` → `IdAllocator`.

**Différé (avec raison, chemin scopé)** :
- **Stdlib metadata F1** : fix complet = `generic_body: Option<HirFunction>` → struct
  export shallow (retire le canal de drift ; le canary n'est que partiel). Massif (miroir
  de tout l'arbre HIR).

**Confirmés blocked / disproportionnés (investigués finement, non fixés)** :
- **VECTOR shuffle-via-variable** : exige de const-évaluer l'init d'une variable **au site
  du check dans `hir_builder`**, or `const_fold` tourne *après* (hir_passes) → infra absente
  à ce point. Edge case (latent codegen).
- **GENERICS B6 (clé cache = `Debug`)** : non-bug (le `Debug` dérivé est injectif
  aujourd'hui). Fix « clé structurelle » = cascade `Eq`+`Hash` sur `HirType` et tout ce
  qu'il contient (`FunctionSig`/`ArraySize`/…), OU clé-hash à **risque de collision** (pire).
  Disproportionné pour un smell.
- **VISITOR choke-points** : même le walker le plus simple (`break_continue`) a une
  sémantique **par-variant nuancée** (un `ForLoop` visite init/cond/update à profondeur
  *externe*, le corps à profondeur *interne*) — un classifieur `is_loop()` uniforme
  **changerait le comportement**. Refactor par-walker à haut risque (sûreté mémoire),
  pas un swap mécanique. Latent (aucun trou déclenchable).
- **CROSS F1** : « struct export shallow » pour `generic_body` = mirroir figé de **tout
  l'arbre HIR** (body = `HirBlock`/`HirStmt`/`HirExpr`), énorme. Le canary `size_of` reste
  la garde pragmatique.
- **RUNTIME S3-1** : même verdict que **Stdlib metadata F1** ci-dessus — un fix
  à quatre couches plus un bump de schéma pour une fuite bornée.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/temp_local.rs` (`LocalMinter`) ;
`crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs` (clé de monomorphisation, `Debug`) ;
`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` (`stdlib_metadata_shape_is_pinned_to_schema_version`,
le canari `size_of`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/loops/idiom.rs` ; `.claude/audit/contract/`.
**Docs** : `.claude/docs/sema/lowering/stdlib-generic-monomorphisation.md`.
**Proposition** : chaque entrée « Confirmé bloqué » reste une décision documentée ; une
adoption (`LocalMinter`, `snapshot_then_stamp`, `IdAllocator` pour `thunk_counter`) se fait
seule, iso-sémantique, si elle réduit une copie.
**Preuve** : `stdlib_metadata_shape_is_pinned_to_schema_version` reste vert ; `cargo test
--workspace` pour les adoptions.
**Ce qui bloque** : Stdlib metadata F1 et CROSS F1 demandent un miroir de tout l'arbre HIR
dans `stdlib_meta.bin` (bump de schéma, bincode positionnel) ; VECTOR shuffle-via-variable
exige une const-évaluation à `hir_builder`, avant `const_fold`.
**Taille** : L (F1), S (adoptions).
**Dépendances** : Stdlib metadata F1 dépend du bump `CURRENT_SCHEMA_VERSION`.

**À déplacer :** `features.md` pour « Stdlib metadata F1 » et « CROSS F1 » (ouvertures de
contrat stdlib/HIR, pas du refactor iso-comportement). Le reste reste ici.

## §81 — Collections qui possèdent un élément de classe : la machinerie de reclaim se ferme d'un bloc 🟡

**À déplacer :** `bugs.md` (fuites et double-free évités par construction : une
entrée de bogue, pas une dette de refactor ; l'entrée reste ici jusqu'au
déplacement).

Plusieurs fuites et un signal fragile tiennent au même manque, et se ferment
ensemble ou pas du tout. Aucune n'est un double free : chaque trou penche du côté
de la fuite, par construction.

**Généralisation owned-class.** Le mécanisme existe pour l'élément `string` et
pour `Shared<U>` : leaf `ArrayElementCleanup::FreeString`, stamp d'instance
`HirProgram::owned_string_array_fields` lu par `synth_dtor`, et nœud
`HirStmtKind::ReclaimSlot { place, cleanup }` inséré avant chaque store
d'écrasement par `element_reclaim::insert_reclaim_and_mark_moves` sous le
gate public-mutator.

Ce qui est fait : la voie owned-class existe. `ArrayElementCleanup::classify`
rend `DtorThenFree` pour `HeapOwned<Classe>` **contre une preuve** (tests
`test_classify_owned_class_with_evidence_destructs_each_slot` et
`test_classify_owned_class_without_evidence_releases_no_slot`), `ReclaimSlot`
est émis avant un store d'écrasement, et `insert_return_incs`
(`element_ownership.rs`) incrémente le `return` d'une projection `Shared` forte :
la moitié `pop` est close.

Ce qui reste : le gate d'instance (`element_reclaim::insert_reclaim_and_mark_moves`
sous le gate public-mutator, `owned_string_array_fields` pour le seul `string`) —
son retrait demande la garantie de propriété unique côté appelant
(`container_acquire` ne détache qu'un `string`), la longueur balayée par le
destructeur (ci-dessous) et une surface de lecture qui ne rend pas un slot que la
collection possède.

**Sortie d'élément : `removeAt` reste.** Il prend l'élément dans un local
**avant** de réallouer, et le nouveau buffer ne le contient plus, donc le `return`
ne peut pas être une lecture du slot ; la référence du conteneur part avec le
buffer abandonné, que `free_array` libère nu, et le receveur n'émet rien. Le
balayage pleine capacité reste : il lit la longueur du buffer et non `len`.
Fermer `removeAt` demande soit de borner le balayage (`0..len`), soit d'inc le
local explicitement ; les deux moitiés se ferment ensemble ou pas du tout.

**Le résidu rehash-before-grow.** `ArrayList`/`HashMap`/`HashSet<Shared<U>>`
add/get/iterate/grow/rehash/set/removeAt sont sains
(`instantiate::element_ownership` inc + destructor dec, samples drop-counter).
La fuite survivante est sur le **buffer abandonné**, pas sur un écrasement.
`clear` (remise à zéro des métadonnées) et `remove` (tombstone) laissent
l'élément *inatteignable mais vivant* dans le buffer ; seul le balayage pleine
capacité du destructeur le libère. Quand un `__rehashInto` / `__growTo` passe
avant, il ne copie que les entrées **vivantes**, et le buffer abandonné est
libéré **nu** : lié à un local (`oldData` / `oldMeta` / `oldKeys` / `oldVals`)
et relâché en sortie de portée sans nettoyage par élément. Les repros
drop-counter (`HashMap<i32, Shared<Guard>>`, une cellule partagée) donnent :
clear seul → 10/10 ; clear + grow forcé → 48/50 ; remove ×10 + grow forcé →
43/50.

**Remesure requise.** Ces comptes viennent d'exécutions ponctuelles. Ce que la
mesure doit montrer, pour que l'entrée tienne : le nombre de `drop()` manquants
dans chacune des trois formes, l'écart entre elles qui désigne le buffer
abandonné comme seul coupable, et le compte inchangé que donne la variante liant
chaque slot mort à un local.

Non réparable depuis `.axle` — les mêmes repros montrent que lier chaque slot
mort à un local dans `__rehashInto` (`let deadVal : V = oldVals[i];`) ne change
rien (48/43), car un
corps porté contourne `refcount_balance` et `element_ownership` ne stampe que
les **stores de paramètre**. Le fermer demande un dec par élément sur le buffer
abandonné plus une mise à null des slots déplacés, pour que le null-skip du
balayage rende les deux moitiés disjointes.

**Le signal `internal_helper_fids` — inatteignable aujourd'hui, prouvé, mais sa
moitié d'atteignabilité est déjà fausse.** Le signal marque toute méthode appelée
depuis une sœur. Énuméré : HashMap/HashSet → {`__rehashInto`, `__insertRaw`} ;
ArrayList → {`__growTo`, `indexOf`, `sort()`, `sortDescending`,
`__introsortDescending`, `__floorLog2`, `__introsort`, `__reverseRange`, `__swap`,
`__heapSort`, `__partition`, `__insertionSort`, `__siftDown`, `__radixSort`}.
L'ensemble contient déjà **trois méthodes publiques** — `sort()` et
`sortDescending()` (atteintes depuis la surcharge `sort(dir : Sort)`) et `indexOf`
(atteinte depuis `contains`).

Le signal est *nécessaire mais imprécis*. Nécessaire : sans lui `__insertRaw`
serait inc'd et sur-compterait à chaque rehash. Imprécis : les trois méthodes
publiques sont mal classées, et cela ne coûte rien seulement parce que le
**filtre par store** l'absorbe — aucune ne stocke un élément reçu en paramètre.
`__insertRaw` est le seul membre qui prend un élément en paramètre et le stocke,
et son unique appelant `__rehashInto` passe `oldKeys[i]` / `oldVals[i]` — des
lectures `Index`, donc des déplacements. `ArrayList.set` atteint son slot par
`setUnchecked`, qui descend vers le **même** nœud `Assign` → `HirLValue::Index`
(seul `check` diffère), et garde donc son inc.

La marge est d'une méthode naturelle : un `addAll` / `putAll` / constructeur de
copie appelant `self.put(…)` range `put` dans l'ensemble interne, lui retirant
son inc **et** son reclaim à *chaque* appel — y compris les appels directs
utilisateur — soit un double free. Le correctif par origine est interprocédural
(un paramètre est déplacé-dedans ssi chaque site d'appel intra-classe passe une
lecture `Index` du stockage) et demande un fait de plus : si le buffer source est
*abandonné*, car un `addAll` lisant un conteneur étranger vivant ne doit **pas**
décrémenter sa source.

**Un élément de classe possédée blanchi par un appel fuit sans diagnostic.**
`put(dst, src[0])` sort l'objet de la vue de `drop_insertion::elem_ownership`, qui
disqualifie alors les deux buffers : aucun ne marche ses slots, l'objet fuit.
C'est la direction sûre — le double free est fermé par construction
(`ArrayElementCleanup::classify` ne peut pas nommer `DtorThenFree` sans preuve) —
mais la fuite est silencieuse. La fermer demande un résumé interprocédural « ce
callee prend possession de l'argument ». La forme `setUnchecked(dst, j,
getUnchecked(src, i))` tombe du même côté, pour la même raison : la preuve porte
sur les apparitions du buffer, pas sur `BoundsCheckPolicy`.

**La face « champ » de la preuve d'éléments est affirmée, pas dérivée.**
`hir_builder::synth_dtor::field_cleanup` passe `objects: SlotOwnership::Owned`
pour tout champ `T[]`, sur l'argument de propriété unique (un champ n'est rempli
que par une valeur `own` / `new` — un emprunt est E0513). L'argument tient pour la
valeur du champ ; il n'est vérifié pour aucun de ses **slots**. Aucune forme
mesurée ne le casse aujourd'hui (`a.items[0] = b.items[0]` entre deux classes rend
un seul `drop()`) : la même analyse deny-par-défaut, portée sur un champ, la
remplacerait par une preuve. **Remesure requise** pour ce témoignage : c'est un
compteur de `drop()` sur une forme, à refaire contre un corpus qui a grandi, et
un seul `drop()` reste ce que la mesure doit montrer.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/element_ownership.rs`
(`insert_element_incs`, `insert_return_incs`, `internal_helper_fids`),
`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/element_reclaim.rs`,
`crates/0-base/axle_hir/src/stmt/element_cleanup.rs` (`ArrayElementCleanup::classify`),
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/fields/field_plan.rs`
(`string_elem_ownership`), `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`.

**Docs** : `.claude/docs/stdlib/collections.md`, `.claude/docs/memory/ownership/`.

**Proposition** : le gate d'instance s'étend à `HeapOwned<Classe>[]` une fois la
propriété unique prouvée côté appelant ; `removeAt` borne son balayage à `0..len`
ou incrémente son local ; le buffer abandonné d'un rehash reçoit un dec par
élément avant sa libération nue. Le signal `internal_helper_fids` devient une
analyse interprocédurale (un paramètre est déplacé-dedans ssi chaque site
intra-classe passe une lecture `Index` du stockage, et si le buffer source est
abandonné).

**Preuve** : les samples drop-counter `ArrayList` / `HashMap` / `HashSet` sur
`Shared<Guard>` (une cellule partagée comptant les `drop()`), dans
`tests/samples/compile_pass/collections`, et les tests
`test_classify_owned_class_*` d'`element_cleanup.rs`. Une remesure sur arbre propre
doit montrer le compte de `drop()` manquant dans chacune des formes.

**Ce qui bloque** : la garantie de propriété unique côté appelant ; un corps porté
contourne `refcount_balance` et `element_ownership` ne stampe que les stores de
paramètre, donc relier chaque slot mort à un local ne suffit pas. Le
`put(dst, src[0])` blanchit la propriété (fuite silencieuse, direction sûre) et
demande un résumé « ce callee prend possession de l'argument ».

**Taille** : L.

**Dépendances** : aucune. Le retrait du gate suit la validation drop-counter sur arbre propre.

## §165 — Un handle de tâche est un `i64` nu dans tout le runtime 🟢

Aucun newtype `TaskHandle` n'existe. Le runtime passe le handle d'une tâche, d'une
coroutine, d'un timer ou d'une opération d'IO comme un `i64` nu : `axle_await(handle: i64)`,
`current_task_handle`, `TaskIdentity::handle`, `Waiter::Task { handle: i64, home }`,
la table `TaskTable` (`HashMap<i64, TaskEntry>`), et la clé d'armement du réacteur.
Un `i64` de résultat élargi et un handle sont donc interchangeables pour le
compilateur Rust.

Le handle porte un tag de propriétaire dans ses bits hauts et une séquence dans ses
bits bas (`handle_bind::mint_handle` ; `owner_of` les lit). Un newtype doit donc
porter ces bits, pas seulement un `i64`. Les invariants de codegen
`AWAIT_HANDLE_NOT_INT` et `CANCEL_HANDLE_NOT_INT` (`error/msg/invariants/concurrency.rs`)
et le diagnostic E0729 (`handle_type_not_portable`) écrivent noir sur blanc « handle
i64 par contrat ABI » : le changement réécrit ces trois textes avec lui.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/task/handle_bind.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/task/side.rs`.

**Docs** : `.claude/docs/concurrency/handle-space.md`, `.claude/docs/runtime/modules/concurrency.md`.

**Proposition** : un newtype `#[repr(transparent)]` côté Rust qui porte le tag de
propriétaire ; la frontière `extern "C"` garde `i64` et le convertit à l'entrée ;
une passe d'`axle_internal_lint` refuse un paramètre ou champ `handle` / `*_handle`
de type `i64` sous `concurrency/` hors des `extern "C"`. Cette passe n'existe pas
(la passe `VestigialHandle` ne regarde que le côté Axle).

**Preuve** : la suite d'intégration `cargo test -p axle_cli --test integration` sur
les échantillons spawn / await / cancel ; la passe de lint doit rougir sur un paramètre
`handle: i64` hors `extern "C"`.
> **À reconfirmer :** aucun test unitaire de `handle_bind` vérifiant le tag n'a été localisé.

**Ce qui bloque** : la frontière C. Le codegen passe et reçoit des `i64`, et le
réacteur garde la clé dans le mot utilisateur du noyau. Le changement touche chaque
signature `extern "C"` du runtime et chaque module de `concurrency/` : il se fait
en une passe dédiée.

**Taille** : L.

**Dépendances** : aucune.

## §188 — `io_abandon` tient un index socket → clés à côté de celui du réacteur 🟢

`concurrency/coro/io_abandon.rs` garde, par fil, l'ensemble des clés que ce fil
a armées pour chaque socket — à l'armement, au réarmement, au désarmement, à
l'oubli des clés abandonnées et à la teardown — pour savoir quoi rendre quand un
`close()` d'un autre fil lui poste le socket. Le réacteur tient déjà la même
information dans sa propre table : deux index du même fait, écrits à cinq
endroits.

Ce qui existe : le réacteur sait compter les clés armées sur un socket
(`keys_armed_on`, `crates/4-runtime/axle_reactor/src/queue.rs`) et les rendre sans
supprimer l'inscription (`axle_reactor_forget_dropped`, `crates/4-runtime/axle_reactor/src/lib.rs`).
`disarm(socket)` (`queue.rs`) supprime l'inscription noyau sans rendre les clés.
`io_abandon` garde donc son propre index socket → clés (`KeysBySocket`,
`note_socket_released`, `take_abandoned_keys`), et `io_poller::release_whole`
enchaîne désarmement et `note_socket_released`, deux index pour un même fait.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/coro/io_abandon.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/coro/io_poller.rs`,
`crates/4-runtime/axle_reactor/src/lib.rs`, `crates/4-runtime/axle_reactor/src/queue.rs`.

**Docs** : `.claude/docs/concurrency/io-reactor.md`.

**Proposition** : une entrée du réacteur `axle_reactor_disarm_into(socket, out, cap) -> i64`
qui compte puis remplit puis supprime l'inscription en un appel ; `io_abandon` lit
les clés au réacteur au lieu de les suivre, et disparaît.

**Preuve** : les tests de contrat de l'abandon d'`io_poller` (fichier de test à
localiser), inchangés, et la disparition de l'index `io_abandon`.

**Ce qui bloque** : rien de structurel ; le réacteur doit accepter une primitive
qui fait compter et supprimer dans le même appel, sans fenêtre où une clé est
armée sans être rendue.

**Taille** : S à M.

**Dépendances** : aucune.

## §189 — La règle d'export des attentes est écrite une fois par script de build 🟢

Le stdlib dérive le fait `@wait(parks)` de ses fonctions par point fixe sur ses
modules (`crates/5-stdlib/axle_stdlib/build_modules/wait_export.rs`,
`derive_module`) ; le runtime exporte la déclaration seule depuis son propre
`build.rs`. Les deux répondent pareil tant qu'aucun corps de `runtime/lang` n'atteint
un natif qui se parque, mais la règle vit en deux endroits. Les lignes de dispatch
par trait sont re-clées : `build_by_trait` dans sema
(`crates/2-sema/axle_sema/src/hir_analyses/dispatch/trait_dispatch_rows.rs`, consommé
par `async_check` et `may_throw`) et `rows_by_trait` dans `wait_export.rs`. Le moteur
existe (`derive_with_known_parks`) ; il n'est pas exposé à la sortie de build.

**Où** : `crates/5-stdlib/axle_stdlib/build_modules/wait_export.rs`,
`crates/2-sema/axle_sema/src/hir_analyses/dispatch/trait_dispatch_rows.rs`.

**Docs** : `crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md` (entrée 63, champ `wait`).

**Proposition** : une porte `exported_waits(&[HirProgram], …)` dans `axle_hir_facts`,
qui s'appuie sur les lignes de trait de sema, appelée par les deux scripts de build.

**Preuve** : un test unitaire de cette porte, qui fasse exporter `Parks` à une
fonction de bibliothèque atteignant un natif parqué par un récepteur de trait.

**Ce qui bloque** : rien de structurel ; la porte doit vivre dans une couche que
les deux scripts de build peuvent lier.

**Taille** : S.

**Dépendances** : aucune.

## §190 — La politique de taille du pool de porteurs vit dans `host/cpu_count.rs` 🟢

**À trancher** : la doc de `host/` (`.claude/docs/runtime/README.md`, l. 65-106)
assigne délibérément la taille à `host/` (« ce que le compilateur ne peut pas
savoir »), ce qui contredit la direction de cette entrée. Décider avant tout
déplacement, et réécrire la doc si la politique migre.

Aujourd'hui : la politique vit dans `host/cpu_count.rs` (`default_count`,
`MIN_CARRIER_COUNT`, `MAX_CARRIER_COUNT`, `from_env`, et `carrier_count`
l. 62, `pub(crate)`). `carrier/registry.rs:114` ne contient qu'une fonction
`carrier_count` qui délègue : c'est le seul résidu de la séparation.

**Où** : `crates/4-runtime/axle_runtime/src/host/cpu_count.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`,
`crates/7-dev/axle_internal_lint/src/passes/env_read_is_primed.rs`.

**Docs** : `.claude/docs/runtime/README.md` (l. 65-106), `.claude/docs/runtime/modules/concurrency.md`.

**Proposition** (si la décision penche vers le registre) : déplacer la politique
(bornes et défaut) dans `carrier/registry.rs` et ne garder dans `host/` que le
fait hôte `hardware_threads`. Sinon, supprimer la délégation et écrire dans la doc
que `host/` porte la politique.

**Preuve** : `env_read_is_primed` vert après le déplacement, sans entrée de liste
blanche nouvelle.

**Ce qui bloque** : la décision de design ci-dessus ; le déplacement touche
`carrier/registry.rs`, `thread/os_thread.rs` et la passe `env_read_is_primed`, dont
la table nomme `cpu_count` comme site d'amorçage.

**Taille** : S.

**Dépendances** : aucune.

## §191 — Des noms de symboles runtime écrits en clair dans des messages d'invariant 🟢

Quatre sites codegen écrivent encore le nom du symbole dans le message de leur
`expect_*` : `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/arena_finalizer.rs:76`
(« axle_arena_finalizers_len answers an i64 count »), `alloc/transitions.rs:72` et
`mem/new_array.rs:342` (« axle_shared_alloc returns a pointer »),
`ops/magic_div.rs:162` (`axle_sdiv_magic`, un retour struct). Le symbole vient de
`axle_common::abi`, le message le recopie : un renommage laisse un message qui ment.

Fait : le module `hir_codegen/runtime/returned.rs` existe (`of_call` / `narrow`,
qui prennent la constante `symbol::*` et refusent par
`msg::runtime_return_wrong_kind`), et le message de prefetch ne nomme plus le
symbole (`PREFETCH_HOST_QUERY_NO_VALUE`). Les quatre `expect` se ferment en passant
par `returned` ; `magic_div` demande en plus un genre `Struct` dans `RuntimeReturn`.

**Où** : les quatre sites ci-dessus, `crates/3-codegen/axle_codegen/src/hir_codegen/runtime/returned.rs`,
`crates/3-codegen/axle_codegen/src/error/msg/invariants/memory.rs`.

**Docs** : `.claude/docs/codegen/runtime-interface/runtime-calls.md`.

**Proposition** : chaque lecture de retour passe par `returned::of_call` / `narrow`,
et le message ne recopie plus le nom.

**Preuve** : `cargo test -p axle_cli --test integration` vert (les échantillons
d'allocation partagée et de division magique), et `cargo test -p axle_codegen` pour
le message d'erreur ; une passe de lint sur le texte des messages `expect` doit
rougir sur les quatre sites avant le correctif.

**Ce qui bloque** : rien ; la garde n'existe pas (`inline_symbol_literal` ne lit que
les littéraux en argument, pas le texte des messages `expect`).

**Taille** : S.

**Dépendances** : aucune.

> **À reconfirmer :** `builtins/string_clone.rs` est listé par l'entrée d'origine ; le site n'a pas été relocalisé.

## §192 — `axle_coro_is_done` ne dit pas la question qu'il pose 🟢

`axle_coro_is_done` (`symbol::CORO_IS_DONE`, `crates/0-base/axle_common/src/abi/symbol.rs`)
répond « consommer ce handle est-il libre de bloquer ? » — la garde de réentrée de la
machine — ce qui est plus étroit que ce que nomme le nœud HIR `HirExprKind::HandleIsDone`,
et que le mot « done » : un handle absent répond prêt. Le nom n'en dit rien ; la doc
de `symbol.rs` (près de `TASK_IS_ALIVE`) et `.claude/docs/concurrency/handle-space.md`
le rappellent seuls.

**Où** : `crates/0-base/axle_common/src/abi/symbol.rs`,
`crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs` (ligne `CORO_IS_DONE`, l. 417),
`crates/4-runtime/axle_runtime/src/concurrency/coro/create.rs` (`axle_coro_is_done`),
l'étiquette `LL_HANDLE_IS_DONE` de `axle_codegen::labels`.

**Docs** : `.claude/docs/concurrency/handle-space.md`.

**Proposition** : renommer le symbole, le nœud et l'étiquette avec la question qu'ils
posent (par exemple « le handle est-il prêt à être consommé sans bloquer »). Renommage
ABI : le catalogue `runtime_fn`, la définition runtime et le lowering changent
ensemble.

**Preuve** : le catalogue `runtime_fn` vert après le renommage, et aucune occurrence
de l'ancien nom (`grep` sur `crates/` et `.claude/docs/`).

**Ce qui bloque** : rien de fonctionnel ; le symbole fait partie de l'ABI et le
changement doit être atomique.

**Taille** : S.

**Dépendances** : aucune.

## §200 — Le graphe des modules du runtime n'est tenu qu'en paires : ses cycles longs ne sont vus par rien 🟡

La règle `runtime-module-cycle` d'`axle_internal_lint`
(`crates/7-dev/axle_internal_lint/src/passes/runtime_module_cycle.rs`, table `LISTED`
l. 33) refuse un cycle de **deux** modules du runtime hors de sa liste, qui ne fait
que rétrécir. Elle ne voit pas un cycle de trois modules ou plus. Le graphe est déjà
extrait (`runtime_module_graph.rs` : `ModuleGraph::of`, `mutual_pairs`, `unreached`),
donc la seule chose qui manque est la mesure des composantes fortement connexes :
`carrier`, `wait`, `thread_finish`, `thread` et `coro` en partagent une (le drain du
porteur lit la table de tâches, la fin d'un fil attend par `wait_until`, et la conduite
d'une attente fait un pas de porteur).

**Où** : `crates/7-dev/axle_internal_lint/src/passes/runtime_module_cycle.rs`,
`crates/7-dev/axle_internal_lint/src/passes/runtime_module_graph.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/wait/drive.rs`.

**Docs** : `.claude/docs/runtime/modules/concurrency.md` (`os_thread` n'importe rien
de `wait` ni de `carrier` ; le cycle passe par `thread_finish`).

**Proposition** : une règle sur la taille de la plus grande composante fortement
connexe, avec un plafond qui ne peut que baisser. Le plafond est fixé à l'état actuel
une fois la décision d'architecture prise.

**Preuve** : fixture `alpha → beta → gamma → alpha` que la règle doit refuser, et une
fixture acyclique qu'elle doit accepter (`crates/7-dev/axle_internal_lint/tests/passes.rs`).

**Ce qui bloque** : une décision d'`@arch` sur le chemin chaud du parc — l'inversion
`wait → carrier` (l'attente recevrait sa primitive de parc par un contrat au lieu de
nommer `carrier::run_step`) coûte-t-elle quelque chose sur le chemin rapide du parc ?
Sans cette décision, un plafond ne peut que figer l'état actuel.

**Taille** : M.

**Dépendances** : §201 (replier les modules change le graphe).

## §201 — Des modules racine du runtime vivent dans un dossier qui a son `mod.rs` 🟢

`lib.rs` déclare à la racine du crate, par `#[path]`, des fichiers qui sont
dans un dossier dont le `mod.rs` est un autre module : `carrier_id`,
`carrier_registry`, `carrier_deference` (dans `concurrency/carrier/`),
`task_side`, `task_table`, `handle_bind` (dans `concurrency/task/`),
`coro_round`, `coro_scheduler`, `io_poller` (dans `concurrency/coro/`),
`thread_finish`, `spawn_args`, `spawn_latch`, `os_thread` (dans
`concurrency/thread/`). Le dossier dit « sous-module », le chemin du module dit
« voisin » : un lecteur qui suit `crate::carrier::…` ne trouve pas
`carrier_registry`, et un lien `[`crate::carrier::registry`]` ne résout pas.

**Ce qui bloque** : replier chacun comme enfant de son dossier peut recréer une
paire que la règle `runtime-module-cycle` refuse — `task_side` devenu enfant de
`task` refait `carrier ↔ task`, puisque le porteur nomme la face tâche — donc
chaque déplacement demande de revérifier le graphe module par module, et
certains devront rester voisins (ou sortir du dossier).

**Garde** : `cargo run -p axle_internal_lint` vert après chaque déplacement,
sans ligne nouvelle dans `LISTED` ; et, une fois tous traités, une passe qui
refuse un `#[path]` de `lib.rs` pointant dans un dossier qui a son `mod.rs`.

**Où** : `crates/4-runtime/axle_runtime/src/lib.rs` (les lignes `#[path]`, dont
`carrier_registry` l. 155, `coro_round` l. 176, `task_side` l. 284, `thread_finish` l. 294,
`io_poller` l. 204), `crates/4-runtime/axle_runtime/src/concurrency/carrier/`,
`concurrency/task/`, `concurrency/coro/`, `concurrency/thread/`.

**Docs** : `.claude/docs/runtime/modules/concurrency.md`.

**Proposition** : replier chaque module racine dans son dossier comme enfant, quand le
graphe le permet ; les modules qui créeraient une paire refusée restent voisins, et
`lib.rs` ne porte plus de `#[path]` vers un dossier qui a son `mod.rs`.

**Preuve** : `cargo run -p axle_internal_lint` vert après chaque déplacement, sans
ligne nouvelle dans `LISTED` ; la passe de refus de `#[path]` (absente aujourd'hui)
rougit sur le `lib.rs` actuel avant le correctif.

**Taille** : M.

**Dépendances** : §200 (le graphe des cycles décide quels modules peuvent se replier).

## §228. La discipline de traversée HIR : un trou de walk, un audit de `matches!`, une parité de descente 🟡

Trois gestes, de valeur décroissante, tous en prévention — un walk partiel est
une analyse partielle silencieuse.

- **Le trou des walks à trois formes de boucle.** `check_no_hir_stmt_walk_wildcard`
  exige l'énumération exhaustive à partir de **3** variantes,
  `check_no_manual_full_hir_walk` ne rejette un walk complet qu'à partir de **4** :
  un parcours qui couvre exactement trois formes (`While` / `DoWhile` / `ForLoop`
  sans `ForOf`) passe les deux, et l'analyse prétend « traiter toutes les boucles »
  en ratant les `for x of range` — codegen lit alors un fait par défaut, peut-être
  faux. Remède : un helper exhaustif `for_each_loop_body` dans `axle_hir`, que les
  analyses appellent au lieu d'énumérer chacune leur sous-ensemble ; ajouter une
  forme de boucle casse alors **un** helper. C'est ce que
  `ControlFlowRef::for_each_branch` fait déjà pour les branches — le modèle existe.
- **Les `matches!` qui gouvernent une décision de sûreté.** Un
  `matches!(…kind, …)` sert parfois de **liste blanche exhaustive implicite**
  (« si c'est l'une de ces formes, c'est sûr ; sinon on ignore ») : une variante
  oubliée y est une décision d'échappement, de libération ou d'élision de garde
  prise par omission, invisible au compilateur comme au watchdog (qui ne regarde
  que la forme du `match`, pas ce qu'on en fait). Audit ciblé sur les `matches!`
  dont le résultat gouverne un échappement, une libération ou une élision.
- **La parité `visit` / `visit_mut` / `rewrite`.** Trois squelettes de descente
  coexistent dans `axle_hir/src/visitor/` ; un champ descendu par l'immuable et
  oublié par le muable fait qu'une passe qui réécrit rate un sous-arbre qu'une
  passe qui lit voit très bien. Rien ne le vérifie. Le minimum utile est un test
  de parité : sur un programme témoin couvrant toutes les variantes, l'ensemble
  des `HirNodeId` visités par `walk_hir_*` et par `walk_hir_*_mut` est identique.

État vérifié : `for_each_loop_body` n'existe pas ; le modèle `ControlFlowRef` est dans
`crates/0-base/axle_hir/src/expr/project.rs` ; aucun test de parité `visit` / `visit_mut`
n'existe (seul `IdCollectorMut` dans `crates/0-base/axle_hir/src/visitor/mod.rs`) ; les
deux gardes existent : `tools/watchdogs/check_no_hir_stmt_walk_wildcard.sh` (seuil à
3 variantes de boucle) et `tools/watchdogs/check_no_manual_full_hir_walk.sh` (seuil à 4).

**Où** : `crates/0-base/axle_hir/src/visitor/mod.rs`, `crates/0-base/axle_hir/src/expr/project.rs`,
`tools/watchdogs/check_no_hir_stmt_walk_wildcard.sh`, `tools/watchdogs/check_no_manual_full_hir_walk.sh`.

**Docs** : `.claude/docs/overview/watchdogs.md`.

**Proposition** : un helper exhaustif `for_each_loop_body` dans `axle_hir` que les
analyses appellent au lieu d'énumérer leur sous-ensemble ; un test de parité sur un
programme témoin qui couvre toutes les variantes (l'ensemble des `HirNodeId` visités
par `walk_hir_*` et `walk_hir_*_mut` est identique) ; un audit des `matches!` qui
gouvernent un échappement, une libération ou une élision.

**Preuve** : le test de parité doit rougir si une descente oublie un champ côté
mutable ; la fixture `check_no_manual_full_hir_walk` doit rejeter un walk à trois
formes de boucle une fois le seuil abaissé (à vérifier dans `test_watchdogs.sh`).

**Taille** : M.

**Dépendances** : aucune.

## §229. `for_lsp()` est une liste d'exclusion, et un commentaire a survécu à sa fonction 🟡

`PipelineConfig::for_lsp()` (`hir_passes/pipeline.rs`) part de `for_optional(true)`
puis **désactive à la main** les passes qui réécrivent ou suppriment des
expressions (`inline_trivial`, `ctor_inline`, `factory_inline`, `dce`, `peephole`,
`strength_reduce`, `auto_vectorize`, `self_tail_call`, `licm`,
`const_propagate_let`, `cse`, `safe_field_narrow`, `gather_prefetch` — la liste
grandit à chaque passe ajoutée). Chaque exclusion porte aujourd'hui une bonne
raison en commentaire, mais la sûreté repose sur la mémoire de qui ajoute une
passe : le jour où une passe réécrivant des expressions est ajoutée sans être
ajoutée **ici**, la compilation passe, les tests CLI passent, et le LSP casse en
silence — hover et go-to-def rendent `None` sur les expressions réécrites, sans
la moindre erreur. Remède : chaque transform déclare s'il préserve les spans
source, et `for_lsp()` n'active que ceux qui le font — une passe ajoutée sans le
déclarer est **OFF en LSP par défaut**, le défaut tombe du bon côté.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/pipeline.rs` (`for_lsp` l. 295,
`TransformsToggle::for_optional` l. 231, test `lsp_preset_disables_inline_trivial`).

**Docs** : `.claude/docs/sema/pipeline/config.md`.

**Proposition** : chaque transform déclare s'il préserve les spans source ; `for_lsp()`
n'active que ceux qui le font. Une passe ajoutée sans déclaration est désactivée en LSP
par défaut.

**Preuve** : un fixture compilé en mode LSP dont l'index de spans couvre toutes les
positions source d'un programme témoin ; une passe qui déclare mal sa propriété de
spans doit rougir.

**Taille** : M.

**Dépendances** : aucune.

## §241. Les traits réservés de `collections.axle` décrivent un contrat qu'aucun conteneur livré n'honore 🟡

`axle/collections/collections.axle` déclare `trait Iterator<T>`, `Collection<T>`,
`List<T>`, `Set<T>` et `Map<K, V>` — des contrats nommés dans lesquels une classe
opte par `: Trait`, et dont le contrôle de conformité exige l'ensemble des
méthodes. Aucune des trois classes livrées n'en implémente un (`class
ArrayList<T> {`, `class HashMap<K, V> {`, `class HashSet<T> {`, sans supertype),
et **trois de leurs signatures contredisent la surface livrée** :

| trait | déclare | le conteneur livré |
|---|---|---|
| `List::get(index)` | `T ! IndexOutOfBoundsException` | `ArrayList::get` → `T \| null` (`arraylist.axle:154`) |
| `List::set(index, v)` | `T ! IndexOutOfBoundsException` | `ArrayList::set` → `bool` (`:215`) ; l'ancien contrat est `replace` (`:247`) |
| `Map::get(key)` | `V ! NoSuchElementException` | `HashMap::get` → `V \| null` (`hashmap.axle:387`) |

Le trait `List<T>` décrit donc la surface **d'avant** la rupture 0.15.0, et c'est
lui que `docs/src/recipes/collections.md` avait recopié. Trancher : aligner les
traits sur ce que les conteneurs font, ou les retirer s'ils ne servent aucune
classe utilisateur — et mettre `.claude/docs/stdlib/collections.md` au même état,
dont la section « Reserved traits » les présente comme la surface que la
conformité fait respecter.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/collections.axle` (les traits),
`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`,
`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`,
`crates/5-stdlib/axle_stdlib/axle/collections/hashset.axle`.

**Docs** : `.claude/docs/stdlib/collections.md` (sections « Reserved traits » et
« Limits / Uncabled », qui disent encore que les traits sont déclarés sans classe qui les
implémente).

**Proposition** : soit aligner les signatures des traits sur la surface livrée (`get`
renvoie `T | null`, `set` renvoie `bool`, `Map::get` renvoie `V | null`), soit retirer
les traits qu'aucune classe utilisateur n'utilise. Dans les deux cas, la doc suit.

**Preuve** : les échantillons `compile_pass` de la collection ; un échantillon qui
déclare `: List<T>` sur une classe utilisateur doit compiler (ou être rejeté) selon le
choix.

> **À reconfirmer :** les numéros de ligne des signatures (`arraylist.axle:154`, `:215`,
> `:247`, `hashmap.axle:387`) n'ont pas été reliés au fichier courant.

**Taille** : S.

**Dépendances** : aucune.

## §267 — Trois parcours des cadres `catch`, trois relations de couverture 🟡

`exception_check` (pile `catch_stack` d'identifiants), `EdgeScan`
(`HashSet<TypeId>` testé contre le `throws` **déclaré** de l'appelé) et
`CallEffectPass` (rangs testés contre le **masque** réel) tiennent chacun leur
propre pile de cadres. Les relations ne sont pas les mêmes : un appelé qui fait
`await` d'une classe dynamique et déclare `! Boom` est « couvert » pour `EdgeScan`
et « non couvert » pour `call_effects` (l'échappée sans nom ne se couvre jamais).
Aucun défaut observable aujourd'hui — seul le masque est lu — mais c'est le piège
de la prochaine passe qui lira l'autre. Un type de cadres unique dans `axle_hir`,
avec une seule fonction « cette classe est-elle couverte », supprime la
divergence.

**Garde** : un test qui construit un appelé `await` sous un `try` et exige que les
trois parcours rendent le même verdict.

État vérifié : la question « cette classe est-elle couverte ? » existe déjà en une
fonction dans `axle_hir` (`caught_here`, `crates/0-base/axle_hir/src/query/exception_coverage.rs`,
l. 73), mais les trois parcours gardent leur propre pile et ne l'appellent pas.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/exceptions/exception_check.rs`
(`visit_try_catch`, pile de cadres), `crates/2-sema/axle_hir_facts/src/call/from_hir.rs`
(`EdgeScan`), `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs`
(`CallEffectPass`), `crates/0-base/axle_hir/src/query/exception_coverage.rs`.

**Docs** : `.claude/docs/sema/checks/` (le parcours des exceptions).

**Proposition** : un type de cadres unique dans `axle_hir`, avec une seule fonction
« cette classe est-elle couverte », lue par les trois parcours.

**Preuve** : un test qui construit un appelé `await` sous un `try` et exige que les trois
parcours rendent le même verdict.

**Ce qui bloque** : aucun défaut observable aujourd'hui (seul le masque est lu) ; le
travail est de la prévention.

**Taille** : M.

**Dépendances** : aucune.

## §268 — `HirCallTarget::Constructor` n'a plus de producteur, et la résolution de constructeur par nom ne voit que le premier 🟡

Sema ne construit plus `HirCallTarget::Constructor` (la construction passe par une
allocation avec le `FunctionId` résolu stampé), mais la variante et ses chemins
(`ctor_fid_by_class`, `resolve_ctor_fid`, `CtorIndex::edge`) restent, et résolvent
**par nom** — donc le premier constructeur seulement, faux pour une classe qui en
déclare plusieurs. `address_taken` et `thread_locality` lisent maintenant le
constructeur du nœud ; `inherited_ctors` de `call_effects` cherche en remontant la
chaîne. Retirer la variante et ces chemins, ou les faire refuser une classe
surchargée.

**Garde** : le retrait de la variante casse la compilation de chaque consommateur.

**Où** : `crates/0-base/axle_hir/src/expr/call_target.rs` (la variante),
`crates/0-base/axle_hir/src/program/query/call_resolve.rs` (`resolve_ctor_fid` l. 42,
`ctor_fid_by_class` l. 64), `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs`
(`inherited_ctors` l. 120).

**Docs** : `.claude/docs/sema/` (la forme des appels, pages `lowering/`).

**Proposition** : retirer la variante `HirCallTarget::Constructor` et ses chemins
(`ctor_fid_by_class`, `resolve_ctor_fid`, `CtorIndex::edge`), ou faire refuser une classe
qui déclare plusieurs constructeurs tant que la résolution par nom est là.

**Preuve** : le retrait casse la compilation de chaque consommateur ; l'échantillon de
classe à constructeurs multiples doit rester vert.

**Taille** : M.

**Dépendances** : aucune.

### 287. `ctor_field_init::super_required` re-dérive deux faits de `ctor_check` 🟢

L'ensemble des constructeurs (`TypeIndices::constructors_of` contre
`own_ctor_candidates` pour la résolution de `super(…)`) et l'arité
(`params.len() <= 1`, un `user_arity` écrit à la main).

**Garde** : exposer `ctor_check::inherited_ctor_candidates` / `user_arity` et les
lire ici, ou estampiller « la base exige `super` » une fois.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ctor_field_init/rules.rs` (`super_required`,
l. 61, appelée l. 31), `crates/2-sema/axle_sema/src/hir_builder/expr/mem/ctor_check.rs`
(`inherited_ctor_candidates`, l. 205, **privée** aujourd'hui).

**Docs** : `.claude/docs/sema/checks/` (les contrôles de constructeur).

**Proposition** : exposer `ctor_check::inherited_ctor_candidates` et `user_arity`
(`pub(crate)`) et les lire dans `super_required` ; ou estampiller « la base exige
`super` » une fois, dans la passe qui le sait.

**Preuve** : les échantillons de constructeur avec `super(...)` existants restent verts ;
un champ requis manquant reste rejeté.

**Taille** : S.

**Dépendances** : aucune.

### 288. Un `return` passe toujours par `lower_into_slot`, et seul `bounded_reads` pèle le `NullableWrap` 🟡

Un retour nullable gagne une racine `Cast(NullableWrap)`. `recognise.rs` pèle
(`peel_nullable_wrap`) ; les autres lecteurs de la forme du retour
(`accessor_shape`, `tail_call`, les estampilles « retourne du frais ») n'ont pas
été audités — une estampille perdue en silence ne coûte que de la performance.

**Garde** : un helper partagé qui pèle une fois, lu par chaque `sole_return` /
`body.result` matcher.

**Où** : `crates/0-base/axle_hir/src/expr/predicates.rs` (`peel_nullable_wrap`, l. 47) ;
les lecteurs à auditer : `accessor_shape`, `tail_call`, les estampilles « retourne du
frais ». `recognise.rs` est déjà un lecteur qui pèle.

**Docs** : `.claude/docs/sema/analyses/lowering-stamps.md`.

**Proposition** : un helper partagé qui pèle une fois, lu par chaque `sole_return` /
`body.result` matcher.

**Preuve** : un retour nullable qui perd son estampille doit rougir sur un test de
performance ou d'IR ; à défaut, un test unitaire du helper sur `Cast(NullableWrap)`.

**Taille** : S.

**Dépendances** : aucune.

### 289. L'unicité d'un symbole C (E0778) se vérifie par crate, la doc dit « par programme » 🟢

La doc de la passe dit désormais « par crate » (`//!` de `native_symbol_collision.rs`) :
la moitié « dire » du remède est faite. Reste la moitié de fond : `reject_duplicate_native_symbols`
tourne une fois par AST de crate, avec une table neuve, donc deux crates d'un workspace qui
lient le même symbole non catalogué ne sont pas comparées. `declared_type_names`
(`hir_builder/pipeline/front.rs`) montre la collecte sur l'ensemble des crates qu'il
faudrait reproduire.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/passes/native_symbol_collision.rs`
(`reject_duplicate_native_symbols`, l. 34), `crates/2-sema/axle_sema/src/hir_builder/pipeline/front.rs`.

**Docs** : `.claude/docs/errors/codes/types-and-members.md` (E0778, « one C symbol, one binding »).

**Proposition** : collecter les symboles non catalogués sur l'ensemble des crates, comme
`declared_type_names`, ou restreindre la doc de E0778 au périmètre réel.

**Preuve** : un workspace de deux crates qui lient le même symbole non catalogué doit
produire E0778 (un `compile_fail` multi-crate) ; sans le correctif, il passe.

**Taille** : S.

**Dépendances** : aucune.

## §397 — Deux dérivations indépendantes de « qui peut lever »

`hir_analyses::may_throw` et `axle_hir_facts::call::from_hir` + `cfg::unwind::carrier`
dérivent indépendamment la même question (« ce nœud porte-t-il une arête
d'unwind »). `call_graph.rs` le reconnaît (« mirrors the call-edge resolution
in `may_throw` ») : un miroir non typé est une dérive en attente — le portage
d'un bord exigerait de relire les deux ; l'entrée d'un bras de `catch` du lattice
de propriété lit déjà `cfg::unwind`, donc une divergence déplacerait aussi l'état
dont un handler part.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`, `crates/2-sema/axle_sema/src/hir_analyses/shared/call_graph.rs`, `.../cfg/unwind.rs`.

**Repro** : `git grep -n "mirrors the call-edge" crates/2-sema` — le commentaire
du miroir est sa seule garde.

**Garde** : porter la dérivation dans une seule crate et la lire de l'autre, ou
un test de parité qui marche les deux sur un corpus et refuse une divergence.

**Taille** : M.

**Dépendances** : aucune.

---

## §398 — `InstantiationKey::of` = `format!("{args:?}")` : une clé de cache par Debug-format

La clé de monomorphisation des classes et fonctions génériques est le rendu
`Debug` du `Vec<HirType>`, alloué à chaque consultation de cache. Le contrat
« distinct ⇒ distinctes » est porté par un test plutôt que par le type : un
`Debug` custom ou un champ non imprimé d'une variante `HirType` fusionnerait
deux instanciations en une (corps partagé, mauvais `type_args`). C'est la
famille de l'aller-retour par chaîne, côté cache.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs` (`InstantiationKey::of`).

**Docs** : `.claude/docs/sema/typing/traits-and-generics/generics.md`.

**Garde** : un newtype dérivant `Eq`/`Hash` sur une forme structurelle canonique
(ou `HirType: Hash` dérivé) fait entrer la clé dans le compilateur — le test
`test_instantiation_key_*` reste comme garde de transition.

**Taille** : S.

**Dépendances** : aucune.

---

## §399 — Le walker du lattice de propriété est un arbre, pas un CFG

Le walker de `hir_checks/ownership/flow` marche les statements comme un arbre.
Deux trous ont été fermés sans changer la forme : le header de boucle est un
nœud de son cycle (test, corps et latch réitérés ensemble, l'update `for` au
latch) et l'entrée d'un bras de `catch` est le meet des états aux sites levants
du `try`. Ce sont deux fixpoints locaux posés dans un parcours d'arbre : le
`break` reste un no-op qui laisse la marche continuer après lui, et rien ne
relie un site à un autre que la récursion. Le projet possède déjà `local_cfg` /
`cfg::descent`, qui font exactement le pont arbre → CFG pour le reclaim ;
unifier le lattice sur ce pont remplacerait les fixpoints locaux par un seul
modèle.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/`, contre `crates/2-sema/axle_hir_facts/src/cfg/`.

**Docs** : `.claude/docs/memory/ownership/flow-lattice.md`.

**Ce qui bloque** : le lattice porte des faits par binding (pas par place) et le
CFG de `axle_hir_facts` ne connaît pas les bindings — le portage demande de
faire descendre les bindings dans le CFG, ce que `local_cfg` fait pour son
propre sous-ensemble.

**Taille** : L.

**Dépendances** : aucune.

---

## §426 — `program.lambdas` est une table morte en prod, et dix-sept consommateurs plus quatre pages docs y rattachent des faits

Le builder hoiste **toute** lambda (capturante ou non) dans
`program.functions` via `LambdaFunction::hoist` ; `push_lambda` n'est appelé
que par des tests, `program.lambdas` est donc **toujours vide** en prod, et
`HirExprKind::Lambda` n'est jamais émis (codegen : `LAMBDA_LEAKED_PAST_SEMA`).
Pourtant dix-sept fichiers de sema parcourent la table (`return_widening`,
`dce`, `array_idioms`, `slot_class`, `bound_dispatch`, `field_len/scan`,
`hir_dump`, …), des commentaires affirment le faux (« a body left on
`HirProgram.lambdas` would be skipped » — scénario impossible), et quatre
pages `.claude/docs` répètent la prémisse (`lsp/hover.md`, `lsp/lints.md`,
`sema/analyses/lowering-stamps.md`, `sema/analyses/lowering-stamps/bounds-and-length.md`).
Deux doc-intros portent l'autre face de la même prémisse (§432).

**Où** : `crates/0-base/axle_hir/src/program/doors.rs` (`push_lambda`), `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda.rs` (`LambdaFunction::hoist`), les 17 consommateurs (`git grep 'program.lambdas\|\.lambdas()' crates/2-sema`).

**Repro** : `program.lambdas.is_empty()` est vrai post-build, pour tout
programme avec lambda.

**Ce qui bloque** : le danger n'est pas le vestige, c'est l'invariant porteur
non écrit — « toute lambda est hoistée en fonction non-native, donc couverte
par les ~40 passes functions-only » n'existe nulle part comme contrat. Une
future lambda non hoistée (async-lambda, capture par référence) serait
silencieusement sautée par chaque analyse functions-only pendant que les
dix-sept parcours de la table donnent une fausse confiance.

**Garde** : supprimer la table et le variant (le kill propre) ; sinon un
invariant post-build « `lambdas` vide » dans `axle_hir::program::invariants`,
et la correction des quatre pages docs dans le même commit.

**Taille** : M.

**Dépendances** : §432 (les doc-intros portées par la même prémisse).

---

## §449 — `loop_bounds_hoist` est déclaré `StampPass` « n'ajoute jamais » mais réécrit `check` et retargete `call.target`

La row est construite par `analysis!` avec l'ensemble d'invalidation vide
(contrat du schedule : « only ever adds »). Or `flip` écrit
`i.check = BoundsCheckPolicy::Elided` et retargete `call.target` vers le jumeau
non gardé, plus `mark_exact` sur l'index — un rewrite déguisé en stamp. Le
champ `check` est le fait estampé par `range`/`bounds_dom`/`bounds_redundancy`,
muté bien après sans `destroys` déclaré. Aucun lecteur sema de `check` ne court
après aujourd'hui, donc pas de miscompile live — mais la déclaration du
schedule ment, et toute passe bounds future déplacée après lira un `check` que
le contrat dit figé.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/groups.rs` (`flip`), `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` (la row).

**Garde** : déclarer la row avec `destroys = FactSet::of(SemaFact::BoundsStamps)`
(ou un fait dédié). Un test interne : « toute row `analysis!` qui écrit un champ
préalablement écrit par une autre row reddens ».

**Taille** : S.

**Dépendances** : §450 (les arêtes manquantes de la même row).

## §450 — Trois arêtes `requires` manquantes dans le schedule : l'ordre dépend de la déclaration, pas du contrat

- `loop_bounds_hoist` consomme `index_signedness` (`compute_nonneg_locals`
  fonde sa preuve d'overflow) sans `requires` déclaré — l'index est
  obligatoire, un réordonnancement ferait lire un ensemble vide sans un seul
  diagnostic.
- `array_count_check_downgrade` lit `nonneg_values` (publié par `range`) avec des
  `requires` transitifs uniquement, à travers `nonneg_params` qui est
  *optionnelle*.
- `short_trip` lit `loop_guard_ranges` (écrit par `range` et étendu par
  `nonneg_params`), mêmes `requires` transitifs.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` (les trois rows), `loops/loop_bounds_hoist/run.rs`, `memory/array_count_check_downgrade.rs`, `loops/short_trip.rs`.

**Garde** : déclarer `range` / `index_signedness` explicitement dans les trois
rows — une arête transitive à travers une row optionnelle n'est pas un contrat.
Aucun test ne change pour l'ordre courant.

**Taille** : S.

**Dépendances** : §449.

## §452 — `set_declared_array_uninit_ok` : deux écrivains du même fait dans deux phases sans arête entre elles

> **À reconfirmer :** les deux reconnaissances portent aujourd'hui sur des
> formes disjointes (calloc vs déclaration littérale) — dérive programmée, pas
> constatée.

Le fait « ce tableau déclaré n'a pas besoin d'init » est écrit par
`calloc_elision` (pre-check) et par `unzeroed_alloc` (post-check), séparés par
toute la phase Verify, sans arête `requires`/`forbids` — un flag monotone sans
porte de retrait : si un transform intermédiaire introduisait un tableau dont
l'init redevient nécessaire, rien ne rougit.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/idioms/array_idioms/calloc_elision.rs`, `unzeroed_alloc/mod.rs`, `crates/2-sema/axle_sema/src/hir_builder/pipeline/clean_program.rs`.

**Garde** : une porte unique avec le protocole dans la porte, ou une arête
`forbids` de l'une vers l'autre.

**Taille** : S.

**Dépendances** : §453 (le second couple qui demanderait le premier `forbids`).

## §453 — `returns_fresh_alloc` : trois écrivains dans trois phases, dont un effaceur, sans arête déclarée

> **À reconfirmer :** l'ordre positionnel actuel est correct — le mécanisme
> manque, pas le comportement.

Le fait est écrit par `drop_insertion` (la preuve), remis à
`conservative(false)` par `async_lowering` (l'effacement documenté), et importé
des exports par `free_function` (build). Rien dans un schedule n'exprime
l'effacement : c'est l'ordre positionnel de `clean_program` qui porte le
contrat. Réordonner `lower_async` après le post-check ferait lire par
`thread_result_release` une preuve « fresh » sur le corps machine au lieu du
corps naturel — et licencier un `noalias` faux.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/mod.rs` (l'effacement), `memory/drop_insertion`, `hir_builder/pipeline/free_function.rs`.

**Garde** : un `SemaFact::FreshAllocProof` détruit par la row async_lowering —
le mécanisme `destroys` existe déjà pour les transforms.

**Taille** : S.

**Dépendances** : §452.

---

## #glm — audit GLM (2026-11-01)

*Les entrées vérifiées depuis (`§397`, `§398`, `§399`, `§426`) ont rejoint le
corps du fichier et gardent leur `§` ; restent ici les deux pièces non
rejouées.*

### §400 — La correction mémoire des collections vit dans sema, sans garde-filet dans leur crate

L'acquisition d'élément, `releaseSlot`, l'auto-free des tampons, l'acquisition
de string au call-site et l'analyse body-to-body de l'ownership FFI vivent
entièrement dans les passes de `axle_sema`. Le commentaire de `hashmap.axle`
(`getOrDefault` → `__locate`) le dit crûment : un simple changement de style —
déléguer à un helper — introduirait une fuite par appel. Les collections sont
correctes tant que ces analyses ne régressent pas, mais rien dans leur propre
crate ne le vérifie : cinq copies du probe sont « requises » par un commentaire.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/`, contre `crates/2-sema/axle_sema/src/hir_passes/memory/`.

**Docs** : `.claude/docs/stdlib/collections.md`.

**Garde** : un watchdog de la forme des corps de collections (le corpus
d'intégration `ALLOC_BALANCED` sur les cinq collections, lancé à chaque PR
stdlib, est la forme la plus proche d'existant) ; ou l'élargissement du
compteur d'allocations aux appels runtime, qui rendrait la fuite visible par le
compteur et non par la lecture.

**Taille** : M.

**Dépendances** : §42 (les deux côtés du compteur d'allocations ne couvrent pas
les mêmes chemins).

### §401 — La couverture de catch est comptée par noms (sema) et par ids (codegen)

La couverture des clauses `catch` est établie par **noms** côté sema
(`exception_check`) et par **ids** côté codegen (`catch_closure`) — deux
ensembles équivalents-mais-différents. `dispatch.rs` choisit le dernier handler
sans test quand `Rethrow::Never` : si les deux modèles divergent, c'est le
mauvais handler qui s'exécute, sans diagnostic. C'est le seul endroit du
backend où « si cet ensemble était faux, X serait faux d'abord » est la seule
défense.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/exceptions/`, `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/` (`catch_closure`, `dispatch.rs`).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md`.

**Ce qui bloque** : faire porter le même ensemble (les deux peuvent lire un
fait sema : « cette clause couvre ce type id ») — le stamp existe probablement
sous une forme déjà écrite pour la couverture E0xxx ; la porte est de le nommer
et de le lire des deux côtés.

**Garde** : un test IR-text où une clause de catch nommée et son id divergent —
l'actuel est le contrôle : ils ne divergent pas aujourd'hui.

**Taille** : M.

**Dépendances** : §267 (trois parcours des cadres catch).

## #glm — audit GLM, passe 3 (2026-11-01)

*La table `lambdas` n'a pas été rejouée : l'entrée reste ici en attente de
vérification.*

## #glm — audit GLM, passe 4 (2026-11-01)

### §454 — Le handover lit la preuve `returns_owned_string` avant qu'elle ne soit complète

> **À reconfirmer :** l'inversion de fenêtre est tracée ; la divergence de
> verdict dépend d'un `spawn f(s)` dont `f` est un producteur string non natif.

`stamp_handovers` (pre-check) documente que `returns_owned_string` « has not
run yet » pour le *résultat* attendu d'un `await`. Mais la même table alimente
aussi la preuve `launched_hands_over` pour les *arguments* des lancements — au
moment du pre-check, elle ne contient que les shims natifs. Un `spawn f(s)` dont
`f` est un producteur string prouvé plus tard reçoit un handover dégradé, puis
`thread_result_release` (analyses) relit la table complète : les deux lectures
d'une même preuve à deux fenêtres différentes peuvent diverger sur un même
`HirSpawn`. Les deux directions sont des fuites documentées, jamais un release
d'un alias — incohérence de verdict, pas de sûreté.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/entry.rs`, `crates/2-sema/axle_sema/src/hir_builder/pipeline/clean_program.rs`.

**Garde** : un second passage du handover après l'étape qui complète la preuve
string, ou la preuve portée sur le nœud.

**Taille** : M.

**Dépendances** : §174 (la famille handover).

### §455 — `EnumeratedCalls` déclare les constructeurs complets que ne liste aucune marche

> **À reconfirmer :** le contrat est faux pour cette classe, mais le seul
> consommateur actuel saute le cas « sites vides » — le bug est latent, porté
> par la discipline du consommateur.

Le filtre d'`EnumeratedCalls::build` exclut natif/async/template/entrée/valeur/
override/trait-slot — pas les constructeurs, dont les arêtes ne sont listables
par aucune marche du module (`HirCallTarget::Constructor` répond `None` à
`named_function`, et `super(args)` est un énoncé invisible du collecteur). Un
constructeur répond `complete(ctor) == true` aujourd'hui. Le prochain
consommateur qui traite zéro site comme une preuve vacuelle semera un fait de
paramètre sur un constructeur alimenté par `super(0)`.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/shared/enumerated_calls.rs`.

**Garde** : rendre le filtre exhaustif (exclure les constructeurs) ou
documenter le contrat ; un test `!complete(ctor)`.

**Taille** : S.

**Dépendances** : §397 (la même famille de miroirs de marches).

### §456 — `sole_class_bodies` : une rangée de dispatch absente vaut accord sur le corps unique

> **À reconfirmer :** l'écart de preuve est réel, l'impact nul tant qu'E0026
> avorte la compilation.

`SoleClassBodies::of` accepte le corps unique dès que chaque descendant
satisfait `rows.get(…).is_none_or(…)` — l'**absence** de rangée vaut accord.
Une rangée absente a deux causes de nature différente : le descendant
n'atteint pas le trait, ou `build_row` a refusé une rangée incomplète (E0026
déjà émis). Dans le second cas le corps statique est minté sur la foi d'un trou
de table ; l'invariant documenté « this table and the dispatch cannot disagree »
repose sur une lecture plus faible que ce que la phrase promet.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/dispatch/sole_class_bodies.rs`.

**Garde** : remplacer `is_none_or` par « la rangée existe et concorde » ; aucun
test ne change pour les programmes sains.

**Taille** : S.

**Dépendances** : §268 (le voisin de la résolution de constructeurs).

### §503 — `ArrayRepeat.uninit_ok` est un `bool` là où `NewArray.data_init` est un `DataInit`

`T[N](v)` porte `uninit_ok : bool` ; `new T[n]` porte `data_init : DataInit`. Les deux
disent la même chose — le tampon peut-il commencer non écrit ? — avec deux types, deux
noms et deux portes d'écriture (CONV-015 : un drapeau sémantique est une énumération).
Le lecteur qui passe d'une forme à l'autre doit savoir que `uninit_ok == true` est
`DataInit::Unzeroed`.

**Où** : `crates/0-base/axle_hir/src/expr/` (`ArrayRepeat`),
`crates/2-sema/axle_sema/src/hir_passes/memory/unzeroed_alloc/`,
`crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/repeat.rs`.

**Garde** : remplacer le champ par `data_init: DataInit` derrière un `set_data_init`
(CONV-040) ; le champ est sérialisé dans le blob de la stdlib, donc
`CURRENT_SCHEMA_VERSION` monte et `METADATA_VERSIONS.md` reçoit son entrée.

**Taille** : M.

### §504 — `HirAllocStrategy` redit `DataInit` avec le vocabulaire de libc

`HugeCalloc` et `LibcCalloc` sont les paliers d'un tampon zéroïsé, `HugeAlloc` et
`LibcMalloc` ceux d'un tampon non écrit : le palier répète `data_init`, et codegen
lit les deux (`zeroes_on_allocation()` fait le pont). Deux faits pour une
décision peuvent diverger, et les noms disent l'appel de libc (`calloc`, `malloc`) là
où le lecteur du langage attend ce que le tampon contient (CONV-039).

**Où** : `crates/0-base/axle_hir/src/program/model/alloc_strategy.rs`,
`crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/`,
`crates/3-codegen/axle_codegen/src/hir_codegen/mem/new_array.rs`.

**Garde** : ne garder dans la stratégie que le palier (`Libc`, `Huge`, …) et laisser
`data_init` choisir le sous-appel au site d'émission ; un test IR par palier et par
valeur de `data_init`.

**Taille** : M.

## Audit `hir_builder` / `hir_codegen` (2026-11-11)

### §552 — `hash_key`, `cmp3`, `sort_key` et la coercition de `print` se dispatchent sur le type dans codegen 🟡

Quatre lowerers choisissent leur émission en inspectant `args[0].ty` : plus d'une
centaine de tests de forme sur `HirType` à eux quatre. Leurs en-têtes l'assument — le
choix est fait là pour que la monomorphisation n'ait rien à réécrire. C'est une
décision de forme prise par codegen (CONV-001) : un type sans stratégie sort en erreur
interne sans `Span` utilisateur, aucune passe HIR ne peut spécialiser ou plier ces
appels, et le tableau « quel type se hache comment » est réparti entre trois fichiers.

**Repro** : `grep -c "HirType::" crates/3-codegen/axle_codegen/src/hir_codegen/builtins/{hash,cmp3,sortkey}.rs crates/3-codegen/axle_codegen/src/hir_codegen/builtins/print/coerce.rs`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/hash.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/cmp3.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/builtins/sortkey.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/print/coerce.rs`.

**Pistes** : une passe sema placée après la monomorphisation stampe la stratégie sur le
nœud d'appel ; codegen la transcrit. L'argument « la monomorphisation reste aveugle »
tient toujours, puisque la passe tourne après elle.

**Garde** : `opt_floor_equivalence` et les planchers IR inchangés ; un `compile_fail`
pour un type sans stratégie, aujourd'hui erreur interne.

**Détail** : [`ARCHITECTURE_SEMA_CODEGEN_BOUNDARY_2026-11-11.md`](../audit/architecture/ARCHITECTURE_SEMA_CODEGEN_BOUNDARY_2026-11-11.md).

**Taille** : L.

### §553 — Deux lecteurs de codegen gardent en production un repli que seules les fixtures de test atteignent 🟢

`signature_return_type` recalcule le type de retour promu quand `effective_return_type`
vaut `Unit` et que le type déclaré ne l'est pas. `read::class::site_constructor` répond
pour un site d'allocation sans constructeur stampé par la règle que le stamp transcrit (le
seul constructeur de la classe, sinon celui de l'ancêtre le plus proche). Les deux cas
n'existent que pour un HIR construit à la main : sema stampe les deux faits sur tout
programme analysé. Aucun des deux replis ne diverge, mais chacun masque un stamp oublié au
lieu de le signaler.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/functions/return_policy.rs` (`signature_return_type`),
`crates/3-codegen/axle_codegen/src/hir_codegen/read/class/registry.rs` (`site_constructor`).

**Mesure** : les deux replis désactivés, le corpus compilé et exécuté passe en entier,
et 188 tests unitaires de `axle_codegen` échouent, tous sur la même erreur de
vérification LLVM (un `ret` de valeur dans une fonction déclarée `void`) : ce sont les
fixtures qui posent `return_type` sans `effective_return_type`. Aucun échec n'a été
attribué au repli du constructeur, que le premier masque peut-être.

**Pistes** : les fixtures passent par un constructeur de test qui applique `main_signature`
et `site_constructor::run` ; les deux lecteurs deviennent des lectures nues, et un site
sans stamp dont la chaîne déclare un constructeur devient une erreur interne.

**Garde** : les tests de `functions/` et de `alloc/` verts sans les replis.

**Taille** : M (le nombre de fixtures à faire passer par le constructeur de test).

### §555 — Vingt-deux `mod.rs` portent de la logique, et quatre modules de tests en ligne restent à sortir 🟢

CONV-019 veut un `mod.rs` de câblage. Dans `hir_builder` et `hir_codegen`, vingt-deux
dépassent 120 lignes de production, jusqu'à 380 (`hir_builder/expr/mod.rs`, qui est le
dispatch de toute expression).

Les modules de tests géants sont sortis dans des fichiers frères, sauf quatre dont le
corps contient une fixture en colonne zéro (une chaîne multi-lignes), qu'un déplacement
mécanique pourrait altérer : `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/plan.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/expr/casts.rs`,
`crates/2-sema/axle_sema/src/hir_builder/expr/coerce/string_concat.rs`,
`crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default.rs`.
Les fabriques de fixtures (`sp`, `int`, `lit`) restent réécrites dans chaque module de
tests.

**Repro** : `wc -l` sur les `mod.rs` des deux dossiers, en s'arrêtant au premier
`#[cfg(test)]` ; les deux tableaux de la fiche en donnent le relevé.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/`, `crates/3-codegen/axle_codegen/src/hir_codegen/`.

**Pistes** : le contenu d'un `mod.rs` descend dans un fichier nommé ; les quatre modules
restants se déplacent à la main, en vérifiant leurs fixtures ; un `test_support` par crate
porte les fabriques.

**Garde** : une règle `axle_internal_lint` sur la taille de production d'un `mod.rs`,
avec sa fixture refusée.

**Détail** : [`ARCHITECTURE_LOWERING_AND_EMISSION_LAYOUT_2026-11-11.md`](../audit/architecture/ARCHITECTURE_LOWERING_AND_EMISSION_LAYOUT_2026-11-11.md),
qui porte aussi la coupe des dossiers trop larges.

**Taille** : L, découpable fichier par fichier.

### §556 — La monomorphisation retrouve la classe et la méthode d'un symbole en le découpant, et les noms synthétisés sont écrits en ligne 🟡

`method_clone.rs` retrouve la classe et la méthode d'un symbole de la stdlib en le
découpant (`strip_prefix`, puis `find("_Class_")`), et renomme un symbole utilisateur en
remplaçant un préfixe. Le découpage ment dès qu'un nom de classe en contient un autre
précédé d'un soulignement. Par ailleurs les noms que le lowering fabrique
(`safe$recv$…`, `…$mono…`, `…::Entry`) et le nom de méthode `concat` sont des littéraux
au site d'usage (CONV-005, CONV-044).

**Repro** : `grep -n 'fn rebrand_user_class_symbol\|fn parse_stdlib_method_symbol' crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/method_clone.rs`.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/method_clone.rs`,
`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method/safe_nav.rs`,
`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/free_fn.rs`,
`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs`.

**Pistes** : un symbole se construit depuis ses parties (module, classe, méthode)
conservées sur la fonction, il ne se re-parse pas ; les noms synthétisés passent par des
fabriques nommées dans un module, comme `labels/` côté codegen.

**Garde** : un test qui instancie deux classes génériques dont un nom contient l'autre.

**Taille** : M.

### §557 — Le HIR abrège les noms de l'AST, et ses nœuds portent trente-trois drapeaux `bool` 🟢

`AddressOf` devient `AddrOf`, `Assignment` `Assign`, `CompoundAssignment` `Compound`,
`Unshare` `TryUnwrapShared` ; la famille des libérations mêle `Free`, `Drop` et
`Destroy` dans deux ordres de mots (CONV-039). Dix payloads d'expression ou de
statement et vingt-trois champs de `HirFunction` / `HirLocal` / `HirParameter` sont des
`bool` (CONV-015), ce que `§503` relève déjà pour un seul d'entre eux.

**Où** : `crates/0-base/axle_ast/src/`, `crates/0-base/axle_hir/src/expr/`,
`crates/0-base/axle_hir/src/stmt/`.

**Pistes** : la table de correspondance de la fiche, un renommage par commit ; chaque
`bool` devient une énumération à deux variantes derrière son `set_*`.

**Garde** : `axle_doccheck` (les noms cités) et les dispatchers exhaustifs.

**Détail** : [`ARCHITECTURE_AST_HIR_VOCABULARY_2026-11-11.md`](../audit/architecture/ARCHITECTURE_AST_HIR_VOCABULARY_2026-11-11.md).

**Taille** : L.

### §558 — `fuse_entries` réécrit les accès par une marche à bras `_ =>` 🟡

La fusion clé/valeur → entrées reconnaît `Local`, `Field`, `Index` et `Assign(Index)`
et laisse passer toute autre forme (dix bras `_ =>`). Une nouvelle forme d'accès à l'un
des deux tableaux fusionnés ne serait pas réécrite et ne casserait rien à la compilation
(CONV-003).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/fuse_entries/rewrite.rs`,
`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/fuse_entries/mod.rs`.

**Pistes** : la marche nomme les variantes qu'elle ignore, ou `verify.rs` refuse la fusion
dès qu'un des deux tableaux apparaît sous une forme que la réécriture ne connaît pas.

**Garde** : un test sema sur une classe fusionnée dont une méthode lit la longueur
d'un des deux tableaux fusionnés.

**Taille** : S.

### §559 — Le store d'une adresse dans un champ entier de frame async est réconcilié d'après la forme LLVM 🟢

`reconcile_store_shape` regarde le type LLVM de la valeur et celui du slot : un pointeur
écrit dans un slot entier devient un `ptrtoint`, un pointeur écrit dans un tableau en
ligne est refusé. Le premier cas est celui d'un champ de frame de coroutine déclaré à une
largeur entière et qui tient une adresse : c'est une forme que le lowering async connaît
et que rien ne dit dans le HIR. (Les frontières `T | null` qui étaient décidées de la
même façon ne le sont plus : sema pose le `NullableWrap`, codegen lit le type HIR.)

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/assignment/store_shape.rs`,
`crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/`.

**Pistes** : le lowering async type le champ comme une adresse, ou pose un cast explicite
sur la valeur qu'il y range ; `reconcile_store_shape` ne garde que le refus.

**Garde** : le corpus des coroutines ; une erreur interne si une valeur arrive sans la
forme du slot.

**Taille** : S.

### §563 — Les conditionnels que des passes sema fabriquent ont des bras de largeurs différentes, réconciliés à l'émission 🟢

Un `let`, un store, un champ de littéral de struct, un argument, un `return` et les bras
d'un `if` expression ou d'un `match` écrits dans le source portent leur élargissement
numérique comme un `Cast` posé par sema. Il reste les conditionnels que des passes
construisent elles-mêmes : le `get(i) ?? d` ouvert par `accessor_coalesce`, la garde de
`?.`, la normalisation async, la garde d'un prefetch, le repli de Mersenne. Leurs deux
bras n'ont pas toujours la largeur du nœud, et `coerce_numeric` les y amène à l'émission
à partir des deux types HIR. Retirer cette réconciliation fait échouer le corpus sur
« diamond branches produced mismatched LLVM types ».

**Repro** : retirer l'appel à `coerce_numeric` dans `lower_arm` et lancer le corpus.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/expr/control.rs` (`lower_arm`),
`crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs` (`store_arm_result`) ; les producteurs :
`crates/2-sema/axle_sema/src/hir_analyses/bounds/accessor_coalesce/`,
`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method/safe_nav.rs`,
`crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/normalize.rs`,
`crates/2-sema/axle_sema/src/hir_passes/loops/gather_prefetch/mod.rs`,
`crates/2-sema/axle_sema/src/hir_passes/numeric/mersenne_modulo/fold.rs`.

**Pistes** : une porte unique de construction d'un conditionnel dans `axle_hir`, qui
prend le type du nœud et pose le cast sur chaque bras ; chaque producteur passe par elle.

**Garde** : le corpus et les planchers IR ; une erreur interne si deux bras arrivent à
des largeurs différentes.

**Taille** : M.

### §564 — Les diagnostics affichent encore `Point*`, `&T` et `arena<T>`, et la complétion `[T; n]` 🟢

`pretty_type` rend `HeapOwned<T>` en `T*`, un emprunt en `&T` et une référence d'arène en
`arena<T>` : trois formes qui ne s'écrivent pas en Axle, où une classe se nomme sans étoile
et où le palier n'apparaît pas dans le type. La complétion du LSP rend de son côté un
tableau en `[T; n]` et `[T]`, la syntaxe de Rust, quand le langage écrit `T[n]` et `T[]`.
(Le nullable, lui, s'affiche désormais `T | null`.)

**Repro** : `let p : Point = 3;` → le message cite `Point*`.

**Où** : `crates/2-sema/axle_sema/src/pretty/mod.rs` (`pretty_with`),
`crates/6-tools/axle_lsp/src/completion/type_ref.rs` (`format_type_ref`).

**Pistes** : décider ce qu'un diagnostic doit montrer du palier (rien, ou une note à part),
puis rendre la forme source ; aligner la complétion sur `pretty_type`.

**Garde** : les tests de `pretty` et ceux de la complétion.

**Taille** : S.

### §617 — Le teardown d'un payload d'enum classe ses éléments de tableau dans le codegen 🟡

`stmt/drop_enum.rs::emit_dyn_array_free` appelle `ArrayElementCleanup::classify_with_facts` avec
l'évidence `ElementOwnership::owns_objects()` : c'est le codegen qui décide comment les éléments
d'un tableau porté par un variant sont libérés, et sous quelle preuve de possession. Les trois
autres lecteurs de ce classifieur sont en sema (`drop_insertion`, `synth_dtor`), qui stampent
`HirStmtKind::FreeArray { element_cleanup }` ; ici la décision est prise au moment d'émettre, hors
de portée de toute analyse sema (terminaison, effets, atteignabilité du destructeur appelé).

**Repro** : `enum Bag { Empty, Of(Item[]) }` avec une classe `Item` à destructeur ; le
`DropEnumPayload` du HIR ne nomme aucune forme d'élément, et l'IR contient pourtant la marche
`dtor_then_free`.

**Pistes** : porter la forme par variant et par champ sur `HirStmtKind::DropEnumPayload` (ou sur
la définition de l'enum), stampée par `drop_insertion` là où il émet le statement ; le codegen
lit. Champ sérialisé : bump de `CURRENT_SCHEMA_VERSION` et entrée `METADATA_VERSIONS.md`.

**Garde** : un test `axle_sema` qui lit la forme sur le statement, et la règle
`hir-fact-call-in-codegen` étendue à `classify_with_facts`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/drop_enum.rs`,
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/emit_dec.rs`.

**Taille** : M.

### §619 — L'identité de l'entrée et la promotion du retour de `main` sont recalculées par le codegen 🟡

L'entrée du programme est reconnue par `name == "main"` à environ six endroits du codegen, et le
type de retour promu de `main` est recomposé à partir de trois champs
(`return_type`, `effective_return_type`, l'identité d'entrée) à deux endroits qui peuvent
diverger : la signature se déclare `i32` d'après la promotion recalculée, le corps ne lit que le
stamp. Les drapeaux d'initialisation SIMD et d'enregistrement des classes d'exception sont posés à
la construction de l'AST et lus tels quels par `emit_body`.

**Repro** : un `HirFunction { name: "main", return_type: Unit, effective_return_type: Unit }` au
corps vide est déclaré `i32` et son corps finit par `unreachable`, sans `ret i32 0`
(`functions/tests.rs::test_void_main_fixture_falling_off_the_end_returns_zero`).

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/functions/return_policy.rs:23-35,62-64`,
`functions/declare.rs:72,300`, `functions/emit_body.rs:96-122`, `exit/clean.rs:105-194`,
`crates/0-base/axle_hir/src/program/model/function_methods.rs:362`.

**Pistes** : `HirFunction::is_entry` et `HirFunction::entry_return_promoted`, écrits par la passe de
signature de `main`, lus par `read/` ; les deux drapeaux déplacés dans une analyse HIR. Champs
sérialisés : bump de `CURRENT_SCHEMA_VERSION` et entrée `METADATA_VERSIONS.md`.

**Garde** : le test ci-dessus, et une règle `axle_internal_lint` qui refuse `== "main"` dans
`axle_codegen`.

**Taille** : M.

### §620 — Le choix `udiv`/`sdiv` et la clause `INT_MIN / -1` sont dérivés des plages par le codegen 🟡

`ops/div_guard.rs` choisit la famille d'instruction (`udiv` si les deux plages sont non négatives)
et décide si la clause de débordement est vivante, d'après les plages, alors que
`DivGuard::needs_overflow_guard()` existe dans `axle_hir` et n'est jamais appelée. Le codegen
refait le même travail pour une constante (`const_div.rs` : puissance de deux, `0`, `±1`, avec
sa propre table de `INT_MIN` qui double `HirType::int_min_u64`), pour l'éligibilité au chemin
`magic` (`magic_div.rs` : type `i64`, signedness recalculée, opérande constant), et la division
d'un vecteur ignore `DivFacts` pour toujours émettre la garde complète. La division composée
`x /= n` n'a aucun stamp de garde (`HirCompoundExpr` n'en porte pas) : garde complète, même quand
le sema a prouvé le diviseur positif.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/ops/div_guard.rs:92-117,144,148`,
`ops/const_div.rs:60-263`, `ops/magic_div.rs:97-103`, `ops/arith.rs:255-265`,
`assignment/assign.rs:193-194,255-258`.

**Pistes** : `DivFacts` porte la signedness de l'instruction, la clause de débordement et la
stratégie (`ShiftUnsigned{k}`, `ShiftSigned{k}`, `Magic`, `Guarded`) ; `HirCompoundExpr` porte
`signedness` et `div_guard` ; le codegen lit.

**Garde** : les 23 tests de `ops/tests.rs` (prédicats et gardes lus dans l'IR), et un test
`axle_sema` qui lit la stratégie sur le nœud.

**Taille** : L.

### §621 — L'atomicité d'un compte de références sans nœud `Refcount*` est recalculée par le codegen 🟡

Pour les sites qui n'ont pas de nœud `RefcountInc`/`RefcountDec` (la capture d'une fermeture, le
teardown de son environnement, la transition `own ↔ Shared`), le codegen dérive l'atomicité de
`thread_local_shared_classes`. L'atomicité est le fait qui sépare un `Shared<T>` compté sans
atomiques d'un compté avec : deux calculs qui divergent, et deux fils libèrent le même objet.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/closures/create.rs:63`,
`closures/drop_env.rs:73`, `alloc/transitions.rs:95`, `read/memory.rs:16-21`,
`expr/signedness.rs:184-189`.

**Pistes** : `Capture::atomicity`, `OwnedEnvField::atomicity` et `HirTryUnwrap::atomicity`, écrits
par `hir_analyses::memory::thread_locality` ; le codegen lit.

**Garde** : les 24 tests de `thread_locality`, et
`concurrency/shared_behind_a_launched_trait_is_counted_atomically.axle`.

**Taille** : M.

### §622 — Des largeurs, des extensions et des revendications `nsw`/`nuw` sont composées à l'émission 🟡

`HirBitBinary` n'a pas de `unified_ty` (`HirArithBinary` et `HirCmpBinary` en ont un) : le codegen
réconcilie les largeurs de `& | ^` et des décalages d'après les largeurs LLVM. La revendication
`nsw`/`nuw` de l'induction d'un `for … of` est composée dans `latch.rs` d'après la forme de la
borne, la signedness du compteur et celle de la plage. Les bras d'un ternaire et les opérandes
arithmétiques de largeurs différentes sont coercés sans nœud `Cast` (le sema accepte le bras plus
étroit). Un `i1` force `zext` quelle que soit la signedness stampée, alors que `Bool` porte
`Signed`. La plage d'un `bool` ou d'un `char` chargé est posée d'après la forme du type.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/ops/mod.rs:58-66,137-185`,
`loops/range/latch.rs:90-139`, `loops/range/lower.rs:98`, `expr/control.rs:113-145`,
`ops/arith.rs:57-58`, `expr/int_width.rs:38-43`,
`optimization/metadata/range_md.rs:117-119`.

**Pistes** : `unified_ty` sur `HirBitBinary` (passe de promotion) ; `HirForOfStmt::induction_wrap`
(passe de forme de boucle) ; des nœuds `Cast` explicites ; un stamp d'extension pour une
coercion depuis un booléen ; la plage d'un `bool`/`char` dans une seule table de `read/`.

**Garde** : `ops/tests.rs` et `loops/tests.rs`, qui lisent les prédicats et les drapeaux dans l'IR.

**Taille** : M.

### §623 — Le codegen décide à nouveau de la stratégie d'allocation, du constructeur, de la libération et de la disposition d'un environnement 🟡

`AllocSite::new` jette `HirAllocation::strategy` (dont `StdlibFfiHandle`) et `alloc/heap.rs`
re-décide par `is_stdlib_handle(ty)`. Quand `ctor_fid` est `None`, `read/class/registry.rs`
remonte au constructeur du plus proche ancêtre. La libération d'un `Free` ou d'un `FreeArray` est
choisie d'après le type statique de l'opérande (en-tête, élément, pile) et sa taille est relue
dans l'en-tête en profil de statistiques. Trois sources disent la disposition d'un environnement
de fermeture (`HirClosure::captures[*].ty`, `closure_env.field_tys`, `DropClosureEnv.field_tys`).
Une signature « porte la voie d'échec » est recomposée à partir de dix champs HIR, et le nombre
d'emplacements LLVM en queue est recalculé à `bind_params` alors que `declare` le fixe déjà.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs:51,237-239`,
`alloc/site.rs:34-43`, `alloc/free.rs:45`, `alloc/array_free.rs:154-196,264-266`,
`closures/create.rs:30-31`, `closures/capture.rs:44-45`, `closures/drop_env.rs:60`,
`read/function.rs:39-56`, `functions/bind_params.rs:36-39`.

**Pistes** : lire `site.strategy` ; `HirAllocation::ctor_fid` toujours résolu par le sema ;
`HirStmtKind::Free { has_header }` et une taille de libération portée comme `DropArray` le fait ;
une seule disposition d'environnement, lue partout ; `HirFunction::failure_transport` et une
structure de disposition de signature partagée par `declare` et `bind_params`.

**Garde** : les 24 tests de `alloc/shape_tests.rs` et les 7 de `closures/tests.rs`, plus un test
`axle_sema` par stamp.

**Taille** : L.

### §624 — Le codegen dérive la forme d'un GEP, d'une clause `catch`, d'un tag d'enum et d'une longueur d'après la forme d'un type ou d'une valeur 🟡

`mem/index/gep.rs` reconnaît un `Local` pour en dériver la longueur du tampon d'un builtin
vectoriel, force `Elided` et la signedness par défaut pour tout builtin, et choisit la forme du GEP
(`[N x T]` en ligne ou plat) deux fois, d'après le type puis d'après `len_source`.
`mem/index/length.rs` retombe sur une lecture d'en-tête quand `HirLenSource::Unknown`.
`aggregates/enum_tag.rs` décide « cet opérande est un enum » d'après la forme de la valeur LLVM, et
`enum_ctor.rs` relit la largeur du tag dans la structure mappée au lieu du backing déclaré.
`exceptions/dispatch.rs` calcule les classes qu'accepte une clause `catch` en marchant sur le type.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs:64-98,301-328`,
`mem/index/length.rs:51-99`, `aggregates/enum_tag.rs:19-20`, `aggregates/enum_ctor.rs:50-58`,
`exceptions/dispatch.rs:147-159`.

**Pistes** : `HirVectorBuiltinCall.len_source` et une politique de bornes stampée ;
`HirIndexExpr.gep_shape` écrit par `len_source` ; sema stampe `Header` ou `Const` sur tout nœud
synthétisé, `Unknown` devient une erreur interne ; un marqueur enum/entier sur la comparaison ;
`tag_bits` sur `EnumCtor` ; `HirCatchClause.accepted_class_ids` ; le plafond d'éléments que LLVM
porte dans `axle_common::limits`.

**Garde** : les tests de `mem/tests.rs`, `aggregates/tests.rs`, `exceptions/tests.rs`.

**Taille** : L.

### §625 — Le partage en unités de codegen dérive de la forme du programme ce que le sema sait 🟢

`reach_is_stamped` conclut « le sema a élagué les corps non atteints » parce qu'une fonction est
`Unreached` ; `is_replicated` recompose `inline_hint == Always && !c_export && !entrée` ;
`emits_a_body` relit `is_native`, `is_template_body` et `reach`. Le fait qu'un module appelle un
noyau de mathématiques vectorielles est lu dans les symboles du module LLVM au lieu de
l'être sur ce que le lowering des builtins a émis.

**Où** : `crates/3-codegen/axle_codegen/src/units.rs:231,244,255`,
`compiler/vector_kernels.rs:129,136`.

**Pistes** : un drapeau de programme `reach_pruned` écrit par l'analyse `reach` ; un placement par
fonction (`Owned`/`Replicated`) écrit par l'analyse d'inlining ; l'ensemble des noyaux nommés,
stampé par le lowering des builtins vectoriels.

**Garde** : les tests de `units.rs` (plan, déterminisme, réplication, bornes), et un test sema
par stamp.

**Taille** : M.

### §626 — Le noyau du codegen décide des politiques que son appelant devrait décider, et nomme la langue 🟡

Le noyau est censé être agnostique de la langue (R-09) et ne rien décider qui soit une politique.
Il fixe pourtant : `MAX_CLAIMABLE_ALIGN = 16` et un `cap_alignment` appliqué en silence à chaque
accès, la recette d'un allocateur `malloc` (`allocator_plan`), le modèle TLS `LocalExec` pour une
portée « binaire entier » (sûr pour un exécutable seulement), le CPU de base et `DEFAULT_RELOC`,
l'enregistrement en dur des cibles x86 et aarch64, le comportement de fusion `Warning` de tous les
drapeaux de module, un thread par sortie sans plafond, « un pointeur nul est fatal » dans
`emit_checked_alloc`, le retrait de `target-cpu` à l'import, l'édition de liens `Internal` de toute
fonction synthétisée, et le renommage silencieux d'un symbole dupliqué par `declare_function`.
La convention ABI d'un slot `i64` (`abi64`), l'ordre d'un pointeur large et la disposition d'un
tag-premier y sont aussi. Quatre littéraux de la langue (`"axle.probe"`, `"axle.md.identity"`,
`"Axle"`) vivent dans `metadata/`. Le catalogue d'effets des symboles runtime
(`runtime_attrs/plan.rs`) double `axle_common::abi::runtime_fn` (CONV-005).
`BuiltinDispatcher::register(u32::MAX, …)` demande environ quatre milliards d'emplacements à
`DenseMap::insert` : un abort là où un refus typé est dû, l'identifiant n'étant pas borné à la porte.
`builtins/string_clone.rs:89` lit `args[0]` sans contrôler l'arité : un appel sans argument panique au lieu de se refuser.

**Où** : `crates/3-codegen/axle_codegen_kernel/src/attributes/align.rs:22`, `memory.rs:55-84`,
`attr_plan.rs:205-247`, `globals.rs:67-74`, `target.rs:94-101,304-342,361-370`,
`ir_module.rs:124-134,264`, `units.rs:59-70`, `alloc.rs:87-92`, `link.rs:261-287`,
`synth_fn.rs:81`, `builder/abi64.rs`, `builder/fat_ptr.rs`, `builder/tagged.rs`,
`builtins.rs:118`, `dense_map.rs:40`, `metadata/{mod,distinct,rewrite}.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/plan.rs:123,135`.

**Pistes** : chacune devient un paramètre (une cible, un type de sortie, un `OnNull`, un nom de
genre de métadonnée) ; les effets d'un symbole runtime vont sur la ligne `runtime_fn` ;
`#[must_use]` sur le verdict.

**Garde** : les tests du noyau (`src/tests/`), et une règle `axle_internal_lint` qui refuse un
littéral de langue dans `axle_codegen_kernel`.

**Taille** : L.

### §627 — `validate_references` ne regarde aucune cible d'appel ni aucun `LocalId` d'expression 🟠

`HirProgram::validate_references` ne regarde que les méthodes des classes et des exceptions. Aucune
cible d'appel (`HirCallTarget`), aucun `LocalId`, `ParamId` ni `HirNodeId` d'expression n'est borné
par sa table. Le parcours de `assert_well_formed` (`program/invariants.rs`) couvre déjà les
placeholders d'expressions et d'instructions ; c'est le lieu où ajouter ces bornes.

**Repro** : construire un `HirProgram` à la main dont une expression lit `LocalId(99)` dans un corps
qui n'a pas cette locale ; `validate_references()` ne panique pas.

**Où** : `crates/0-base/axle_hir/src/program/invariants.rs` (`validate_references`), appelé par
`hir_builder/pipeline/clean_program.rs` (`assert_invariants`).

**Pistes** : étendre le parcours `HirVisit` de `assert_well_formed` (ou un visiteur voisin) pour borner
ces identifiants ; un refus typé plutôt qu'un `assert!` dès que la porte sert en production.

**Garde** : un test `axle_hir` qui construit un identifiant hors table et doit rougir sans la borne ;
le corpus `compile_pass` reste vert (un faux positif y serait un vrai trou de sema).

**Taille** : S à M.

### §628 — L'empreinte du programme ne lit pas le contenu des chaînes et alloue une `String` par entrée de table 🟡

`fingerprint::hash_side_tables` hache `strings.len()` : une passe qui réécrirait les octets d'une
chaîne déjà internée sans en ajouter passerait pour n'avoir rien changé, alors que
`HirProgram::strings` est un champ `pub`. Aujourd'hui aucune passe n'écrit dans une entrée
existante (seule la porte d'internement `push`), donc le trou est latent. Par ailleurs `unordered`
construit un `Vec<String>` de la représentation `Debug` de chaque élément avant de le trier : le
coût suit la taille des tables à chaque empreinte prise. Ce coût n'est pas mesuré.

**Où** : `crates/0-base/axle_hir/src/program/fingerprint.rs` (`hash_side_tables`, `unordered`),
`crates/0-base/axle_hir/src/program/hir_program.rs:63`.

**Pistes** : hacher le contenu des chaînes (le pool est petit) ou fermer le champ derrière la
porte d'internement et garder le compte ; mesurer d'abord l'empreinte sur un gros programme avant
de spécialiser `unordered`.

**Garde** : un test `fingerprint` qui réécrit une entrée de `strings` en gardant le compte et doit
faire bouger l'empreinte.

**Taille** : S (contenu des chaînes) ; M (collections, après mesure).

### §629 — La preuve `inbounds` est liée à l'index, pas à l'allocation 🟠

`InBounds` porte l'index et l'origine (`ProofOrigin`), mais ni la base ni l'étendue : un jeton minté
par `guard_index(idx, len_a, …)` est accepté par `element_addr(shape, buffer_b, idx, …)` dès que
`idx` est le même `Int`, alors que `buffer_b` peut être plus court que `len_a`. `guard_condition`
prend `about` et `bad` séparément sans montrer que `bad` porte sur `about`, `assume_static` est la
parole de l'appelant, et `WordSpan` garde la même preuve sans la lier à la base de
`load_word` / `store_word`. Lier la preuve à la valeur SSA de la base refuserait du code correct (la
base est rechargée entre la garde et le GEP) : il faut une identité d'allocation que sema estampille
et que le noyau compare.

**Repro** : deux buffers de tailles différentes, une garde contre la longueur du plus grand,
`element_addr` sur le plus petit avec le même index : le GEP `inbounds` est émis.

**Où** : `crates/3-codegen/axle_codegen_kernel/src/builder/bounds.rs` (`InBounds`, `guard_condition`),
`builder/gep.rs` (`element_addr`), `builder/word.rs` (`WordSpan`).

**Pistes** : une identité d'allocation (`HirLenSource` côté sema, un jeton opaque côté noyau) portée
par la garde et par `element_addr`, qui refuse la discordance ; `Asserted` refusé là où une garde est
possible ; les sites qui assertent aujourd'hui (`concat`, `fill`, `array_free`, `join_narrow`,
`gep.rs` Elided/Waived) passent d'abord à une identité nommée.

**Garde** : un test du noyau qui construit le repro et doit rougir sans la comparaison ; une règle
`axle_internal_lint` qui refuse `assume_static` hors des sites listés.

**Taille** : L.

### §630 — Les portes de constantes `splat`, `const_lanes` et `const_fields` ne refusent ni largeur ni arité 🟡

`VectorRepr::splat(lane)` et `VectorRepr::const_lanes(lanes)` passent leurs opérandes à
`const_vector` sans comparer la largeur de chaque voie à l'élément du vecteur ; `const_lanes`
vérifie le nombre de voies, pas leur type. `StructRepr::const_fields(fields)` passe les siens à
`const_named_struct` sans vérifier ni le nombre de champs ni leur type. Les portes voisines
(`const_exact`, `Types::const_array`, `Types::vector`) refusent par une valeur ; celles-ci
construisent une constante mal formée, ou font échouer une assertion de LLVM.

**Repro** : `vector(i64, 4).splat(<constante i32>)` ; `struct_of([i64]).const_fields(&[])`.

**Où** : `crates/3-codegen/axle_codegen_kernel/src/builder/repr_kinds.rs` (`splat`, `const_lanes`,
`const_fields`).

**Pistes** : la même vérification que `const_array_of` (constante du type exact de l'élément),
écrite une fois et lue par les trois portes ; le retour devient `Option` ou `IrResult`, et les
appelants de `splat` et `const_fields` lisent le verdict.

**Garde** : un test par porte dans la suite `repr_and_values` du noyau (fichier
`minted_constants.rs`), qui doit rougir sans la vérification. Aucun n'est écrit : sans le refus,
le cas fait avorter le processus de test.

**Taille** : S.

### §631 — `store_word` ne connaît pas la largeur du mot, et `ByteSwap` ne porte pas la sienne 🟡

`load_word` reçoit la largeur du mot ; `store_word` ne la reçoit pas et écrit la valeur qu'on lui
donne, quelle que soit sa largeur, à l'adresse que couvre le `WordSpan`. Une garde prise pour un
mot de 16 bits autorise donc une écriture de 64. `ByteSwap` enveloppe une `Function` nue : un
échange déclaré pour 64 bits et utilisé sur un mot de 32 n'est refusé que tard, par le contrôle
des arguments de l'appel. Le lien entre la preuve et la base est le sujet de §629 ; ici c'est le
lien entre la preuve et la largeur.

**Repro** : `word_out_of_range(idx, len, W16, …)`, puis `store_word(base, span, <valeur i64>, …)` :
le `store i64` est émis.

**Où** : `crates/3-codegen/axle_codegen_kernel/src/builder/word.rs` (`WordSpan`, `store_word`,
`ByteSwap`, `swapped`).

**Pistes** : `WordSpan` et `ByteSwap` portent leur `WordWidth` ; `load_word` et `store_word`
refusent une valeur, un échange ou une largeur demandée qui n'est pas celle du span.

**Garde** : deux tests dans la suite `repr_and_values` du noyau (fichier `word_access.rs`) :
valeur trop large, échange d'une autre largeur ; rouges sans le refus.

**Taille** : S.

### §632 — La stratégie d'une comparaison est choisie par le codegen d'après la forme des types et de la valeur abaissée 🟡

`ops/cmp.rs` choisit entre cinq chemins (nullable étiqueté, `string | null`, chaînes, paire de
pointeurs, scalaires) en lisant la forme de `lhs.ty`, de `rhs.ty` et de `unified_ty`, puis en
demandant à la **valeur LLVM** si elle est un pointeur (`as_pointer()`). Le choix dépend donc de
la façon dont un opérande s'est abaissé, pas d'un fait que le sema a écrit. `cmp/nullable.rs`
reconnaît le littéral `null` au même indice : un `null` typé `Nullable<i32>` placé à gauche est
pris pour l'opérande étiqueté et finit en erreur interne (`cmp_pointers rhs must be int-like`).
Le sema type ce littéral `Nullable<Unit>`, donc aucun programme réel n'y arrive aujourd'hui ;
seul un HIR construit à la main le montre.

**Repro** : un `HirCmpBinary` dont `lhs` est `NullLiteral` typé `Nullable(I32)` et `rhs` un
paramètre `Nullable(I32)`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/ops/cmp.rs` (`cmp`),
`ops/cmp/nullable.rs` (`cmp_nullable`), `ops/cmp/strings.rs` (`cmp_string_nullable`).

**Pistes** : un champ `strategy` sur `HirCmpBinary`, écrit par la passe qui écrit déjà
`unified_ty` et `signedness` (`TaggedNullable`, `NullTest`, `StringContent`, `Identity`,
`Scalar`) ; le codegen lit et ne regarde plus la valeur.

**Garde** : les tests de comparaison de `ops/tests.rs` (prédicats lus dans l'IR), et un test
`axle_sema` qui lit la stratégie sur le nœud.

**Taille** : M.

### §633 — La hiérarchie des classes et la recherche des archives sont chacune dérivées deux fois 🟢

Trois petites redites, sans faute connue aujourd'hui. `read/class/hierarchy.rs` filtre
`HirTypeDef::Exception` pour `exception_registrations` et re-parcourt toute la table des types à
chaque `has_subclass`, alors que le sema stampe déjà les descendants d'une classe (pas ceux d'une
exception). `read/program.rs` prend des `u32` nus dans `interned_string` et `global_const`
(CONV-016). `binary/lib_lookup.rs` écrit deux fois la disposition des dossiers autour de
l'exécutable (`find_axle_lib` et `search_directories`) et lit l'environnement du processus sur
place, ce qui oblige ses tests à modifier des variables globales sous un verrou.

**Repro** : aucun symptôme ; ajouter un dossier de recherche demande deux modifications qui
doivent rester d'accord.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/read/class/hierarchy.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/read/program.rs`,
`crates/3-codegen/axle_codegen/src/binary/lib_lookup.rs`.

**Pistes** : un stamp « a une sous-classe » qui couvre aussi les exceptions, lu par le codegen ;
`StringId` et `GlobalId` dans les deux signatures ; une seule liste de dossiers, construite à
partir d'un instantané de l'environnement que les tests fabriquent.

**Garde** : les tests voisins des trois fichiers (`hierarchy_tests.rs`, `program_tests.rs`,
`lib_lookup_tests.rs`).

**Taille** : S.

### §635 — Le démontage d'un `T[N]` de structs émet une instruction par case, sans plafond 🟡

`inline_elements_teardown` construit un bloc de `count` instructions `StackDtor`, une par case du
tableau, chacune adressée par un `Index` à indice constant marqué `BoundsCheckPolicy::Checked`.
Rien ne borne `count` : un local `Buf[4096]` dont la struct tient un tampon donne 4096 appels de
destructeur déroulés et autant de contrôles de bornes sur un indice que le type prouve déjà.

**Repro** : `struct Buf { data : i32[] }` puis `let bufs : Buf[4096] = …;` dans une fonction ;
lire le nombre d'appels au destructeur dans `--emit=llvm-raw`.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/inline_elements.rs`.

**Pistes** : au-delà d'un seuil nommé dans `axle_common::limits`, une boucle comptée sur les cases ;
`BoundsCheckPolicy::Elided` pour un indice inférieur à la taille par construction.

**Garde** : un test d'IR qui compte les appels au destructeur pour un grand `N`, et le balayage
`alloc_balanced`.

**Taille** : S.

### §638 — Les noyaux vectoriels `sinf` / `cosf` sont proposés sans regarder l'architecture de la cible 🟠

`Compiler::vector_kernels` répond `Folded` dès que l'optimiseur tourne, que la cible est l'hôte et
qu'une feuille est enregistrée. Le corps des noyaux (`simd_dispatch/vmath.rs`) n'existe que sous
`#![cfg(target_arch = "x86_64")]`, et la table `VectorMath` ne connaît que quatre voies `f32`. Sur
un hôte d'une autre architecture, si la feuille est enregistrée sans corps, un appel nommerait un
noyau que rien ne définit. Constat de lecture : à confirmer sur un hôte AArch64, où la feuille
générée peut aussi être vide et le symbole jamais déclaré.

**Repro** : sur un hôte AArch64, une boucle `@float(fast)` sur `x.sin()` en `f32` à `-O2` ; lire si
`__axle_simd_sin_f32x4` apparaît dans l'IR et si l'édition de liens passe.

**Où** : `crates/3-codegen/axle_codegen/src/compiler/vector_kernels.rs`,
`crates/4-runtime/axle_runtime/src/simd_dispatch/vmath.rs`,
`crates/0-base/axle_hir/src/tables/vector_math.rs`.

**Pistes** : `VectorMath::lane_counts` prend l'architecture de la cible et répond vide hors
x86-64 ; ou la porte `vector_kernels` lit la présence d'un corps dans la feuille.

**Garde** : un test de `vector_kernels` sur une cible AArch64 qui attend `Absent`.

**Taille** : S.

### §639 — `copy` d'une chaîne partage la source en silence quand le builtin de clonage manque 🟢

`CopySource::detached_string` appelle le builtin `__string_clone` ; quand `builtins::id_for` ne le
trouve pas, il rend une lecture de la chaîne source. La copie nomme alors la même chaîne que
l'original, sans diagnostic. Le destructeur ne libère un champ `string` que si chaque écriture y
pose un producteur possédé, donc le résultat est une fuite ou un partage, pas une double
libération ; mais c'est un repli muet là où une erreur interne typée est due.

**Repro** : aucun build courant n'omet le builtin ; le chemin se lit dans le code.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/mem/value_gestures/duplicate.rs`.

**Pistes** : une erreur interne quand le builtin manque, ou la résolution du builtin faite une fois
au démarrage du contexte.

**Garde** : un test unitaire de `duplicate` avec une table de builtins sans `__string_clone`.

**Taille** : S.

### §648 — Le choix d'abaissement d'un appel vit dans l'ordre d'une chaîne `if let` du codegen 🟡

Pour un appel `Function`, le codegen essaie dans l'ordre : intrinsèque flottant
(estampille `HirFunction.intrinsic`), routine vectorielle (estampille du site,
`CallEffect::vector_math`), cellule atomique (`HirFunction.atomic_lowering`), puis appel
simple. Trois estampilles, sur deux porteurs, écrites par trois passes ; leur priorité
n'existe que dans l'ordre des branches. Le test atomique est répété dans le bras `Method`.

**Repro** : lire `lower_call` ; ajouter une quatrième estampille demande de savoir où
l'insérer dans la chaîne.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs`.

**Pistes** : une énumération estampillée par sema, `CallLowering { Plain, FloatIntrinsic,
Atomic, VectorMath }`, lue par un `match`. `VectorMath` reste un candidat : le codegen
garde la décision de l'offrir, qui dépend du mode flottant de la fonction et du module.
Un champ sérialisé de plus demande de monter `CURRENT_SCHEMA_VERSION`.

**Garde** : les tests d'IR des trois abaissements, et un test qui donne deux estampilles
au même appel.

**Taille** : M.

### §649 — Des décisions de forme restent prises par le codegen d'après un type ou une valeur 🟡

Trouvées à la relecture de la branche, en plus de la stratégie de comparaison (§632) :

| Où | Ce que le codegen décide |
|---|---|
| `expr/casts.rs`, `NullableUnwrap` | la représentation, d'après la forme de la valeur LLVM |
| `expr/casts.rs`, `reinterpret` | laquelle de quatre conversions un seul `CastKind::Reinterpret` désigne |
| `expr/match_pattern.rs`, `match_const_eq` | égalité de chaînes ou comparaison d'entiers, d'après le type HIR |
| `mem/index/gep.rs`, `IndexAccess::unchecked` | la source de longueur d'un builtin vectoriel, en regardant si le receveur est un local |
| `mem/index/gep.rs`, `gep_shape` | la forme du GEP, d'après le type du receveur |
| `alloc/free.rs`, `lower_free` | chemin à en-tête ou `free` simple, d'après `is_dynamic_array()` |
| `alloc/heap.rs`, `is_class` | la pose de l'étiquette de type, d'après la définition du type |
| `concurrency/thunk.rs`, `target_abi_args` | le passage d'un argument par emplacement, d'après `is_static_array()` |
| `concurrency/spawn.rs` | le type de l'emplacement du résultat, en retirant `Future` à la main alors que `SpawnKind` le dit déjà |
| `builtins/hash.rs`, `lower_hash_key` | la stratégie de hachage, d'après le type de la clé |

**Repro** : chaque ligne se lit dans le fichier cité.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/`.

**Pistes** : une estampille par décision, posée par la passe sema qui connaît déjà la
réponse (`classify_cast` pour les conversions, `pattern_lower` pour le motif constant,
`len_source` pour l'accès vectoriel).

**Garde** : le lint `hir-fact-call-in-codegen` étendu à ces lectures de type, et les tests
d'IR existants.

**Taille** : L, une décision à la fois.

### §650 — La libération gardée contre le nul est écrite quatre fois dans le codegen 🟢

`refcount/dec.rs` (`open_dec_null_guard`), `trait_drop.rs` (`emit_switch`), `free.rs`
(`lower_drop_owned_object`) et `array_free.rs` ouvrent chacun leur garde, émettent le
corps et la referment. Seul `dec.rs` a une fonction pour ça, et pour ses propres
étiquettes.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/`.

**Pistes** : une porte du noyau codegen, `NullGuard::open_if(nullability, …)`, qui rend
`None` quand la valeur est prouvée non nulle. `free.rs` prend aujourd'hui un `nullable:
bool` : sema estamperait une `PointerNullability` sur `DropOwnedObject` et
`DropTraitObject`.

**Garde** : IR brut identique sur les benchs et `compile_pass`.

**Taille** : S.

### §651 — Petites redites relevées à la relecture de la branche 🟢

| Redite | Où | Porte à créer |
|---|---|---|
| l'ensemble des identifiants de traits, reconstruit à la main | `synth_dtor/mod.rs`, `fields/field_plan.rs`, `program/program_facts.rs`, `escape/handover/entry.rs` | une méthode de `HirProgram` |
| un accès indexé aux champs par défaut, en littéral | `value_gestures/copy_source.rs`, `array_copy.rs`, environ huit aides de tests | un constructeur dans `axle_hir` |
| `push_class` / `push_struct` / `push_destructor` | `teardown_set_tests.rs`, `program_facts_tests.rs`, `type_ops_tests.rs`, `template_instances.rs` | un constructeur de tests HIR partagé |
| la garde `condition_is_write_free` avant chaque `narrow_true` / `narrow_false` | `bounds/range/interp.rs` | la garde dans `narrow.rs` |

`flow/mod.rs` porte aussi environ 1 600 lignes de tests sous 130 lignes de production :
à sortir dans `flow/tests/`.

**Garde** : IR brut identique ; les tests existants.

**Taille** : S chacune.

### §652 — Le `Walker` de `drop_insertion` recopie les tables du programme et refait des lectures par fonction 🟡

Relevé à la relecture de la branche, sans rien changer aux preuves.

| Constat | Où | Piste |
|---|---|---|
| le `Walker` a une cinquantaine de champs, dont seize sont des références déjà tenues par `ProgramTables` | `walk/walker.rs`, `walk/for_function.rs` | garder `ProgramTables` entier dans le `Walker` (`self.tables.x`) |
| `binding_writes` marche le corps deux fois par fonction | `for_function.rs` et `IndexOnlyLocals::of` | passer l'ensemble déjà calculé |
| trois analyses sont vides sans `await` ni lancement, trois autres sans local tableau ou chaîne | `AwaitedValues::of`, `HandleStores::of`, `abandoned_future_handles`, `sole_object_owners`, `LocalElementOwners::of`, `StringAccumulators::of` | un relevé de forme du corps, et chaque analyse sautée quand il la dit vide |
| `returns_fresh::compute` refait à chaque tour quatre calculs qui ne lisent pas les verdicts | `program/returns_fresh.rs` | les sortir de la boucle, comme `temps` |
| `OwnedStringProducers` est construit trois fois dans la passe | `program_facts.rs`, `returns_fresh.rs`, `OwnedStringFacts` | un accesseur sur `OwnedStringFacts` |
| le littéral `CalleeReturns { facts, proven, dispatch }` est écrit à sept endroits, et deux `impl FreshTemps` sont identiques | `ledger/acquisition.rs`, `returns_fresh.rs`, `walker_ops.rs`, `elements/` | un constructeur, et un seul porteur de `FreshTemps` |
| `Withheld::ReleasedByHand` couvre aussi une libération dans un corps différé | `ledger/withheld.rs` | un nom qui dit les deux |

**Garde** : IR brut identique sur les benchs et `compile_pass`, et le binaire d'un
programme à plusieurs crates ; pour chaque analyse sautée, un test qui compare son
résultat à celui de l'analyse complète.

**Taille** : M pour les tables du `Walker`, S pour chacune des autres.

### §653 — Redites et noms relevés dans `drop_insertion`, `relational` et le codegen des appels au runtime 🟢

Relevé à la relecture de la branche, sans rien changer.

| Constat | Où | Piste |
|---|---|---|
| la boucle « instructions puis résultat » écrite à la main | `relational/` : `invariant/external_write.rs`, `field_mutation.rs`, `literal_writes.rs`, `fault/interproc_fault/call_site.rs`, `container/grow_precondition.rs`, `dataflow/units.rs`, `dataflow/nonneg.rs`, `test_support.rs` | `walk_hir_block`, là où le visiteur ne redéfinit pas `visit_stmt` |
| deux fonctions jumelles | `relational/fault/fault_lower/kill.rs` | une seule, paramétrée par ce qui diffère |
| trois reconnaisseurs de « liaison nue » qui ne traversent pas les mêmes enveloppes (`peel_casts`, rien, `peel_transparent`) | `drop_insertion/` | décider si l'écart est voulu ; sinon une seule porte dans `axle_hir` |
| `stores_by_handle` rend des comptes qui valent tous 1 après filtrage | `drop_insertion/handles/` | rendre un ensemble |
| un bras `_ =>` sur `HirExprKind` | trois visiteurs de `drop_insertion`, et `is_pure` dans `fault_lower/write.rs` | nommer les variantes |
| noms qui ne disent pas la chose | `call_hands_over_self`, `BodyBarrier`, `SurrenderedScrutinees::of` (rend un ensemble de paramètres) | à renommer |
| « déclarer un symbole du runtime puis l'appeler », sans synchronisation de l'arène | `concurrency/` : `join_resume.rs`, `thunk.rs`, `await_op.rs`, `discard.rs`, `join_create.rs`, `coro_create.rs`, `args_block.rs` ; `builtins/string_clone.rs` | une porte sœur de `RuntimeCall`, qui vérifie les arguments contre le catalogue |
| « déclarer un intrinsèque d'après les types des arguments, l'appeler, exiger une valeur » | `builtins/bits.rs`, `hash.rs`, `cmp3.rs`, `ops/float_intrinsic.rs`, `ops/cmp/strings.rs` | rendre publique la forme de `vector_builtins::call_intrinsic` |
| la lecture de l'en-tête de longueur puis le masque de l'étiquette statique | `builtins/string_clone.rs` (`read_masked_len`), `builtins/strings.rs` | une méthode de `ObjectHeaders` qui prend ses étiquettes |
| le compteur de symboles synthétisés incrémenté à la main | `concurrency/thunk.rs`, `join_resume.rs`, `array_drop.rs` | une méthode de `ModuleCg` |
| `require_int_handle` sert aussi pour une durée, et rend alors le message du handle | `concurrency/await_op.rs` | `require_int` et un message pour la durée |
| un message de diagnostic en littéral | `loops/range/latch.rs`, `ops/float_intrinsic.rs` | `error::msg` |
| des tests hors de la convention de nom, qui refont `param` / `mk_expr` | `loops/idiom.rs` | les aides du module (`buffer`, `range`, `one_statement_program`) |

**Garde** : IR brut identique sur les benchs et `compile_pass` ; les tests existants.

**Taille** : S chacune, M pour les deux portes d'appel du codegen.

### §654 — Reconnaisseurs recopiés et portes à ouvrir dans `axle_hir`, relevés dans les passes et les analyses 🟢

Relevé à la relecture de la branche, sans rien changer.

| Constat | Où | Piste |
|---|---|---|
| « cette expression est le local `id` » encore écrit à la main, hors de `HirExpr::is_local` | `axle_hir_facts/ownership/index_only.rs` (`NamedLocals::is_local` : tout local, sans identifiant, un autre contrat) ; `bounds_redundancy/access.rs` (`as_local`, qui rend l'identifiant) | deux contrats à nommer, ou à laisser en l'état |
| l'étendue héritée d'un nœud synthétisé, encore écrite à la main dans `async_lowering/mod.rs` (`synth`) et `monotonic_break/rewrite.rs` (`build_break_check`) | `Span::inherited_from`, déjà utilisé par les autres passes |
| « cette expression mentionne le local » en six visiteurs, qui ne comptent pas tous les captures et les cibles d'écriture | `array_idioms/mod.rs` (`references_local`), `upsert_idiom/recognise.rs` (`mentions_local`), `fault_lower/recognise.rs` (`mentions_local`), `drop_insertion/walk/first_store.rs` (`mentions_local`), `auto_vectorize/reduce.rs` (`expr_reads_local`), `unzeroed_alloc/local_uses.rs` | choisir un contrat, puis une seule porte ; `HirExpr::local_reads` et `HirExpr::binding_writes` existent déjà |
| `unzeroed_alloc/local_uses.rs` pose deux questions sans les nommer : `LocalUseFinder` (`expr_references_local`, `stmt_references_local`) compte une cible d'écriture comme une mention, `BindingMutationFinder` (`stmts_mutate_binding`, `expr_mutates_binding`, `block_mutates_binding`) lit les écritures enracinées dans la liaison (champ, élément) | `crates/2-sema/axle_sema/src/hir_passes/memory/unzeroed_alloc/local_uses.rs` | deux portes nommées dans `axle_hir` (une mention qui inclut les cibles, une écriture enracinée), puis migrer |
| quatre requêtes qui ne sont pas de la résolution d'appel | `axle_hir/src/program/query/call_resolve.rs` : `value_type_trait_closure`, `ctor_fid_by_class`, `fn_id_by_name`, `resolve_value_method_fid` | les ranger avec `implemented_trait_closure` et les requêtes de classe |
| noms | `is_inert_value_ty` et `is_inert_value_type` (une lettre d'écart), `VectorElem::is_signed` (vrai pour un flottant), `VectorShape::new` (constructeur positionnel) | à renommer ; un littéral pour `VectorShape` |
| le littéral `HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)` répété dans les tests | `axle_hir/src/expr/predicates.rs` | l'aide `expr_of` que les tests de `call_target.rs` ont déjà |

**Garde** : IR brut identique sur les benchs et `compile_pass` ; les tests existants. Pour
`may_throw`, un test qui ajoute une variante et voit la compilation casser.

**Taille** : S chacune.

### §655 — Constats de la relecture du noyau sema, de `axle_hir_facts` et des vérifications 🟡

Relevé à la relecture de la branche, sans rien changer.

**Noyau (`axle_sema_kernel`)**

| Constat | Où | Piste |
|---|---|---|
| une étiquette fournie (`provides`) qui reprend celle d'un passe obligatoire écrase l'entrée en silence : un passe qui l'exige est refusé comme « exige un passe optionnel », et deux passes fournissant la même étiquette sont acceptés | `pass/order.rs`, `check_order` | refuser par `DuplicateLabel` |
| deux union-find, dont un indexe directement là où l'autre passe par `.get()` | `ownership/backing.rs` (`Backings`), `ownership/sharing.rs` (`SharingLedger`) | un `UnionFind` dont l'appelant choisit le survivant |
| `scale_bound` rend un `ScaleOutcome` sans `#[must_use]` : un refus ignoré saute les bornes | `relational/zone.rs` | `#[must_use]` |
| `KernelError::Schedule*` recopie `OrderError` variante par variante | `error.rs` | `KernelError::Schedule(OrderError)` |
| `ParamIndex::of` additionne `start + param` sans saturation, alors que `nodes_of` sature | `axle_hir_facts/src/call/param_index.rs` | comparer `param < end - start` |
| l'aide de test `edge(dbc, hi, lo, c)` recopiée huit fois, `GRID_EDGES` et `grid_store` deux fois | `relational/`, `bounds/` | un module de tests partagé |
| les champs `by`, `plan`, `origin` de `ResourceState` sans doc | `ownership/resource.rs` | les documenter |

**Repro de `check_order`** : la table `[Lower "x"]`, `[Optimise "w" provides ["x"]]`,
`[Lower "y" requires ["x"]]` est refusée par `RequiresOptionalPass { optional: "x" }`
alors que `x` est obligatoire.

**`axle_hir_facts` et `axle_hir`**

| Constat | Où | Piste |
|---|---|---|
| « les locaux qu'un motif de `for` lie » écrit à la main | `place/storage_names.rs`, `handle_flow/walk/control.rs` (`pattern_locals`), `loop_arena_scope/annotate.rs`, `licm/invariance.rs`, `loop_invariant_divisor.rs`, `branch_outline/region.rs`, `gather_prefetch/declared.rs`, `relational/graph/cfg/stmt.rs` | `HirForPattern::locals() -> &[LocalId]` |
| trois reconnaisseurs de la racine d'une place, aux contrats différents (profondeur, `SelfExpr`) | `place/root.rs`, `place/receiver.rs`, `StorageName::root_of` | dire dans chaque doc en quoi il diffère des deux autres |
| des identifiants en `u32` nu | `PlaceRoot::Local(u32)`, `RootBinding::{Param, Local}(u32)` | `LocalId`, `ParamId` |
| un bras `_ =>` sur `HirTypeDef` | `ownership/retention.rs`, `build` | nommer les variantes |

**Vérifications et constructeur sema**

| Constat | Où | Piste |
|---|---|---|
| un plus grand point fixe écrit à la main : un local survit si chaque écriture est une fonction nue ou la copie d'un local qui survit | `hir_checks/concurrency/closure_capture.rs`, `env_free_locals` | `dataflow::conjunctive::Requirements` |
| deux visiteurs « écritures de chaque local » de même forme | `closure_capture.rs` et `handle_origins.rs` (`LocalWrites`) | un seul, qui rend ce que les deux lisent |
| `try_eval` et `eval_operand` répètent les mêmes trois bras | `hir_builder/int_eval/mod.rs` | `eval_operand` appelle `try_eval` puis vérifie la largeur |
| deux tests de pureté d'une place qui ne traversent pas les mêmes formes | `assignment/compound.rs` (`expr_is_pure_chain`), `drop_insertion/fields/field_store.rs` (`is_pure_place`) | une porte sur `HirExpr` / `PlaceRef` |
| `peel_local` refait `peel_casts().reads_local()` | `idioms/array_idioms/alias.rs` | l'appeler |
| `resolve_class_method` / `resolve_type_method` sont des fonctions libres sur le programme | `hir_checks/traits/trait_conformance.rs` | des méthodes de `HirProgram` |
| les aides de test `Count`, `user_function`, `count_in` recopiées | `lambda_capture.rs`, `compound.rs`, `rmw.rs` | `crate::tests` |

**Garde** : pour `check_order`, un test de table qui fournit une étiquette déjà portée ;
pour le reste, IR brut identique et les tests existants.

**Taille** : S chacune ; M pour l'union-find commun.

### §656 — Constats de la relecture des commentaires dans `drop_insertion`, le constructeur HIR et `peephole` 🟢

Relevé à la relecture de la branche, sans rien changer.

| Constat | Où | Piste |
|---|---|---|
| l'inversion et le retournement d'un `CmpOp` écrits six fois ; la variante de `null_propagate` laisse exprès les opérateurs autres que l'égalité | `numeric/peephole.rs` (`invert_cmp`), `bounds/range/narrow.rs` (`negate_cmp`, `flip_cmp`), `hir_builder/bounds/propagate.rs`, `hir_builder/narrowing/null_propagate.rs`, `peephole/three_way.rs` | `CmpOp::inverted()` et `CmpOp::mirrored()` dans `axle_hir` |
| `projected_element` rend `(Place, &HirExpr, bool)` et `reject_projected` prend ce booléen | `drop_insertion/elements/reclaim_proof.rs` | une énumération à deux variantes |
| six ensembles `HashSet<LocalId>` parallèles | `drop_insertion/reclaim/local_reclaim.rs`, `Scan` | un relevé par local |
| deux marches jumelles sur un ensemble de candidats, de politiques différentes (démontage, reprise en cours de portée) | `elements/elem_disqualifier.rs` (`Disqualifier`), `elements/reclaim_proof.rs` (`OwnershipScan`) | une marche commune paramétrée par la politique |
| `element_read` lit le receveur sans `peel_transparent`, `bare_candidate` le retire | `elements/elem_disqualifier.rs` | décider si l'écart est voulu |
| trois constructeurs synthétisés de même forme, qui diffèrent par le corps, `is_native`, `throws` et `link_symbol` | `hir_builder/stdlib_class/register.rs` | un constructeur commun qui prend ces quatre réponses |
| des `use` au milieu d'un corps de fonction | `stdlib_class/register.rs` | en tête de fichier |
| un bras `_ => {}` sur `HirStmtKind` | `async_lowering/normalize.rs`, `Hoister::rewrite_stmt` | nommer les variantes |
| trois clones avant de remplacer `expr.kind` | `numeric/peephole.rs`, `try_rewrite_bool_pattern` | un `mem::replace` |
| des commentaires d'esquisse dans le corps de grands tests | `async_lowering/mod.rs` | la doc du test |

**Garde** : IR brut identique sur les benchs et `compile_pass` ; les tests existants.

**Taille** : S chacune ; M pour la marche commune des deux preuves d'éléments.

## §716. Les décideurs de stockage encore hors du centre (reste du lot D) 🟡

Plan : §0.G de `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md`.

Chaque stockage sur une cible possédante porte le verdict de la récupération qui l'a examiné, et
celui qui n'en porte aucun est une erreur interne (`store_without_release_verdict`). Reste :

| Objet | Ce qu'il faut construire |
|---|---|
| lecture de la décision | les récupérations concluent puis déposent ; elles ne lisent pas la décision déposée pour émettre la libération |
| fuites déclarées des stockages | `DisplacedOwnerUnproven` (local que `local_reclaim` ne prouve pas seul propriétaire, `q = p` vers un nullable, tableau de tableaux) et `DisplacedValueShared` côté local (`s ??= v`, `x = f(x)`) restent des fuites déclarées ; `AXLE_OWNERSHIP_AUDIT` les liste |
| écritures du constructeur de base | un premier stockage d'un champ hérité est déclaré `DisplacedStoreUnplaced` faute de savoir si `super(..)` l'a écrit ; un appel de méthode sur `self` qui écrit le champ avant le premier stockage n'est pas vu |

Restent retenus par §696 : un membre d'un ensemble d'alias stocké sous une branche ou dans une
boucle qu'une valeur de sortie nomme, qu'une copie postérieure nomme ou qui part dans une valeur
rendue non primitive, un tableau dont les cases possèdent un stockage.

Un résultat d'appel qui peut être un alias (`hands_over` faux) reste retenu par conception ; seul un
verdict `ReturnedStorage::Param { index }` en prouverait une partie.

Décideurs encore hors du centre : transfert côté tâche (`ArgHandover` : le verdict par
argument de `spawn` vit sur `HirSpawn` ; `moved_out` et `payload_binder_move` le relisent par
`frame_gives_up`, `value_positions` par `departure_kinds::handed_over_kind`, au lieu d'une ligne clé
`(nœud spawn, index d'argument)`), jointure et résultat de thread (aucune table n'a d'écrivain
unique pour la libération du résultat de thread), et :

| Décideur | Ce qui reste |
|---|---|
| `refcount_balance` / `object_sharing` | l'équilibre des comptes (`SharingLedger`, les `RefcountInc` d'alias) n'est pas déposé dans la `DecisionTable` : seul `Counted` l'est. Le dec de sortie d'une liaison `Shared<T>` forte (`walk/decl.rs`, le lieur de `match` dans `walk/stmt.rs`) est décidé sur place, sans verdict `CountVerdict` déposé ni clôture contre les `RefcountInc` posés par `refcount_balance` (l'appariement inc → liaison est positionnel, à construire). L'élision `Borrows` n'a plus qu'un décideur (sema), tenu par `axle_sema/tests/refcount_borrows_agreement.rs` |
| `register_cleanup` | les seuls enregistrements sans claim qui restent sont ces deux sites forts et les deux lecteurs de `field_store` ; `check_release_filed_through_one_door.sh` refuse tout autre |
| destructeur par type | `owned_strings` / `shared_slots` sont une seule décision (`synth_dtor/field_payloads.rs`) lue par le destructeur et par `FieldPlan` ; la forme de la libération d'un champ reste choisie par son type (`owned_field_cleanup`), recalculée par `synth_dtor/plan.rs` et par `fields/field_plan.rs` : un `FieldReleases` calculé une fois attend d'abord une vérification d'accord des deux sur le corpus |

**Blocages connus** (relevés en traitant ce lot) :

- destructeur par type calculé une fois (`FieldReleases`) : `synth_dtor/plan.rs` et
  `fields/field_plan.rs` tournent sur deux programmes (avant et après les transformations) ; une
  vérification d'accord sur le corpus d'abord, puis une conception de la table ;
- `CountVerdict` par site de comptage : fermer contre les `RefcountInc` demande d'apparier chaque
  incrément à son binding, or les incréments sont des instructions préfixées repérées par
  position ; une fermeture naïve produirait de fausses erreurs internes ;
- clé `(nœud spawn, index d'argument)` et table unique du résultat de thread : à faire ensemble,
  dans `escape/handover/{stamp,last_use}.rs` et `hir_analyses/memory/thread_result_release.rs`.

**Garde** : corpus vert à chaque étape, échantillons `-O 0 --alloc-stats` et `-O 2`,
marqueurs `ALLOC_UNBALANCED` retirés quand ils deviennent faux.

## §753. Le nettoyage de la revue du diff de `fix/ledger-sweep` n'est pas fini 🟡

Une revue en 8 lots du diff `main..fix/ledger-sweep` a relevé environ 350 constats ; les S1
sont réglés ou réfutés, une grande partie des S2/S3 est corrigée. Le reste, vérifié encore
présent à `ceee8feca` :

| Zone | Constat | Correctif visé |
|---|---|---|
| `synth_dtor` | `CleanMoveIns` calculé avant et après les inliners (les verdicts d'appel, eux, passent par `ProgramCallees::solved_returns` et `drop_insertion` refuse un raffinement qui en perd un) | une estampille lue, ou une vérification d'accord sur le corpus |
| `bindings/` | tests unitaires absents pour `departing.rs`, `caller_owned_params.rs`, `flag_in_place.rs`, `result_names.rs`, `owner_set.rs`, `flag_statements.rs` ; `departing.rs` et `flag_candidates/scan.rs` près du plafond | un test par fichier vu rouge, `BeyondUse` et `verdict` dans leurs fichiers |
| `launch_result/proofs.rs`, `result_alias.rs`, `drop_insertion/bindings/call_moves.rs`, `hir_checks/concurrency/async_check/lent_launch.rs`, `escape/handover/fate.rs`, `async_lowering/mod.rs` | `result_may_borrow_arguments(ty, hands_over: bool)` : un `bool` positionnel (CONV-015) lu par six sites dans quatre lots | une enum `HandsOver::{Yes, No}` au prédicat, les six appels changés ensemble |
| `reclaim.rs`, `clean_move_ins.rs`, `drop_insertion/{bindings/sole_use_temps,elements/elem_ownership,fields/disqualifier}.rs`, `synth_dtor/shared_slots.rs` | `is_safe_move_in(.., &HashSet<u32>)`, `CleanMoveIns` et `FreshTemps::is_sole_use_fresh(u32)` portent des ids de locaux nus (CONV-016) | `HashSet<LocalId>` et `is_sole_use_fresh(LocalId)`, implémenteurs de `FreshTemps` compris |
| `drop_insertion/bindings/value_positions.rs` (`kept_argument_kind`) | re-demande `holders_of` après `CallMoves::keeps_argument` pour choisir `Container` ou `OwnParam` : la sortie vers un conteneur est décidée par deux prédicats | une méthode `OwnershipFacts::departure_of(..)` consommée par `CallMoves`, `value_positions` et les visiteurs d'échappement |
| divers | les S3 restants de `report1`/`report3` (vocabulaire « departure », en-têtes `//!` de 30+ lignes, noms) | au fil des passages |

Les rapports de la revue ne sont pas versionnés ; ce tableau est la liste de travail.

**Garde** : `axle_internal_lint`, `check_release_filed_through_one_door.sh`, et la passe complète.

**Taille** : M.

## §792. Ce que la revue de `hir_checks`, `codegen`, `lint` et `cli/tests` a laissé 🟡

Constats vérifiés présents, non corrigés dans le même lot :

| Zone | Constat | Correctif visé |
|---|---|---|
| `hir_checks/flow/assignment_flow.rs`, `ownership/closeable_check/flow/expressions.rs`, `ownership/place_aliases.rs` | un bloc `async { }` est lu de trois façons : affectations comptées comme certaines (E0010), relâchement indulgent (closeable), `Straight` (alias de places) | une lecture unique portée par `AssignmentFacts` ; la lecture « s'exécute sur une autre tâche » est la plus stricte pour E0010 et change ce qui est accepté, à mesurer sur le corpus |
| `closeable_check/release.rs` (`ReleaseRules::handed_over_by`) et `ownership/flow/walk/expr.rs` (`hand_off`) | la règle « quels opérandes cette expression cède » est écrite deux fois | une méthode d'`axle_hir` à côté de `expr/hand_off.rs`, lue par les deux |
| `HirLocal::static_buf_count` (`axle_hir_facts/src/place/counts.rs`) | la règle « jamais lu brut » n'a aucune porte mécanique : le champ reste `pub` | une passe d'`axle_internal_lint` qui refuse la lecture du champ hors de `counts.rs`, avec fixture rejetée et acceptée |
| `hir_checks/flow/definite_assignment` | `x += 1` sur un local non assigné le définit sans lecture : `let x : i32; x += 1; return x;` est accepté | refuser la lecture implicite d'un `Compound` / `IncDec`, ou documenter l'acceptation ; échantillon `compile_fail` |
| `hir_codegen/loops/range/latch.rs` (`StepFlags::within`, `LatchOverflow::of`) | codegen compose nsw/nuw à partir de trois estampilles et d'une enum locale | sema estampille les drapeaux du pas sur la méta de boucle, à côté de `inclusive_step` ; le tableau de `codegen/lowering/loops.md` passe à la page des estampilles |
| `crates/6-tools/axle_cli/tests/*.rs` | six binaires de test incluent `integration/scratch.rs` en entier, avec des `#[allow(dead_code)]`, pour `unique_nonce` seul | un fichier de support minimal que tous incluent |
| `axle_mcp/src/introspect/own.rs` (`owns_storage`) | re-dérive le cas « tampon promu en ligne » depuis l'init du `let` ; `HirLocal::owns_heap_storage` n'existe plus et le champ brut est fermé par `BufferCounts` | une méthode dans `axle_hir_facts::place::counts` (`names_heap_storage` et pas de décompte de confiance), appelée par `own.rs` ; test `axle_own` avec un tampon promu qui n'est pas l'init directe d'un `let` |

**Garde** : `axle_internal_lint` pour la porte du champ ; un échantillon par comportement changé.

**Taille** : M.

### §780 — Les deux marches d'apparitions d'`elements/` portent chacune leur table de lignes 🟡

`elem_disqualifier.rs` (démontage) et `reclaim_proof.rs` (récupération) décident chacune
`element_store`, `element_read`, la lecture de `arr.length`, `note_discarded_store` et l'unicité de
l'objet rangé (`stores_fresh_object` contre `moves_in_unique_object` / `is_fresh_buffer`). Seuls le
prêt du tableau entier (`CalleeReturns::lends_buffer_of`) et la liste des genres sans ligne
(`unrowed_kinds.rs`) sont écrits une fois. Les deux preuves sont volontairement inégales (la seconde
refuse un second nom, une projection qui nomme du stockage), donc la table commune doit être
générique sur la clé du candidat (`LocalId` contre `Place`) et porter l'écart comme une donnée.

**Repro** : aucun symptôme ; une ligne ajoutée d'un seul côté laisse les deux preuves conclure
différemment sur le même tableau.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/elem_disqualifier.rs`,
`elements/reclaim_proof.rs`.

**Garde** : les tests de `elem_ownership` et de `reclaim_proof`, plus un test par ligne partagée vu
rouge sans elle.

**Taille** : M.

### §781 — `clean_move_in_locals` est re-dérivé par trois lecteurs de `drop_insertion` 🟡

`LocalElementOwners::of` (`elements/element_reclaim.rs`), `owned_array_producers.rs` et
`unique_array_params.rs` (`with_element_facts`) rappellent `clean_move_in_locals(f, ..)` et re-marchent
le corps, alors que `CleanMoveIns` annonce que chaque lecteur lit sa table. Le tableau est construit
dans `program/program_facts.rs` après `OwnedArrayProducers::compute` et `UniqueArrayParams::compute` :
il faut le construire avant, le faire porter par `OwnedArrayInputs` et par les entrées de
`walk/for_function.rs`, puis lire `in_body(f)`. Les mêmes ensembles `own_params` et `FrameFacts` sont
construits deux fois dans `element_reclaim.rs`. À vérifier : la table est calculée sur le corps avant
toute réécriture, `walk/for_function.rs` lit le corps au moment de la marche.

**Repro** : aucun symptôme ; le coût est un re-parcours par corps et par appelant.

**Où** : `elements/element_reclaim.rs`, `elements/owned_array_producers.rs`,
`elements/unique_array_params.rs`, `program/program_facts.rs`, `walk/for_function.rs`, tous sous
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/`.

**Garde** : le balayage `alloc_balanced` et les tests de `element_reclaim` (un corps réécrit entre la
construction de la table et la marche ne doit pas changer le verdict).

**Taille** : S.

### §818 — Le point fixe de `purity` est écrit à la main, et sa sortie au plafond est muette 🟡

`hir_analyses/effects/purity.rs` (`run`) itère `classify_function` sur tous les corps jusqu'à ce
qu'un tour ne change rien, au plus `functions.len() + 1` tours, en mettant la table à jour en place
(Gauss-Seidel) : un appelant classé après son appelé dans le même tour lit déjà la nouvelle entrée.
Le plafond est argumenté par la plus longue chaîne d'appels, mais rien ne le vérifie : si l'argument
tombe (un pas non monotone), la boucle sort au plafond et `program.purity` reçoit une table
partielle, sans que personne le sache. Le noyau n'a qu'un point fixe tour par tour
(`dataflow::iterate_to_fixpoint`) ; il lui manque la variante en place.

**Repro** : aucun symptôme connu ; le défaut est l'absence de verdict à la sortie.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/effects/purity.rs` (`run`, `classify_function`) ;
`crates/2-sema/axle_sema_kernel/src/dataflow/` pour un moteur en place qui rende un verdict
`#[must_use]` (convergé ou plafonné).

**Garde** : un test du noyau où un pas non monotone atteint le plafond et rend le refus ; dans
`purity`, une sortie au plafond qui retombe sur `PurityInfo::default()` pour chaque fonction, vue
rouge sans le correctif.

**Taille** : S.

### §819 — La règle « un décalage se prend modulo la largeur » est dérivée deux fois 🟢

Le constructeur HIR insère le masque `n & (largeur - 1)` sur le compte d'un décalage
(`hir_builder/expr/binary/shift_count.rs`), et la couche d'intervalles le redérive
(`Interval::shift_count_in`, `axle_sema_kernel/src/interval/bitwise.rs`, appelé par
`axle_hir_facts/src/int/transfers.rs`). Après le transfert du `&`, le compte masqué est déjà dans
`[0, largeur - 1]`. Le transfert de `bit_binary` calcule aussi `shift_count` pour `&`, `|` et `^`, où
il ne sert pas. À vérifier d'abord : tout décalage qui atteint la couche d'intervalles porte-t-il le
masque (corps reconstruits, stdlib précompilée, nœuds synthétisés) ? Si oui, une source suffit ;
sinon la seconde est une défense à nommer comme telle.

**Repro** : aucun symptôme ; deux énoncés d'un même fait.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/binary/shift_count.rs`,
`crates/2-sema/axle_sema_kernel/src/interval/bitwise.rs` (`shift_count_in`),
`crates/2-sema/axle_hir_facts/src/int/transfers.rs` (`bit_binary`).

**Garde** : les tests d'intervalle des décalages et un test `range` sur `x << n` dont `n` dépasse la
largeur.

**Taille** : S.

### §820 — `ExitFrames` tient trois piles parallèles que rien ne lie 🟡

`axle_sema_kernel/src/ownership/exits/frames.rs` garde `loops: Vec<usize>`,
`handlers: Vec<Handler<H>>` et `regions: Vec<Region>`, poussées et dépilées ensemble par
`enter_loop`, `enter_handler`, `leave_loop`, `leave_handler` (`exits/leave.rs`). Un appel qui oublie
l'une d'elles les désaccorde sans que rien ne le dise. Une seule pile de `(Region, plancher)`, dont
les deux autres se déduisent, rend le désaccord impossible.

**Repro** : aucun symptôme ; une même structure d'imbrication écrite trois fois.

**Où** : `crates/2-sema/axle_sema_kernel/src/ownership/exits/frames.rs`, `exits/leave.rs`.

**Garde** : les tests de `exits` (sorties croisées refusées, `LoopFrameMismatch`) inchangés, et un
test où une entrée sans sortie assortie est refusée comme valeur.

**Taille** : S.

### §821 — `ScopeStack::iter` trie chaque cadre à chaque appel 🟢

`axle_sema_kernel/src/scope.rs` (`iter`) collecte puis trie les liaisons de chaque cadre à chaque
appel, pour rendre un ordre de clés stable. Le codegen l'appelle
(`axle_codegen/src/hir_codegen/ctx/scope_stacks.rs`, `emit_state.rs`). À mesurer d'abord : ces
appels sont-ils sur un chemin par instruction ? Si oui, garder l'ordre dans le stockage (une
`BTreeMap` par cadre) ou donner à la recherche inverse son propre accès ordonné.

**Repro** : aucun symptôme mesuré ; un tri `O(n log n)` par cadre et par appel.

**Où** : `crates/2-sema/axle_sema_kernel/src/scope.rs` (`ScopeStack::iter`) ;
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/scope_stacks.rs`.

**Garde** : les tests de `scope.rs` sur l'ordre des clés ; le temps de compilation de `blockland`
avant et après.

**Taille** : S.

### §822 — `Graph::of` abandonne en silence une arête dont une extrémité n'est pas numérotée 🟡

`axle_sema_kernel/src/relational/graph/layout.rs` (`Graph::of` et `out_edge_offsets`) passe une arête
dont `endpoints_of` ne trouve pas les deux nœuds (`continue`). Retirer une contrainte rend les
distances plus lâches, donc la réponse reste sûre, mais personne n'apprend qu'une contrainte a été
perdue : un défaut de numérotation devient une élision manquée sans trace. Il faut compter les
arêtes abandonnées sur le `Graph` et faire répondre `relax` par un refus quand le compte n'est pas
nul, ou prouver qu'aucune arête ne peut manquer sa numérotation.

**Repro** : aucun symptôme connu.

**Où** : `crates/2-sema/axle_sema_kernel/src/relational/graph/layout.rs` (`Graph::of`,
`Numbering::endpoints_of`, `out_edge_offsets`).

**Garde** : un test du noyau qui construit un `Dbc` dont une clé échappe à la numérotation et voit le
refus.

**Taille** : S.

### §823 — Deux solveurs avant dans le noyau : `solve_forward` et `forward_dataflow_widened` 🟡

Le noyau garde le solveur par liste de travail (`dataflow::solve_forward`) et un solveur par tours
avec élargissement (`forward_dataflow_widened`, `dataflow/forward.rs`), dont le seul appelant de
production est le relationnel (`bounds/relational/dataflow/flow.rs`, `run_dataflow`). Deux moteurs
pour une même question doivent rester d'accord sur la convergence, l'élargissement et le refus.
Porter `flow.rs` sur `solve_forward` (avec son élargissement) et supprimer le solveur par tours.

**Repro** : aucun symptôme ; un second moteur à garder juste.

**Où** : `crates/2-sema/axle_sema_kernel/src/dataflow/forward.rs` (`forward_dataflow_widened`),
`crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/dataflow/flow.rs`.

**Garde** : les suites relationnelles et l'inventaire `bench_check_inventory` inchangés après le
portage ; les tests du noyau sur l'élargissement portés vers `solve_forward`.

**Taille** : M.


### §844 — L'échappement lit l'intérieur de `drop_insertion`, une passe qui tourne après lui 🟡

La ligne `escape_analyse` (pré-vérifications) importe `drop_insertion::CallMoves`,
`drop_insertion::TakenFields`, `drop_insertion::program::returns_fresh` et
`drop_insertion::program::callee_returns::TraitDispatch` ; `hir_analyses::memory` réexporte
`drop_insertion::{CalleeReturns, ProgramCallees}`. Les deux lignes lisent donc les mêmes preuves,
ce qui est voulu, mais une ligne amont dépend des modules internes d'une passe aval : il a fallu
élargir leur visibilité, et la recette des tables de résultats est écrite deux fois
(`escape/result_tables.rs` et `drop_insertion/program/program_facts.rs`), à deux fenêtres
différentes du pipeline.

**Repro** : aucun symptôme ; une dépendance qui remonte le pipeline.

**Piste** : sortir dans un module neutre de `hir_passes/memory/` (ou `hir_analyses/memory/`) ce que
les deux lignes lisent : `CallMoves` et sa marche d'épine, `returns_fresh` avec les preuves qu'il
compose (`parked_locals`, `sole_use_temps`, `transferred`, `taken_element`, `fresh_locals`,
`path_verdict`), `TakenFields`, et un seul constructeur des tables de résultats appelé par les deux
lignes. `drop_insertion` et `escape` n'importent alors plus l'un de l'autre.

**Garde** : une grille `check_*.sh` qui refuse `drop_insertion::` sous `escape/` et sous
`hir_analyses/`, avec `escape/result_tables.rs` dans sa fixture de rejet ; les suites `escape` et
`drop_insertion` inchangées.

**Taille** : L.

### §845 — L'échappement et `drop_insertion` rayent le cadre de coroutine sur deux conditions 🟡

`drop_insertion` raye le cadre d'une coroutine comme détenteur d'un argument dès que le résultat ne
peut pas emprunter les arguments et que l'argument n'est pas copié
(`CallMoves::argument_holders`). L'échappement ne le raye que pour un appel qu'un `await` consomme
sur place (`EscapeCollector::mark_call_argument`, `awaited_in_place`). Sur un appel `async` non
attendu sur place dont le résultat peut emprunter un argument, l'échappement estampille `Escapes`
(quelqu'un d'autre libère) pendant que `drop_insertion` dépose la libération de l'appelant et
qu'`async_lowering` ne dépose rien pour le cadre. La sûreté tient alors au refus
`async_check::lent_launch`, qu'aucune des deux passes ne voit.

**Repro** : aucun symptôme connu ; la forme est refusée en aval.

**Piste** : un verdict posé sur le nœud d'appel par l'échappement (qui détient l'argument une fois
l'appel rendu), lu par `drop_insertion` et `async_lowering`, à la place des deux lectures.

**Garde** : un test qui construit l'appel non attendu sur place et lit le même verdict des deux
côtés.

**Taille** : M.

### §846 — Des faits de `drop_insertion` calculés à deux fenêtres du pipeline 🟡

Trois questions sont posées deux fois sur des corps qui ont changé entre-temps :

| Fait | Première lecture | Seconde lecture |
|---|---|---|
| `TakenFields` | `returns_fresh` et l'échappement, sur le corps brut | la marche, après le repli `first_store` et `own_param_binding` |
| `SoleUseTemps` / `LiteralTakeover` | le plan de champs, sur le corps non replié | la marche (`carried_fields`, `value_positions`) |
| tables de résultats (`returns_fresh`, chaînes, `CalleeVerdicts`) | `escape/result_tables.rs` | `program_facts.rs`, après `own_arg_temps`, `rebound_shared_params`, `refcount_balance` |

Aujourd'hui chaque écart penche vers la fuite (le repli n'ajoute que de la fraîcheur), mais rien ne
l'impose. `own_param_binding` juge en outre chaque paramètre sur une copie de la fonction où il est
seul lié, puis lie tous les admis à la fois.

**Repro** : aucun symptôme connu.

**Piste** : replier les premiers stockages sur tout le programme avant `ProgramFacts`, puis calculer
une fois par fonction, dans `ProgramTables`, ce que les deux fenêtres lisent ; à défaut, un test de
corpus qui compare les deux lectures. Après `own_param_binding`, refuser (E0001) un corps dont un
`TransferredParam` n'appartient à aucun ensemble planifié.

**Garde** : le test de corpus qui compare les deux lectures de chaque fait.

**Taille** : L.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §881 — Several folders of `hir_builder` and `hir_codegen` are named for a mix of subjects, and `hir_builder/expr` holds 110 files 🟢

The folders do not say what they hold. `hir_builder/passes` (23 files) mixes pre-registration (`preregister_*`, `register_refusals`), global constants (seven `global_const*`/`folded_const` files), three checks, the `@target` filter and the `use` resolution. `hir_codegen/concurrency` (23 files) mixes the launch, the join, the hand-over of results and the coroutines. `hir_codegen/expr` holds three `match_*` files and the calls beside the conversions. `hir_builder/type_def` (19 files) mixes traits, classes and layouts. `hir_builder/stdlib_class` mixes the synthesis of stdlib classes and the monomorphisation of every generic class, user classes included. `hir_builder/expr/dispatch/` holds the calls, the concurrency and the intrinsics, which is not dispatch. Five files sit loose at the root of `hir_builder` (`api.rs`, `scope.rs`, `rebound.rs`, `module_key.rs`, `declaration_visitor.rs`).

Repro: `ls crates/2-sema/axle_sema/src/hir_builder/passes` lists 23 files of unrelated subjects; the same construct has different folder names on each side (`expr/mem/` against `alloc/` + `aggregates/` for allocation, `expr/access_grp/` against `mem/` for access).

MISSING FACT: a folder per subject, with the same name for a construct on both sides (the two `vector_builtins` folders, one per crate, are the model). Each move is one folder per commit, with `axle_doccheck` and the `kind-match-outside-dispatcher` allowlist updated in the same commit; the emitted IR must stay identical.

**Guard**: the IR of the benchmarks and the `compile_pass` samples is byte-identical before and after each move; `axle_doccheck` resolves the moved paths in the docs.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/` (`passes/`, `expr/dispatch/`, `stdlib_class/`, `type_def/`, root files), `crates/3-codegen/axle_codegen/src/hir_codegen/` (`concurrency/`, `expr/`), `crates/7-dev/axle_internal_lint/` (allowlist).
**Size**: M
**Source**: `.claude/audit/architecture/ARCHITECTURE_LOWERING_AND_EMISSION_LAYOUT_2026-11-11.md`, section 3 (no ledger id before this entry).

### §882 — `HirStmt` has no identity, and desugared statements keep no origin mark 🟢

A `HirStmt` is `{ span, kind }` with no id (`crates/0-base/axle_hir/src/stmt/mod.rs`, struct `HirStmt`), whereas every expression node carries a `HirNodeId`, and ten `HashMap<HirNodeId, _>` tables key proven facts on it (`crates/0-base/axle_hir/src/ids.rs`). A statement that a fact must name (a condition, a release) therefore has to be found through its enclosing expression or its position. The forms that sema desugars (`for-of`, destructuring, string interpolation, `?.`) also leave no trace of their source shape: the AST shape is lost at lowering, and the day an HIR pass or a diagnostic needs it, nothing carries it.

Repro: a statement rebuilt by `refresh_stmt_ids` (`crates/0-base/axle_hir/src/build/id_refresh.rs`) is "unstamped in every id-keyed table" by its own doc comment; no statement-level key exists to follow it.

MISSING FACT: a stable identity on `HirStmt` (a `HirStmtId` newtype allocated like `HirNodeId`) and an `Origin` enumeration recording the source form of a desugared statement. Both are serialised fields: the change bumps the blob schema (CURRENT_SCHEMA_VERSION, METADATA_VERSIONS.md).

**Guard**: a sample whose statement-keyed fact survives a clone of its enclosing block (fails without the id); a `--emit=hir` check that a `for-of` statement reports its `Origin`.
**Where**: `crates/0-base/axle_hir/src/stmt/mod.rs` (`HirStmt`), `crates/0-base/axle_hir/src/build/id_refresh.rs`, `crates/0-base/axle_hir/src/ids.rs`.
**Size**: M
**Source**: `.claude/audit/architecture/ARCHITECTURE_AST_HIR_VOCABULARY_2026-11-11.md` ("Information the AST has and the HIR does not keep"); the ARCHITECTURE_SEMA_CODEGEN_BOUNDARY file's "HIR gaps" line points here too.

### §889 — The internalisation knob is off by default: a binary path that forgets it emits external user functions 🟢

`internal_linkage_default` (`crates/3-codegen/axle_codegen/src/compiler/mod.rs`) is `false` by default; only the CLI (`crates/6-tools/axle_cli/src/pipeline/mod.rs`) and the MCP (`crates/7-dev/axle_mcp/src/compile/mod.rs`) set it, and the blob-bitcode path forces it to `false`. A future consumer of `Compiler` that omits it emits user functions as `External`, so IPO and ICF collapse for that path silently. The post-link pass `internalize_post_link` is the safety net, but it runs only when the stdlib bitcode is merged (`crates/3-codegen/axle_codegen/src/compiler/pipeline.rs`, the `stdlib_merged` gate).

MISSING FACT: either every final-binary emission path is required to set the knob (a check), or the internalisation of a final executable is decoupled from the stdlib merge.

**Guard**: a test that every final-binary emission door either sets `internal_linkage_default` or runs `internalize_post_link` with the stdlib merged.
**Where**: `crates/3-codegen/axle_codegen/src/compiler/mod.rs`, `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs`, `crates/3-codegen/axle_codegen/src/compiler/emit.rs`, `crates/6-tools/axle_cli/src/pipeline/mod.rs`, `crates/7-dev/axle_mcp/src/compile/mod.rs`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_SYMBOL_VISIBILITY_2026-07-13.md` (S4 knob).

### §896 — The `Stack` closure tier is safe only if the escape analysis is complete; two escape routes have no sample 🟡

A closure whose environment is classed `EnvTier::Stack` puts its environment in the creator's frame (`crates/3-codegen/axle_codegen/src/hir_codegen/closures/mod.rs`, `build_entry_alloca`). The tier is downgraded from `Heap` only when the escape promoter (`crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs`) proves the closure does not escape. If one escape route is missed, a closure that outlives its frame keeps a dangling environment: a use-after-free at the first capture read. The codegen transcribes the tier and has no guard of its own. The two routes the sample set does not exercise are a capture into another closure and a store into a heap object's field; the sema code for them exists (`store_lands_in_frame` / `mark_if_heap` and the E0700/E0731 refusals) but no `compile_pass` sample holds it.

Repro: a program that captures a local into a closure, passes that closure into a second closure, and stores a closure into a field of a heap object; run it under `--alloc-stats` and a sanitizer; each escaping environment must be tiered `Heap`.

MISSING FACT: none in the analysis; the missing part is the guard, which is a sample per route plus a fail-safe rule: whenever the escape analysis cannot decide, the tier falls back to `Heap`, and that fallback is an asserted default rather than a convention.

**Guard**: two `compile_pass` samples (capture-into-closure; store-into-heap-field) whose run reads the captured value after the creator returns, and an assertion test that an undecided escape yields `Heap`.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/escape/collector/mod.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/closures/mod.rs`, `tests/samples/compile_pass/functions/` (new samples beside `closure_capture_*.axle`).
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_CLOSURE_CAPTURE_2026-07-13.md` (S1 F2 latent; the `environment-layout` part is in §623).

### §897 — The enum discriminant is not cross-checked against the payload variant in codegen, and the union alignment coupling is implicit 🟢

Codegen reads two fields of one pattern: `discriminant` (compared with the tag, `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs`) and `variant_index` (selector of the payload struct, `variant_payload_struct`). Nothing ties them to the same variant. The pattern lowering sets both together (`crates/2-sema/axle_sema/src/hir_builder/pattern_lower.rs`), so the risk is low, but a divergent stamp would compare the tag against one variant and destructure the payload of another. Separately, the re-interpreted payload load (`bind_enum_payload`) is safe only because the union storage is aligned to the maximum of the variant alignments (`crates/3-codegen/axle_codegen/src/hir_codegen/decl_types.rs`, `union_storage`); that coupling is written nowhere.

Repro: none at run time (the stamps agree today); a unit test that builds a pattern whose `discriminant` and `variant_index` designate two variants must fail, once the check exists.

MISSING FACT: either the codegen derives `discriminant` from `variants[variant_index]` (one source), or a debug assertion ties the two; and a comment at `bind_enum_payload` states the alignment invariant of the union storage.

**Guard**: a unit test in `match_enum` that a mismatched `discriminant`/`variant_index` pair is rejected by the assertion; an IR test that the union alignment equals the maximum of the variant alignments.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs` (`bind_enum_payload`, the discriminant compare), `crates/3-codegen/axle_codegen/src/hir_codegen/decl_types.rs` (`union_storage`).
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_ENUM_DISCRIMINANT_LAYOUT_2026-07-13.md` (S3 F1, S4 F3; the F2 bit-pattern comment is optional and not staged).

### §898 — A user downcast (`as`) is trusted at run time: no compile_fail sample holds the reassignment between the `is` proof and the cast 🟡

`x as Derived` is accepted only after a static `is` proof (`downcast_without_is_proof`, `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/type_ops.rs`), and the cast then becomes a pointer reinterpretation with no tag check. The proof is a dataflow fact: it is valid only while the variable keeps the narrowed class. The narrowing is dropped at a reassignment (`TypeScope::clear`, pinned by the unit test `clear_reassign_drops_narrowing_across_frames`), but no `compile_fail` sample exercises the case, and no run-time check backs the proof. A proof that survived a reassignment would reinterpret an object of another class.

Repro (to be run): `let x : Base = Derived(); if x is Derived { x = Other(); let d = x as Derived; use(d.field); }`, expected a compile refusal; the sample is the guard.

MISSING FACT: none in the analysis; the missing parts are the samples that lock the proof against reassignment and aliasing, and optionally a debug-mode tag check at the cast (the mirror of the default arm of trait dispatch).

**Guard**: `tests/samples/compile_fail/` samples for the reassignment and the alias cases, which must be rejected; a debug-build run that aborts on a tag mismatch at the cast.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/type_ops.rs` (the `is` proof and the downcast), `crates/3-codegen/axle_codegen/src/hir_codegen/expr/casts.rs` (the cast lowering), `tests/samples/compile_fail/`.
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_RTTI_TYPEID_2026-07-13.md` (S3 F2; the F1 asymmetry is closed).

### §899 — The tier of a stack-promoted value is pinned only by a comment; no single `tier_of(alloc_expr)` door guards it against `type_tier()` 🟢

After escape promotion the allocation expression becomes `StackAlloc` while the local keeps the type `HeapOwned` (`crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs`, "Type annotation is intentionally kept as HeapOwned"). The tier of such a value is therefore the allocation variant, and `HirType::type_tier()` (`crates/0-base/axle_hir/src/ty/tier.rs`) answers `Heap`. Every current reader uses the variant, and `tier.rs` says in its own doc that a caller deciding what to emit must read the node; nothing enforces it. A future pass that derives the tier from the type would emit a `free()` on a frame alloca (undefined behaviour). Separately, codegen forces `Alloca` on owned string locals by combining `slot_class` with `owns_ffi_string` (`crates/3-codegen/axle_codegen/src/hir_codegen/stmt/var_decl.rs`); that override belongs to one sema decision.

Repro: a stack-promoted `HeapOwned` local whose only reader is a new pass that calls `type_tier()`; the audit's expected failure is a release on the frame (to be run under a sanitizer when the door exists).

MISSING FACT: a single sema-side helper `tier_of(alloc_expr)` that is the only door to a tier after promotion, with `type_tier()` unreachable from the codegen and drop paths; and one sema stamp that makes `owns_ffi_string` imply `Alloca`, removing the codegen override.

**Guard**: a unit test that `tier_of` of a promoted allocation is `Stack` while `type_tier` is `Heap`, and a `compile_pass` sample that frees a stack-promoted string correctly; a watchdog or lint that rejects a call to `type_tier` on the emission path.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs`, `crates/0-base/axle_hir/src/ty/tier.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/var_decl.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/tier_resolver.rs`.
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_SLOT_CLASS_TIER_2026-07-13.md` (S2 F1/D1, S4 F4/D3).

### §900 — "Can this operand be duplicated, reordered or dropped?" is answered by six local deciders that accept different shapes 🟡

The question is decided in at least six places of the HIR pass region, each with its own predicate: `upsert_idiom/recognise.rs` (`is_pure`), `own_arg_temps.rs` (`is_inert`), `auto_vectorize/legality.rs` (`is_pure_bound`), `licm/invariance.rs` (`is_hoistable_init`, `contains_trapping_div_mod`, `is_hoistable_load`), beside the canonical `HirExpr::is_pure_arith_leaf` (`crates/0-base/axle_hir/src/expr/predicates.rs`). The three inliners agree because all of them use the canonical predicate; the local copies do not agree with each other. `upsert is_pure` accepts a `Cast` that `is_pure_bound` refuses, and `is_inert` accepts an `AddrOf` of a binding place that no other copy accepts. A copy narrower than the canonical one loses a rewrite; a copy widened independently would miscompile.

Repro: a loop whose bound is `(x as i64)` is vectorised or not depending on which of the two predicates answers; compare the `--emit=llvm` output of `auto_vectorize` with and without the cast.

MISSING FACT: one total classifier on `HirExpr` returning an `OperandEffect` (`Inert`, `PureArith`, `ReadOnly`, `MayTrap`, `Acts`), with an exhaustive `match` and no wildcard, and each caller asking for the level it needs.

**Guard**: a table test per `HirExprKind` family pinning each level; `#[must_use]` on the classifier; a compile break on a new variant.
**Where**: `crates/0-base/axle_hir/src/expr/predicates.rs`, `crates/2-sema/axle_sema/src/hir_passes/idioms/upsert_idiom/recognise.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/own_arg_temps.rs`, `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/legality.rs`, `crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-passes.md` (fact F1, ranked consolidation 2; the F12 arity-gate inconsistency is part of it).

### §901 — `ctor_inline` decides on a pre-splice escape verdict that the post-splice run may reverse 🟡

`ctor_inline` asks whether a raising constructor's allocation escapes by running `escape::escaping_allocations` on the program before the splice (`crates/2-sema/axle_sema/src/hir_passes/dispatch/ctor_inline/mod.rs`), and `escape_analyse` then decides again after the splice (`pre_check.rs`). The splice is taken on a verdict about another program. When the two runs disagree, the release of an abandoned block on the raised edge follows the second verdict while the splice followed the first.

Repro (to be run): a raising constructor whose object is stored into a container only after the splice (the source of the escape changes its shape during the splice); `--alloc-stats` must balance and no block may be released on the raised edge while the container still names it.

MISSING FACT: a single stamp: ctor_inline's question is run through the same row as `escape_analyse` (or the verdict is stamped once, and `escape_analyse` may refine it but never reverse it).

**Guard**: a sample with a raising constructor whose container escapes only after the splice, balanced under `alloc_balanced`; an IR test that the release on the raised edge is the one the post-splice verdict names.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/dispatch/ctor_inline/mod.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/escape/escaping_allocations.rs`, `crates/2-sema/axle_sema/src/hir_passes/pre_check.rs`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-passes.md` (fact F6, ranked consolidation 7; the doc marks it open and does not verify it with a sample).

### §903 — The `DefScan` write scan classifies writes by hand instead of `ExprWrite` 🟢

The relational least-fixpoint write scan `DefScan` (`crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/dataflow/nonneg/def_scan.rs`) classifies the writes of a body with its own match on `HirExprKind`. The shared classifier `ExprWrite` (`crates/0-base/axle_hir/src/expr/writes.rs`) names every variant with no wildcard arm, and the relational kill sets read it. Two scans over the same body can disagree on a new place kind, and nothing reports it until a proof is wrong. Found by reading; no sample.

Repro: none (structural). The divergence is a reading of the two matches.

**Guard**: an agreement test over the corpus: every local that `ExprWrite` reports as written is a definition or an exclusion in `DefScan`.
**Where**: `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/dataflow/nonneg/def_scan.rs`, `crates/0-base/axle_hir/src/expr/writes.rs`, `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/dataflow/nonneg.rs:201`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-analyses.md`, C3 and Limits table.

### §904 — The `synchronized` monitor exclusion keys its sets on bare `u32` ids 🟢

`monitor_exclusion` keeps its read-only and confined sets as `HashSet<u32>` of local ids (`crates/2-sema/axle_sema/src/hir_analyses/memory/monitor_exclusion.rs:44,63,68,69,107,112`), where CONV-016 asks for the `LocalId` newtype. Found by reading; no misbehaviour known.

Repro: none. The fault would be a `u32` of another id space passed in; no such caller found.

**Guard**: the type itself (`HashSet<LocalId>`); no sample needed.
**Where**: `crates/2-sema/axle_sema/src/hir_analyses/memory/monitor_exclusion.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-analyses.md`, F15 and Limits table.

### §919 — The ownership decision centre's planned guards are not written, and the Counted balance has no pinned relation to the decision table 🟡

What is missing at `HEAD` (2026-11-29, by `git grep`):
- the §5.2 adapter tests (`test_release_owner_*`, `test_retention_ctor_*`, `test_hands_over_trait_call_object_sharing_agrees_with_callee_returns`, `test_field_claims_enum_field_second_holder_refused`): none of these names exists; `release_owner.rs` does not exist (the decisions live in `drop_insertion/decision/`);
- the §5.3 corpus cross-checks: `crates/2-sema/axle_sema/tests/ownership_agreement.rs` holds one test, `test_corpus_dtor_enum_teardown_equals_final_plan`; the others (`test_corpus_escape_confined_implies_receiver_not_parked`, `test_corpus_every_allocation_has_one_release_owner`, `test_corpus_codegen_unwind_free_matches_release_owner`, `test_corpus_release_owner_same_at_o0_and_o3`, `test_corpus_unwind_field_releases_match_the_decision`) are not written. `release_owner_verifier.rs` and `storage_agreement.rs` cover part of the same ground;
- the §5.4 samples (`ctor_parks_self_raises`, `conditional_move_non_let_binding`, `spawn_field_chain_argument`, `arena_ctor_raises`, `trait_call_result_shared`): none exists;
- the Counted release: the `SharingLedger` of the kernel and the refcount-balance pass do not share a verdict with the decision table's `Counted` kind, and no test pins the two to each other.

**Guard**: each named test or sample is seen red with its rule reverted; each corpus test carries a non-vacuity floor.
**Where**: `crates/2-sema/axle_sema/tests/ownership_agreement.rs`, `tests/samples/compile_pass/memory/`, `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/decision/`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §5.2 to §5.4; §0.G.5 item 6.

### §941 — Loop exits re-emit the unwind steps by hand instead of reading the function-exit list 🟡

Function exits read the ordered cleanup table (`ctx/cleanup/steps.rs`, the `STEPS` table), but `unwind_to_loop_edge` (`stmt/break_continue.rs`) calls the same emitters one by one with the `LoopContext` floors. The comment of `steps.rs` asks that a step added to the list be added to the loop edge at the same position, and nothing checks it. A `break` out of a `synchronized` block that holds an FFI string is the case where the order matters: the mutex must be released before the string is freed.

Repro: `synchronized(m) { let s = <ffi string>; if c { break; } }`; under `--emit=llvm` the order of `mutex unlock` and `STRING_FREE` on the break edge must match the order on the normal exit; the expected answer is that the orders match; nothing in the tree pins it.

**Guard**: an IR test in `crates/6-tools/axle_cli/tests/integration/` (on the model of `bool_store_width_ir.rs`) asserting the `mutex-unlock` then `STRING_FREE` order on the loop edge; it must be red when `unwind_to_loop_edge` reorders its calls.

**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cleanup/steps.rs` (`steps::emit`, a floor `Bound { All, AboveSnapshot(LoopUnwindSnapshot) }`); `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/break_continue.rs` (`unwind_to_loop_edge`); `ctx/emit_state.rs` (`LoopContext`).

**Size**: M

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 2).

### §942 — `PipelineConfig::diagnostics` (`DiagnosticToggle`) is written and never read in production 🟢

The enum `DiagnosticToggle` (`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs:176`), its field `PipelineConfig::diagnostics`, the write in `for_lsp` and the test that asserts that write are the only uses: no production code reads the field. It is a dead state that suggests a switch which does not exist.

Repro: `grep -rn "\.diagnostics" crates/2-sema/axle_sema/src/hir_passes` returns only writes and the test assertion of `pipeline.rs`.

**Guard**: the removal itself is the guard: the workspace must build and the `compile_pass` / `compile_fail` samples stay identical; a test that the LSP preset still disables the same passes must stay green.

**Where**: `crates/2-sema/axle_sema/src/hir_passes/pipeline.rs`.

**Size**: S

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 1.2).

### §943 — String-free calls are repeated in five codegen sites instead of one helper 🟢

The `RuntimeCall::new(cg, symbol::STRING_FREE).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)` pattern is copied in `stmt/cleanup.rs` (`lower_string_free`), `ctx/cleanup_chain.rs` (`free_owned_ffi_slot`), `alloc/array_free.rs` (`emit_free_string_slot`), `stmt/drop_enum.rs` and `concurrency/discard.rs`. Each copy can drift from the others on the label or the argument.

Repro: none (the copies are identical today); the drift channel is the copies themselves.

**Guard**: the emitted IR of the existing `compile_pass` samples with an owned string must stay identical, and a grep gate that finds only one `STRING_FREE` call builder.

**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/` (the five files above; one new helper `emit_string_free` beside `alloc/`).

**Size**: S

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 1.1).

### §946 — `LoopShape` stamped by sema: affine, strided, random-access or generic loops 🟢

`hir_analyses/loops/loop_shape.rs` stamps only `has_outer_continue`. A shape enum stamped on every loop (`Affine | Strided | RandomAccess | Generic`) would factor the detectors of `hir_analyses/loops/loop_unroll/*`, which each re-derive the same facts. The name `LoopShape` is already taken on the codegen side (`hir_codegen/loops/mod.rs`, `While | For | DoWhile`, the shape of the emitted CFG), so the sema stamp needs another name. Large workstream, medium value; to be assessed only after the alias and `coerce_numeric` clean-ups.

Repro: none; the cost is duplicated detection, visible in the loop-unroll detectors.

**Guard**: the existing `loop_unroll` tests keep their verdicts; a sema test per shape asserts the stamp on a representative loop.

**Where**: `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_shape.rs`; `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_unroll/`.

**Size**: L

**Source**: `.claude/audit/proposals/codegen/codegen-transcriber-residue.md` (phase C).

### §947 — Files over the 450-line guideline in codegen are split for readability, not for a gate 🟢

No file exceeds the 450-production-line rule of CONV-017 (the `file-too-long` gate passes), so nothing is red. The plan lists sub-theme splits for `loops/range/`, `ctx/emit_state/`, `ctx/program_codegen/`, `ctx/cache_api/`, `alloc/` and `error/msg/invariants/` if time allows. Polish only.

Repro: none.

**Guard**: `axle_internal_lint --rule file-too-long` stays green; the IR of the `compile_pass` samples is unchanged by each split.

**Where**: the sub-folders named in the plan under `crates/3-codegen/axle_codegen/src/hir_codegen/`.

**Size**: M

**Source**: `.claude/audit/proposals/codegen/codegen-transcriber-residue.md` (phase D).

### §949 — `analyses_run` is an untyped bit: "not yet analysed" reads as "analysed and negative" 🟢

The bit `analyses_run` read before its pass has run is `false`, the same value as "analysed, negative". The conservatism is correct today, but the type does not carry the difference, and the same polarity on the `may_throw` side skips an exception poll. A three-valued verdict (`NotRun | Negative | Positive`) would make the distinction a type rather than a convention.

Repro: none reachable today; the hazard is the reading order of a future pass.

**Guard**: a kernel test asserting that a verdict read before its pass is `NotRun`, and the existing `may_throw` poll tests staying green.

**Where**: `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` (the `on_ran` bit); `crates/2-sema/axle_sema_kernel/src/pass/` (the scheduler).

**Size**: S

**Source**: `.claude/audit/proposals/annotations/01-etat-actuel.md` (I-3).

### §950 — `@vectorize` / `@unroll` still travel as a type copied through 23 files, outside the annotation engine 🟡

`axle_common::vectorize::VectorizeHint` is parsed, carried as an AST field, copied into a HIR field, read in codegen, and inferred by `loop_unroll`, in 23 files. The annotation engine resolves `@vectorize` / `@unroll` in its table, but their values do not travel through it: a new hint means a new copy in each layer.

Repro: `git grep -l VectorizeHint -- crates` lists 23 files; adding a hint field touches each one.

**Guard**: after the move, `git grep -l VectorizeHint -- crates` lists the single resolver and its readers (a named bound), with an IR test that `@unroll(4)` still sets the same unroll count.

**Where**: `crates/0-base/axle_common/src/vectorize.rs`; `crates/2-sema/axle_sema/src/hir_builder/annotation/`; `crates/3-codegen/axle_codegen/src/hir_codegen/loops/`.

**Size**: M

**Source**: `.claude/audit/proposals/annotations/01-etat-actuel.md` (mechanism A, `@vectorize` / `@unroll`).

### §951 — Annotation names of the statement parser are literals outside the annotation table 🟢

The loop-slot parser matches the tokens `"vectorize"` and `"unroll"` as string literals (`axle_parser/src/statements/mod.rs`, around lines 180-181), while the annotation engine resolves the same names through its `Registry` of `Spec`s (`axle_sema_kernel/src/annotation/registry.rs`). Two sources of the same names can drift: a rename in the registry leaves the parser accepting the old word.

Repro: rename the `Spec` `unroll` in the registry to `unrolled` and run a `compile_pass` sample with `@unroll(4)`: the parser still accepts the literal, the registry refuses the name at sema, and the diagnostic is a surprise rather than a single source.

**Guard**: a test asserting that every name the parser accepts is a `Spec` of the registry (one list, read from the registry), red when a name is added to the parser only.

**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs`; `crates/2-sema/axle_sema_kernel/src/annotation/registry.rs`.

**Size**: S

**Source**: `.claude/audit/proposals/annotations/05-doublons.md` (§5.1).

### §952 — Compiler facts are read through dedicated fields, not through one uniform attribute access 🟡

Each compiler fact is a field of `HirFunction` or of the loop record, read by its own pattern (`matches!(f.inline_hint, …)`, `f.link_name`, `l.vectorize`). The design of report 05 §2 replaced these with one `AttrSet` and `has` / `get` helpers, migrated one field at a time (add the set, switch one reader, check equality, remove the field). That design was not built: the fields remain, and each new fact adds a field and its readers.

Repro: none; the cost is the number of sites touched per new fact (the `VectorizeHint` case, §950, is the measured instance).

**Guard**: after one migrated fact, a test that the reader gives the same answer through the set and through the field (equality before the field is removed).

**Where**: `crates/0-base/axle_hir/src/program/model/function.rs` (`HirFunction`); the readers under `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/` and `loops/metadata.rs`.

**Size**: L

**Source**: `.claude/audit/proposals/annotations/05-doublons.md` (§2 and the migration note).

### §966 — The LSP lists the loop hints `vectorize` / `unroll` a second time, beside the parser's literals 🟢

The parser reads the two loop-hint words as string literals in `parse_loop_annotation`
(`crates/1-frontend/axle_parser/src/statements/mod.rs:L162-L187`), and the LSP
`@`-completion lists the same two words in its own `LOOP_HINTS` table
(`crates/6-tools/axle_lsp/src/completion/doc_tags.rs:L27-L35`). The declaration
annotations already come from one table; the loop hints do not. The missing fact is a
single list that both read: a rename on one side is seen by no test on the other.

**Guard**: `crates/6-tools/axle_lsp/tests/handlers.rs` `at_completion_proposes_doc_tags_and_annotations`, extended to require that every `LOOP_HINTS` name parses as a loop annotation.
**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs`; `crates/6-tools/axle_lsp/src/completion/doc_tags.rs`.
**Size**: S.
**Source**: the annotation redesign audit, removed once its outcome lived in `axle_sema_kernel::annotation` (see git history of `.claude/audit/proposals/annotations/`).

### §967 — `AnalysesRun` still declares one hand-written bit per analysis beside the schedule table 🟢

The schedule table now orders the analyses and checks their `requires`
(`crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`), but each analysis still
needs its own field on `AnalysesRun` (`crates/0-base/axle_hir/src/program/analyses_run.rs`,
the `analyses_run!` list) and its own `mark_analysis_ran` door
(`crates/0-base/axle_hir/src/program/model/analysis_doors.rs:L302-L314`). The
missing fact is a registry in which the bit comes from the row itself, so that
adding an analysis means one row and nothing else. Repro (by reading the code, not run): a bit
declared in `analyses_run!` with no table row is never set, and `assert_analyses_ran`
reports it only in a debug build; the two lists are kept in step by hand.

**Guard**: `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` test `test_analyses_schedule_requires_are_satisfied_by_order`, extended so that every bit of `AnalysesRun` is named by one row.
**Where**: `crates/0-base/axle_hir/src/program/analyses_run.rs`; `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`.
**Size**: M.
**Source**: the annotation migration audit (phase 6, not started as written), removed with its design; see git history of `.claude/audit/proposals/annotations/`.

### §975 — Function ids and string ids are not stable across edits 🟡

Missing fact: the incremental cache needs a key that survives an edit. Today `FunctionId` is the vector length at push time, `HirNodeId` comes from one counter for the whole program, and `StringId` is a sequential index of `HirProgram::intern_string`, so removing one declaration renumbers every later id.
Static reading (not run): `hir_builder/passes/preregister_ids.rs:50-67` pushes the placeholder with `push_function`; `hir_builder/ctx/snapshot.rs:34-44` mints `HirNodeId` from one counter; `axle_hir/src/program/doors.rs` interns strings sequentially.
Minimal repro to write: two programs that differ only by one removed leading function; the cache key of an untouched function must be equal in both.

**Guard**: a test that compiles the two programs and asserts equal keys for the untouched functions (to write; there is no `tests/incremental/` yet).
**Where**: `crates/0-base/axle_hir/src/ids.rs`, `crates/0-base/axle_hir/src/program/doors.rs`, `crates/2-sema/axle_sema/src/hir_builder/ctx/snapshot.rs`, `crates/0-base/axle_hir/src/program/hir_program.rs`.
**Size**: M (the `DefPath` and function-local ids are the prerequisites of §15.2; the string table alone is S).
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-01, B-03, B-04.

### §976 — `LowerCtx` is passed whole to every lowering function 🟡

Missing fact: a per-function query cannot borrow only its function's state, because each lowering takes `&mut LowerCtx`, which owns the whole `HirProgram`, the error sink and the naming cache. The per-function half (`fn_ctx: FunctionCtx`) is already split out; the program half is not.
Static reading (not run): `crates/2-sema/axle_sema/src/hir_builder/ctx/lower_ctx.rs:35-100` (five clusters, `fn_ctx` at line 100); no `ProgramCtx` or `ExprCtx` type exists.
Minimal repro to write: none needed for a refactor; the guard is a compile-time borrow split.

**Guard**: the existing cross-pass invariants (`crates/2-sema/axle_sema/tests/invariants.rs`) must stay green after the split; a function lowerer that takes only `ExprCtx<'f>` must fail to compile if it touches `program`.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/ctx/{lower_ctx,function_ctx,snapshot}.rs` and every lowering call site.
**Size**: L.
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-02.

### §978 — Inputs of the query system are not fingerprintable: options, handle classes, no `StableHash` 🟢

Missing fact: the cache needs `AnalyzeOptions` as a hashed input, the set of stdlib handle classes derivable per class, and a `StableHash` derive that skips spans and node ids. None exists today.
Static reading (not run): `crates/2-sema/axle_sema/src/hir_builder/api.rs:44-86` (plain `Clone` struct); `crates/0-base/axle_hir/src/program/fact_doors.rs:64` and `hir_builder/function/mod.rs:446` (the set is a `pub` field of `HirProgram`); no `StableHash` in `crates/`.
Minimal repro to write: none (a missing fact); the guard is a fingerprint test that changes one option and expects a different key.

**Guard**: a test that flips one field of `AnalyzeOptions` and asserts the fingerprint changes; a test that re-parses the same source with shifted spans and asserts the fingerprint is equal.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/api.rs`, `crates/0-base/axle_hir/src/program/fact_doors.rs`, `crates/0-base/axle_hir/src/program/hir_program.rs`, `crates/0-base/axle_ast/` (derives).
**Size**: S for `AnalyzeOptions` and the handle set; M for the `StableHash` derive (about 50 structs).
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-06, B-07, B-12.

### §979 — The driver owns process-wide and per-call state the cache would have to share 🟢

Missing fact: the cache needs one `SourceMap` that outlives a call, and one metadata input instead of a process singleton. Today `SourceMap::new()` is created per invocation, and `stdlib_metadata()` is a `static` `OnceLock`.
Static reading (not run): `crates/6-tools/axle_cli/src/pipeline/front.rs:195`, `:262`, `:283`, `:300` and `pipeline/mod.rs:401` (`SourceMap::new()`); `crates/6-tools/axle_cli/src/pipeline/mod.rs:181-182` (`static CELL: OnceLock<StdlibMetadata>`).
Minimal repro to write: none; a missing fact. The guard: a second pipeline call in the same process must see the source ids of the first (to write once the map is shared).

**Guard**: the existing `crates/6-tools/axle_cli/tests/integration/` suite stays green; a unit test asserts that two calls in one process resolve the same `SourceId` for the same file.
**Where**: `crates/0-base/axle_diagnostics/src/source.rs:85`, `crates/6-tools/axle_cli/src/pipeline/{front,mod}.rs`.
**Size**: S for both.
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-08, B-11.

### §990 — `axle_fmt::bin_sym` duplicates `BinaryOp::symbol` 🟢

Two operator-symbol tables exist: `bin_sym` in `crates/6-tools/axle_fmt/src/lower/exprs/atoms.rs:115` and `BinaryOp::symbol` in `crates/0-base/axle_ast/src/expression/operators.rs:83`.

**Guard**: the formatter's existing tests keep their output unchanged after `bin_sym` is removed in favour of `BinaryOp::symbol`.
**Where**: `crates/6-tools/axle_fmt/src/lower/exprs/atoms.rs`, `crates/0-base/axle_ast/src/expression/operators.rs`.
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§6, §7 item 7)

### §1012 — Four cleanup mechanisms with four scopes: `defer` per block, `finally` per construction, scope destructor, arena rewind 🟡

A cleanup is written in four places with four scopes: `defer` runs at block exit, `finally` at the exit of its construction, the synthesised destructor at the exit of the owner's scope, and the arena rewind runs the destructors of the arena objects. Each is justified on its own, but a reader has four mechanisms to learn to « release something ». The review's target: one cleanup surface, one ordering rule, and one place where each release is written.

MISSING FACT: the target surface (which of the four stays a user word) and the single ordering rule across them, written in the spec before any code moves.

**Guard**: a `compile_pass` sample per mechanism that releases in the expected order (exit code pinned), and the balance of allocations (`--alloc-stats`) on the samples that mix them.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/` (the `finally` lowering), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (the scope destructor), the arena finalizers in `crates/4-runtime/axle_runtime/src/mem/arena/`.
**Size**: M
**Source**: `.claude/audit/reviews/axle-surface-syntax-review-2026-11.md` (X-03, §7.5)
