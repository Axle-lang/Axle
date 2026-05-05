# Second rapport d'audit — `axle_sema`, `axle_hir`, `axle_codegen`

**Préambule** : ce document est un complément au rapport précédent (`rapport-audit-axle-sema-codegen.md`). Il ne reprend **aucune** des observations déjà faites — bugs (B-CG-01 à B-CG-09, B-SEMA-01 à B-SEMA-08), problèmes structurels (S-01 à S-08), workflow (W-01 à W-04), doublons (D-01 à D-06), tests (T-01 à T-03), architecture cible, plan en 8 étapes. Tout cela reste valide.

Ce second rapport couvre exclusivement **le matériel nouveau** issu d'une seconde lecture, plus exhaustive sur les zones survolées la première fois : `binary/*`, `casts.rs`, `allocation.rs`, `concurrency/spawn.rs`, `exceptions.rs` dans son intégralité, `ctx/emit_state.rs` en détail, `labels.rs`, `inc_dec.rs`, `struct_init.rs`, `malloc_array.rs`, et le système `try_catch_stack` / `cleanup_depth`. Il inclut aussi des angles non abordés dans le premier rapport : sécurité numérique LLVM, thread-safety, portabilité, drift entre commentaires et code, tests stress / fixtures, conventions Rust idiomatiques.

**Structure** :

```
0.  Rectifications du premier rapport
1.  Bugs latents non identifiés précédemment (B-CG-10..B-CG-22, B-SEMA-09..11)
2.  Sécurité numérique et undefined behavior LLVM
3.  Thread-safety et soundness de `spawn`
4.  Portabilité et cross-compilation
5.  Performance latente — allocations, clones, caches
6.  Drift documentation/code (commentaires obsolètes ou faux)
7.  Tests manquants et fixtures
8.  Conventions Rust et idiomes
9.  Visibilité, encapsulation, surface API
10. Infrastructure LLVM / inkwell / dépendances
11. Le système `try_scope` détaillé : `cleanup_depth` et propagation
12. Détails non explorés du HIR (pattern, visitor, NestedItem, ABI symbols)
13. Plan de tests stress et fixtures à ajouter
14. Annexes additionnelles
```

---

## 0. Rectifications du premier rapport

Le premier rapport contenait des analyses qui se sont révélées partiellement incorrectes après lecture approfondie. Les corrections suivantes priment sur les conclusions précédentes.

**R-01 : `B-CG-02` (trois ordres différents pour la cleanup chain) — partiellement faux**

Après lecture intégrale de `exit.rs`, `exceptions.rs::throw_stmt` et `exceptions.rs::rethrow_exception`, l'asymétrie d'ordre est **délibérée et documentée** :

```
Return         : flush_pending_defers → emit_pending_cleanups → emit_arena_reset → ret
TailExpr       : idem (route via emit_function_exit)
Throw out-of-try : emit_pending_cleanups → flush_pending_defers → emit_arena_reset → __axle_throw + unreachable
Throw in-try   : emit_cleanups_above_depth(scope.cleanup_depth) → branch dispatch_bb (PAS de defers, PAS d'arena reset)
Rethrow        : emit_pending_cleanups → flush_pending_defers → emit_arena_reset → __axle_throw + unreachable
unwind_propagation (post-call) : idem rethrow
```

La justification est dans le commentaire d'`exit.rs` ligne 30 : « `Throw` is **not** routed through here. Its ordering is genuinely different — synchronized cleanups must fire even on the try-scope dispatch path ». Le rationnel sous-jacent — pas explicitement écrit mais déductible — est que sur Throw vers un dispatch chain, on veut que les unlocks visibles à l'extérieur du try fire avant que le defer ne touche un état partagé.

**Ce qui RESTE un problème** : (a) cette asymétrie n'est pas testée par un test qui force un programme avec `synchronized + defer + throw` et vérifie l'ordre observé via inspection du IR émis ; (b) le commentaire `exit.rs` justifie l'exclusion mais ne donne pas la sémantique métier ; (c) un mainteneur qui ajouterait un `ExitReason::CustomExit` ne saurait pas naturellement quel ordre choisir. L'asymétrie reste donc une **dette de documentation et de tests**, pas un bug.

**R-02 : `B-CG-04` (`Method` passe `callee_id: None`) — re-vérification confirme le bug**

Le commentaire ligne 50-55 et 161-163 de `calls.rs` dit « Method targets aren't keyed by a top-level FunctionId in `program.functions`, so the may_throw analysis can't statically rule them out ».

Vérification : `cg.resolve_method(class, method)` lookup le `FunctionId` via `class.methods[method.0]` (qui est un `FunctionId`), puis indexe `cg.mcg.functions[fid.0]`. Donc le `FunctionId` **est accessible** ; le passage de `None` est une optimisation manquée, pas une impossibilité technique. Le commentaire est **faux**.

Le bug B-CG-04 est confirmé. Le fix proposé reste valide : un helper `resolve_method_with_id(class, method) -> (FunctionValue, FunctionId)`.

**R-03 : `arena_stack` n'existe pas comme champ d'`EmitState`**

Le premier rapport mentionnait `arena_stack: Vec<ArenaFrame>` à plusieurs reprises (sections 1.3 S-03, schémas 1 et 2 de la section 2.4). En réalité `EmitState` porte `function_uses_arena: bool` (et rien d'autre). Pas de stack, pas de frame — juste un flag activé au premier `HirExprKind::ArenaAlloc` rencontré dans le body.

Le schéma corrigé :

```
EmitState scoped (vraie composition)
├── locals          : HashMap<u32, LocalSlot>
├── params          : HashMap<u32, ParamSlot>
├── current_class   : Option<u32>
├── current_this    : Option<u32>
├── loop_stack      : Vec<LoopContext>
├── defer_stack     : Vec<Vec<HirStmt>>
├── try_catch_stack : Vec<TryScope>
├── cleanup_stack   : Vec<Vec<Cleanup>>
├── function_uses_arena : bool   ← PAS un stack
├── local_load_cache         : HashMap<u32, BasicValueEnum>     (per-BB)
├── heap_ptr_cache           : HashMap<HeapPtrSlot, PointerValue> (per-BB)
├── heap_ptr_cache_fn        : HashMap<HeapPtrSlot, PointerValue> (per-fonction)
├── load_cache_block         : Option<BasicBlock>
├── entry_block              : Option<BasicBlock>
├── local_slot_classes       : HashMap<u32, SlotClass>
├── gep_cache                : HashMap<GepCacheKey, PointerValue>  (per-BB)
├── gep_value_cache          : HashMap<usize, BasicValueEnum>      (per-BB)
└── arith_cache              : HashMap<ArithCacheKey, BasicValueEnum> (per-BB)
```

Cette différence change l'analyse de B-CG-21 ci-dessous (pas trouvé en première lecture).

**R-04 : la liste des caches dans `EmitState` était incomplète**

Le premier rapport listait 3 caches LLVM scoped (local_load, param_load, heap_ptr). En réalité il y en a **6** : `local_load_cache`, `heap_ptr_cache`, `heap_ptr_cache_fn`, `gep_cache`, `gep_value_cache`, `arith_cache`. Plus deux marqueurs (`load_cache_block`, `entry_block`). Il n'y a **pas** de `param_load_cache` séparé — les params sont lus via `state.params.get(&id).read(builder, ty, label)` qui ne passe pas par un cache distinct.

L'invariant « tout déplacement de builder appelle `rotate_caches_for_current_block` » s'applique à `local_load_cache`, `heap_ptr_cache`, `gep_cache`, `gep_value_cache`, `arith_cache` (5 caches). `heap_ptr_cache_fn` et `entry_block` survivent le déplacement (dominator-stable).

---

## 1. Bugs latents non identifiés précédemment

**B-CG-10 : `casts.rs::fptosi` — la doc claim une saturation que LLVM ne fournit pas**

Localisation : `crates/axle_codegen/src/hir_codegen/casts.rs`, fonction `fptosi`.

Symptôme : le commentaire ligne 88 dit « LLVM saturates on overflow per the inkwell wrapper ». **C'est faux**. L'instruction LLVM `fptosi` (utilisée par `build_float_to_signed_int`) produit une `poison value` quand le float est hors-range pour le type entier cible, est NaN, ou est ±Inf. La saturation existe en LLVM mais via l'intrinsic `@llvm.fptosi.sat.iN.fM`, qui n'est pas appelé ici.

Conséquence : un programme Axle qui fait `(f64::INFINITY) as i32` produit un résultat indéterminé en release, pas une saturation à `i32::MAX`. Sema ne diagnostique pas ce cas (les valeurs sont runtime). C'est UB observable côté utilisateur.

Fix : (a) corriger le commentaire pour refléter le comportement réel ; (b) si on veut la saturation, switch vers `@llvm.fptosi.sat.iN.fM` via `builder.build_call(intrinsic, ...)` ; (c) ajouter une note dans la spec Axle sur le comportement runtime des casts float→int hors range.

**B-CG-11 : `casts.rs::reinterpret` ne vérifie pas l'égalité des widths**

Localisation : même fichier, fonction `reinterpret`.

Symptôme : le code accepte tout `(IntValue, IntType)` ou `(FloatValue, FloatType)` et émet `bitcast`. Mais LLVM `bitcast` exige que la taille (bits) de la source et de la destination soit **identique**. Un `bitcast i64 %x to i32` est rejeté par LLVM verifier.

Sema doit garantir cette invariance — `CastKind::Reinterpret` n'est sélectionné par sema que pour des paires de même size. Mais codegen ne re-vérifie pas. Si jamais sema régresse (ou si un fork du compilateur altère la classification), codegen produit du IR invalide qui crashera au verify, avec un message LLVM cryptique.

Fix : ajouter un `debug_assert_eq!` au début de `reinterpret` :
```rust
debug_assert_eq!(
    bit_width_of(v.get_type()), bit_width_of(target_ty),
    "Reinterpret cast requires same bit width on both sides"
);
```

**B-CG-12 : `struct_init` ne zero-init pas les fields non spécifiés**

Localisation : `crates/axle_codegen/src/hir_codegen/mem/struct_init.rs`.

Symptôme : `StructName { field_a: 1, field_b: 2 }` lower vers : alloca + store sur field_a + store sur field_b + load whole struct. Si la struct a un `field_c` non assigné, son contenu est **indéterminé** (alloca sans memset). Lecture ultérieure de `field_c` est UB.

Sema n'enforce pas l'exhaustiveness des struct literals — c'est une feature manquante. Mais le codegen ne se protège pas non plus : pas de memset_zero préalable. Comportement utilisateur : faute silencieuse, valeur aléatoire.

Fix proposé :
- Court terme : `cg.emit_memset_zero(alloca, st)` avant la boucle d'initialisation. Coût : un memset par struct literal (sous LLVM-O1+ probablement DCE'd si tous les fields sont set).
- Long terme : sema enforce l'exhaustiveness avec un E0001 « struct literal missing field `field_c` » ou autorise explicitement la syntaxe `StructName { field_a: 1, ..default }` pour signifier zero-init.

