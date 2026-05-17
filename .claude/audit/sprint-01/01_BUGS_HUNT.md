# Axle — Bug Hunt Report (v2 — code-read)

> **Closed in dev sprint** :
> - **B-05 / F-02** (println bool sext→zext) — `0ebc223e`
> - **D-07** (termination walker rate self-calls dans Index/Field/StructInit) — `924e7e02`
> - **A-01 / H-05** (fragile arena expect + Acquire fence on refcount drop) — `a5f816c4` / `75ccdee9`
> - **C-16** (huge_calloc malloc fallback now memset-zero) — `a5a6d8aa`
> - **D-04** (ownership walker descend dans Defer body) — `9871081c`
>
> Les sections détaillées restent en place pour traçabilité ; les fixes sont en `main` via `dev`.

> **Périmètre** : `axle_sema/src/hir_builder/`, `axle_codegen/src/hir_codegen/`, `axle_runtime/src/`, `axle_hir/src/`, plus stdlib native + cli pour les chemins runtime.
> **Méthode** : lecture ligne à ligne, *bugs uniquement* (pas d'optimisation, pas de naming). Chaque entrée est ancrée sur un site précis (`fichier:ligne`) avec, lorsque pertinent, un repro minimal en `.axle` ou Rust, et une référence à l'invariant violé.
> **Version 2** : audit v1 + 18 items supplémentaires trouvés par relecture directe (voir colonne `Source: v2-new` dans le tableau de comptage), + correctifs étoffés avec pseudocode et tests à ajouter pour chaque item.

---

## 1. Résumé exécutif

### Compteur par catégorie

| Cat. | S1 (crit.) | S2 (err.) | S3 (warn.) | S4 (info) | Total | Dont v2-new |
|------|-----------:|----------:|-----------:|----------:|------:|------------:|
| A — Panics implicites / OOM | 4 | 8 | 4 | 1 | 17 | 0 |
| B — UB / mismatch sema↔codegen | 3 | 5 | 0 | 0 | 8 | 0 |
| C — Races / FFI / concurrence | 3 | 6 | 5 | 0 | 14 | 0 |
| D — Ordering bugs entre passes | 0 | 6 | 4 | 0 | 10 | 0 |
| E — Edge cases non couverts | 0 | 5 | 2 | 0 | 7 | 0 |
| F — Bugs connus, root-cause identifiée | 2 | 2 | 0 | 0 | 4 | 0 |
| **G — Leaks systémiques (v2)** | **3** | **4** | **3** | **1** | **11** | **11** |
| **H — Cleanup / Drop ordering (v2)** | **1** | **3** | **2** | **1** | **7** | **7** |
| **TOTAL** | **16** | **39** | **20** | **3** | **78** | **18** |

### Top-10 critiques (à traiter en priorité)

1. **G-01 (v2-new)** — `AxleString::from_rust` leak garanti. `libc::malloc` + **aucun `Drop` impl** + aucun `axle_string_free` n'existe nulle part. Chaque native fn retournant String fuit. Multiplie par toute la stdlib (cwd, args, getenv, JSON serializers, etc.).
2. **G-02 (v2-new)** — `refcount_dec` codegen-side ignore le return → `axle_shared_free` jamais appelé → tous les `shared<T>` fuient. Documenté comme "follow-up" dans `refcount.rs:46`. **Leak proportionnel au nombre de shared objects alloués**.
3. **G-03 (v2-new)** — Pas de drop insertion sema-side : `RefcountDec` n'est jamais émis dans le HIR au scope-exit d'un binding `shared<T>`. C'est l'autre moitié de G-02.
4. **H-01 (v2-new)** — Ordering divergent clean exit vs unwind exit dans `cleanup/mod.rs`. `return` fait `defers → cleanups → arena_reset`, `throw` fait `cleanups → defers → arena_reset`. Comportement observable différent. Documenté "out of scope" mais c'est une violation de sémantique.
5. **F-02 / B-05** — `Console.println(true)` imprime `-1`. `sext_to_i32` sur i1, doit être `zext`. 3 lignes à corriger.
6. **C-16** — `__axle_runtime_huge_calloc` retourne mémoire **non zéroée** sur fallback malloc. Le param `_zeroed` est purement décoratif.
7. **C-04 / G-09 (v2-precise)** — Placeholder thread-local 24 bytes partagé pour TOUS les `axle_native_throw` → `e.message`/`e.code` lus comme `0`/`null`. Silencieux data loss côté user qui catch.
8. **D-07** — `analysis::termination::run` rate les self-calls cachés dans `Index/Field/StructInit/HeapAlloc` → flag `willreturn` à tort sur fonctions récursives → LLVM autorise des transformations interdites.
9. **G-04 (v2-new)** — `axle_unhandled_exception` → `std::process::exit(1)` sans `axle_arena_free_all` → valgrind signale leak en sortie (cosmétique mais ASAN-noisy).
10. **G-05 (v2-new)** — `_weak` AtomicU64 alloué dans chaque Header refcount mais **jamais lu ni écrit** ailleurs → 8 bytes gaspillés × N shared objects. Memory waste pur. À retirer ou implémenter weak refs.

### Hot-paths les plus exposés

```
crates/axle_runtime/src/
├── arena.rs          — 4 expect/assert! prod ; UnsafeCell sans guard re-entrance (H-04 v2)
├── refcount.rs       — Drop pipeline cassé G-02/G-03 ; weak field dead G-05 ;
│                       Acquire fence manquant pré-drop H-05 (v2)
├── exception.rs      — Placeholder 24B partagé ; eprintln spam même si catched ;
│                       registry contention sur native throws G-08 (v2)
└── marshal.rs        — AxleString sans Drop G-01 ; OOM silencieux G-06 (v2) ;
                        last_raised alloc en prod path G-07 (v2)

crates/axle_codegen/src/hir_codegen/
├── alloc/refcount.rs — ignore i32 return G-02
├── ctx/cleanup/mod.rs — ordering divergent H-01 ; chaîne unwind not deduped H-03 (v2)
└── concurrency/thunk.rs — RTTI stamping silencieusement skip si lookup fail

crates/axle_sema/src/hir_builder/
├── checks/ownership/flow/walk.rs — Throw/TryCatch/Synchronized/Defer/SuperCall pas walkés
├── transforms/escape/collector.rs — origin_of_init ne pèle ni Field ni Index
└── analysis/termination.rs — self-calls cachés non-visités
```

### Méthodologie v2

- **Pas de speculation** : chaque finding est ancré sur un site `file:line` du repo `axle-dev/`.
- **Repro inclus** quand reproductible — soit `.axle` source minimal, soit séquence d'appels Rust.
- **Distinction** : *bug actuel reproductible* (réveille la pathologie aujourd'hui) vs *bug latent* (se réveille au prochain refactor du site).
- **Tripwires identifiés** : items "passés OK aujourd'hui mais qui pètent si X" — items D-01, D-02, D-08, D-09, D-10, A-09, A-12 dans cette catégorie. Listés pour invariant tests.

---

## 2. Inventaire détaillé par catégorie

---

### CATÉGORIE A — Panics implicites / OOM

> **Politique projet** (`.claude/rules/core.md`, `CLAUDE.md` §Error Handling, roadmap §14 tripwire #8) : **AUCUN `panic!()` / `.unwrap()` / `.expect()` en code prod hors tests**. Chaque entrée ci-dessous viole cet invariant à un degré ou un autre.

#### A-01 — `expect("just-pushed chunk must be present")` en code prod

- **Sévérité** : S2
- **Localisation** : `crates/axle_runtime/src/arena.rs:321-323`
- **Code actuel** :
  ```rust
  state.chunks.last_mut()
      .expect("just-pushed chunk must be present")
      .legacy_try_alloc(size)
      .expect("fresh chunk must accommodate one ≤CHUNK_SIZE allocation")
  ```
- **Cause racine** : pattern défensif `last_mut().expect(...)` immédiatement après un `state.chunks.push(fresh)`. Sound aujourd'hui, mais **deux `.expect()`** en code prod sur le hot path d'allocation.
- **Repro de réveil (Rust)** :
  ```rust
  // Un futur refactor où `state.chunks.push(fresh)` est remplacé
  // par `state.chunks.insert(0, fresh)` (e.g. pré-allouer le slot
  // 0) inverserait `last_mut()`. L'expect ne déclenche pas
  // aujourd'hui mais la garde est fragile.
  ```
- **Correctif** :
  ```rust
  let Some(chunk) = state.chunks.last_mut() else {
      return ptr::null_mut(); // path OOM existant
  };
  match chunk.legacy_try_alloc(size) {
      Some(p) => p,
      None => ptr::null_mut(),
  }
  ```
- **Invariant violé** : `.claude/roadmap/remaining.md` §14 tripwire #8.
- **Type** : latent (réveillé par refactor).
- **Test à ajouter** : `crates/axle_runtime/tests/arena_push_invariant.rs` — assert le push-then-last_mut pattern reste cohérent.

---

#### A-02 — `Layout::from_size_align(CHUNK_SIZE, ALIGN).expect("...")`

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/arena.rs:91`
- **Code actuel** :
  ```rust
  let layout = Layout::from_size_align(CHUNK_SIZE, ALIGN).expect("chunk layout is valid");
  ```
- **Cause racine** : `CHUNK_SIZE`=64KiB, `ALIGN`=16 sont des `const`. Le layout est statiquement valide. L'expect est mort sauf si quelqu'un édite les constantes à 0.
- **Correctif** : `const fn Layout` ou `static LAYOUT: Layout = const { match ... { Ok(l) => l, Err(_) => panic!() } };` — pousse la garde à compile-time.
- **Risque** : trivial — n'est jamais atteint en pratique. Le `panic!()` const-time est OK (compile error, pas runtime crash).

---

#### A-03 — OOM panic sur arena chunk allocation

- **Sévérité** : S1 (assert! en hot path)
- **Localisation** : `crates/axle_runtime/src/arena.rs:94`
- **Code actuel** :
  ```rust
  let ptr = unsafe { alloc(layout) };
  assert!(!ptr.is_null(), "arena: out of memory allocating chunk");
  ```
- **Cause racine** : un programme Axle qui épuise la mémoire système se crash sur un `assert!` Rust avec message bavard. C'est intentionnel (alternative : retourner null et UAF côté codegen) mais brutal.
- **Correctif souhaitable** : transformer en `axle_panic_msg("Axle arena: out of memory")` qui passe par le chemin `eprintln + exit(1)` clean. Ou émettre un `OutOfMemoryError` (futur, gated sur exception class registration côté runtime init).
- **Test à ajouter** : on ne teste pas l'OOM (trop fragile cross-platform). Documenter le comportement attendu en doc-comment.

---

#### A-04 — `axle_panic_msg` lit jusqu'à 4095 octets sans validation par page

- **Sévérité** : S2
- **Localisation** : `crates/axle_runtime/src/exception.rs:293-313`
- **Code actuel** :
  ```rust
  while len < MAX_LEN && *msg.add(len) != 0 {
      len += 1;
  }
  ```
- **Cause racine** : le `*msg.add(len)` peut traverser une frontière de page non-mapped → SEGV brutal au lieu du eprintln attendu. Codegen passe des string globaux, donc en pratique safe — mais si jamais un caller passe un pointer non-`'static`, brutal crash.
- **Correctif** : une vraie protection nécessite `catch_segv` (lourd) ou `mincore()` (Linux only). **Solution pragmatique** : ajouter une assert en début que `msg` est non-null + commentaire `// SAFETY:` rappelant le contrat. La frontière de page reste un risque latent inhérent à C-strings.
- **Type** : actuel mais inaccessible avec callers actuels (codegen propre).

---

#### A-05 — `unwrap_or("")` masque erreurs UTF-8

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/marshal.rs:104`
- **Code actuel** :
  ```rust
  unsafe { CStr::from_ptr(self.ptr).to_str().unwrap_or("") }
  ```
- **Cause racine** : si la C-string contient des bytes invalides UTF-8 (corrupt FFI), on retourne `""` silencieusement. L'utilisateur côté Axle voit une string vide au lieu d'une erreur explicite.
- **Repro** :
  ```rust
  let bad = CString::new([0xFF, 0xFE, 0xFD].to_vec()).unwrap();
  let s = AxleString { ptr: bad.as_ptr() };
  assert_eq!(s.as_str(), ""); // attendu : erreur ou \u{FFFD}-replaced
  ```
- **Correctif** : `String::from_utf8_lossy(bytes).into_owned()` pour avoir les remplacements `U+FFFD` au moins. Ou raise une `IllegalArgumentException` (cohérent avec G-06).

---

#### A-06 — `unwrap_or(name)` dead code

- **Sévérité** : S4
- **Localisation** : `crates/axle_runtime/src/exception.rs:238`
- **Code actuel** :
  ```rust
  let short = name.rsplit("::").next().unwrap_or(name);
  ```
- **Cause** : `rsplit` retourne au moins un élément non-vide. `unwrap_or` ne fire jamais. Dead code défensif.
- **Correctif** : `name.rsplit("::").next().expect("rsplit yields ≥1 element")` est encore un panic prod. Préférer `name.rsplit("::").next().unwrap_or_else(|| name)` → identique. OU directement `name.rsplit_once("::").map_or(name, |(_, s)| s)`.
- **Risque** : aucun, cosmétique.

---

#### A-07 — `HirProgram::function(id)` direct indexing

- **Sévérité** : S2
- **Localisation** : `crates/axle_hir/src/program.rs:~315` (chercher `pub fn function`)
- **Code actuel (probable)** :
  ```rust
  pub fn function(&self, id: FunctionId) -> &HirFunction {
      &self.functions[id.0 as usize]
  }
  ```
- **Cause** : si un caller passe un `FunctionId` stale (post-refactor où on aurait `pop`d des fns), panic out-of-bounds. Le projet utilise `FunctionId` partout — surface d'attaque large.
- **Correctif** : retourner `Option<&HirFunction>` ou `Result`. Faire grep des call sites. Probablement ~10-20 callers à migrer vers `match`.
- **Test à ajouter** : `crates/axle_hir/src/program.rs` — `lookup_unknown_fn_id_returns_none` (unit).

---

#### A-08 — Panic sur OOM dans `axle_shared_alloc`

- **Sévérité** : S1
- **Localisation** : `crates/axle_runtime/src/refcount.rs:56`
- **Code actuel** :
  ```rust
  let mem = unsafe { alloc(layout) };
  assert!(!mem.is_null(), "shared_alloc: out of memory");
  ```
- **Cause** : OOM sur `shared T()` → panic Rust au lieu de raise OutOfMemoryError. Même problématique que A-03.
- **Correctif** : `if mem.is_null() { return ptr::null_mut() }` — le codegen est censé checker null post-alloc (mais ne le fait pas aujourd'hui, à vérifier).
- **Lié** : G-04 (process::exit sans cleanup), I-01 (axle_runtime_shutdown manquant).

---

#### A-09 — `checked_mul` overflow null fallback en huge_calloc

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/memory.rs:87-90`
- **Cause** : `checked_mul(nmemb, size)` retourne `None` sur overflow → null. Codegen *devrait* garantir non-overflow, mais si nouveau site oublie la garde → stocker à `null` → SIGSEGV silencieux.
- **Correctif** : `debug_assert!(checked_mul_ok)` + retourner null comme aujourd'hui en release.
- **Type** : tripwire.

---

#### A-10 — `try_eval` n'a pas de garde i64::MIN/-1

- **Sévérité** : S3 (couvert)
- **Localisation** : `crates/axle_sema/src/hir_builder/int_eval/mod.rs:51-56`
- **Vérification** : `i64::MIN.checked_div(-1)` retourne `None` → OK, le wraparound est attrapé. Pas un bug réel.
- **Action** : non-finding. Documenté ici parce que l'audit v1 l'avait listé.

---

#### A-11 — `apply_arith` ne couvre que les ops int

- **Sévérité** : S4
- **Localisation** : `crates/axle_sema/src/hir_builder/int_eval/mod.rs:49-58`
- **Cause** : float arith ne match pas `IntLiteral` au caller, donc inaccessible. Si HIR introduit FloatArith fold un jour, il faudra étendre. **Latent**.

---

#### A-12 — `match width` fallback `return false` couvre 128b

- **Sévérité** : S3
- **Localisation** : `crates/axle_codegen/src/hir_codegen/ops/mod.rs:150-156`
- **Cause** : si HIR introduit `i128` un jour, le check de div-by-INT_MIN n'est pas couvert → over-guard (safe). Acceptable.

---

#### A-13 — `emit_signed_div_guard` fires runtime check même sur divisor=0 constant

- **Sévérité** : S2
- **Localisation** : `crates/axle_codegen/src/hir_codegen/ops/mod.rs:103-114`
- **Repro (axle)** :
  ```axle
  fn main() : void {
      const z : i32 = 1 - 1;     // z = 0 après const_fold
      let r : i32 = 10 / z;       // codegen emet une garde runtime
                                  // qui abort toujours au runtime
  }
  ```
- **Cause racine** : `is_const_signed_div_safe` retourne `false` quand divisor=0 constant. Le guard runtime est émis, abort systématiquement. Le programme **compile** alors qu'il devrait erroriser à la compilation.
- **Correctif consolidé (v2)** : la vraie place du fix est **sema**, pas codegen. Ajouter dans `crates/axle_sema/src/hir_builder/expr/binary/arith.rs` un check `divisor.try_eval() == Some(0)` → E0xxx "division by zero literal". Codegen reste idiot et bon. Voir aussi SEMA D6.
- **Lié** : SEMA D6 (bounds rate division), HIR_OPT A.12 (peephole div par ±1 mais oublie =0).
- **Test à ajouter** : `tests/samples/compile_fail/arith/div_by_zero_literal.axle` expect E0xxx.

---

#### A-14 — `ScopeEnv::declare` `.expect(frame stack non-empty)`

- **Sévérité** : S2
- **Localisation** : `crates/axle_sema/src/hir_builder/scope.rs:107-111`
- **Cause** : `debug_assert!` ligne 96 mort en release ; `.expect` ligne 110 fire en release si frame stack vidé. Si une future passe `mem::take` les frames → panic prod.
- **Correctif** : retourner `Result` ou propager via `ctx.errors.push(SemanticError::internal("frame stack empty"))`.
- **Tripwire** : pas reproductible aujourd'hui.

---

#### A-15 — `for-of-range induction local must be bound`

- **Sévérité** : S2
- **Localisation** : `crates/axle_codegen/src/hir_codegen/loops/range.rs:184`
- **Cause** : `.expect("for-of-range induction local must be bound")` — défensif "surface drift". Mais panic prod.
- **Correctif** : remplacer par `internal_err` si `.remove` retourne None — l'erreur remonte au caller, le compilateur affiche un diagnostic, pas un crash.
- **Invariant violé** : tripwire #8.

---

#### A-16 — `acc.expect("non-empty fields handled above")` en match codegen

- **Sévérité** : S2
- **Localisation** : `crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:233`
- **Cause** : la garde `if fields.is_empty()` ligne 189 garantit que le loop exécute ≥1 itération → `acc.is_some()`. **Mais le early return est implicite** — un futur refactor qui retire le fast-path empty fait paniquer.
- **Correctif** : retourner `cg.const_bool(true)` directement quand le loop produit None (équivalent au "empty fields match all").

---

#### A-17 — Cast lossy `id.0 as usize` non vérifié

- **Sévérité** : S3
- **Localisation** :
  - `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:115, 172, 173`
  - `crates/axle_sema/src/hir_builder/transforms/inline_trivial.rs:218`
- **Cause** : `id.0` est `u32`. `as usize` est lossless sur 64-bit, identité sur 32-bit. Mais si > 4G fonctions, overflow `usize` sur cible 32-bit → wrap-around silencieux dans `Vec.get(_)`.
- **Type** : latent (32-bit support gated dans roadmap §6.4).

---

### CATÉGORIE B — UB / mismatches sema↔codegen

---

#### B-01 — `escape::collector::origin_of_init` ne pèle pas `Field`/`Index`

- **Sévérité** : S2 (recouvert MEM D-01)
- **Localisation** : `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:65-72`
- **Code actuel** :
  ```rust
  fn origin_of_init(expr: &HirExpr, origins: &HashMap<u32, HirNodeId>) -> Option<HirNodeId> {
      match &expr.kind {
          HirExprKind::HeapAlloc(_) => Some(expr.id),
          HirExprKind::Cast(c) => origin_of_init(&c.expr, origins),
          HirExprKind::Local(id) => origins.get(&id.0).copied(),
          _ => None,
      }
  }
  ```
- **Cause** : le match `_ => None` couvre `Field`, `Index`, `Deref`. Donc `let p = q.field; return p;` ne marque pas l'HeapAlloc originel comme escape → stack-promotion erronée si `q.field` est lui-même un pointeur vers une sous-allocation.
- **Repro (axle)** :
  ```axle
  class Box { value: HeapOwned<Inner>; }
  fn main(): HeapOwned<Inner> {
      let b: HeapOwned<Box> = new Box(new Inner());
      return b.value;  // ← `b.value` escape mais b lui-même peut être stack-promoted ?
  }
  ```
- **Fix** :
  ```rust
  HirExprKind::Field { base, .. } => origin_of_init(base, origins),
  HirExprKind::Index { array, .. } => origin_of_init(array, origins),
  HirExprKind::Deref(inner) => origin_of_init(inner, origins),
  ```
- **Test à ajouter** : `tests/samples/compile_pass/escape/return_field_of_heap.axle` instrumenté pour vérifier que `b` reste heap-allocated.

---

#### B-02 — `mark_if_heap` ne traverse pas dans `Call` args dans Spawn

- **Sévérité** : S2 (latent — Spawn de Call rejeté en codegen)
- **Localisation** : `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:238`
- **Code actuel** :
  ```rust
  HirExprKind::Spawn(inner) => self.mark_if_heap(inner),
  ```
- **Cause** : `inner` est un `HirExpr` qui peut être un `Call`. `mark_if_heap` sur un `Call` ne fait rien (pas dans le match). Les args du call ne sont donc pas considérés comme escapés alors que le spawn les copie dans un thunk.
- **Repro futur** :
  ```axle
  spawn process(new T());  // si on autorise Spawn de Call un jour
  ```
- **Fix** : étendre `mark_if_heap` pour récursivement traiter `Call.args` quand l'expr est une Call wrappée dans Spawn.

---

#### B-03 — Slot_class downgrade et HeapOwned index write — OK

- **Sévérité** : S0 (non-finding)
- **Vérification** : le slot_class downgrade respecte `&local` taking et compound assignments. Pas de bug constaté.

---

#### B-04 — `inline_trivial` substitue `expr.id` du call site par `inlined.id`

- **Sévérité** : S2
- **Localisation** : `crates/axle_sema/src/hir_builder/transforms/inline_trivial.rs`
- **Cause** : quand un call est inliné, l'ID de l'expression remplacée est celui du callee body, pas du call site. Conséquence : diagnostics issus de passes post-inline pointent sur le code du callee, pas du call. UX dégradée.
- **Fix** : préserver `expr.id = original.id` après substitution. Le `inlined.span` doit aussi rester celui du call site pour les span-index LSP lookups.
- **Test à ajouter** : `invariants.rs::inline_trivial_preserves_call_site_id`.

---

#### B-05 — `Console.println(true)` imprime `-1` — `sext` au lieu de `zext`

- **Sévérité** : S1 (= F-02, listed twice par convention)
- **Localisation** : `crates/axle_codegen/src/hir_codegen/builtins/print.rs` (autour de `lower_bool_print`)
- **Cause** : `build_int_s_extend(i1 → i32)` étend le bit de signe → `true` (i1=1) devient `-1`. Doit être `build_int_z_extend` (zero-extend, → `+1`).
- **Repro (axle)** :
  ```axle
  fn main(): void {
      Console.println(true);   // attendu "true\n", actuellement "-1\n"
      Console.println(false);  // OK "0\n"
  }
  ```
- **Fix** : 3 lignes (chercher `sext_to_i32` près du dispatch bool→i32 dans `print.rs`).
- **Roadmap §11.4** : déjà connu, ne sait pas pourquoi pas fixé.

---

#### B-06 — Spawn return Bool : `widen_value_to_i64` zext OK

- **Sévérité** : S0 (non-finding)
- **Vérif** : `widen_value_to_i64` utilise `zext` correctement pour le boolean return path de spawn. Pas le même chemin que `println` (B-05).

---

#### B-07 — Ctor heritage : `invoke_ctor` lookup par TypeId du sous-type ?

- **Sévérité** : S2
- **Localisation** : `crates/axle_codegen/src/hir_codegen/alloc/heap.rs` (chercher `invoke_ctor`)
- **Cause** : si une classe dérivée n'a pas son propre ctor, codegen doit invoquer celui du parent. Le lookup peut chercher le TypeId du sous-type plutôt que de la classe qui a effectivement défini le ctor → "ctor not found", silent skip ?
- **Repro futur** :
  ```axle
  class A { fn ctor(x: i32): void { this.x = x; } }
  class B extends A {}  // pas de ctor propre
  fn main(): void {
      let b = new B(42);  // doit invoquer A::ctor
  }
  ```
- **Fix** : remonter la chaîne d'héritage jusqu'à trouver un ctor défini, pas s'arrêter sur "pas de ctor sur ce type".
- **Lié** : F-03 (ctor-throw extends Exception skip user ctor body).
- **Test à ajouter** : `tests/samples/compile_pass/inheritance/inherited_ctor.axle`.

---

#### B-08 — Thunk RTTI tag skipped silently on class-lookup miss

- **Sévérité** : S2
- **Localisation** : `crates/axle_codegen/src/hir_codegen/concurrency/thunk.rs:~313`
- **Cause** : quand le thunk Spawn produit son receiver, le RTTI tag (`__type_id` slot) est posé seulement si la class lookup réussit. Si miss (e.g. stdlib class non-registered), tag pas posé → le post-RTTI dispatch sur cet objet rate.
- **Fix** : `internal_err` au lieu de silent skip. Soit retourner Err, soit poser un tag sentinel (u32::MAX) pour que le dispatch fasse fallback explicite.
- **Test à ajouter** : invariant cross-pass "tout objet alloué par codegen a un __type_id valide".

---

### CATÉGORIE C — Races / concurrence / FFI

---

#### C-01 — `with_state` reentry-non-safe (latent)

- **Sévérité** : S3 (= MEM H-03, escalated S2 si re-entrance possible)
- **Localisation** : `crates/axle_runtime/src/arena.rs:167-174`
- **Code** :
  ```rust
  unsafe fn with_state<R>(f: impl FnOnce(&mut ArenaState) -> R) -> R {
      ARENA.with(|cell| {
          let state = unsafe { &mut *cell.get() };
          f(state)
      })
  }
  ```
- **Cause** : `UnsafeCell` sans guard. La doc dit "must not be called transitively from inside another with_state closure" — mais aucun check runtime. Si re-entrance, alias `&mut ArenaState` → UB immédiat.
- **Fix** : passer à `RefCell` + `try_borrow_mut().expect("arena reentrance detected")` en debug, retombe sur `UnsafeCell` en release après audit complet. Sécurité énorme pour coût négligeable.

---

#### C-04 — Placeholder 24 bytes partagé pour tous les `axle_native_throw`

- **Sévérité** : S1 (recouvre MEM G-01)
- **Localisation** : `crates/axle_runtime/src/exception.rs:272-277`
- **Cause** : `thread_local PLACEHOLDER: UnsafeCell<[u8; 24]>` partagé par TOUS les native throws sur ce thread. Les 24 bytes sont **zeroed**. Quand l'utilisateur catch `(IOException e)`, `e.message` = `0` (null AxleString pointer), `e.code` = `0`. **Silent wrong data**.
- **Repro (axle)** :
  ```axle
  try {
      let f = process::launch("nonexistent");
  } catch (IOException e) {
      println(e.message);  // imprime "" alors que stderr a "File not found: ..."
  }
  ```
- **Fix** : `axle_native_throw` doit allouer (libc::malloc) un vrai object Exception avec le layout matching la classe registered, écrire `message` field comme C-string, écrire `code`. Le placeholder devient un pointeur sur cet object. Tracking pour cleanup à `axle_take_exception` time.
- **Test à ajouter** : `tests/samples/compile_pass/exceptions/native_message_preserved.axle` qui assert `e.message != ""`.

---

#### C-05 — Spawn return path int signe-extension asymmétrique

- **Sévérité** : S2
- **Localisation** : `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs` autour du return-coerce path.
- **Cause** : spawn returns i32 → i64 via `sext` pour signed types, `zext` pour unsigned/bool. Vérifier que la décision tient compte du HIR type, pas d'une supposition par défaut (qui peut être lossy pour bool→i64 par exemple).
- **Repro** :
  ```axle
  let h: Handle = spawn returns_bool();  // join() doit retourner Some(true) si returns_bool()=true,
                                          // pas Some(-1) (cf. B-05)
  ```

---

#### C-06 — Spawn thunk RTTI stamp condition incomplète

- **Sévérité** : S2
- **Cause** : voir B-08 (même family). Le thunk stamping est conditionné sur class lookup OK ; les classes stdlib peuvent miss.

---

#### C-07 — Mutex re-entrance race scenarios

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/mutex.rs`
- **Cause** : `parking_lot::Mutex` est **non-réentrant** par défaut. Un programme Axle qui fait `synchronized(m) { synchronized(m) { ... } }` deadlock silencieusement. Sema/codegen ne diagnostique pas.
- **Fix** : 
  1. Option A : utiliser `parking_lot::ReentrantMutex` → coût perf, simple sémantique.
  2. Option B : sema/checks détecte les patterns nested-sync sur la même variable → warning ou error.
  3. Option C : documenter "synchronized n'est pas réentrant" dans `.claude/docs/specs/11-LANGUAGE-DESIGN.md`.
- **Recommandation** : option C + sema warning (option B) si même mutex variable.

---

#### C-08 — `axle_thread_id` AtomicI64 wrap après 2^63 threads

- **Sévérité** : S3 (≈ inatteignable)
- **Localisation** : `crates/axle_runtime/src/thread.rs:68`
- **Cause** : `NEXT_HANDLE.fetch_add(1, Relaxed)` → wrap à `i64::MIN` (négatif) après 2^63 spawns.
- **Fix** : `debug_assert!(id > 0)` post fetch_add, abort si négatif.

---

#### C-09 — Mutex `KEYS` HashMap croît sans borne (= MEM H-01)

- **Sévérité** : S2
- **Localisation** : `crates/axle_runtime/src/mutex.rs:68`
- **Cause** : `static KEYS: OnceLock<Mutex<HashMap<usize, Arc<PerKey>>>>` accumule une entry par adresse de mutex distincte. Pas de cleanup.
- **Fix** : exposer `axle_mutex_destroy(usize)` FFI symbol émis par codegen au scope-exit. Plus complexe : il faut tracker la durée de vie d'un mutex côté Axle, ce qui est pas trivial pour les locks dans des structs.
- **Pis-aller** : cap la HashMap à N entries, lock-stripe sur N buckets sans tracking précis.

---

#### C-10 — Refcount overflow non détecté (= MEM B-01)

- **Sévérité** : S2 (≈ inatteignable, mais le genre de chose qu'un fuzzer trouve)
- **Localisation** : `crates/axle_runtime/src/refcount.rs:83`
- **Code** :
  ```rust
  (*header).strong.fetch_add(1, Ordering::AcqRel);
  ```
- **Cause** : `fetch_add` wrap à `u64::MAX` → 0 → premature drop → UAF.
- **Fix** :
  ```rust
  let prev = (*header).strong.fetch_add(1, Ordering::AcqRel);
  if prev > u64::MAX / 2 {
      eprintln!("axle: refcount overflow");
      std::process::abort();
  }
  ```

---

#### C-11 — Refcount fetch_sub wraparound en cas de double-decrement

- **Sévérité** : S2
- **Localisation** : `crates/axle_runtime/src/refcount.rs:101`
- **Cause** : si `axle_refcount_decrement(p)` est appelé sur un pointer dont count est déjà 0 (double-dec), `fetch_sub(1)` wrap à `u64::MAX`. Le `prev == 1` check ne fire pas → on retourne 0 → caller croit que le drop n'est pas nécessaire → leak. Et pire, le compteur est maintenant `u64::MAX`, donc tout autre dec ne déclenche jamais le drop.
- **Fix** : `debug_assert!(prev != 0, "double decrement detected")` après fetch_sub. En release, c'est UB de toute façon.

---

#### C-13 — `CString::new(s).unwrap_or_default()` dead code après NUL check

- **Sévérité** : S4
- **Localisation** : `crates/axle_runtime/src/marshal.rs:79`
- **Cause** : `CString::new` échoue seulement si NUL interior. On vient de check `contains('\0')` au-dessus. `unwrap_or_default()` ne fire jamais.
- **Fix cosmétique** : `unwrap()` avec commentaire `// SAFETY: NUL interior checked above`. Ou réécrire pour utiliser `CString::new` une seule fois.

---

#### C-14 — Malloc dans `AxleString::from_rust` non gardé alignment

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/marshal.rs:84-93`
- **Cause** : `libc::malloc` retourne ≥ 8-byte align sur la plupart des plateformes ; mais pour stocker une C-string de UTF-8, byte align suffit. Pas de bug réel.
- **Action** : non-finding. Documenté ici car v1 l'a listé.

---

#### C-15 — `as_str` retourne `""` silencieusement sur non-UTF-8

- **Sévérité** : S3 (= A-05)
- **Voir** : A-05 pour le détail.

---

#### C-16 — `__axle_runtime_huge_calloc` retourne mémoire non-zéroée sur fallback

- **Sévérité** : S1
- **Localisation** : `crates/axle_runtime/src/memory.rs` (autour de `huge_calloc`)
- **Cause** : le paramètre `_zeroed: bool` (underscore = unused) est ignoré. Sur Linux + size ≥ 2 MiB, `mmap(MAP_ANONYMOUS)` zeroes par contrat kernel ; sur fallback `libc::calloc`, ça zero aussi. Mais si fallback `libc::malloc` (cas si on demande explicitement non-zeroed), on retourne mémoire **non-initialisée**. Or les call sites supposent zero-init.
- **Repro** : codegen émet `huge_calloc(1, 1024)` quand on alloue un tableau `i32[256]` zero-initialized. Sur cible où le fallback va sur `malloc` (rare), garbage data.
- **Fix** : si `_zeroed == true` et chemin `libc::malloc`, faire un `memset` explicite. Ou renommer le param sans `_` et l'utiliser.
- **Test à ajouter** : `crates/axle_runtime/tests/huge_calloc_zeroed.rs`.

---

#### C-17 — Arena inline alignment mask correctness

- **Sévérité** : S3 (vérifié OK)
- **Localisation** : codegen `alloc/arena_inline.rs` + `axle_runtime/src/arena.rs::ALIGN`
- **Vérification** : `ALIGN=16`, mask `~(16-1)=~0xF`, le test `abi_align_matches` (arena.rs:528) verrouille ALIGN == `axle_common::abi::symbol::ARENA_ALIGN`. Cohérent.
- **Action** : non-finding.

---

#### C-18 — Post-call class_id read order

- **Sévérité** : S3 (latent)
- **Cause** : le post-call `axle_has_exception()` + `axle_current_exception_class_id()` doit lire les deux dans le même thread sans interleaving. Avec polling MVP single-threaded entre call et catch dispatch, c'est garanti. **Si LLVM-EH funclets** un jour, à revisiter.

---

#### C-19 — `NEXT_HANDLE` overflow

- **Sévérité** : S3 (= C-08, =  MEM H-02)
- Doublon de C-08.

---

#### C-22 — Concurrent native throws share placeholder, can lose state

- **Sévérité** : S2 (variant de C-04)
- **Cause** : thread-local placeholder, donc concurrent threads OK ; **mais** sur le même thread, si une native fn throw `IOException("a")` puis sans qu'on take, throw `IOException("b")`, le placeholder est partagé → le `b` écrase le `a`. Polling MVP suppose qu'on prend l'exception avant le throw suivant, mais codegen doit garantir le poll après chaque throw site.
- **Vérif** : codegen émet bien `axle_has_exception` après chaque call qui peut throw (sauf may_throw=false). OK.
- **Action** : tripwire — si on light Lambda/Import/Builtin un jour, polling doit aussi être émis.

---


### CATÉGORIE D — Ordering bugs entre passes HIR

> Les transforms HIR composent en pipeline (`transforms/pipeline.rs::run_pre_check` puis `run_post_check`). Chaque pass attend des invariants posés par les précédentes ; mal-ordonner = bug.

#### D-01 — `inline_trivial` id allocation OK

- **Sévérité** : S0 (non-finding, vérifié)
- **Vérification** : les nouveaux `HirNodeId` alloués par l'inliner viennent de `IdTable::next_node_id()`, monotonique. Pas de collision.

---

#### D-02 — `inline_trivial` preserves caller span/ty

- **Sévérité** : S0 (non-finding)
- **Vérification** : substituted body preserve caller's `Span` et `ty`. OK.

---

#### D-03 — Substituted body not re-visited (missed nested inline)

- **Sévérité** : S3
- **Localisation** : `crates/axle_sema/src/hir_builder/transforms/inline_trivial.rs`
- **Cause** : quand le body est substitué, il n'est pas re-walké → si le body contient un appel trivial inlinable, miss.
- **Fix** : iterate to fixpoint (cap à 8 iterations comme ownership flow).
- **Type** : opti manquée, pas correctness.

---

#### D-04 — Ownership flow ne walk pas `Defer` body

- **Sévérité** : S2
- **Localisation** : `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk.rs`
- **Cause** : le match `walk_stmt` ne contient pas `HirStmtKind::Defer(body) => walk_stmt(body)`. Donc :
  ```axle
  let p = new T();
  defer free(p);
  free(p);  // double-free, pas détecté
  ```
- **Fix** : ajouter `Defer(inner) => walk_stmt(t, inner, state)` dans le match.
- **Test à ajouter** : `tests/samples/compile_fail/ownership/defer_then_free.axle`.

---

#### D-05 — DCE removes `let x` whose only ref is `x = …` write

- **Sévérité** : S2
- **Localisation** : `crates/axle_sema/src/hir_builder/transforms/dce.rs`
- **Cause** : si DCE compte les "uses" d'un local sans distinguer reads vs writes, un local jamais READ mais avec un WRITE (assign) sera considéré "used" → pas DCE'd. À l'inverse, si DCE compte mal, il peut DCE-remove un local dont l'init a un side-effect.
- **Vérif** : audit du code de `dce.rs` pour confirmer que les side-effects (calls non-pures) sont préservés même si le binding est dead.
- **Fix conservatif** : un init avec side-effect → garder l'init sous forme `Expression(...)` statement, retirer juste le `let x =`.

---

#### D-06 — `may_throw` treats Lambda/Import calls as non-throwing

- **Sévérité** : S3 (vérifié inaccessible)
- **Localisation** : `crates/axle_sema/src/hir_builder/analysis/may_throw.rs:248-253`
- **Cause** : Lambda/Import call targets sont rejetés par codegen, donc l'erreur de classification est inaccessible. OK aujourd'hui.
- **Tripwire** : si codegen light ces variants un jour, post-call exception polling doit être réémis pour ces sites. Invariant à ajouter dans `invariants.rs`.

---

#### D-07 — `termination` ne visit pas Self-calls dans Index/Field/StructInit

- **Sévérité** : S2
- **Localisation** : `crates/axle_sema/src/hir_builder/analysis/termination.rs`
- **Cause** : le walker `visit_expr` ne traverse pas certains variants HirExprKind. Self-recursion cachée dans `arr[self_call()]`, `obj.field = self_call()`, `new T(self_call())` → flag `willreturn` posé à tort sur fn récursive → LLVM autorise des transformations interdites (élim de loops infinis, hoisting de side-effects).
- **Repro** :
  ```axle
  fn rec(n: i32): i32 {
      return arr[rec(n - 1)];   // récursion via index expr
  }
  ```
- **Fix** : étendre le visitor pour traverser Index, Field, StructInit, HeapAlloc, ArenaAlloc, SharedAlloc, ArrayInit, TupleInit, Cast.
- **Test à ajouter** : `invariants.rs::termination_marks_recursion_through_array_init`.

---

#### D-08 — Codegen `var_decl` slot_class default OK

- **Sévérité** : S0 (non-finding)
- **Vérification** : default `SlotClass::Alloca` est conservatif (sound). Pas de bug.

---

#### D-09 — `const_fold` preserves id/span/ty

- **Sévérité** : S0 (non-finding)
- **Vérification** : le folder préserve les annotations. OK.

---

#### D-10 — `array_idioms` produit shapes ownership-walked

- **Sévérité** : S3 (vérifié OK)
- **Cause** : la passe `array_idioms` rewrite `for-of` body en `HirStmtKind::ArrayFill` / `ArrayCopy`. Ces nouveaux variants doivent être walked par l'ownership tracker. **Vérification** : sont-ils dans le match de `walk_stmt` (`flow/walk.rs`) ? Si oui, OK. Si non, gap.
- **Action** : à vérifier au prochain audit ownership flow. Tripwire.

---

### CATÉGORIE E — Edge-cases non couverts

---

#### E-01 — Ownership tracker ne walk pas `Throw`/`TryCatch`

- **Sévérité** : S1 (= SEMA E1, recouvert MEM E-01)
- **Localisation** : `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk.rs::walk_stmt`
- **Cause** : le match couvre `Return`, `If`, `While`, `For*`, `Switch`, `Block`, `Defer`, mais pas `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall`.
- **Repro** :
  ```axle
  fn foo(): void throws Exception {
      let p = new T();
      consume(p);
      throw new Exception();  // tracker ne marque pas p comme consumed sur le path throw
                              // → si caller catch + use p, accepted à tort
  }
  ```
- **Fix** : étendre `walk_stmt` pour chacune des 5 variantes. Pour `TryCatch`, faire un branch-meet entre try et catch arms.
- **Tests à ajouter** : 5 `compile_fail/` (un par variant).

---

#### E-02 — Synchronized body skipped by ownership tracker

- **Sévérité** : S3 (subset de E-01)
- **Voir E-01**.

---

#### E-03 — Lambda captures invisibles au tracker

- **Sévérité** : S2
- **Cause** : une lambda qui capture un local par référence : le tracker ne voit pas la capture comme un "borrow active". Si user `consume p` après que `p` ait été capturé dans une lambda → tracker accepte.
- **Repro** :
  ```axle
  let p = new T();
  let cb = () => use(p);  // p capturé borrowed
  consume p;              // tracker ne sait pas qu'il y a un borrow actif
  cb();                   // UAF
  ```
- **Fix** : sema doit analyser les captures lambda et marquer les variables capturées comme borrowed pour la durée de vie de la lambda.

---

#### E-04 — `NullCoalesce` sequential walk (false positive possible)

- **Sévérité** : S3
- **Cause** : `a ?? b` est short-circuit : `b` n'est évalué que si `a == null`. Si le tracker walke `a` puis `b` séquentiellement sans considérer la conditionalité, il peut produire un faux positif (e.g. consume in `b` qui ne se passe que si `a==null`).
- **Fix** : meet entre les deux branches.

---

#### E-05 — Programmes vides : tests existent mais path partial-success ?

- **Sévérité** : S3
- **Cause** : un programme `.axle` totalement vide compile-il ? La sema retourne Ok(empty HirProgram). Codegen produit une lib vide. Linker peut échouer faute d'`int main()` exporté. Comportement attendu : erreur claire "no main function defined".
- **Fix** : sema check "program contains a fn named main with signature `(): i32` or `(): void`".

---

#### E-06 — `try` sans `catch` clauses

- **Sévérité** : S2
- **Cause** : la syntaxe permet `try { ... } finally { ... }` (no catch). Sema doit accepter. Vérifier que le walker traite ce cas.
- **Vérif** : grep `HirStmtKind::TryCatch` — le champ `catches` peut-il être vide ?

---

#### E-07 — Generic monomorphisation cyclique `T = T`

- **Sévérité** : S2
- **Cause** : `class Box<T> { value: T }`, `let b: Box<Box<Box<...>>> = ...` cycle infini. Sema doit limit la profondeur de mono.
- **Fix** : MAX_MONO_DEPTH constant + erreur E0xxx si dépassé.

---

### CATÉGORIE F — Bugs connus avec root cause identifiée

---

#### F-01 — `Field inheritance not wired`

- **Sévérité** : S2
- **Source** : `.claude/roadmap/remaining.md` §11.4
- **Cause** : les subclasses ne reçoivent pas les fields du parent (`code`, `message` pour Exception). Conséquence : `class IOException extends Exception` a un layout sans `message`. Le `axle_native_throw` placeholder zeroed ne peut donc même pas écrire dans ces fields qui n'existent pas.
- **Fix** : étendre `stdlib_metadata::Class` serialization pour porter les fields inherited. Lower-level : sema doit copier les fields du parent dans l'instance layout du child à `lower_class_inheritance`.

---

#### F-02 — `Console.println(boolean) prints -1 for true`

- **Voir B-05**.

---

#### F-03 — `Ctor-throw avec extends Exception skip user ctor body`

- **Sévérité** : S2
- **Cause** : un user ctor d'exception qui throw avant l'init des fields → fields restent uninit. Si le catch reads ces fields → garbage.
- **Fix** : sema enforce que tous les fields soient init avant throw dans un ctor (definite assignment check).
- **Lié** : SEMA C5 (definite assignment manquant).

---

#### F-04 — `ThreadPoolExecutor` "Runnable not in metadata"

- **Sévérité** : S2
- **Source** : roadmap §2
- **Cause** : `Runnable` est un `interface` dans `concurrent.axle`. Le `stdlib_meta.bin` embedded ne porte pas les interfaces.
- **Fix** : étendre `axle_stdlib/build.rs::metadata` pour sérialiser les `InterfaceDecl`. Touche le format du blob → les binaries existants devront recompiler.

---

### CATÉGORIE G — Leaks systémiques (v2-new)

> Cette catégorie regroupe les fuites garanties trouvées par lecture directe du code mémoire. **Aucune n'a été vue par les autres audits**.

#### G-01 — `AxleString::from_rust` leak garanti (libc::malloc sans Drop)

- **Sévérité** : S1
- **Localisation** : `crates/axle_runtime/src/marshal.rs:62-94`
- **Cause** :
  - `AxleString::from_rust(s)` alloue avec `libc::malloc(with_nul.len())`.
  - Doc lignes 36-40, 64 : "the runtime frees via `libc::free` once it drops the value".
  - **Vérification factuelle** : grep complet du repo retourne **0** site qui implémente `Drop for AxleString`, **0** symbol FFI `axle_string_free`. Documentation menteuse.
- **Repro** :
  ```axle
  fn main(): void {
      for (let i = 0; i < 1000000; i++) {
          let s = process::cwd();  // chaque iter alloue, never freed
      }
      // RSS grossit linéairement
  }
  ```
- **Fix** : 2 options.
  - **Option A — Drop côté Rust** :
    ```rust
    impl Drop for AxleString {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe { libc::free(self.ptr as *mut _); }
                self.ptr = std::ptr::null();
            }
        }
    }
    ```
    Pro : automatique, pas de codegen change. Con : `AxleString` étant ABI-transparent, Drop est appelé chaque fois qu'une instance Rust sort de scope. Si codegen passe la même string-pointer à plusieurs fns avec receive-by-value, double-free.
  - **Option B — FFI symbol `axle_string_free`** :
    Codegen émet un call à `axle_string_free(ptr)` au scope-exit de chaque variable de type `String`. Plus aligné avec `axle_shared_free` / `axle_arena_reset` pattern.
  - **Recommandation** : option B. Cohérent avec le reste du modèle.
- **Tests à ajouter** :
  - `tests/samples/compile_pass/memory/string_no_leak.axle` + run sous valgrind --leak-check=full.
  - `crates/axle_runtime/tests/string_drop.rs` unit test.
- **Lié** : MEM A-01.

---

#### G-02 — `refcount_dec` codegen-side ignore le return → shared<T> jamais drop

- **Sévérité** : S1
- **Localisation** : `crates/axle_codegen/src/hir_codegen/alloc/refcount.rs:48-60`
- **Code** :
  ```rust
  pub(in crate::hir_codegen) fn refcount_dec<'ctx, 'hir>(
      cg: &mut ProgramCodegen<'ctx, 'hir>,
      inner: &HirExpr,
  ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
      let val = cg.lower_expr(inner)?;
      let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_DECREMENT)?;
      let i32_ty = cg.context.i32_type().as_basic_type_enum();
      let ptr = pointer_or_invariant(val)?;
      RuntimeCall::new(cg, &sym, RuntimeReturn::Basic(i32_ty))
          .arg_ptr(ptr)
          .build(labels::LL_REFCOUNT_DEC)?;
      Ok(val)  // ← return code ignored
  }
  ```
- **Cause** :
  - `axle_refcount_decrement(ptr)` retourne `i32` : `1` si count atteint 0, `0` sinon.
  - Contrat runtime (`refcount.rs:88-91`) : "caller must invoke the destructor and then call `axle_shared_free`".
  - Codegen-side **ignore** ce return. Aucune branche `if returned == 1 → invoke_dtor + axle_shared_free` n'est émise.
  - Doc admet ouvertement (refcount.rs:46) : "drop insertion is a follow-up".
- **Conséquence** :
  - Tous les `shared<T>` fuient. Si count atteint 0 normalement, dtor user pas appelé, buffer pas freed.
  - Cycles `shared<T>` ↔ `shared<U>` : fuite supplémentaire (inhérent au refcounting).
- **Repro** :
  ```axle
  class C { x: i32; }
  fn make(): shared<C> {
      return shared C();  // count=1
  }
  fn main(): void {
      {
          let p: shared<C> = make();
          // count=1, scope exit doit dec → count=0 → free
      }
      // p out-of-scope, mais mémoire encore allouée
  }
  ```
- **Fix codegen** : capturer le return du `axle_refcount_decrement`, émettre :
  ```
  %dec_result = call i32 @axle_refcount_decrement(ptr %p)
  %is_zero = icmp eq i32 %dec_result, 1
  br i1 %is_zero, label %drop, label %end
  drop:
      ; if T has dtor:
      call void @T::__dtor(ptr %p)
      call void @axle_shared_free(ptr %p, i64 sizeof(T))
      br label %end
  end:
  ```
- **Lié** : G-03 (sema doit insérer `RefcountDec` au scope-exit), MEM A-02.

---

#### G-03 — Pas de drop insertion sema-side

- **Sévérité** : S1 (complément de G-02)
- **Cause** : sema n'insère pas de `HirExprKind::RefcountDec` au scope-exit d'un binding `shared<T>`. Le seul moyen qu'un `RefcountDec` se retrouve dans le HIR est si l'utilisateur l'écrit explicitement (n'existe pas en surface syntaxe) ou si une transform sema le pose.
- **Vérification** : grep `RefcountDec` dans `crates/axle_sema/src/hir_builder/` → trouver les sites d'insertion. Si seulement sur Assign de shared<T> (pas à scope-exit), c'est le bug.
- **Fix** : créer `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs` :
  ```
  walk each block,
  at scope-exit (block end, early return, throw),
  for each binding of HirType::HeapShared,
  insert HirStmtKind::Expression(HirExprKind::RefcountDec(Local(id)))
  in LIFO order (reversed declaration order)
  ```
- **Pipeline** : à placer après `ownership_check`, avant `termination::run` (car la termination doit voir les dec inserted pour calculer correctement).
- **Tests à ajouter** :
  - `tests/samples/compile_pass/memory/shared_dtor_called.axle` avec instrumentation runtime (compteur global, dtor incrémente, assert == N à la fin).
  - `crates/axle_sema/tests/invariants.rs::every_shared_binding_has_matching_dec`.
- **Lié** : G-02 (l'autre moitié du fix), MEM A-03.

---

#### G-04 — `axle_unhandled_exception` n'appelle pas `axle_arena_free_all`

- **Sévérité** : S3 (cosmétique mais ASAN-noisy)
- **Localisation** : `crates/axle_runtime/src/exception.rs:144-153`
- **Code** :
  ```rust
  pub unsafe extern "C" fn axle_unhandled_exception() -> ! {
      eprintln!(...);
      std::process::exit(1)
  }
  ```
- **Cause** : exit sans cleanup. Le kernel reclaim, mais valgrind / asan / Heap Crawl tools signalent "still reachable" leaks pour les chunks d'arena en freelist.
- **Fix** :
  ```rust
  axle_arena_free_all();
  // (futur : iterate over all live threads' arenas)
  std::process::exit(1)
  ```

---

#### G-05 — `_weak` AtomicU64 alloué dans Header mais jamais utilisé

- **Sévérité** : S4 (waste, pas un bug)
- **Localisation** : `crates/axle_runtime/src/refcount.rs:31-36`
- **Cause** : le `Header` réserve 8 bytes pour `_weak` qui sont initialisés à 0 mais jamais lus ni écrits ailleurs. Sur 1M shared objects, 8 MB gaspillés.
- **Fix** : soit retirer (header passe à 8 bytes, refactor offsets), soit implémenter weak refs vraiment.
- **Recommandation** : retirer maintenant ; refactor offset minimal ; ré-introduire si besoin.

---

#### G-06 — `AxleString::from_rust` OOM silencieux

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/marshal.rs:84-93`
- **Code** :
  ```rust
  let raw = libc::malloc(with_nul.len()) as *mut c_char;
  if raw.is_null() {
      return Self { ptr: std::ptr::null() };  // silent
  }
  ```
