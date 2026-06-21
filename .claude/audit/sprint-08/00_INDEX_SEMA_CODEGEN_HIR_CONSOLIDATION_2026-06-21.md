# Index — Campagne de consolidation `sema` / `codegen` / `hir` (sprint-08)

> **Date de la campagne** : 21 juin 2026
> **Périmètre** : `crates/axle_sema`, `crates/axle_codegen`, `crates/axle_hir` — audit **par sous-dossier**, un rapport par thématique.
> **Objectif** : consolidation de l'existant. **Aucune feature.** Toutes les corrections proposées sont **iso-sémantiques** : les tests unitaires, les programmes `.axle` valides (`compile_pass`) et les programmes volontairement défectueux attendus `result.is_failed` (`compile_fail`) doivent rester respectivement verts et rouges au même code d'erreur.
> **Mode** : audit statique (lecture intégrale + `grep`, sans `cargo build`/`test`). Chaque finding est sourcé `fichier:ligne`.
> **Volume** : **74 rapports**, **~439 findings**, dont **9 rapports à sévérité dominante S1** (sûreté mémoire / crash compilateur).

---

## Comment lire ces rapports

Chaque rapport est **autonome**, nommé `AXLE_<CRATE>_<SOUS-DOSSIER>_<THÉMATIQUE>_2026-06-21.md`, pour être assigné et fermé indépendamment. Sévérités :

- **S1** — crash (panic compilateur) ou sûreté mémoire du binaire produit (double-free / use-after-free / OOB / fuite déterministe / exception avalée).
- **S2** — bug logique, drift de contrat sema↔codegen (CONV-001), miscompile latent, diagnostic manquant.
- **S3** — convention / dette technique / lacune de test.
- **S4** — info / cosmétique.