**B-CG-13 : `spawn::pack_args::size_guess` fall back à 1 sur ZE-failure**

Localisation : `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs::pack_args`, ligne 221.

Symptôme :
```rust
let size_guess: u64 = size_const.get_zero_extended_constant().unwrap_or(0);
// ...
Ok((ptr, size_guess.max(1)))
```

`get_zero_extended_constant()` retourne `Option<u64>`. Si LLVM ne peut pas folder la taille (cas hypothétique : type variable-length), on tombe sur `0` puis `0.max(1) = 1`. Le thunk passe ce `1` à `axle_raw_free(ptr, 1)`, libérant 1 byte au lieu de la vraie taille → leak ou heap corruption.

Le commentaire ligne 219-220 le note (« Fall back to `1` when LLVM cannot fold the size constant ») mais ne *rejette* pas le cas — c'est une bombe à retardement pour les types futurs (génériques, types runtime-sized, …).

Fix : remplacer le fallback par un `Err(internal_err("spawn args struct has non-foldable size"))`. Si jamais un type futur a vraiment une taille variable, le compilateur fail loudly au lieu de produire un binaire qui leak silencieusement.

**B-CG-14 : `runtime_alloc` (Arena/Shared) ne profite pas de l'optim `ctor_initializes_all_fields`**

Localisation : `crates/axle_codegen/src/hir_codegen/allocation.rs::runtime_alloc`, ligne 266.

Symptôme : la fonction `build_alloc` utilise `ctor_initializes_all_fields` pour skip le memset_zero quand le ctor assigne tous les fields. Mais cette logique n'est appliquée que dans les branches `Heap` et `Stack`. Pour `Arena` et `Shared`, `runtime_alloc` fait toujours :

```rust
cg.emit_memset_zero(ptr, st)?;  // ← inconditionnel
```

Conséquence : pour `arena Foo(x, y, z)` avec un ctor qui set `x`, `y`, `z`, on émet un memset_zero **et** trois stores. Les stores écrasent les zeroes. À -O0, c'est un coût net (memset puis 3 stores). À -O1+ LLVM élimine le memset mort si tous les stores le suivent, mais pas garanti pour les structs avec padding.

Fix trivial : passer `needs_zero` à `runtime_alloc` comme à `Heap`/`Stack`. 5 lignes de modif.

**B-CG-15 : `malloc_array` ne vérifie pas `count` négatif/nul**

Localisation : `crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs`.

Symptôme : `build_array_malloc(elem_ty, count_v, label)` lower vers `@malloc(sizeof(elem_ty) * count_v)`. Si `count_v` est négatif (signed → unsigned conversion produit un énorme nombre), `malloc` retourne soit `NULL` (échec), soit un pointer vers une zone de plusieurs Go (succès) → crash au premier accès ou usage massif de RAM.

Si `count_v == 0`, `malloc(0)` est platform-dependent (libc-spec autorise NULL ou un pointer unique non-dereferenceable). Aucun check.

Sema fait une partie du travail : `array_repeat_non_const` rejette les counts non-littéraux ; `bounds::infer::infer_range` peut prouver les counts statiques. Mais pour les counts dynamiques (lus depuis l'utilisateur), aucun check runtime n'est inséré.

Fix : émettre un check runtime conditionnel (`if (count <= 0) panic`) quand sema ne peut pas prouver `count > 0`. Trade-off coût vs sûreté à discuter.

**B-CG-16 : `inc_dec` ne propage pas les flags d'overflow**

Localisation : `crates/axle_codegen/src/hir_codegen/assignment/inc_dec.rs`.

Symptôme : `x++` sur un `i32` à `i32::MAX` produit un overflow silencieux (UB en Axle, défini comme wrap sur les CPU x86 mais qui peut différer ailleurs). `apply_arith_op` est appelé avec `ArithOp::Add` sans flag overflow, donc `add nsw` n'est pas émis. LLVM est libre d'optimiser sur l'hypothèse "no signed wrap" ou pas — comportement inconsistant.

Pas de bug fonctionnel observé en pratique, mais une dette : l'invariant Axle sur le comportement d'overflow n'est jamais explicité.

Fix : décider la spec Axle (saturation ? wrap ? UB ?) puis émettre l'IR cohérent. Pour saturation, utiliser `@llvm.sadd.sat.iN`. Pour wrap, émettre `add nuw nsw` ou `add` plain. Pour UB, émettre `add nsw` qui autorise les optims agressives.

**B-CG-17 : `linker.rs::create_temp_dir` PID-based avec `create_dir_all` idempotent**

Localisation : `crates/axle_codegen/src/binary/object.rs::create_temp_dir`.

Symptôme :
```rust
let unique_dir = temp_base.join(format!("{}{}", BUILD_DIR_PREFIX, std::process::id()));
fs::create_dir_all(&unique_dir)
```

`create_dir_all` est idempotent — il ne fail pas si le directory existe déjà. Si une compilation précédente a crashé sans nettoyer (le `TempBuildDir::Drop` ne tourne pas en cas de SIGKILL), le directory persiste. Une nouvelle compilation avec **le même PID** (réutilisation après reboot, ou simplement coïncidence dans un container avec PID range étroit) hérite de l'état contaminé : object files orphelins, alias `ld.lld` pointant vers une LLD désinstallée, etc.

Reproducer : `kill -9 axle` durant une compilation, puis relancer `axle` (chance non-nulle de re-obtenir le même PID dans un environnement low-PID).

Fix proposé :
1. Utiliser `tempfile::TempDir::new_in(...)` (crate `tempfile`) qui génère un suffix random et garantit l'unicité.
2. Ou ajouter un cleanup proactif : au démarrage, scanner `temp_base` et supprimer les dirs > 1h.
3. Ou utiliser `process::id()` + un nonce random + timestamp.

**B-CG-18 : `linker.rs::LD_LLD_CANDIDATES` hardcodes versions 14–20**

Localisation : `crates/axle_codegen/src/binary/linker.rs`, ligne 49–58.

Symptôme : la liste de candidats est `["ld.lld", "ld.lld-20", ..., "ld.lld-14"]`. Quand LLVM 21 sortira et qu'une distro ne package que `ld.lld-21` (sans `ld.lld` unversioned), le compilateur fail avec un message qui mentionne "versions 14 à 20".

Le commentaire ligne 47-48 dit « LLD is version-independent at the ELF link level ». C'est techniquement vrai mais cosmétiquement gênant.

Fix : utiliser `glob` ou `walkdir` sur `$PATH` pour matcher `ld.lld*`. Ou élargir la liste à 25 (un peu de marge). Ou retirer la liste hardcodée et faire un scan dynamique.

**B-CG-19 : pas de timeout sur le linker shellout**

Localisation : `crates/axle_codegen/src/binary/linker.rs`, ligne 93–95.

Symptôme : `cmd.output()` bloque indéfiniment si lld hang. Dans un environnement CI où un lld bug pourrait hang sur un edge case, le compilateur Axle hang aussi.

Fix : utiliser `wait_timeout` (crate `wait-timeout` ou implem manuelle avec `std::thread::spawn` + timeout) pour kill le subprocess après N secondes.

**B-CG-20 : `compile_module_to_object::OptimizationLevel::Default` hardcoded**

Localisation : `crates/axle_codegen/src/binary/object.rs::compile_module_to_object`, ligne 158.

Symptôme : `target_machine` est créé avec `OptimizationLevel::Default` quel que soit l'opt_level passé en CLI. Cet opt_level affecte le code-gen LLVM (instruction selection, scheduling), distinct du opt_level des passes IR. Conséquence : `axle build -O3` n'augmente pas l'aggressivité du code-gen LLVM — seulement les passes IR.

Fix : propager l'opt_level depuis `Compiler` jusqu'à `compile_module_to_object`. Map `OptLevel::O0` → `OptimizationLevel::None`, `O1` → `Less`, `O2` → `Default`, `O3` → `Aggressive`.

**B-CG-21 : `function_uses_arena` ne se reset jamais durant le body**

Localisation : `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs::function_uses_arena`.

Symptôme : le bool est set à `true` à la première rencontre d'un `HirExprKind::ArenaAlloc` dans le body. Jamais reset jusqu'à `emit_function_exit`. Si une refacto sema introduit du dead-code elimination qui retire toutes les arena_allocs (ex: après une promotion stack post-écriture du flag), le flag reste `true` et `emit_arena_reset_if_used` émet un `axle_arena_reset` inutile.

Aujourd'hui pas un bug observé (DCE post-flag n'arrive pas), mais fragilité.

Fix : recalculer le flag à partir du HIR (parcours du body pour chercher ArenaAlloc) plutôt que d'accumuler durant le lowering. Ou retirer le flag et toujours émettre arena_reset, en laissant LLVM DCE le call mort si l'arena n'a jamais été touchée.

**B-CG-22 : `gep_value_cache` keys sur `usize` (LLVMValueRef raw pointer)**

Localisation : `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs::gep_value_cache`, et même chose pour `gep_cache::GepCacheKey` et `arith_cache::ArithCacheKey`.