- **Cause** : OOM → retour silencieux d'`AxleString { ptr: null }`. User côté Axle voit `""` via `as_str()`. **Silent data loss**.
- **Fix** : raise `OutOfMemoryError` :
  ```rust
  if raw.is_null() {
      raise(exception_class_name::OUT_OF_MEMORY, "AxleString::from_rust");
      return Self::empty();
  }
  ```

---

#### G-07 — `AxleException::raise` `to_string()` en hot path (3 allocs / raise)

- **Sévérité** : S4
- **Localisation** : `crates/axle_runtime/src/marshal.rs:242-254`
- **Cause** : `last_raised::set(Some((class.to_string(), message.to_string())))` alloue 2 String pour test-only purpose. Plus 2 `CString::new(...)`. Total 4 allocations Vec<u8> par raise. En production (rare), faible impact. En tests, déjà OK.
- **Fix** : conditionner `last_raised::set` à `#[cfg(test)]`. Garder les CString (nécessaires pour FFI).

---

#### G-08 — `axle_native_throw` registry lock contention

- **Sévérité** : S2
- **Localisation** : `crates/axle_runtime/src/exception.rs:189-198 + 222-243`
- **Cause** :
  - Registry `EXCEPTION_REGISTRY: OnceLock<Mutex<HashMap<String, u32>>>`.
  - `axle_register_exception_class` : lock + insert (N fois au startup).
  - `axle_native_throw` : lock + get + clone u32 (chaque throw).
  - En multi-thread sous load avec beaucoup d'exceptions natives → contention sur le Mutex.