> ⚠️ Beaucoup de findings S1/S2 sont **latents** (désamorcés aujourd'hui par un invariant tenu par discipline, ou non déclenchables par la surface actuelle du langage). Ils sont classés au niveau de gravité qu'ils atteindraient **si l'invariant cédait**. C'est exactement la cible du mandat : « faire en sorte que les bugs ne surviennent pas », en transformant chaque invariant implicite en garde exécutable.

---

## 🔴 Priorité absolue — les 9 findings S1 (« aucune merde mémoire »)

| Rapport | Finding S1 | Nature |
|---|---|---|
| `AXLE_SEMA_HIR_BUILDER_EXPR_ACCESS_GRP_POINTER_OPS` | `deref_lvalue` n'émet pas `deref_non_pointer` : `*<non-pointeur> = void_fn()` franchit sema et **panique** sur `into_pointer_value()` en codegen | crash compilateur (entrée non gardée) |
| `AXLE_SEMA_HIR_CHECKS_OWNERSHIP_BORROW_ESCAPE` | `borrow_escape` ne traite que `Return(Some)` ; le retour implicite par **tail-expression** (`block.result`) laisse un param `borrowed` s'échapper sans E0513 | **use-after-free** silencieux |
| `AXLE_SEMA_HIR_PASSES_CORE_REFCOUNT_BALANCE` | `refcount_balance` n'incrémente que `HeapShared` strict, alors que `drop_insertion` décrémente aussi `HeapWeak` et `Nullable<HeapShared>` → dec sans inc apparié | **double-free** (`Nullable<Shared>`) |
| `AXLE_SEMA_HIR_PASSES_ESCAPE_PROMOTION` | Deux asymétries d'échappement : arg tas `borrow` vers une `async fn` (déplacé dans le frame coroutine persistant) ; payload objet d'`EnumCtor` promu en arène (aucun bras `EnumCtor` dans le `FrameWalker`) | **use-after-free** (×2) |
| `AXLE_SEMA_HIR_PASSES_AUTO_VECTORIZE` | Le store vectoriel `Elided` supprime la garde de bornes runtime du store scalaire `Checked` sur un `malloc<T>(N)` parcouru par une borne non prouvée `≤ N` | **débordement de tas** silencieux (au lieu d'un `axle_panic_oob`) |
| `AXLE_SEMA_HIR_PASSES_SLOT_UNINIT` | `uninit_alloc` fait passer un tableau zéro-fill (512 o–32 Kio) du tier stack au tier heap **après** que `drop_insertion` a renoncé au free | **fuite mémoire déterministe** |
| `AXLE_CODEGEN_ASSIGNMENT` | `apply_bit_op` **panique** (`into_int_value`) sur un compound bit flottant (sema ne garde pas le compound comme l'opérateur bit autonome) ; sur `bool[]`, store `i1` dans slot `i8` = miscompile | crash + miscompile |
| `AXLE_CODEGEN_LOOPS` | `for`-of sur un range **flottant** fait paniquer le compilateur (`into_int_value` sur phi `f64`) car sema n'exige pas un élément entier | crash sans diagnostic |
| `AXLE_XCUT_SEMA_CODEGEN_EXCEPTION_MODEL` | `new Foo()` ne taint pas la fonction allouante dans `may_throw` (alloc-expr ignorée par le scanner) → le caller skippe son poll post-appel | **exception du constructeur silencieusement avalée** (même angle mort sur E0005) |

> Trait commun de la majorité : un **fait de sûreté que sema doit stamper/refuser n'est pas produit**, et codegen exécute l'invariant supposé sans filet (`into_pointer_value`/`into_int_value` non gardés). Le fix générique est double : (a) **rendre l'entrée illégale rejetée en sema** (diagnostic `is_failed` à ajouter au corpus `compile_fail`), (b) **transformer le `into_*_value()` nu de codegen en erreur typée** (`internal_err`) plutôt qu'un panic — un crash compilateur n'est jamais acceptable pour un projet public.

---

## Rapports par zone

### A. `axle_sema/hir_builder` — construction AST→HIR (21 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_SEMA_HIR_BUILDER_CORE_ORCHESTRATION` | S2 | `build_workspace_with_opts` oublie de propager `strict_error_model` au ctx (divergence de config workspace+stdlib+opt-in) |
| `AXLE_SEMA_HIR_BUILDER_PIPELINE_PHASE_ORDERING` | S2 | Destructeurs synthétisés (`crate_id=ROOT` par Default, créés après `stamp_crate_symbols`) → collision de symboles / double-free latent en workspace |
| `AXLE_SEMA_HIR_BUILDER_CTX_LOWERCTX_UNSAFE` | S3 | `begin_function` ne réinitialise que 3/11 champs per-fn (pas `unsafe_depth`) → drift sûreté-mémoire latent ; fix : `FunctionCtx::fresh()` |
| `AXLE_SEMA_HIR_BUILDER_EXPR_DISPATCH_CALLS` | S2 | Substitution générique clé sur la classe définissante au lieu du receiver concret → fausse dès qu'une méthode générique est héritée |
| `AXLE_SEMA_HIR_BUILDER_EXPR_VECTOR_BUILTINS` | S2 | `v.shuffle` accepte des indices hors borne (validation différée) → `shufflevector` IR indéfini en aval |
| `AXLE_SEMA_HIR_BUILDER_EXPR_ACCESS_GRP_POINTER_OPS` | **S1** | `*<non-pointeur> = …` non rejeté → panic codegen (voir liste S1) |
| `AXLE_SEMA_HIR_BUILDER_EXPR_BINARY` | S2 | `bit::check` stampe `lhs.ty` alors que codegen produit la largeur la plus large (And/Or/Xor) — drift CONV-001 masqué par re-coercion |
| `AXLE_SEMA_HIR_BUILDER_EXPR_COERCE_CAST` | S3 | Casts sains ; état mort représentable : `HirTypeCheck.negated` toujours `false` threadé sema→codegen |
| `AXLE_SEMA_HIR_BUILDER_EXPR_CTRL_MATCH_VALUEBLOCK` | S3 | `HirExprKind::If` est un variant d'expression **vestigial** jamais produit (ternary émet toujours `Ternary`) |
| `AXLE_SEMA_HIR_BUILDER_EXPR_LEAVES` | S3 | Scan linéaire `types.iter().find(id==ns_id)` doublé alors que l'invariant `id==index` permet un `get(id.0)` O(1) |
| `AXLE_SEMA_HIR_BUILDER_EXPR_MEM` | S2 | `new Foo<T>()` sur générique inconnu n'émet **aucun** diagnostic (`try_instantiate=None` silencieux) vs E0014 sur le chemin non-générique |
| `AXLE_SEMA_HIR_BUILDER_EXPR_ROOT` | S2 | `compound()` renvoie un `HirExpr::Error` **muet** (sans diagnostic) sur opérateur compound non classé — masquage d'erreur |
| `AXLE_SEMA_HIR_BUILDER_BOUNDS` | S2 | `IntRange` autorise une range inversée `lo>hi` → faux E0293 / élision sur range vide ; garde `lo>=hi→unknown()` |
| `AXLE_SEMA_HIR_BUILDER_INT_EVAL_OVERFLOW` | S2 | `signed_range_of` clôt son match par `_ => return None` → futur type entier silencieusement non contraint, overflow checks tombent |
| `AXLE_SEMA_HIR_BUILDER_STMT` | S3 | Triplet `push/propagate×3/pop` de narrowing dupliqué 4× et désynchronisé de `with_scope` → helper iso-sémantique |
| `AXLE_SEMA_HIR_BUILDER_TYPE_DEF` | S2 | Garde E0001 anti-`extends Exception` contournable par forward-référence (lit `ctx.program` rempli en ordre de passe 3) |
| `AXLE_SEMA_HIR_BUILDER_TYPES` | S2 | `BodySubstituter::visit_call_target` ne retargette pas `Constructor(template_id)` (lu par codegen pour le layout) + `if let` non exhaustif |
| `AXLE_SEMA_HIR_BUILDER_STDLIB_CLASS_INSTANTIATE` | S2 | Mismatch SSOT classe→i32 (doc) vs i64 (code) ; effacement par dimension ABI → `ArrayList<File>`/`ArrayList<Socket>` partagent l'instance |
| `AXLE_SEMA_HIR_BUILDER_FUNCTION` | S3 | CONV-026 OK ; `HirParameter::self_param` ment sur le type du self (User valeur vs HeapOwned réel) — override oublié dans `preregister_signatures` |
| `AXLE_SEMA_HIR_BUILDER_PASSES` | S2 | `on_variable` appelle `insert_global` sans contrôle de collision → `let foo=0; let foo=1;` compile sans E0003 (global orphelin) |
| `AXLE_SEMA_HIR_BUILDER_UTIL` | S2 | `root_binding_of_expr` avale `TupleAccess` dans `_ => None` → E0281 peut manquer la mutation d'un param `mut` ; fix via `PlaceRef`/`as_place` exhaustif |

### B. `axle_sema/hir_analyses` + `hir_checks` — analyses & vérifications (6 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_SEMA_HIR_ANALYSES_CORE_ALLOC_ROUTING` | S2 | `ffi_string_ownership` ignore l'ownership `own` des params callee (double-free latent) ; walk `alloc_routing` masque tout futur variant sous `_ => {}` |
| `AXLE_SEMA_HIR_ANALYSES_INDEX_SIGNEDNESS` | S2 | Faux positif `nonneg` : le collecteur ne descend pas dans les targets lvalue → `arr[i=-1]=…` non démoté → zext d'index négatif → GEP OOB |
| `AXLE_SEMA_HIR_ANALYSES_LOOP_UNROLL` | S3 | Axe sain ; seuils magiques `8`/`1..=8` hors `axle_common::limits` (CONV-007) + zéro test unitaire |
| `AXLE_SEMA_HIR_CHECKS_CORE` | S2 | `double_await` ne détecte pas un double-await **en boucle** (corps visité une seule fois) → UAF runtime non diagnostiqué |
| `AXLE_SEMA_HIR_CHECKS_FLOW` | S2 | **Aucune** analyse init-avant-usage : `let x:i32; return x;` → ICE codegen au lieu d'un diagnostic sema |
| `AXLE_SEMA_HIR_CHECKS_OWNERSHIP_BORROW_ESCAPE` | **S1** | Borrow s'échappe par tail-expression sans E0513 (voir liste S1) |

### C. `axle_sema/hir_passes` — optimisations & gestion mémoire HIR (10 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_SEMA_HIR_PASSES_CORE_REFCOUNT_BALANCE` | **S1** | Weak/`Nullable<Shared>` : dec sans inc apparié → double-free (voir liste S1) |
| `AXLE_SEMA_HIR_PASSES_ESCAPE_PROMOTION` | **S1** | 2 UAF (async borrow arg, EnumCtor arène) (voir liste S1) |
| `AXLE_SEMA_HIR_PASSES_DROP_INSERTION` | S2 | Chemin `FreeArray` sans collapse d'alias de déclaration ni skip `moved_out`/`explicit_freed` (asymétrie vs `DropArray`) → double-free latent |
| `AXLE_SEMA_HIR_PASSES_ASYNC_LOWERING` | S2 | `add_pend_slot` renvoie un index de champ même quand le push échoue silencieusement → GEP hors-borne latent |
| `AXLE_SEMA_HIR_PASSES_AUTO_VECTORIZE` | **S1** | Store vectoriel élide la garde de bornes (voir liste S1) |
| `AXLE_SEMA_HIR_PASSES_ARRAY_IDIOMS` | S2 | Cœur sûr ; ordre `array_idioms→uninit_alloc` annule l'élimination du `calloc` ; peephole zéro-fill dépendant de l'ordre des passes |
| `AXLE_SEMA_HIR_PASSES_INLINE_TRIVIAL` | S2 | `substitute_params` ne vérifie pas que l'arité couvre les `Param` référencés → `Param` orphelin hissable (IR fausse latente) |
| `AXLE_SEMA_HIR_PASSES_LICM` | S3 | Cœur de légalité sain ; dette de test (for-of/Destructure/gate scalaire) |
| `AXLE_SEMA_HIR_PASSES_LOOP_MISC` | S2 | `monotonic_break` : affectation dynamique du flag (`flag = expr`) non interdite → break prématuré, miscompile de la sémantique d'arrêt |
| `AXLE_SEMA_HIR_PASSES_SLOT_UNINIT` | **S1** | Tableau zéro-fill promu heap après renoncement au free → fuite déterministe (voir liste S1) |

### D. `axle_sema` — divers (4 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_SEMA_ASSIGNABILITY` | S2 | `array_compatible_for_init` autorise le widening d'élément (`i8[]→i64[]`) sous `VariableInit` → stride GEP incohérent → relecture OOB |
| `AXLE_SEMA_ERROR_MSG_DIAGNOSTICS` | S3 | Sous-système sain (0 unsafe / 0 `{:?}` / 0 `Span::dummy`) ; lacune de tests sur le rendu (`Display` + macro `def_error!`) |
| `AXLE_SEMA_PRETTY_HIR_DUMP` | S3 | `HirCallTarget::Lambda(LocalId)` rendu `lambda#…` (collision de namespace avec `LambdaId`) ; expr/stmt/ops sans tests |
| `AXLE_SEMA_TESTS_COVERAGE` | S2 | Le harnais `samples.rs` n'assert que `is_err()` et ignore les en-têtes `// EXPECT_ERROR:` → vérification par code exact (E0504/E0505/E0513) absente du test sema rapide |

### E. `axle_codegen` — HIR→LLVM IR (22 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_CODEGEN_COMPILER_ENTRY` | S2 | `module.verify()` seulement sur `--emit=bitcode` ; les 4 autres sorties laissent passer de l'IR invalide-mais-linkable jusqu'à lld |
| `AXLE_CODEGEN_BINARY_EMISSION` | S3 | Message inline non centralisé (CONV-008) ; code de sortie lld absent du message ; exécutable partiel non nettoyé sur échec |
| `AXLE_CODEGEN_ERROR_MSG` | S2 | 2 factories rendent un type HIR en `{:?}` au lieu de `pretty_type` (CONV-009 que le watchdog rate) |
| `AXLE_CODEGEN_HIR_CODEGEN_CORE_DISPATCH` | S2 | `is_generic_template_method` re-dérive « corps de template générique » du shape HIR au lieu de lire un champ stampé (CONV-001) |
| `AXLE_CODEGEN_EXPR_DISPATCHER` | S2 | Le dispatcher `EnumCtor` jette `variant_index` (stampé sema) et re-dérive la variante par recherche linéaire — drift CONV-001 |
| `AXLE_CODEGEN_STMT_DISPATCHER` | S2 | `flush_pending_defers` ne garde pas la terminaison : `defer return;` émet de l'IR après un terminator (IR malformée) |
| `AXLE_CODEGEN_OPS` | S2 | `v += w` vectoriel crashe (`into_int_value` sur `VectorValue`) et contourne la garde de division/signedness ; router via `ops::arith_vector` |
| `AXLE_CODEGEN_MEM_INDEX_GEP` | S2 | `receiver.rs` convertit un slot `Direct` via `into_pointer_value()` **sans garde** (panic implicite, CONV-021/023) |
| `AXLE_CODEGEN_ALLOC_TRANSITIONS` | S2 | OOM de `axle_shared_alloc` renvoie null mais `emit_share_owned` memcpy/memset dedans sans garde → exception attrapable transformée en null-deref |
| `AXLE_CODEGEN_AGGREGATES_ARRAY` | S2 | `array_repeat` re-dérive le tier huge/libc au lieu de lire la stratégie stampée (CONV-001) → mismatch désallocateur = corruption de tas |
| `AXLE_CODEGEN_ASSIGNMENT` | **S1** | `apply_bit_op` panique sur compound bit flottant + miscompile `bool[]` (voir liste S1) |
| `AXLE_CODEGEN_BUILTINS` | S3 | `coerce_print_arg` clôt par `_ =>` non exhaustif (CONV-003) ; chemins d'erreur non testés |
| `AXLE_CODEGEN_CONCURRENCY_SPAWN_CORO` | S2 | Leak déterministe de la box composite quand une Task retournant Tuple/User/Array throw (runtime jette le pointeur, unbox+free court-circuité) |
| `AXLE_CODEGEN_EXCEPTIONS_UNWIND` | S2 | L'unwind sans try-scope exécute les `finally` avec l'exception encore armée → ré-observation parasite + saut des `finally` englobants |
| `AXLE_CODEGEN_FUNCTIONS_EMIT` | S3 | 2 axes critiques sains (pas de mirror EmitState, pas de push post-freeze) ; lacune de tests sur les garde-fous freeze/unreachable |
| `AXLE_CODEGEN_LOOPS` | **S1** | `for`-of sur range flottant → panic (voir liste S1) |
| `AXLE_CODEGEN_CTX_EMITSTATE_CLEANUP` | S2 | Piles LIFO correctement gardées ; asymétrie de nullage des slots owned-ffi-string (intra-boucle vs sortie fn) → drift double-free latent |
| `AXLE_CODEGEN_RUNTIME_ABI` | S2 | `declare_runtime_fn` renvoie la fn cachée par nom sans vérifier `fn_ty` → drift de signature codegen↔runtime = IR corrompu |
| `AXLE_CODEGEN_OPTIMIZATION_ATTRS_NOALIAS` | S3 | `noalias` prouvé-ou-omis (sain) ; couverture de test IR affirmée mais inexistante (module `aliasing` mort) |
| `AXLE_CODEGEN_OPTIMIZATION_INTRINSICS` | S3 | Paramétrage correct ; dead code `apply_to_basic`, literal `""` au lieu de `LL_NOOP`, tests manquants |
| `AXLE_CODEGEN_OPTIMIZATION_METADATA` | S2 | Garde slot-0 absente avant le FFI brut `LLVMReplaceMDNodeOperandWith` dans `distinct_md` (S2 latent) |
| `AXLE_CODEGEN_VECTOR_BUILTINS` | S3 | Dispatch `cpuid→AtomicPtr` thread-safe ; SSOT de la liste des shapes triplée codegen/runtime + trou de tests |

### F. `axle_hir` — modèle de données partagé (7 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_HIR_EXPR_MODEL` | S2 | `expr_can_break` ignore `NullCoalesce` que `for_each_branch` traite comme branche → deux classifieurs control-flow divergent |
| `AXLE_HIR_STMT_MODEL` | S3 | `HirSuperCall.base_class` champ mort → état illégal `base_ctor=Some/base_class=None` représentable |
| `AXLE_HIR_TY_MODEL_UNSIGNED_INVARIANT` | S2 | `is_freeable` inclut `HeapWeak` via `is_pointer_like` → `free(weak)` traverse le gate sema (double-free latent) |
| `AXLE_HIR_PROGRAM_IDTABLE_FREEZE` | S3 | Table `globals` sans helper invariant (`push_global`) → calcul de `GlobalId` inline ; write-once garanti seulement par assert debug-only |
| `AXLE_HIR_VISITOR_EXHAUSTIVENESS` | S2 | `walk_stmt_rewrite`/`handle_stmt` ne descendent pas dans `ForLoop.init` → binding for-init `Shared`/`own` jamais nettoyé (fuite déterministe) |
| `AXLE_HIR_STDLIB_METADATA_SERDE` | S2 | `schema_version` stampé mais **jamais vérifié** au décodage → blob périmé explose en cascade au lieu d'échouer net |
| `AXLE_HIR_CORE_ROOT` | S3 | État mort sur `HirProgram` (`escape_params`/`param_mutation`/`aliasing`) → invite un futur miscompile via attributs LLVM lus à tort comme stampés |

### G. Transversaux sema↔codegen (4 rapports)

| Fichier | Sév. | Finding dominant |
|---|---|---|
| `AXLE_XCUT_SEMA_CODEGEN_CONV001_SHAPE_DRIFT` | S3 | Contrat fondateur tenu (4 watchdogs verts) ; commentaire obsolète dans `gep.rs` nommant le champ-miroir supprimé `nonneg_locals` (CONV-004 fantôme) |
| `AXLE_XCUT_SEMA_CODEGEN_CAST_COERCION_RECONCILE` | S2 | `float→int` interdit en `as` utilisateur mais **inséré silencieusement** comme widening implicite d'argument/retour (perte de donnée) |
| `AXLE_XCUT_SEMA_CODEGEN_CONCURRENCY_MODEL` | S3 | Modèle d'exécution bien stampé/lu ; bras `_` masquant dans le mapping type-handle→runtime (miscompile muet possible) |
| `AXLE_XCUT_SEMA_CODEGEN_EXCEPTION_MODEL` | **S1** | `new Foo()` ne taint pas `may_throw` → exception du ctor avalée (voir liste S1) |

---

## Verdict global

La codebase reste **de très bonne facture industrielle** : 0 `.unwrap()`/`panic!` de production dans sema/codegen, centralisation effective des chaînes (ABI/labels/messages), dispatchers `HirExprKind`/`HirStmtKind` exhaustifs, cap 450 lignes globalement respecté, famille de watchdogs CI qui verrouille la couche structurelle. **Aucun des 9 S1 n'est un bug grossier** : ce sont des **trous de couverture** dans des passes de sûreté par ailleurs soignées, et des **`into_*_value()` nus** côté codegen qui paniquent au lieu d'échouer proprement quand sema a laissé passer une forme illégale.

Trois motifs récurrents dominent et orientent les corrections :

1. **Sema ne rejette pas / ne stampe pas une forme illégale, codegen l'exécute sans filet.** (les 9 S1, + `CHECKS_FLOW`, + `EXPR_MEM`/`EXPR_ROOT`/`STDLIB_CLASS`.) → ajouter le diagnostic sema (`compile_fail`) **et** convertir le `into_*_value()` nu en `internal_err`.
2. **Asymétrie entre une passe qui produit (inc/alloc/drop) et une passe qui consomme (dec/free).** (`REFCOUNT_BALANCE`, `DROP_INSERTION`, `SLOT_UNINIT`, `ALLOC_TRANSITIONS`, `CTX_EMITSTATE_CLEANUP`, `HIR_TY is_freeable`.) → unifier les deux côtés derrière **un seul classifieur exhaustif** (le pattern `as_control_flow`/`for_each_branch` déjà en place est le modèle à généraliser).
3. **Re-dérivation d'un fait du shape HIR en codegen (drift CONV-001) et walks/match à bras `_` masquants.** (`CORE_DISPATCH`, `EXPR_DISPATCHER`, `AGGREGATES_ARRAY`, `EXPR_BINARY`, + tous les `_ =>` relevés.) → stamper le champ en sema, rendre les `match`/walks exhaustifs sans `_`.

## Ordre de traitement recommandé

1. **Les 9 S1 d'abord** (priorité explicite « aucune merde mémoire »), dans l'ordre : les 3 paniques compilateur (`ACCESS_GRP_POINTER_OPS`, `CODEGEN_ASSIGNMENT`, `CODEGEN_LOOPS`) — risque nul, on ajoute une garde + un `compile_fail` ; puis les 6 sûreté-mémoire du binaire (`OWNERSHIP_BORROW_ESCAPE`, `REFCOUNT_BALANCE`, `ESCAPE_PROMOTION`, `AUTO_VECTORIZE`, `SLOT_UNINIT`, `XCUT_EXCEPTION_MODEL`).
2. **`AXLE_SEMA_TESTS_COVERAGE` en parallèle** — câbler la vérification `// EXPECT_ERROR:` au niveau sema verrouille les diagnostics de sûreté avant tout refactor (risque nul).
3. **Les S2 d'asymétrie alloc/free** (motif 2) — `DROP_INSERTION`, `ALLOC_TRANSITIONS`, `CTX_EMITSTATE_CLEANUP`, `HIR_TY is_freeable`, `ANALYSES_CORE` (ffi_string own).
4. **Les S2 de drift CONV-001 + walks `_` masquants** (motif 3) — `CORE_DISPATCH`, `EXPR_DISPATCHER`, `AGGREGATES_ARRAY`, `INT_EVAL signed_range_of`, `EXPR_BINARY`, `UTIL root_binding_of_expr`, `HIR_EXPR_MODEL`/`HIR_VISITOR`.
5. **Les S2 de diagnostic manquant** — `CHECKS_FLOW` (init-avant-usage), `EXPR_MEM`/`EXPR_ROOT`/`TYPE_DEF`/`PASSES` (globals dup), `STMT_DISPATCHER` (defer après terminator), `EXCEPTIONS_UNWIND`, `CONCURRENCY` (leak box).
6. **Dette S3 / lacunes de tests / SSOT** — `LOOP_UNROLL`/`VECTOR_BUILTINS`/`OPT_*` (seuils + tests), `BINARY_EMISSION`/`CODEGEN_ERROR_MSG` (centralisation), `PRETTY`/`ERROR_MSG` (tests de rendu), nettoyage des champs/variants morts (`EXPR_CTRL If` vestigial, `HIR_STMT base_class`, `HIR_CORE_ROOT` état mort, `XCUT_CONV001` commentaire fantôme).

**Aucune des corrections proposées ne change le comportement d'un programme valide.** Elles ajoutent des diagnostics sema sur des formes aujourd'hui acceptées à tort (donc de nouveaux `compile_fail`), des gardes qui transforment un panic/crash futur en erreur typée localisée, et des `match` exhaustifs qui forcent une décision à la compilation.