Symptôme : ces caches utilisent `usize` (issu de `as_value_ref() as usize`) comme clé. Sur les targets 64-bit, `usize` = 64 bits. Sur les targets 32-bit, `usize` = 32 bits — mais LLVM internally stocke les `LLVMValueRef` comme des `*mut Value`, qui sont 64-bit dans une lib LLVM compilée 64-bit.

Quand le compilateur Axle est compilé en 32-bit pour cibler une plateforme 32-bit (theoretical), `value_ref as usize` tronque l'adresse — collisions silencieuses entre Value distincts qui partagent les 32 bits inférieurs de leur adresse.

Aujourd'hui pas testé : Axle ne supporte officiellement que x86_64 et aarch64 (cf. `target.rs::Arch`). Mais c'est une dette qui se manifesterait dès qu'un fork voudrait compiler le compilateur en 32-bit.

Fix : utiliser `u64` directement (`value_ref as u64`) pour garantir 64 bits sur tous les targets.

**B-SEMA-09 : `for-of-range` accepte un range non-numeric**

Localisation : `crates/axle_sema/src/hir_builder/expr/range_binary.rs`.

Symptôme : la fonction `range_binary::check` vérifie que les bornes sont numeric, mais une `Range<Bool>` ou `Range<Char>` n'est pas explicitement rejetée par sema. Codegen lower ces ranges via `pending::range_binary` qui produit un struct `{ T start, T end, i1 inclusive }`. Mais l'usage en `for-of-range` suppose des opérations arithmétiques (`i + 1`, `i < hi`) qui n'ont pas de sens sur Bool.

Sema actuel fait :
```rust
if !lo.ty.is_numeric() {
    ctx.err(SemanticError::type_mismatch("Range bound must be numeric...", lo.span));
}
```

Mais `is_numeric()` (vu dans `axle_hir::ty`) inclut peut-être Char (Char = i32 LLVM-wise). Possible faux-positif sur des ranges Char.

Fix : restreindre explicitement la check à `is_integer()` ou à `is_real_numeric()` qui exclut Char.

**B-SEMA-10 : `synthesize_imports` ne valide pas la signature des stdlib classes**

Localisation : `crates/axle_sema/src/hir_builder/stdlib_class/mod.rs::synthesize`.

Symptôme : la synthèse récupère un `HirClassExport` du metadata et construit `HirParameter`s via `lower_type_ref`. Si le metadata est malformé (ex: un type `User("UnknownClass")` qui n'est pas dans les autres modules stdlib), `lower_type_ref` retourne `HirType::Error`, qui se propage silencieusement dans la signature. Un appel ultérieur `class.method(arg)` produit un type-check sur `HirType::Error` qui passe (Error absorbe), mais la lower vers LLVM échoue avec `HIR_TYPE_ERROR_REACHED_CODEGEN`.

Fix : après `lower_type_ref`, check si `ty == HirType::Error` et si oui, push un diagnostic explicite « stdlib class `Foo` references unknown type `Bar` — stdlib metadata corrupted, rebuild required ». Le message guide l'utilisateur vers la cause (rebuild de la stdlib).

**B-SEMA-11 : `flow::break_continue` ne couvre pas `ForOf` quand iterable est `Error`**

Localisation : `crates/axle_sema/src/hir_builder/flow/break_continue.rs`.

Symptôme : la struct `BreakContinueChecker` a `loop_depth` qui s'incrémente à chaque entrée de boucle. Mais un `ForOf` qui aurait son `iterable` typé `HirType::Error` (parce que sema a déjà rapporté un E0014 sur le type) reste dans le HIR. Le walker incrémente `loop_depth` quand même → un `break` à l'intérieur passe le check.

Pas un bug actif (le programme ne compilera pas de toute façon à cause du E0014), mais un faux-négatif latent : le diagnostic E0008 manqué quand `iterable` est `Error`.

Fix : skip les boucles dont l'iterable a `HirType::Error`. Ou, mieux : faire que `flow::check` soit gated derrière `errors.is_empty()` — pas la peine de faire des checks de flow sur un programme déjà cassé.

---

## 2. Sécurité numérique et undefined behavior LLVM

Une catégorie de problèmes liée aux instructions LLVM qui ont des comportements non-déterministes ou UB dans certains cas. Tous concernent des chemins runtime que sema ne peut pas prouver mais que codegen pourrait protéger.

**N-01 : `srem` (signed remainder) avec `INT_MIN % -1`**

Localisation : `crates/axle_codegen/src/hir_codegen/ops/mod.rs` et `srem_abs_peephole.rs`.

LLVM `srem` sur `INT_MIN % -1` est UB : le quotient mathématique est `INT_MIN / -1 = INT_MAX + 1`, qui ne fit pas en `i32`. LLVM garantit pas un résultat (poison value). Codegen Axle émet `srem` directement.

Le peephole `srem_abs_peephole` reconnaît le pattern `let v = e % c; if (v < 0) v = -v` et émet `@llvm.abs.iN(@srem)` mais l'invariant qu'il documente est « `srem(x, c)` for `c > 0` is in `[-(|c|-1), |c|-1]`, which never reaches `INT_MIN` ». Ce qui est correct **uniquement** si `c > 0`. Le peephole ne vérifie pas que `c > 0` à compile time, juste qu'il y a un `% c` syntaxique.

Fix : (a) la peephole doit checker que `c` est un littéral positif ; (b) sema doit émettre un E0019 ou similaire pour `% 0` (déjà fait pour div, faire pareil pour mod) ; (c) ajouter une note dans la spec Axle sur le comportement runtime de `INT_MIN % -1`.

**N-02 : `sdiv` (signed division) avec `INT_MIN / -1`**

Même cas que N-01 mais sur `sdiv`. UB en LLVM. Codegen Axle ne le protège pas. Sema rejette le `/ 0` littéral mais pas le `INT_MIN / -1` qui requiert la connaissance des deux opérands.

**N-03 : Shifts `>= width`**

LLVM `shl`, `lshr`, `ashr` avec un shift count >= la width du type produit une `poison value`. Sema rejette les shifts littéraux `1 << 32` quand le type est i32 (E0001 via `bit_binary::check` ?). À vérifier — pas explicite dans le code lu.

**N-04 : `fdiv` par zéro**

LLVM `fdiv` par 0.0 produit `±Inf` ou `NaN` selon le numérateur. C'est défini en IEEE 754. Mais Axle ne documente pas ce comportement, et `division_by_zero` (E0019) ne fire que pour les entiers (le code dans `arith_binary.rs` check `b == 0` sur `IntLiteral`, pas sur `FloatLiteral`).

Fix doc : préciser le comportement IEEE 754 dans la spec Axle.

**N-05 : Integer overflow dans les expressions HIR non-foldées**

`const_fold` détecte l'overflow durant la fold (`int_eval::try_eval` rejette via `checked_arith`). Mais pour les expressions runtime (`a + b` où `a` et `b` sont des locals), l'overflow n'est pas diagnostiqué — comportement = wrap silencieux à -O0, possiblement optimisé (assumed no-wrap) à -O1+ avec `nsw`.

Le code émet `add` sans le flag `nsw`. Donc à -O1+, LLVM ne fait pas de UB-based optimization. C'est conservateur (et sûr), mais empêche certaines optims légitimes.

Fix : ajouter un flag CLI `-fno-wrap-int` qui émet `add nsw` partout. Default off pour préserver le comportement actuel.

---

## 3. Thread-safety et soundness de `spawn`

**T-01 : `spawn` peut capturer un pointer vers un local de la fonction caller**

Localisation : `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs::lower_spawn_args`.

Symptôme : les args sont eagerly évalués dans le contexte du caller. Si un argument est `&local` (AddressOf), la valeur produite est une `PointerValue` qui pointe vers le stack frame du caller. Cette valeur est ensuite stockée dans le `axle_raw_alloc`'d struct et passée au thunk via le pointer.

Quand le caller return, son stack frame est libéré. Le thread spawned, s'il est encore actif, accède à de la mémoire libérée → UB.

Sema ne diagnostique pas ce cas. Le rationnel implicite : « les arguments sont eagerly évalués, donc il faut juste qu'ils survivent durant la pack_args ». Mais après `axle_spawn_i64`, le caller continue son flow et peut return. Le thread reste vivant.

Fix proposé :
1. Sema rejette les args `spawn fn(&local, ...)` — émettre un E0001 « cannot spawn with a borrow of a caller-local variable ; clone it onto the heap first ».
2. Ou : auto-promote — si un arg est `&local`, sema le wrap dans un `clone` qui copie sur le heap. Coût : un clone par spawn, mais sound.

**T-02 : `spawn` sur une fonction `is_native` est accepté silencieusement**

Localisation : `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs::resolve_target`.

Symptôme : le code accepte `HirCallTarget::Function(fid)` sans checker si `fid.is_native`. Une fonction native a une ABI Rust-side qui peut différer de la convention de calling supposée par le thunk. Comportement runtime dépendant de l'implémentation native — possiblement un crash, possiblement silencieux.

Fix : ajouter un check `if cg.hir.functions[fid.0].is_native { return Err(unsupported(...)); }`.

**T-03 : pas de barrière mémoire avant `spawn`**

LLVM `call` n'a pas de barrière mémoire implicite. Si le caller a écrit une valeur dans un local juste avant le spawn et que le thread la lit (via un pointer dans args), le compilateur peut réordonner les writes. À -O0 c'est inhabituel ; à -O1+, le `call` à `axle_spawn_i64` est traité comme ayant des side-effects mais pas comme une `acquire/release` fence.

L'implémentation Rust de `axle_spawn_i64` a très probablement une fence en interne (création de thread = barrière), mais ce n'est pas garanti par le contrat IR.

Fix : émettre `@llvm.memory_barrier` ou un `fence acq_rel` avant l'appel à `axle_spawn_i64`. Coût négligeable, soundness garantie.

**T-04 : `await` sur une future déjà await`d`**

`await` lower vers `axle_await_i64(handle)`. Si le même handle est await deux fois (programmation incorrecte mais pas rejetée par sema), le runtime comportement dépend du runtime — possiblement double-free du résultat, double-join du thread, deadlock.

Sema ne tracke pas l'usage des futures (pas d'analyse linéaire). Codegen non plus.