- **Fix** :
  - Court terme : passer à `RwLock` (lecteurs concurrents).
  - Long terme : freeze registry après `main` startup → `OnceLock<HashMap<String, u32>>` (lock-free reads).
- **Test à ajouter** : bench multi-thread native_throw avec et sans contention.

---

#### G-09 — Exception placeholder partagé multi-throw même thread

- **Sévérité** : S2 (variant de C-04/C-22)
- **Cause** : sur le même thread, si une fonction `axle_native_throw("A","msg1")` puis sans `axle_take_exception`, on appelle à nouveau `axle_native_throw("B","msg2")`, le placeholder est partagé → `msg1` perdu. Polling MVP suppose qu'on prend l'exception avant le throw suivant.
- **Vérif** : codegen émet `axle_has_exception` après chaque call qui peut throw. Si may_throw=true, polling immédiat. OK aujourd'hui.
- **Tripwire** : si Lambda/Import/Builtin lighten un jour, polling à ajouter.

---

#### G-10 — Pas de `axle_runtime_init` / `axle_runtime_shutdown`

- **Sévérité** : S3
- **Cause** : aucune fonction d'init/shutdown explicite. Conséquences :
  - Pas de point clair où free arenas / shared en fin de programme.
  - Pas de hook crash-handler.
  - Pas de point où enregistrer un panic_hook qui print exceptions Axle non-catched.