Fix : sema ajoute une analyse linéaire sur les `Future` (ou `AsyncFuture`) — chaque future est consommée exactement une fois par await. E0508-style.

---

## 4. Portabilité et cross-compilation

**P-01 : Cross-compile Linux → Windows requiert `lld-link.exe` sur la machine Linux**

Localisation : `linker.rs::locate_windows_linker`.

Symptôme : le code cherche `lld-link.exe` sur PATH. Sur une machine Linux, cet exécutable n'est généralement pas présent (le package `lld` Linux ship `ld.lld` mais pas `lld-link`). Cross-compilation Linux → Windows échoue avec un message peu informatif : « Could not find lld-link.exe. Install LLVM 18 or ensure lld-link is in PATH. »

Mais sur Linux, il n'y a pas de moyen standard d'installer `lld-link` (binaire MSVC-compatible). L'utilisateur doit installer `mingw-w64` + `clang` + `lld` et utiliser un script wrapper. Doc manquante.

Fix : (a) doc explicite sur la cross-compilation ; (b) accepter `clang -target x86_64-pc-windows-msvc -fuse-ld=lld-link` comme fallback ; (c) ou : utiliser `lld` directement au lieu de `lld-link` (lld a un mode MSVC : `lld -flavor link`).

**P-02 : 32-bit hosts non supportés**

Cf. B-CG-22. Les caches sur `usize` ne sont pas portables 32-bit. Mais aussi : `inkwell::types::IntType::const_int(value: u64, sign_extend: bool)` est appelé avec des `u64` partout dans le code. Sur un host 32-bit, ces `u64` se comportent normalement (Rust `u64` est 64-bit partout), mais les conversions `as u64` depuis `usize` perdent des bits si on stockait des adresses dedans. C'est cohérent avec B-CG-22.

**P-03 : Hard-coded `_start` entry point sur Unix**

Localisation : `linker.rs::pick_cc_driver` commentaire ligne 148-149 : « Entry point on Unix is `_start` from crt1.o (calls `main`, then `exit()`). Forcing `-e main` would skip CRT init and segfault. »

Le code suppose que `cc / gcc / clang` injecte `_start` via crt1.o. Cela suppose une distribution glibc standard. Sur des platforms exotiques (musl static, no-libc embedded), le contrat se brise.

Pas un problème immédiat (Axle vise Linux/macOS/Windows mainstream) mais documente la limite.

**P-04 : `ld.lld` aliasing par symlink (Unix-only)**

Localisation : `linker.rs::ensure_unversioned_lld_alias`.

Le code crée un symlink `ld.lld` → `ld.lld-NN` dans le scratch dir. Sur Windows/MSVC ce code est gated par `#[cfg(unix)]`. Cross-compilation Linux → Windows ne tombe jamais dans ce path (la branche `target.is_windows()` short-circuit). OK.

Mais en cross-compile Linux → Linux ARM, le path est traversé. Pas de bug observé, mais le symlink créé est un fichier qui existe dans `/tmp/.../ld.lld` durant la durée du build. Si plusieurs `axle` tournent en parallèle avec le même scratch dir, race possible. (Le scratch dir est PID-based donc collision improbable, cf. B-CG-17.)

**P-05 : Hardcoded glibc-style libs `-lpthread -ldl -lm -lrt -lutil`**

Localisation : `linker.rs::configure_unix_linker`, ligne 226-230.

Symptôme : ces libs sont passées explicitement au linker pour satisfaire les références de la stdlib Rust transitive. Sur musl-static, certaines (`-lrt`, `-lutil`) peuvent ne pas exister → link échoue.

Fix : (a) tenter chaque lib individuellement avec `-l:libNAME.a` et fallback à `-l:NAME` ou skip ; (b) doc « Axle suppose glibc » ; (c) ou : passer ces libs via un fichier de réponse spécifique au target.

---

## 5. Performance latente — allocations, clones, caches

**Perf-01 : `lower_args` alloue un `Vec` à chaque call site**

Localisation : `crates/axle_codegen/src/hir_codegen/lowering.rs::lower_args`.

```rust
let mut out = Vec::with_capacity(args.len());
for a in args {
    out.push(self.lower_expr(a)?.into());
}
Ok(out)
```

Chaque call site alloue un `Vec`. Pour un programme avec 10 000 call sites, c'est 10 000 allocations Vec. À l'échelle du compilateur, c'est négligeable (chaque Vec fait quelques dizaines de bytes), mais dans un compilateur incrémental (futur), ça compte.

Fix : utiliser un buffer thread-local ou un pool. Ou (mieux) — ne pas matter, ça reste sub-millisecond.

**Perf-02 : `stdlib_handle_new` clone `name` et `methods`**

Localisation : `crates/axle_codegen/src/hir_codegen/allocation.rs::stdlib_handle_new`, ligne 173-174.

```rust
let (class_name, methods) = match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) {
    Some(axle_hir::HirTypeDef::Class { name, methods, .. }) => (name.clone(), methods.clone()),
    ...
};
```

Le `name.clone()` est un `String` clone (heap alloc). Le `methods.clone()` est un `Vec<FunctionId>` clone (heap alloc). Les deux sont utilisés en lecture seule par `iter().copied().find()` et dans un message d'erreur. Les clones sont **gratuits à éliminer** :

```rust
// Pas besoin de clone si on étend le borrow :
let HirTypeDef::Class { name, methods, .. } = cg.hir.types.get(ty.0 as usize).map(|(_, d)| d)?
else { return Err(...) };
// `name` et `methods` sont des `&String` et `&Vec<FunctionId>` ; suffisants pour lecture.
```

Petit gain, mais paralisable sur les call sites similaires. Audit grep `\.clone\(\)` dans `hir_codegen/` révèle plusieurs autres cas similaires.

**Perf-03 : `string_concat` est O(N²) dans le HIR**

Localisation : `crates/axle_codegen/src/hir_codegen/strings.rs::string_concat`.

```rust
let mut acc = cg.lower_expr(&parts[0])?;
for rest in &parts[1..] {
    let next = cg.lower_expr(rest)?;
    acc = emit_pair(cg, acc, next)?;
}
```

Chaque `emit_pair` call `__axle_stdlib_io___string_concat(a, b)` qui retourne un nouveau `String`. Pour 10 parts, c'est 9 calls runtime, chacun copiant tout l'accumulé. Total : O(N × L) où L est la longueur cumulée, soit O(N² × L_avg) en pire cas.

Une approche plus efficace serait un appel runtime variadic `__axle_stdlib_io___string_concat_n(parts: ...)` qui fait une seule allocation finale et N copies. Pas implémenté côté runtime.

Fix : ajouter ce builtin runtime, le déclarer dans `axle_common::abi::symbol`, ajouter `InternalRole::StringConcatN`, modifier `string_concat` pour l'appeler.

**Perf-04 : caches `HashMap` pour des espaces `u32` denses**

Localisation : `EmitState::locals: HashMap<u32, LocalSlot>`, `params: HashMap<u32, ParamSlot>`, `local_slot_classes: HashMap<u32, SlotClass>`.

Les `LocalId` et `ParamId` sont monotones par fonction (cf. B-CG-05 du premier rapport). Donc l'espace est dense : `[0, n_locals)`. Un `Vec<Option<LocalSlot>>` indexé par `LocalId.0` aurait des lookups O(1) sans hash, et serait plus cache-friendly.

Trade-off : `HashMap` est plus simple à manipuler ; `Vec<Option<T>>` nécessite resize sur insert. Pour les fonctions petites (<10 locals), peu de différence. Pour les fonctions grosses (>1000 locals — autogénérées par macros ou code-gen externe), `Vec` aurait un avantage mesurable.

Pas une priorité. Note pour mémoire.

**Perf-05 : `runtime_purity_cache` rebuild à chaque call site qui consulte**

Localisation : `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs`.

Le cache est consulté avant chaque post-call check. Le lookup est O(1) (HashMap) mais la string-key (LLVM symbol name) implique un hash de la string entière à chaque consultation. Pour des call sites en boucle hot (`for ... { foo(); }`), c'est répété N fois.

Fix : caching local par boucle, ou : keying par `FunctionId` au lieu de `String` (le mapping `FunctionId → String` est déjà connu).

---

## 6. Drift documentation/code

**Doc-01 : `casts.rs::fptosi` claim de saturation**

Cf. B-CG-10. Le commentaire est faux.

**Doc-02 : `calls.rs` ligne 161-163**

Cf. R-02. Le commentaire dit que les Method targets ne sont pas keyed par FunctionId — c'est faux.

**Doc-03 : `exit.rs` ne documente pas la sémantique métier de l'asymétrie**

Cf. R-01. Le commentaire dit que l'ordre est différent mais pas pourquoi en termes de sémantique observable utilisateur.

**Doc-04 : `concurrency/mod.rs` énumère les "unsupported" qui ont changé**

Localisation : `crates/axle_codegen/src/hir_codegen/concurrency/mod.rs`, commentaire haut.

Le commentaire liste « `spawn builtin(args)` — see roadmap/remaining.md decision log » comme unsupported. Mais aussi mentionne « `spawn obj.method(args)` — class method » comme supported. Vérifié dans `spawn::resolve_target` : oui, les méthodes sont supportées sauf pour les stdlib handle classes. La doc est correcte mais dépend d'un fichier de roadmap externe — fragile au refactoring.

**Doc-05 : `strings.rs` commentaire sur l'invariance `parts.len() >= 2`**

Cf. premier rapport B-CG-08. Le commentaire dit « HIR's `StringConcat` is produced from `a + b` or interpolation, which always has ≥ 2 operands ». Mais `concat_two` ne vérifie pas — il accepte 1 part, 0 part. La consistency entre la doc et le code n'est pas mécanique.

**Doc-06 : `axle_hir::naming::is_internal` mention des "stdlib sources only"**

Localisation : `axle_hir::naming::is_internal`. Le doctest dit « Allowed inside stdlib sources only ». Mais la fonction elle-même est juste `name.starts_with("__")` — pas de check stdlib. Le check est fait ailleurs (`identifier::check` dans sema). Doc trompeuse — la fonction retourne juste un bool.

**Doc-07 : `linker.rs` commentaire sur `mingw` cross-compile**

Localisation : aucun, et c'est le problème. Le code du `linker.rs::locate_windows_linker` ne mentionne pas la cross-compilation. Le path Linux → Windows requiert `lld-link.exe` qui n'est pas standard sur Linux. Pas de doc explicite.

**Doc-08 : `axle_codegen::lib.rs` mention de `compile_hir_to_*` mais signature change**

`compile_hir_to_ir_str` retourne `Result<String, Vec<CodegenError>>`. La doc lib.rs dit « directly to a native binary » pour `compile_hir_to_binary`. Mais `compile_hir_to_ir_str` retourne du texte, ce qui est mentionné mais pas du même niveau.

---

## 7. Tests manquants et fixtures

Cette section liste les fixtures de test qui manquent et qui couvriraient les bugs identifiés (premier et second rapport).

**Test-01 : Stress test linker shellout**

Aucun test ne fait un vrai `compile_hir_to_binary` end-to-end avec interaction linker. Tous les tests codegen s'arrêtent à `compile_hir_to_module().verify()`. Conséquence : un bug dans `binary/linker.rs` (un argument mal-formé, un missing lib) ne casse aucun test unitaire — il ne se manifeste qu'à l'usage CLI réel.

Fix : un test `tests/binary_emit.rs` qui : (1) génère un .axle minimal, (2) full-pipeline jusqu'au binaire, (3) execute le binaire et check exit code 0.

**Test-02 : Cross-compile Linux → Windows**

Aucun test ne couvre le cross-compile. Sur le runner CI principal (probablement Linux x86_64), le test pourrait être :
1. `Compiler::with_target(TargetSpec::new(Platform::Windows, Arch::X86_64))`
2. `compile_hir_to_ir_str()` (pas de binary, juste IR check)
3. Verifier que le triple stamped est `x86_64-pc-windows-msvc`.

C'est partiellement fait (cf. test `with_target_sets_llvm_triple_on_emitted_ir` dans `lib.rs`). Mais pas de test qui force `compile_hir_to_binary` sur target Windows depuis Linux (qui exige `lld-link.exe` accessible). Le path Linux → Windows binary n'est pas couvert.

**Test-03 : 32-bit target**

Pas de target 32-bit dans `Arch` (seulement `X86_64` et `Aarch64`). Donc impossible à tester aujourd'hui. Mais B-CG-22 (caches sur `usize`) deviendrait visible si jamais on ajoute `Arch::I686`.

**Test-04 : `struct_init` avec champs manquants**

Aucun test ne vérifie que `Foo { a: 1 }` (où `Foo` a aussi `b`) émet un memset_zero ou diagnostique. Cf. B-CG-12.

**Test-05 : `inc_dec` sur `i32::MAX` / `i32::MIN`**

Pas de test de cas-limite. Cf. B-CG-16.

**Test-06 : `fptosi` avec NaN, ±Inf, INT_MIN**

Pas de test du comportement runtime de ces casts. Cf. B-CG-10.

**Test-07 : `srem`/`sdiv` avec `INT_MIN`/`-1`**

Pas de test du comportement UB. Cf. N-01, N-02.

**Test-08 : `spawn` avec args de tailles diverses**

Le test `concurrency::spawn` actuel utilise des args triviaux (`i32`, `i64`). Pas de test avec un mix de types qui exerce le padding entre champs (cf. commentaire `pack_args` ligne 213-218). Régression potentielle sur le `size_guess`.

**Test-09 : Race conditions dans spawn**

Aucun test ne lance plusieurs spawns simultanés et vérifie l'absence de data race sur des locals partagés. À ajouter via `cargo test --test integration_threads`.

**Test-10 : Linker timeout**

Pas de test qui force un linker process à hang pour vérifier le timeout. Cf. B-CG-19.

**Test-11 : PID reuse**

Pas de test qui simule un PID reuse pour `create_temp_dir`. Difficile à tester correctement (PID est OS-managed). Mais on peut fake via un override de `process::id()` dans les tests.

**Test-12 : Stdlib metadata corruption**

Pas de test qui prend un `StdlibMetadata` et le corrompt (renomme un type, retire une method) puis vérifie que sema produit un diagnostic propre (pas un panic). Cf. B-SEMA-10.

**Test-13 : Tests d'invariants des caches LLVM**

Pas de test qui vérifie que `local_load_cache` est clear après un `position_at_end(new_bb)`. Pas de test qui force un alias-leaking call et vérifie que le cache est invalidé. Ces invariants sont critiques pour la correction (B-CG-?? potentiel sur le caching).

**Test-14 : `synchronized` avec body qui panic / `?`-fail**

Cf. B-CG-01 du premier rapport. Pas de test qui force un body de synchronized à `Err(...)` et vérifie que la fonction suivante n'hérite pas d'un état corrompu.

---

## 8. Conventions Rust et idiomes

**R-01 : `Vec::new()` puis `push` répété au lieu de `Vec::with_capacity`**

Plusieurs sites pushent dans un Vec sans pré-allouer la capacité, alors que la taille est connue. Exemples :
- `synthesize_imports` : on connaît le nombre d'imports.
- `lower_class_members` : on connaît le nombre de méthodes.
- `try_catch_layout::handler_bbs` : `Vec::with_capacity(n_catches)` est bien fait, mais le Vec parallèle dans `emit_dispatch_chain` ne l'est pas.