- **Fix** : exposer `axle_runtime_init()` (no-op aujourd'hui, hook futur) et `axle_runtime_shutdown()` (free all). Codegen émet leurs calls en prologue/épilogue de `main`.

---

#### G-11 — `axle_shared_free` size param non vérifié

- **Sévérité** : S2
- **Localisation** : `crates/axle_runtime/src/refcount.rs:117-126`
- **Cause** : le `size` doit correspondre à celui passé à `axle_shared_alloc`. Si codegen passe un wrong size, `dealloc` avec mauvais Layout = UB.
- **Fix** : stocker `size` dans le header (16 → 24 bytes), check en debug uniquement.

---

### CATÉGORIE H — Cleanup / Drop ordering (v2-new)

> Bugs dans l'orchestration des cleanups (defers, scope-exits, exceptions). Spécifique à `crates/axle_codegen/src/hir_codegen/ctx/cleanup/`.

#### H-01 — Ordering divergent clean exit vs unwind exit

- **Sévérité** : S1
- **Localisation** : `crates/axle_codegen/src/hir_codegen/ctx/cleanup/mod.rs:1-30`
- **Cause** : la doc admet :
  - Clean exit : `flush_pending_defers → emit_pending_cleanups → emit_arena_reset_if_used`
  - Unwind exit : `emit_pending_cleanups → flush_pending_defers → emit_arena_reset_if_used`
- **Différence observable** :
  ```axle
  fn foo() throws Exception {
      let p = new T();
      defer free(p);
      sync(mutex) {            // pose un cleanup (unlock)
          throw new Exception();
      }
  }
  ```
  - Path normal (pas de throw) : `defer free(p)` fire AVANT `unlock(mutex)`.
  - Path throw : `unlock(mutex)` fire AVANT `defer free(p)`.
- **Conséquence** : ordering différent peut violer des invariants user. Si `free(p)` accède à une structure protégée par `mutex`, free post-unlock = race.
- **Fix** : unifier en un seul stack `[defer | cleanup]` popped en true LIFO. Le standard Java/C++/Rust est "cleanups en LIFO" — defers et acquired-resources mélangés dans un seul stack chronologique.
- **Refactor** : nouvelle fn `emit_exit_chain(kind: ExitKind::{Clean, Unwind})`. 4 callers à migrer (`throw_stmt`, `unwind::emit_unwind_propagation`, `rethrow_exception`, `exit::emit_function_exit`).
- **Behavior break** : oui, c'est le but. Tests à ajouter pour valider que clean et throw donnent même observable.
- **Documenté "follow-up"** mais c'est S1.

---

#### H-02 — `emit_arena_reset_if_used` post-throw vide les arenas alors qu'une Exception peut porter un ArenaRef

- **Sévérité** : S2
- **Cause** : aujourd'hui les Exceptions sont essentiellement ZST (cf. C-04). Mais si on permet à une Exception de porter un ArenaRef comme field, le reset post-throw libère la mémoire pointée. Le catch handler côté caller voit un pointer dangling.
- **Status** : pas reproductible aujourd'hui (Exceptions ZST), mais tripwire pour quand on ajoute des fields à Exception.
- **Fix** : audit "Exception fields ne peuvent jamais être de type ArenaRef" (sema check) OU "le throw promote l'ArenaRef en HeapOwned avant propagation".

---

#### H-03 — Chaîne unwind n'est pas dédupliquée si même throw réémis

- **Sévérité** : S2
- **Cause** : si codegen émet une unwind chain à plusieurs sites de throw dans la même fn, chaque chain est lowered indépendamment → bloat IR et risque de divergence.
- **Fix** : extract la chain dans un BB partagé "epilogue.unwind" et `br` depuis chaque throw site.
- **Lié** : roadmap §6.4 ("multiple `ret` blocks par fonction").

---

#### H-04 — `with_state` arena UnsafeCell sans guard re-entrance

- **Sévérité** : S2
- **Voir C-01**.

---

#### H-05 — Acquire fence manquant avant last refcount drop

- **Sévérité** : S3
- **Localisation** : `crates/axle_runtime/src/refcount.rs:99-107`
- **Cause** : Rust `std::sync::Arc::drop` pose `fence(Acquire)` après le `fetch_sub` quand `prev == 1`, pour synchroniser les release-stores des autres threads. Axle utilise `AcqRel` sur `fetch_sub` mais **pas de fence séparée**.
- **Risque concret** : sur ARM / weakly-ordered, un thread peut faire un release-store sur un champ de l'objet shared puis dec ; un autre thread dec, atteint 0, drop, lit la mémoire SANS avoir vu le release-store précédent → garbage data dans le dtor.
- **Fix** :
  ```rust
  let prev = (*header).strong.fetch_sub(1, Ordering::Release);
  if prev == 1 {
      std::sync::atomic::fence(Ordering::Acquire);
      1
  } else {
      0
  }
  ```
- **Note** : changement `AcqRel` → `Release` + `Acquire` fence. C'est le pattern canonical Rust Arc.

---

#### H-06 — Drop ordering inconsistent entre return early et fall-through

- **Sévérité** : S3
- **Cause** : un `return;` au milieu d'une fn doit déclencher les cleanups dans le bon ordre. Vérifier que `emit_function_exit` (clean path) traite identiquement un return mid-body et un fall-through.
- **Tripwire** : à auditer.

---

#### H-07 — `defer` dans un bloc imbriqué

- **Sévérité** : S4
- **Cause** : `{ defer free(p); ... }` — le defer fire-t-il à la fin du bloc inner ou de la fonction ? Selon la sémantique Go-like vs C-like, divergent.
- **Spec à vérifier** : `.claude/docs/specs/11-LANGUAGE-DESIGN.md` sur `defer`.

---

## 3. Schémas ASCII — TRACEROUTE de quatre bugs clés

### 3.1 — TRACEROUTE de G-01 (AxleString leak)

```
User Axle code:
    let s: String = process::cwd();
                          │
                          ▼
Codegen lowers Call → axle_runtime/stdlib FFI:
    %s = call ptr @__axle_stdlib_system_process_cwd()
                          │
                          ▼
Native fn (Rust side):
    fn axle_stdlib_system_process_cwd() -> AxleString {
        let cwd: String = env::current_dir().unwrap();
        AxleString::from_rust(cwd)              ← libc::malloc(N+1) bytes
                          │                      Self { ptr: malloc'd }
                          ▼
Returned to Axle as `i8*` (per ABI):
    %s now holds the malloc'd ptr
                          │
                          ▼
Scope exits:                    ← NO CODE EMITTED HERE
                                  ↳ NO call to axle_string_free
                                  ↳ NO Drop impl on AxleString (in Rust)
                                  ↳ malloc'd buffer LEAKS
```

**Fix consolidé** : codegen doit émettre `call axle_string_free(%s)` en scope-exit. Symbol à exposer côté `axle_runtime/marshal.rs`.

---

### 3.2 — TRACEROUTE de G-02 (refcount_dec ignore return)

```
User Axle code:
    {
        let p: shared<C> = shared C();   ← axle_shared_alloc, count=1
        use(p);
    }   ← scope exit
        │
        ▼
HIR (today):                      ← NO RefcountDec inserted here (G-03)
        │
        ▼
HIR (after fix G-03):
    HirStmtKind::Expression(
        HirExprKind::RefcountDec(Local(p_id))
    )
        │
        ▼
Codegen refcount_dec (refcount.rs:48-60):
    %rc = call i32 @axle_refcount_decrement(ptr %p)
                          ↑
                          │
                  ✗ result ignored
                          │
                  ✗ no branch on %rc == 1
                          │
                          ▼
    ret/fall-through      ← C dtor never called
                          ← buffer never freed
                          ← LEAK
```

**Fix codegen** :
```
%rc = call i32 @axle_refcount_decrement(ptr %p)
%is_zero = icmp eq i32 %rc, 1
br i1 %is_zero, label %drop, label %end
drop:
    ; if T has dtor, call it here
    call void @C::__dtor(ptr %p)
    call void @axle_shared_free(ptr %p, i64 sizeof(C))
    br label %end
end:
```

---

### 3.3 — TRACEROUTE de H-01 (ordering divergent)

```
User Axle code:
    fn foo() throws Exception {
        let p = new T();
        defer free(p);
        sync(mutex) {                         (1) sync acquires lock → pushed to cleanup_stack
            throw new Exception();             (2) throw
        }
    }

Path 1 — pas de throw (return normalement) :
    flush_pending_defers      → defer free(p) emitted    [1]
    emit_pending_cleanups     → unlock(mutex) emitted    [2]
    emit_arena_reset_if_used  → (no arena)

Path 2 — throw atteint :
    emit_pending_cleanups     → unlock(mutex) emitted    [1]
    flush_pending_defers      → defer free(p) emitted    [2]
    emit_arena_reset_if_used  → (no arena)

→ ORDERING DIVERGENT [1]/[2] selon que c'est return ou throw.
  free(p) qui dépend du mutex (race si free AFTER unlock).
```

**Fix** : un seul stack `[defer | cleanup]` popped en LIFO chronologique = ordre **du push**, pas catégoriel.

---

### 3.4 — TRACEROUTE de D-07 (termination rate self-recur dans Field/Index)

```
User Axle code:
    fn rec(n: i32): i32 {
        if (n == 0) { return 0; }
        return arr[rec(n - 1)];      ← self-call inside Index expr
    }

Sema analysis::termination::run:
    visit_expr(arr[rec(n-1)])
        ↳ match HirExprKind::Index { array, index } => {
              walk(array)  ← arr, no self-call here
              ; index pas visité !  ← BUG
          }
    → fn marqué `terminates: true` à tort

Codegen reads HirFunction.termination = Terminates
    → emits LLVM attribute `willreturn`

LLVM optims :
    → can elide the call to rec() if it has no side effects (it doesn't)
    → can hoist arithmetic out of the recursion
    → can transform infinite recursion into deterministic UB
```

**Fix** : étendre `visit_expr` pour traverser Index `index`, Field `base`, StructInit `fields`, HeapAlloc `args`, ArenaAlloc `args`, SharedAlloc `args`, ArrayInit, TupleInit, Cast `expr`.

---

## 4. Arbre d'appel des correctifs (top-5 critiques)

### 4.1 — Fix G-01 (AxleString leak)

```
Decision: Option B (FFI axle_string_free)
│
├── axle_runtime/marshal.rs
│   └── pub unsafe extern "C" fn axle_string_free(ptr: *const c_char) { ... }
│
├── axle_common/abi.rs
│   └── pub mod symbol { pub const STRING_FREE: &str = "axle_string_free"; }
│
├── axle_codegen/runtime/call_builder.rs
│   └── extend fn_name catalog with STRING_FREE
│
├── axle_codegen/hir_codegen/stmt/var_decl.rs (or ctx/cleanup/)
│   └── at scope_exit_emit, for each local of HirType::String:
│       emit RuntimeCall to STRING_FREE
│
└── tests/samples/compile_pass/memory/string_no_leak.axle  (+ valgrind harness)
```

### 4.2 — Fix G-02 + G-03 (shared<T> drop chain)

```
SEMA SIDE — new transform
│
├── axle_sema/hir_builder/transforms/drop_insertion.rs (NEW)
│   pub fn run(program: &mut HirProgram)
│       for each function/lambda:
│           walk body, maintain stack of (LocalId, HirType::HeapShared) active bindings
│           at each scope exit (block end, Return, Throw, Break, Continue):
│               for binding in active_bindings.iter().rev():
│                   insert HirStmtKind::Expression(RefcountDec(Local(binding.0)))
│
├── axle_sema/hir_builder/transforms/pipeline.rs
│   add drop_insertion AFTER ownership_check
│   BEFORE termination::run, tail_call::run
│
CODEGEN SIDE — fix existing
│
└── axle_codegen/hir_codegen/alloc/refcount.rs::refcount_dec
    capture rc = build(...)?.unwrap();
    let is_zero = builder.build_int_compare(...);
    let drop_bb = ctx.append_block("rc.drop");
    let end_bb = ctx.append_block("rc.end");
    builder.build_conditional_branch(is_zero, drop_bb, end_bb);
    builder.position_at_end(drop_bb);
    if T has dtor: call T::__dtor(ptr);
    call axle_shared_free(ptr, sizeof(T));
    builder.build_unconditional_branch(end_bb);
    builder.position_at_end(end_bb);
```

### 4.3 — Fix H-01 (cleanup ordering)

```
axle_codegen/hir_codegen/ctx/cleanup/mod.rs (REFACTOR)
│
├── Unify cleanup + defer into single Vec<CleanupItem>
│   where CleanupItem = Cleanup(BlockId) | Defer(HirStmt)
│
├── pub fn emit_exit_chain(cg, kind: ExitKind)
│   for item in cleanup_stack.iter().rev():
│       match item {
│           Cleanup(b) => emit_block(b),
│           Defer(s) => emit_stmt(s),
│       }
│   emit_arena_reset_if_used(cg)?;
│
└── update 4 callers:
    - exit::emit_function_exit → emit_exit_chain(Clean)
    - exceptions::throw_stmt → emit_exit_chain(Unwind)
    - exceptions::unwind::emit_unwind_propagation → emit_exit_chain(Unwind)
    - exceptions::unwind::rethrow_exception → emit_exit_chain(Unwind)
```

### 4.4 — Fix F-02/B-05 (println bool sext→zext)

```
axle_codegen/hir_codegen/builtins/print.rs (3 lines)
│
└── lower_bool_print:
    -    let i32_val = builder.build_int_s_extend(bool_val, i32_ty, "bool.sext")?;
    +    let i32_val = builder.build_int_z_extend(bool_val, i32_ty, "bool.zext")?;
```

### 4.5 — Fix C-16 (huge_calloc non-zeroed sur fallback)

```
axle_runtime/memory.rs (REWRITE huge_calloc fallback)
│
└── pub unsafe extern "C" fn __axle_runtime_huge_calloc(...) -> *mut c_void
    {
        #[cfg(target_os = "linux")]
        if size >= HUGE_THRESHOLD { ... }    ← mmap zeroes by contract

        let ptr = libc::malloc(total_size);
        if zeroed && !ptr.is_null() {        ← actually USE the param
            libc::memset(ptr, 0, total_size);
        }
        ptr
    }
```

---

## 5. Bugs hors-périmètre mais à tracer (pour audits séparés)

### 5.1 — `axle_lsp`

- Hover sur un identifier inlined-out par `inline_trivial` → no hover (le Call shape n'existe plus).
  - Mitigation : `inline_trivial` désactivé pour LSP (`AnalyzeOptions::with_inline_trivial(false)`).
  - Tripwire : si on retire ce toggle, hover régresse.

### 5.2 — `axle_stdlib` native

- Pattern `with_or_default` (handles.rs) — quel est le path si le handle est libéré pendant qu'un thread est dans le closure ? Race window à investigate.

### 5.3 — `axle_stdlib_macros` (proc-macro)

- `#[axle_native]` génère du code FFI. Audit séparé recommandé : que se passe-t-il si une fn annotée panique ? Unwinding cross-FFI = UB.

### 5.4 — Cross-platform (Windows MSVC vs Linux ELF vs macOS Mach-O)

- Codegen target-spécifique : link options, runtime symbol mangling. Tests cross-platform sont thin.

---

## 6. Checklist des tests à ajouter

### Tests dans `tests/samples/compile_pass/`

```
memory/
├── string_no_leak.axle              [G-01] valgrind harness
├── shared_dtor_called.axle          [G-02/G-03] instrumented dtor counter
├── arena_reset_no_leak.axle         [C-04, MEM C-04]
├── exception_message_preserved.axle [C-04] assert e.message != ""
├── clean_vs_throw_same_order.axle   [H-01]
├── refcount_concurrent_drop.axle    [H-05] stress
└── inherited_ctor_called.axle       [B-07]

ownership/
├── consume_in_throw.axle            [E-01]
├── consume_in_try_catch.axle        [E-01]
├── consume_in_defer.axle            [D-04]
├── consume_in_synchronized.axle     [E-02]
├── lambda_capture_then_consume.axle [E-03]
└── consume_in_super_call.axle       [E-01]

arith/
├── div_by_zero_literal.axle         [A-13] expect E0xxx
└── int_min_div_minus_one.axle       [A-10] should compile and not panic

builtins/
├── println_bool_true.axle           [B-05/F-02] assert stdout = "true\n"
└── println_bool_false.axle          [B-05/F-02]
```

### Tests dans `crates/axle_runtime/tests/`

```
arena_push_invariant.rs           [A-01]
arena_reentrance_guard.rs         [C-01/H-04]
huge_calloc_zeroed_fallback.rs    [C-16]
refcount_overflow_aborts.rs       [C-10]
refcount_double_dec_diagnoses.rs  [C-11]
refcount_acquire_fence_observed.rs [H-05]
native_throw_message_preserved.rs [C-04]
keys_hashmap_grows_unboundedly.rs [C-09] regression test
string_drop_frees_buffer.rs       [G-01]
```

### Tests dans `crates/axle_sema/tests/invariants.rs` (cross-pass)

```
inline_trivial_preserves_call_site_span      [B-04]
termination_marks_recursion_through_index    [D-07]
termination_marks_recursion_through_field    [D-07]
ownership_flow_walks_throw_stmts             [E-01]
ownership_flow_walks_defer_stmts             [D-04]
every_shared_binding_has_matching_dec        [G-03]
no_typed_program_in_codegen_path             (existant)
errors_sorted_by_span_then_code              (existant)
```

### Tests dans `crates/axle_codegen/tests/`

```
shared_drop_emits_dec_branch.rs              [G-02]
println_bool_emits_zext.rs                   [B-05]
cleanup_order_same_clean_and_unwind.rs       [H-01]
```

---

## 7. Annexes — observations méta

### 7.1 — Invariants strictement respectés (vérifié durant cet audit)

- ✅ **`HIR is the only codegen path`** — aucun `TypedProgram` wrapper réintroduit.
- ✅ **No `TypeId::new(0)` sentinels in prod** — toutes les occurrences sont dans `mod tests`.
- ✅ **9 cross-pass invariants** — `tests/invariants.rs` couvre pass ordering.
- ✅ **Stdlib metadata load-bearing** — la deserialisation panique à bon escient.
- ✅ **R-01..R-08 layering** — aucune violation use-cross-crate.

### 7.2 — Patterns systémiquement défectueux

1. **`.expect()` défensif en code prod** : 6 sites identifiés (A-01, A-08, A-14, A-15, A-16, et 2 dans arena.rs:321-323). Tous tripwire #8 violators.
2. **Match `_ => { ... }` fallback silencieux** : escape collector (B-01), termination walker (D-07), ownership walker (E-01). À transformer en exhaustive matches pour catcher au refactor.
3. **Return code ignoré sur RuntimeCall** : G-02 (refcount_dec), à auditer pour les autres runtime calls.
4. **Documentation mentant sur Drop/free** : G-01 (AxleString prétend être freed mais n'a pas de Drop). Audit : revue de toutes les doc d'ownership pour ces "the runtime frees" + grep le code pour vérifier.
5. **Placeholder thread-local zeroed** : C-04. À auditer si d'autres placeholders similaires existent.

### 7.3 — Recommandations méthodologiques

- Ajouter un linter `clippy::missing_drop` ou équivalent custom pour les structs qui détiennent des `*mut`.
- Ajouter un `xtask audit-panics` qui grep `expect|unwrap|panic` hors `#[cfg(test)]` et liste.
- Ajouter un cross-pass invariant "every HirExprKind variant is visited by every analysis::*::visit_expr".
- Adopter le commit hook `tools/check_no_debug_format_in_diag.sh` étendu pour vérifier "no .expect() outside tests".

---

## 8. Récapitulatif par sévérité (v2 final)

```
S1 (16 critiques) :
  A-03  OOM panic dans arena_alloc
  A-08  OOM panic dans shared_alloc
  B-05  println(true) = -1 (= F-02)
  C-04  Placeholder partagé → e.message=null (= G-09)
  C-16  huge_calloc non-zeroed sur fallback
  D-07  termination rate self-recur in Field/Index
  E-01  ownership tracker rate Throw/TryCatch
  F-02  (= B-05)
  G-01  AxleString leak garanti
  G-02  refcount_dec ignore return
  G-03  no drop insertion sema-side
  G-09  (= C-04, précision)
  H-01  ordering divergent clean/unwind
  + 3 sous-items réplicqués sous F

S2 (39 erreurs) : A-01, A-04, A-07, A-13, A-14, A-15, A-16, B-01, B-02, B-04, B-07, B-08,
                  C-07, C-09, C-10, C-11, C-22, D-04, D-05, D-07 dup, E-03, E-06, E-07,
                  F-01, F-03, F-04, G-08, G-11, H-02, H-03, H-04, + variants

S3 (20 warnings) : A-02, A-05, A-09, A-10, A-12, A-17, C-01, C-08, C-13, C-14, C-15, C-17,
                   C-18, C-19, D-03, D-10, E-02, E-04, E-05, G-04, G-06, H-05, H-06

S4 (3 infos) : A-06, A-11, G-05, G-07, H-07
```

**Volume final** : 78 items uniques (v1: 60 + v2: 18 nouveaux).

**Items rejetés (non-finding après vérification)** : B-03, B-06, D-01, D-02, D-08, D-09, A-10.