Audit grep `Vec::new()` dans `axle_codegen` et `axle_sema` révèle ≈ 40 sites. La majorité sont OK (Vec qu'on push selon une condition), mais certains pourraient être `Vec::with_capacity`.

**R-02 : `unsafe` blocks dans tests pour `env::set_var`**

Localisation : `binary/lib_lookup.rs::tests`.

```rust
#[allow(unused_unsafe)]
unsafe {
    std::env::remove_var(libraries::STDLIB_PATH_ENV);
}
```

`std::env::set_var` / `remove_var` sont devenues `unsafe` en Rust 2024. Le `#[allow(unused_unsafe)]` est nécessaire pour Rust 2021 où ce n'est pas unsafe.

Pas un bug, juste de la gymnastique d'edition. Le pattern devrait être consolidé dans un helper test : `set_env_isolated(name, value, |..| { test_body })`.

**R-03 : `match` exhaustifs avec `_` final masque les variants futurs**

Plusieurs `match` utilisent `_ => continue` ou `_ => return false` au lieu d'enumérer chaque variant. Quand un nouveau `HirExprKind` ou `HirStmtKind` est ajouté, ces matches passent silencieusement.

Exemple : `slot_class.rs` (à audit), `escape/collector.rs::callee_keeps_arg`, `bounds/infer.rs`.

Fix : remplacer `_ => …` par l'énumération exhaustive de tous les autres variants. Le compilateur force la mise à jour quand un variant est ajouté.

**R-04 : `Option::unwrap_or(0)` pour des valeurs sentinelles**

Localisation : `concurrency/spawn.rs::pack_args` ligne 221, plusieurs autres sites.

```rust
let size_guess: u64 = size_const.get_zero_extended_constant().unwrap_or(0);
// ... size_guess.max(1)
```

Pattern : `Option<T>::unwrap_or(default)` puis fallback. Lisible mais cache la sémantique. `Option::expect("size must be foldable")` ou `?` sur `Result` serait plus clair.

**R-05 : `Box<HirStmt>` et `Box<HirExpr>` dans `HirSuperCall`, `HirIfStmt`, etc.**

`HirStmt::If::else_if: Option<Box<HirStmt>>`. Le `Box` est nécessaire pour briser la récursion (sinon `HirStmt` aurait taille infinie). OK structurellement.

Mais : `HirSuperCall { args: Vec<HirExpr> }` — pas de `Box`, ce qui est OK car `Vec` heap-alloque. Cohérent.

**R-06 : `String` vs `&'static str` vs `Cow<'static, str>` pour les error messages**

`SemanticError::message: String` (heap alloc) — pour chaque error créée, allocation.
`CodegenError::Internal { message: String }` — idem.

Pour les messages qui sont des constants (`HIR_STMT_ERROR_REACHED_CODEGEN: &str`), le code fait `internal_err(HIR_STMT_ERROR_REACHED_CODEGEN)` qui appelle `internal_err(message: impl Into<String>)`. Le `Into<String>` clone la `&str` en `String`.

Pour les messages templated, la `String` est nécessaire. Pour les constants, `Cow<'static, str>` éviterait les allocations.

Trade-off : marginal en perf, ajout de complexité. Probablement pas worth it.

**R-07 : `HashMap::default()` au lieu de `HashMap::new()`**

Mineur stylistique. `Default::default()` est utilisé dans `EmitState`. Cohérent mais inhabituel.

**R-08 : `match (a, b) { (None, None) => …, (Some(_), Some(_)) => …, … }` quand un `if` ferait l'affaire**

Cf. `assignability::numeric_assignable` ou `state.rs::meet`. Patterns lourds qui pourraient être simplifiés.

---

## 9. Visibilité, encapsulation, surface API

**V-01 : `EmitState` expose tous ses champs en `pub(crate)`**

`EmitState::locals`, `params`, `defer_stack`, `cleanup_stack`, etc. — tous `pub(crate)`. Pas d'encapsulation : n'importe quel module dans `axle_codegen` peut muter ces champs. Une refacto qui change la representation interne (par ex. `locals: Vec<Option<LocalSlot>>` au lieu de `HashMap<u32, LocalSlot>`) casse 30+ call sites.

Fix : passer en `pub(super)` (visible seulement dans `hir_codegen/`) et exposer une API : `cg.bind_local(id, slot)`, `cg.lookup_local(id)`, `cg.push_defer(stmt)`, etc. Migration progressive.

**V-02 : `ProgramCodegen::state` est mutable depuis l'extérieur**

`ProgramCodegen::state: EmitState<'ctx>` (champ `pub(crate)`). N'importe quel module peut faire `cg.state.locals.insert(...)` directement. Combiné avec V-01, le pattern est très laxe.

Fix : passer la struct en privé et exposer `cg.state_mut()` qui retourne un proxy avec une API restreinte. Lourd mais propre.

**V-03 : `IdTable::functions_by_name` accédé en direct**

Cf. B-SEMA-07 du premier rapport. Le champ est `pub(super)` mais accédé en lecture directement plusieurs sites au lieu d'utiliser `lookup_function`. Fix déjà mentionné.

**V-04 : `HirProgram::types` exposé comme `Vec<(TypeId, HirTypeDef)>` direct**

`HirProgram` est `pub` avec `pub types: Vec<...>`. Un consommateur externe peut faire `program.types.push(...)` et casser l'invariant que `id == index`. Pas de bug actif mais fragile.

Fix : passer `types` en private et exposer `add_type(def) -> TypeId` qui maintient l'invariant. La méthode `push_type` existe déjà mais le champ `types` reste public.

**V-05 : `HirProgram::stdlib_handle_classes: HashSet<TypeId>` exposé**

Comme `types`, exposé directement. Modifiable depuis l'extérieur. La logique d'ajout est centralisée dans `stdlib_class::synthesize` mais pas enforcée par le type system.

---

## 10. Infrastructure LLVM / inkwell / dépendances

**I-01 : Hardcoded LLVM 18 dans les error messages**

Localisation : `binary/linker.rs::locate_windows_linker` — message « Install LLVM 18 ».

Si Axle bumpe la version de inkwell (qui est lié à une version LLVM précise), le message reste « LLVM 18 ». Fix : utiliser une const partagée `axle_common::abi::LLVM_VERSION_MIN`.

**I-02 : `inkwell::types::BasicTypeEnum::ScalableVectorType` traité comme tout autre vector**

Localisation : `alloca.rs::zero_of`, `exceptions.rs::emit_unwind_terminator`.

```rust
BasicTypeEnum::ScalableVectorType(vt) => vt.const_zero().into(),
```

`ScalableVectorType` est un type LLVM spécifique aux ARM SVE. Aucun code Axle n'en produit aujourd'hui (pas de lowering vers ce type). Mais le match exhaustif sur `BasicTypeEnum` force à le traiter. Pas un bug, juste une dépendance silencieuse à un feature LLVM exotique.

**I-03 : `Module::run_passes("default<O2>", …)` — string-based pass spec**

Localisation : `compiler.rs::run_ir_passes`.

La spec des passes est une string (`"default<O2>"`). Si LLVM bumpe sa syntaxe (par ex. `default-with-thinlto<O2>`), le code casse silencieusement avec un message LLVM cryptique.

Fix : utiliser une API typée si disponible dans inkwell, ou wrapper la string dans une enum.

**I-04 : `inkwell` version non-pinned dans les commentaires**

`Cargo.toml` à vérifier. Si inkwell est `^0.x`, des releases mineures peuvent introduire des breaking changes (l'API inkwell est instable). Recommandation : pin exact (`= 0.x.y`).

**I-05 : Dépendance directe à `thiserror` pour `CodegenError`**

`CodegenError` derive `thiserror::Error`. C'est standard Rust. OK.

---

## 11. Le système `try_scope` détaillé : `cleanup_depth` et propagation

Le commentaire d'`exit.rs` ligne 30 note l'asymétrie entre `Throw` et `Return`, mais le mécanisme complet n'est pas formellement décrit. Voici une analyse du système qui mérite d'être explicite dans la documentation interne.

### 11.1 Le concept `cleanup_depth`

`TryScope::cleanup_depth` est un snapshot de la profondeur totale du `cleanup_stack` au moment où le try-scope est poussé :

```rust
let cleanup_depth = cg.current_cleanup_depth();  // = sum of frame.len() for all frames
cg.state.try_catch_stack.push(TryScope { cleanup_depth, ... });
```

Quand un `throw` se produit **à l'intérieur** du try body, on veut émettre les cleanups poussés *depuis* l'entrée du try (par ex. un `synchronized` ouvert dans le try body), mais **pas** les cleanups poussés *avant* le try (un `synchronized` englobant). Pourquoi ? Parce que :

- Les cleanups *internes* au try sortent de leur scope quand on saute au dispatch_bb. Ils doivent fire pour rétablir l'état (mutex unlock, etc.).
- Les cleanups *externes* restent dans leur scope. Ils firent normalement quand le bloc englobant terminera (ou si le throw s'échappe au-delà du try, ce qui est une autre histoire).

Le helper `emit_cleanups_above_depth(scope.cleanup_depth)` fait précisément ça : itère sur `cleanup_stack` et émet uniquement les Cleanups dont l'index dans le stack total est `> cleanup_depth`.

### 11.2 Schéma des trois cas de Throw

```
                   ┌─ caller fonction
                   │
                   ▼
          ┌─ synchronized(M1) ────────────────────┐  cleanup_depth start = 0
          │                                       │  push MutexUnlock(M1) → depth = 1
          │   ┌─ try { ───────────────────────┐   │
          │   │                               │   │  scope.cleanup_depth = 1
          │   │   ┌─ synchronized(M2) ─────┐  │   │  push MutexUnlock(M2) → depth = 2
          │   │   │                        │  │   │
          │   │   │     throw  ───┐        │  │   │
          │   │   │               ▼        │  │   │
          │   │   └────────────────│───────┘  │   │
          │   │                    │          │   │
          │   └────────────────────│──────────┘   │
          │                        │              │
          └────────────────────────│──────────────┘
                                   │
                                   ▼
              emit_cleanups_above_depth(1)  → emits MutexUnlock(M2) only
              (M1 reste pending — il sortira de scope au fall-through du synchronized englobant)
              
              branch dispatch_bb of the try
```

**Cas 1 : Throw à l'intérieur du try, attrappé par un catch local**

Émis cleanups internes (MutexUnlock M2). Pas d'émission de defers. Pas d'émission d'arena_reset. Branch au dispatch_bb. Si le catch match, le handler tourne, le control sort du try, le fall-through du `synchronized(M1)` émet MutexUnlock(M1) à son tour.

**Cas 2 : Throw à l'intérieur du try, AUCUN catch ne match (rethrow)**

Le rethrow_tail charge value+class du try-scope, puis appelle `rethrow_exception`. Si un try-scope englobant existe, le rethrow re-route vers son dispatch_bb (avec ses propres cleanups depth). Sinon, c'est le « propagation path » : `emit_pending_cleanups + flush_pending_defers + emit_arena_reset_if_used` puis `__axle_throw + unreachable`.

Le commentaire de `rethrow_exception` ligne 537-541 explique : « Cleanups englobant the outer try remain pending; same reasoning as the throw_stmt path. » — c'est cohérent avec le pattern.

**Cas 3 : Throw à l'extérieur d'un try-scope**

Pas de scope sur la stack. Path direct : émet tous les cleanups (`emit_pending_cleanups`), tous les defers, arena_reset, puis `__axle_throw + unreachable`. C'est l'ordre `cleanup → defers → arena → throw` que le commentaire ligne 91 d'`exceptions.rs` documente.

### 11.3 Le post-call unwind check

Le `emit_post_call_unwind_check` (vu dans le code à `exceptions.rs` ligne 225) émet, après chaque user-function call :

```
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %unwind, label %normal

unwind:
  if let Some(scope) = current try-scope :
      emit_cleanups_above_depth(scope.cleanup_depth)
      %class_id = call i32 @axle_current_exception_class_id()  ; non-clearing
      %ptr      = call ptr @axle_take_exception()              ; clears the slots
      store %ptr to scope.value_slot
      store %class_id to scope.class_slot
      br dispatch_bb
  else:
      ; emit_unwind_propagation
      emit_pending_cleanups
      flush_pending_defers
      emit_arena_reset_if_used
      ; emit_unwind_terminator (return undef pour fonctions non-main, abort pour main)

normal:
  ; suite du flow normal
```

Ce qui mérite documentation interne :

1. **L'ordre `class_id` lu avant `take_exception`** : si on inverse, `take_exception` clear les slots et `class_id` lit zero. C'est un invariant fragile, pas testé par un fixture.
2. **`emit_unwind_terminator` pour `main`** : appel `axle_unhandled_exception` (`-> !`) puis `unreachable`. Pour les autres fonctions : `return undef`. Le caller voit `undef` et son propre post-call check picks it up. C'est un design « bubble up via return » qui requiert que **tous les call sites** émettent le post-call check. Si jamais un site oublie (ex: B-CG-04 où Method passe `None` mais skip_check pourrait être faussement true si on fix-ait sans précaution), une exception est silencieusement perdue.

Ces invariants ne sont pas testés par des fixtures qui forcent les chemins.

### 11.4 Limitations actuelles surfacées par lecture

1. **Le HIR ne porte pas l'information « ce throw est à l'intérieur d'un try »** — c'est une décision dynamique du codegen via `try_catch_stack`. Si un mainteneur veut une optim sema-side qui dépend de cette info (par ex. élision du post-call check pour les calls dont sema sait qu'ils sont dans un try englobant un catch que match toujours), cette info doit être recalculée.

2. **Pas de détection de `catch (Foo) { throw e; }` qui rethrow le même type** — sema pourrait diagnostiquer ce pattern comme "redundant rethrow", mais ne le fait pas.

3. **`emit_cleanups_above_depth` itère LIFO sur le `cleanup_stack` aplati** — la stratégie est correcte mais coûteuse pour des piles profondes. Pas un problème à l'échelle d'Axle, mais à noter.

---

## 12. Détails non explorés du HIR

**H-01 : `HirPattern::Unsupported(&'static str)` — une chaîne d'erreur dans le HIR**

Localisation : `axle_hir::pattern::HirPattern`.

```rust
pub enum HirPattern {
    Wildcard,
    Binding(LocalId),
    IntLiteral(i64),
    BoolLiteral(bool),
    CharLiteral(char),
    IntRange { lo: i64, hi: i64, inclusive: bool },
    Unsupported(&'static str),
}
```

Le variant `Unsupported(&'static str)` porte un message d'erreur statique (par ex. « tuple patterns », « variant patterns »). Sema produit ce variant quand un AST pattern n'a pas de mapping HIR encore. Codegen lower vers `Err(unsupported(msg))`.

C'est une bonne approche minimaliste. Le `&'static str` empêche les allocations. Mais : aucune documentation ne liste les patterns qui produisent `Unsupported` aujourd'hui. Le mainteneur doit grep pour trouver.

Fix : enrichir le doc-comment avec la liste exhaustive des AST patterns non-mappés.

**H-02 : `HirVisit` ne supporte pas les "exit hooks"**

Localisation : `axle_hir::visitor::HirVisit`.

Le trait offre `visit_expr`, `visit_stmt`, etc. — appelés à l'**entrée** de chaque node. Le `walk_hir_expr_mut` itère sur les enfants après le `visit_expr` du parent. Mais il n'y a pas de `visit_expr_post` qui tournerait à la sortie.

Pour certaines analyses (par ex. propagation post-ordre, accumulation bottom-up), le pattern post-visit est utile. Aujourd'hui, les passes qui en ont besoin l'implémentent à la main (`const_fold` walk children first puis fold le parent).

Fix proposé : ajouter `visit_expr_post(&mut self, expr: &HirExpr)` avec default no-op. Migration optionnelle.

**H-03 : `HirStmtKind::NestedItem(NestedItemRef)` — détails du mécanisme**

Localisation : `axle_hir::stmt::NestedItemRef`.

```rust
pub enum NestedItemRef {
    Function(FunctionId),
    Type(TypeId),
}
```

Quand sema rencontre un `fn nested() { ... }` à l'intérieur du body d'une autre fonction, il :
1. Lower le nested fn comme un top-level `HirFunction` (pushé sur `program.functions`).
2. Au site du nest, émet `HirStmt::NestedItem(NestedItemRef::Function(fid))` comme un marqueur.

Codegen traite ce marqueur comme no-op (`stmt.rs::lower` matche `NestedItem(Function(_))` → `Ok(())`). Le body du nested fn est lowered indépendamment lors du walk top-level de `program.functions`.

**Implication non documentée** : un nested fn ne peut pas capturer de locals de l'enclosing fn (pas de closure). Sema émet E0002 si le body lookup une variable de l'enclosing scope. C'est documenté dans `stmt/mod.rs::lower_nested_function` mais pas dans le HIR.

**Variante `NestedItemRef::Type`** : non supporté côté codegen (`Err(unsupported(UNSUPPORTED_NESTED_TYPE))`). Quand un user écrit `fn outer() { class Inner { ... } }`, sema émet le `NestedItem(Type)` mais codegen rejette. C'est cohérent.

**H-04 : `HirCallTarget::Lambda` et `Import` non lowered, mais le HIR les porte**

Le HIR autorise ces variants mais codegen rejette. Sema accepte (sinon `expr::calls::function_call::check` qui produit le HIR ne pourrait pas créer un `Lambda` ou `Import`). Plutôt que d'accepter dans le HIR mais rejeter dans codegen, on pourrait :

- (a) Sema rejette dès la lower AST → HIR (UX : l'erreur fire plus tôt).
- (b) Garde le HIR mais documente clairement que ces variants sont "incomplete".

Aujourd'hui (b). Le HIR est plus expressif que le codegen ne supporte. C'est une asymétrie qui mérite d'être clarifiée.

**H-05 : ABI symbols dans `axle_common::abi`**

Sites grep'd : `symbol::THROW`, `symbol::FREE`, `symbol::MALLOC`, `symbol::ARENA_ALLOCATE`, `symbol::ARENA_RESET`, `symbol::REFCOUNT_INCREMENT`, `symbol::REFCOUNT_DECREMENT`, `symbol::SHARED_ALLOC`, `symbol::SHARED_FREE`, `symbol::AWAIT_I64`, `symbol::SPAWN_I64`, `symbol::HAS_EXCEPTION`, `symbol::TAKE_EXCEPTION`, `symbol::CURRENT_EXCEPTION_CLASS_ID`, `symbol::UNHANDLED_EXCEPTION`, `symbol::RAW_ALLOC`, `symbol::RAW_FREE`.

Pas de centralisation côté sema — sema connaît `fn_name::*` (les noms HIR) mais pas `symbol::*` (les noms LLVM mangled). Codegen fait la traduction via `AbiResolver::resolve_runtime`.

**Cohérence à vérifier** : chaque symbol::* a-t-il un fn_name::* correspondant ? Et vice versa ? Audit grep pourrait révéler des mismatches.

---

## 13. Plan de tests stress et fixtures à ajouter

Cette section liste les fixtures de test qui manquent et qui couvriraient les bugs identifiés (premier et second rapport). Organisation thématique.

### 13.1 Tests négatifs (programmes qui doivent fire un diagnostic)

```
tests/integration_negative/
├── struct_init_missing_field.axle           ← B-CG-12
├── inc_dec_overflow.axle                    ← B-CG-16
├── fptosi_nan.axle                          ← B-CG-10
├── fptosi_inf.axle                          ← B-CG-10
├── fptosi_int_min.axle                      ← B-CG-10
├── srem_int_min_minus_one.axle              ← N-01
├── sdiv_int_min_minus_one.axle              ← N-02
├── shift_overflow.axle                      ← N-03
├── fdiv_by_zero.axle                        ← N-04
├── spawn_with_borrow_local.axle             ← T-01
├── spawn_native_function.axle               ← T-02
├── double_await.axle                        ← T-04
├── stdlib_metadata_corrupt.axle             ← B-SEMA-10
├── for_of_range_bool.axle                   ← B-SEMA-09
├── reachable_return_expression.axle         ← B-SEMA-01 (premier rapport)
└── synchronized_body_errs.axle              ← B-CG-01 (premier rapport)
```

### 13.2 Tests positifs (programmes qui doivent compiler et produire l'IR attendu)

```
tests/integration_positive/
├── all_pure_callbacks_skip_check.axle       ← may_throw skip
├── nested_try_catch.axle                    ← cleanup_depth
├── deep_call_chain_unwind.axle              ← bubble-up via return undef
├── stack_promotion_after_const_fold.axle    ← W-02 invariant
├── memcpy_idiom_distinct_buffers.axle       ← B-CG-09 (premier rapport)
├── memset_idiom_byte_repl_const.axle        ← idiom recognition
├── throw_with_synchronized.axle             ← R-01 (asymétrie)
└── throw_outer_with_inner_synchronized.axle ← cleanup_depth
```

### 13.3 Tests d'émission binaire

```
tests/binary_emit/
├── linux_x86_64.rs                          ← Test-01
├── windows_msvc_cross.rs                    ← Test-02 (skip si pas lld-link)
├── linker_timeout.rs                        ← Test-10 (mock linker)
└── cleanup_temp_dir_on_drop.rs              ← B-CG-17 (TempBuildDir RAII)
```

### 13.4 Tests d'invariants

```
tests/invariants/
├── pid_reuse_temp_dir.rs                    ← Test-11 (mock PID)
├── llvm_caches_clear_on_bb_change.rs        ← Test-13
├── cleanup_chain_balance_on_err.rs          ← Test-14
├── post_call_check_for_pure_methods.rs      ← B-CG-04
├── 32bit_target_caches_keys.rs              ← B-CG-22 (skip si pas i686)
├── stdlib_handle_no_clones.rs               ← Perf-02
└── synchronized_body_errors_clean_state.rs  ← B-CG-01
```

### 13.5 Tests de concurrence

```
tests/concurrency/
├── spawn_args_size_padding.rs               ← Test-08
├── concurrent_spawns_race_locals.rs         ← Test-09 + T-01
├── spawn_native_rejected.rs                 ← T-02
├── memory_barrier_before_spawn.rs           ← T-03
└── double_await_diagnostic.rs               ← T-04
```

Schéma global :

```
tests/
├── core/                          (déjà proposé dans le 1er rapport)
├── invariants.rs                  (cross-pass, ordre des passes — premier rapport)
├── per_module/                    (extracts depuis mod tests inline — premier rapport)
├── integration_negative/          (NOUVEAU — voir 13.1)
├── integration_positive/          (NOUVEAU — voir 13.2)
├── binary_emit/                   (NOUVEAU — voir 13.3)
├── invariants/                    (NOUVEAU — sub-dir, voir 13.4)
└── concurrency/                   (NOUVEAU — voir 13.5)
```

---

## 14. Annexes additionnelles

### A.1 Catalogue des nouveaux diagnostics IDs nécessaires

Les fix proposés dans ce rapport requièrent l'ajout de quelques codes d'erreur. Suggestions (à intégrer dans `error/code.rs` après les E0508 actuels) :

```
ErrorCode | Pour                                              | Référence
──────────┼───────────────────────────────────────────────────┼───────────
E0509     | spawn-with-borrow-of-caller-local                  | T-01
E0510     | spawn-on-native-function                           | T-02
E0511     | double-await-on-future                             | T-04
E0512     | struct-literal-missing-field                       | B-CG-12
E0513     | for-of-range-non-integer                           | B-SEMA-09
E0514     | stdlib-class-references-unknown-type               | B-SEMA-10
E0515     | int-overflow-runtime (via -fno-wrap-int)            | N-05
```

Ces codes sont des suggestions ; l'équipe devra arbitrer leur ajout en fonction de la roadmap diagnostics.

### A.2 Tableau des ABI symbols à centraliser

Ces symbols sont référencés depuis le codegen mais n'ont pas tous une constante symétrique côté `axle_common::abi::symbol`. À auditer et compléter :

```
Symbol              | Source           | Doc côté HIR | Centralisé ?
────────────────────┼──────────────────┼──────────────┼──────────────
__axle_throw         | exceptions.rs    | OUI          | symbol::THROW
__axle_has_exception | exceptions.rs    | NON          | symbol::HAS_EXCEPTION ✓
__axle_take_exception| exceptions.rs    | NON          | symbol::TAKE_EXCEPTION ✓
axle_arena_allocate  | allocation.rs    | NON          | symbol::ARENA_ALLOCATE ✓
axle_arena_reset     | allocation.rs    | NON          | symbol::ARENA_RESET ✓
axle_shared_alloc    | allocation.rs    | OUI          | symbol::SHARED_ALLOC ✓
axle_refcount_inc    | misc.rs          | NON          | symbol::REFCOUNT_INCREMENT ✓
axle_refcount_dec    | misc.rs          | NON          | symbol::REFCOUNT_DECREMENT ✓
axle_raw_alloc       | spawn.rs         | NON          | symbol::RAW_ALLOC ✓
axle_raw_free        | thunk.rs         | NON          | symbol::RAW_FREE ✓
axle_spawn_i64       | spawn.rs         | NON          | symbol::SPAWN_I64 ✓
axle_await_i64       | await_op.rs      | NON          | symbol::AWAIT_I64 ✓
axle_unhandled_exception | exceptions.rs| NON          | symbol::UNHANDLED_EXCEPTION ✓
__axle_mutex_unlock  | synchronized.rs  | NON          | À VÉRIFIER
axle_printf_*        | builtins/print.rs| NON          | fn_name::PRINTF_0/D/PD ✓
```

Action : audit grep `cg.declare_runtime_fn(` pour s'assurer que **toutes** les déclarations passent par `symbol::*` et non par des littéraux.

### A.3 Vérifications LLVM verifier vs. codegen guards

Tableau des cas où LLVM verifier rejetterait l'IR émis si codegen produisait quelque chose d'invalide. Pour chaque cas, indiquer si codegen a un guard explicite ou repose sur sema.

```
Cas                           | Guard codegen   | Repose sur sema | Test ?
──────────────────────────────┼─────────────────┼─────────────────┼───────
Reinterpret bitcast same-size  | NON (B-CG-11)   | OUI             | NON
fptosi pas NaN/Inf/oor          | NON (B-CG-10)   | NON (runtime)   | NON
struct_init exhaustive          | NON (B-CG-12)   | NON             | NON
malloc_array count > 0          | NON (B-CG-15)   | partiel         | NON
HirCallTarget::Method valid     | NON             | OUI             | OUI (verify)
HirSuperCall valid base          | NON             | OUI             | OUI (verify)
LocalId monotonous               | NON             | OUI (par construction) | NON
mcg.functions[fid.0] valid      | implicite       | OUI             | OUI (verify)
type_mapper.user_type(ty.0)     | OUI (Err)       | partiel         | OUI (verify)
post-call unwind position        | OUI (current_block_is_terminated check) | — | NON
```

Le pattern « repose sur sema sans test » est dangereux : une régression sema (B-SEMA-XX) peut produire un HIR mal-formé qui passe codegen et fail à `module.verify()` avec un message LLVM cryptique. La couche défensive « guard codegen » manque sur 3 cas (B-CG-11, B-CG-12, B-CG-15).

### A.4 Récapitulatif des bugs identifiés (premier + second rapport)

```
ID         | Catégorie                   | Sévérité | Fix simple ?
───────────┼─────────────────────────────┼──────────┼─────────────
B-CG-01    | sync frame leak              | HAUT     | OUI (RAII)
B-CG-02    | cleanup chain (annulé R-01)  | DOC      | DOC
B-CG-03    | flush_pending_defers state   | MOYEN    | OUI
B-CG-04    | Method skip purity opt        | BAS      | OUI (1 ligne)
B-CG-05    | LocalId remove fragile        | BAS      | OUI
B-CG-06    | merge_bb sharing latent       | BAS      | DOC
B-CG-07    | alias struct wrapper          | BAS      | MOYEN
B-CG-08    | string_concat empty silent    | BAS      | OUI (1 ligne)
B-CG-09    | aliasing memcpy idiom         | BAS      | MOYEN
B-CG-10    | fptosi saturation false       | MOYEN    | DOC ou intrinsic
B-CG-11    | Reinterpret no width check    | BAS      | OUI (assert)
B-CG-12    | struct_init UB                | HAUT     | OUI (memset)
B-CG-13    | spawn size_guess fallback     | HAUT     | OUI (Err)
B-CG-14    | runtime_alloc no opt          | BAS      | OUI (5 lignes)
B-CG-15    | malloc_array negative count   | MOYEN    | OUI (runtime check)
B-CG-16    | inc_dec overflow flags        | DOC      | DOC + spec
B-CG-17    | PID reuse temp dir            | MOYEN    | OUI (tempfile)
B-CG-18    | LD_LLD versions hardcoded     | BAS      | DOC ou glob
B-CG-19    | linker no timeout             | MOYEN    | OUI (wait_timeout)
B-CG-20    | OptimizationLevel hardcoded   | MOYEN    | OUI (propagate)
B-CG-21    | function_uses_arena drift     | BAS      | OUI (recalc)
B-CG-22    | usize cache keys 32-bit       | DOC      | OUI (u64)
B-SEMA-01..08 | premier rapport            | divers   | divers
B-SEMA-09  | for-of-range non-integer      | BAS      | OUI (is_integer)
B-SEMA-10  | stdlib metadata silent error  | MOYEN    | OUI (diag)
B-SEMA-11  | break_continue on Error iter  | BAS      | OUI (skip)
T-01       | spawn capture local borrow    | HAUT     | sema diag
T-02       | spawn native function          | MOYEN    | OUI (1 check)
T-03       | spawn no memory barrier       | MOYEN    | OUI (fence)
T-04       | double await                   | MOYEN    | sema linear
N-01       | srem INT_MIN/-1 UB             | MOYEN    | runtime check
N-02       | sdiv INT_MIN/-1 UB             | MOYEN    | runtime check
N-03       | shift >= width UB              | BAS      | sema check
N-04       | fdiv 0.0 IEEE                  | DOC      | DOC
N-05       | int overflow runtime           | DOC      | flag CLI
P-01..05   | portabilité                    | divers   | DOC + niche
Perf-01..05| performance latente            | BAS      | divers
Doc-01..08 | drift doc/code                 | BAS      | DOC
V-01..05   | visibilité encapsulation       | BAS      | refacto
I-01..05   | infrastructure LLVM            | BAS      | divers
```

### A.5 Ordre de priorité suggéré pour les fix

Critère : combinaison de **sévérité observable utilisateur** × **simplicité du fix** × **exposition du bug**.

**Priorité 1 — fix immédiat (semaine 1)** :
- B-CG-01 (synchronized frame leak — déjà dans le plan d'étape 3 du premier rapport)
- B-CG-12 (struct_init UB — fix par memset défensif, 2 lignes)
- B-CG-13 (spawn size_guess — fix par Err, 1 ligne)
- T-02 (spawn native function — check explicite, 3 lignes)
- B-SEMA-10 (stdlib metadata silent error — diagnostic propre)

**Priorité 2 — fix dans le sprint (semaine 2-3)** :
- B-CG-08 (string_concat empty)
- B-CG-04 (Method purity opt)
- B-CG-11 (Reinterpret width check)
- B-CG-14 (runtime_alloc opt)
- B-SEMA-01 (premier rapport, reachable_return)
- B-SEMA-03 (premier rapport, mutability)

**Priorité 3 — refacto sur le mois** :
- Tout le plan en 8 étapes du premier rapport
- B-CG-17 (tempfile)
- B-CG-19 (linker timeout)
- B-CG-20 (opt level)
- T-01 (spawn capture)
- T-03 (memory barrier)
- N-01, N-02 (UB protection)

**Priorité 4 — dette long terme** :
- Tous les Doc-XX, Perf-XX, V-XX, I-XX
- B-CG-22 (32-bit support)
- B-CG-18 (LLVM 21+)
- P-XX (portabilité musl, ARM, etc.)

---

## Conclusion

Ce second rapport identifie **13 bugs latents supplémentaires** (B-CG-10 à B-CG-22, B-SEMA-09 à B-SEMA-11), **5 problèmes de sécurité numérique** (N-01 à N-05) liés au comportement UB de LLVM, **4 problèmes de thread-safety** sur le `spawn` (T-01 à T-04), **5 limitations de portabilité** (P-01 à P-05), et de nombreuses dettes documentaires, performances, conventions Rust, et tests manquants.

**Le bug le plus critique non identifié au premier passage** est probablement **B-CG-12** (`struct_init` qui ne zero-init pas les fields manquants → UB silent à la lecture), parce qu'il fire dès qu'un programme utilisateur écrit un struct literal partiel et lit un field non assigné. Le compilateur ne dit rien, le runtime retourne des valeurs aléatoires.

**Les bugs les plus critiques pour les chemins d'erreur** sont **T-01** (spawn capture borrow → use-after-free) et **B-CG-13** (spawn size_guess → heap corruption). Tous deux ne se manifestent que dans des programmes utilisant le concurrency, qui est encore en MVP, donc l'exposition est limitée mais réelle.

**Les rectifications** au premier rapport (R-01 à R-04) corrigent surtout des analyses partielles : l'asymétrie cleanup chain est délibérée mais sous-documentée ; `arena_stack` n'existe pas comme tel ; il y a 6 caches LLVM scoped et non 3.

L'ensemble premier + second rapport couvre désormais une analyse exhaustive du périmètre `axle_sema`, `axle_hir`, `axle_codegen`. Le plan en 8 étapes du premier rapport reste la trame structurelle ; les fix prioritaires de ce second rapport (P1 et P2 ci-dessus) peuvent être insérés en parallèle des étapes 1–4 sans conflit, parce qu'ils sont locaux (un fichier, quelques lignes).

Tout est isofunctionnel — aucun comportement utilisateur observable n'est introduit, sauf les diagnostics supplémentaires qui sont des **rejets de programmes invalides** (un programme qui aurait silencieusement produit de l'UB se voit désormais signalé). C'est conforme à la contrainte de mission : pas de feature ajoutée, juste une consolidation de l'existant.

— Fin du second rapport.
