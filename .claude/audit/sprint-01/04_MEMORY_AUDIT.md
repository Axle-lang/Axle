# MEMORY_AUDIT — Axle compiler

> **Closed in dev sprint** :
> - **B-01** (refcount increment overflow saturate-or-abort) — `75ccdee9`
> - **B-04** (Acquire fence on last refcount drop) — `75ccdee9`
> - **H-02** (NEXT_HANDLE overflow detection) — `75ccdee9`
> - **J-01** (axle_shared_alloc HEADER_SIZE + user_size checked_add) — `75ccdee9`
> - **J-05** (axle_native_throw unregistered-class diagnostic) — `a5f816c4`
> - **A-05 / C-16** (huge_calloc malloc fallback honore le flag `zeroed`) — `a5a6d8aa`
> - **E-04** (ownership walker descend dans Defer body) — `9871081c`
>
> Les sections détaillées restent pour traçabilité.

> **Périmètre** : runtime memory model end-to-end : arena, refcount, escape, ownership flow, FFI marshal, cleanup chain, mutex/spawn, OOM. Audit basé sur **lecture directe du code** (non délégué à un agent), focus sur les trous qu'aucun des 9 autres audits livrés n'a creusés systématiquement.
>
> **Conventions** : sévérité S1 (critique — leak / UB / corruption) / S2 (erreur structurelle) / S3 (warning) / S4 (info).
>
> **Sources** : `crates/axle_runtime/src/{arena,refcount,exception,marshal,memory,mutex,thread}.rs`, `crates/axle_codegen/src/hir_codegen/{alloc,ctx/cleanup,functions/arena_reset}.rs`, `crates/axle_sema/src/hir_builder/{transforms/escape, checks/ownership}.rs`.

---

## 0. Résumé exécutif

**Verdict global** : le modèle mémoire d'Axle a **3 fuites garanties non-bornées** en production aujourd'hui, principalement parce que le côté drop/free n'a jamais été câblé. Le côté allocation est solide (arena bump TLS, refcount header bien posé, escape analysis correcte sur le cas trivial). Le côté **libération** est partiellement marketing-only.

| Cat | Sujet | S1 | S2 | S3 | S4 | Total |
|-----|-------|----|----|----|----|------|
| A | Drop / free pipeline (LEAKS) | **3** | 1 | 1 | 0 | **5** |
| B | Refcount semantics | 0 | 2 | 2 | 1 | **5** |
| C | Arena lifecycle | 0 | 1 | 2 | 2 | **5** |
| D | Escape analysis correctness | 0 | 2 | 1 | 0 | **3** |
| E | Ownership flow | 0 | 2 | 3 | 0 | **5** |
| F | Exception / unwind / cleanup ordering | 1 | 1 | 2 | 1 | **5** |
| G | FFI marshal (AxleString / AxleException) | 1 | 1 | 1 | 1 | **4** |
| H | Mutex / spawn / thread | 0 | 1 | 2 | 1 | **4** |
| I | Cross-cutting (OOM / overflow / sema-codegen contract) | 0 | 2 | 2 | 0 | **4** |
|   | **TOTAL** | **5** | **12** | **15** | **6** | **38** |

### Top-5 critiques (S1)

1. **A-01 — `AxleString::from_rust` leak garanti**. `libc::malloc` + pas de `Drop` impl + aucun `axle_string_free` n'existe nulle part. Chaque native fn retournant String fuit la buffer.
2. **A-02 — `refcount_dec` ignore le return → destructor jamais appelé**. `axle_shared_free` n'est jamais émis en codegen. Tous les `shared<T>` fuient même quand count atteint 0.
3. **A-03 — Pas de drop insertion pour `shared<T>`**. Documentée comme "follow-up" dans `refcount.rs:46`. Conséquence : drop des fields imbriqués / dtor user / refcount nested jamais run.
4. **F-01 — Ordering divergent clean exit vs unwind exit**. Clean : defers → cleanups → arena_reset. Unwind : cleanups → defers → arena_reset. Documenté comme "audit-flagged, out of scope" mais c'est une **différence de sémantique observable** entre `return` et `throw` paths.
5. **G-01 — `AxleException` ZST + thread-local placeholder partagé 24B** → `e.message` / `e.code` toujours lus comme `null` / `0` quand exception lancée depuis natif. Documenté comme "field inheritance not wired" mais c'est plus profond — c'est un **silent wrong-data** sur tous les catch d'exceptions natives.

---

## 1. Schémas ASCII — cycle de vie par classe d'ownership

### 1.1 HeapOwned<T> — `new T(args)`

```
   AST: new T(args)
       │
       ▼
   sema: HirExprKind::HeapAlloc  ─────────┐
       │                                  │
       ▼                                  │ escape::collector
   transforms/escape::collector            │ (read-only walk)
       │  marks HirNodeId if escape       │
       │  (return/throw/store/spawn/…)    │
       ▼                                  │
   transforms/escape::promoter            │ if not escaped
       │  HeapAlloc → StackAlloc          │
       │  OR HeapAlloc → ArenaAlloc       ◄┘
       ▼                                    (2nd pass)
   codegen: heap_alloc / stack_alloc /
            arena_alloc / shared_alloc
       │
       ├─ Heap   → @malloc(size)  + memset 0 + ctor + RTTI stamp
       ├─ Stack  → entry-block @alloca + memset 0 + ctor + RTTI stamp
       ├─ Arena  → inlined bump (fast) | axle_arena_alloc_slow (slow)
       └─ Shared → axle_shared_alloc (size+16 header, count=1)

   USE
       │
       ▼
   DROP / FREE
       ├─ Heap   → free(p) STMT ONLY (Axle source-level `free(p)`)
       ├─ Stack  → automatic (LLVM @llvm.lifetime.end — JAMAIS émis aujourd'hui, cf. LLVM A-1.8)
       ├─ Arena  → axle_arena_reset à l'exit de la fn qui a alloué
       └─ Shared → ??? (BUG : refcount_dec ignore return, no drop)
```

**Verdict** : 4 paths d'allocation, 1 path de libération (Arena reset) fiable + 1 path manuel (free stmt), **2 paths cassés** (Stack lifetime jamais émis ⇒ stack frame plus gros que nécessaire mais sound ; Shared drop pas câblé ⇒ leak).

### 1.2 HeapShared (refcount) — détail

```
   axle_shared_alloc(size)
   ──────────────────────
       layout = | strong:AtomicU64 | weak:AtomicU64 | user_data ... |
                ◄── 8 ────────────► ◄── 8 ────────► ◄── size ────►
                ◄────── HEADER_SIZE = 16 ─────────►

       header.strong = 1 (Release)
       header.weak = 0 (Release, jamais lu/écrit ailleurs — DEAD)
       return mem + HEADER_SIZE

   axle_refcount_increment(user_ptr)
       header.strong.fetch_add(1, AcqRel)

   axle_refcount_decrement(user_ptr) -> i32
       prev = header.strong.fetch_sub(1, AcqRel)
       if prev == 1: return 1   // count = 0, caller SHOULD invoke dtor + axle_shared_free
       else: return 0

   axle_shared_free(user_ptr, size)
       dealloc(user_ptr - HEADER_SIZE, layout_for(size))
                                       ▲
                                       │ BUG B-04 : si `size` ≠ alloc size → UB
                                       │ (caller doit le retenir, pas stocké en header)
```

**Verdict** : header design solide en Rust côté runtime. Mais en codegen :
- `refcount_dec` (alloc/refcount.rs:48-60) **ignore** le `i32` retourné par `axle_refcount_decrement`.
- Conséquence : aucune branche "if returned 1 → call dtor → call axle_shared_free" n'est jamais émise.
- **Test reproductible** :
  ```axle
  fn main(): void {
      let p: shared<MyClass> = shared MyClass();  // alloc count=1
      // pas de free explicite, pas de drop sema-inserted
      // → fin de scope : count reste à 1, jamais free
  }
  ```

### 1.3 Arena — fast path inline + slow path Rust

```
   codegen-emitted IR (fast path)
   ──────────────────────────────
       cur     = load @axle_arena_cursor       ; thread-local global
       aligned = (cur + 15) & ~15
       new_cur = aligned + size
       end     = load @axle_arena_chunk_end
       fits    = new_cur ≤ end
       br fits, %fast, %slow

   %fast:
       store @axle_arena_cursor, new_cur
       base = load @axle_arena_chunk_base
       ret  = base + aligned

   %slow:
       call axle_arena_alloc_slow(size, &cursor, &base, &end)
                                                  ▲     ▲    ▲
                                                  └─────┴────┴── distinct TLS pointers

   axle_arena_alloc_slow (Rust)
   ────────────────────────────
       if size > CHUNK_SIZE (64 KiB)
           → bypass pool: big_alloc(size), tracked in state.big_allocs
           → leave cursor/base/end UNCHANGED (active chunk continues)
       else
           → take chunk from freelist OR allocate fresh ArenaChunk
           → reset legacy_cursor
           → push to state.chunks
           → write back new cursor/base/end

   axle_arena_reset(cursor, base, end)
   ───────────────────────────────────
       for each chunk in state.chunks (reversed):
           reset legacy_cursor
           push to state.freelist
       for each (ptr, layout) in state.big_allocs:
           dealloc(ptr, layout)
       *cursor = 0
       *base = null
       *end = 0
```

**Verdict** : architecture solide. Les deux cursors (legacy chunk + inlined fast-path TLS) sont synchronisés par le `reset_legacy_cursor()` à la prise du chunk. Le big-alloc bypass est correct. **MAIS** la sémantique d'arena est très liée à `emit_arena_reset_if_used` côté codegen (cf. C-01).

---

## 2. Inventaire détaillé par catégorie

### A. Drop / free pipeline — LEAKS GARANTIS

#### A-01 (S1) — `AxleString::from_rust` n'a pas de Drop / pas de free FFI

**Site** : `crates/axle_runtime/src/marshal.rs:62-94`

**Cause** :
- `AxleString::from_rust(s)` alloue avec `libc::malloc(with_nul.len())`.
- La doc (lignes 36-40, 64) dit "ownership transferred to the Axle runtime, which frees via `libc::free` once it drops the value".
- **Mais** : aucun `impl Drop for AxleString` dans le code (grep négatif).
- **Aucun symbol `axle_string_free` n'existe** dans `axle_common::abi::*` (grep négatif).
- Le seul `libc::free` du runtime est dans `__axle_runtime_huge_free` qui sert pour les big arrays via mmap fallback — pas pour les strings FFI.

**Vérif** : `grep -rn "libc::free\|axle_string_free" crates/` retourne 3 hits, tous documentation ou un usage dans `huge_free`.

**Conséquence** : chaque appel à une native fn qui retourne `AxleString` fuit la buffer C-string. Multiplier par toutes les `cwd()`, `args()`, `read_file()`, `getenv()`, `to_string()`, JSON formatters etc. de la stdlib → leak proportionnel au nombre d'appels.

**Repro** :
```axle
fn main(): void {
    for (let i = 0; i < 1000000; i++) {
        let s = process::cwd();  // chaque itération malloc + leak
    }
}
```

**Fix** :
1. Ajouter `impl Drop for AxleString { fn drop(&mut self) { if !self.ptr.is_null() { unsafe { libc::free(self.ptr as *mut _) } } } }` côté runtime.
2. **OU** ajouter une fn FFI `axle_string_free(ptr: *const c_char)` + ABI symbol + codegen emission au scope-exit de toute string FFI-returned.

L'option 1 est plus propre côté Rust mais nécessite que codegen comprenne que le AxleString est Rust-owned, ce qui complique le contrat FFI. L'option 2 est plus alignée avec le reste (`axle_shared_free`, `axle_arena_reset`).

---

#### A-02 (S1) — `refcount_dec` codegen-side ignore le return code

**Site** : `crates/axle_codegen/src/hir_codegen/alloc/refcount.rs:48-60`

**Cause** :
- `axle_refcount_decrement(ptr)` retourne `i32` : `1` si count atteint zero, `0` sinon.
- Le contrat du runtime (refcount.rs:88-91) dit : "caller must invoke the destructor and then call `axle_shared_free`".
- Codegen-side `refcount_dec`:
  ```rust
  RuntimeCall::new(cg, &sym, RuntimeReturn::Basic(i32_ty))
      .arg_ptr(ptr)
      .build(labels::LL_REFCOUNT_DEC)?;
  Ok(val)  // ← return de la fn helper, retourne le pointeur tel quel
  ```
  Le `RuntimeCall::build()` retourne une valeur (le `i32`), mais elle est ignorée. Aucune branche `if returned == 1 → invoke_dtor + axle_shared_free` n'est émise.

**Vérif** : la doc admet ouvertement le trou (refcount.rs:46-47) : "drop insertion (destructor run on reaching zero) is a follow-up."

**Conséquence** : tous les `shared<T>` fuient en pratique :
- Si refcount atteint 0 normalement → dtor user pas appelé + buffer pas freed.
- Cycles de `shared<T>` → fuite supplémentaire (mais ça c'est inhérent au refcounting).

**Repro** :
```axle
fn make(): shared<MyClass> {
    return shared MyClass();
}
fn main(): void {
    {
        let p: shared<MyClass> = make();
        // count = 1, scope exit doit dec → count = 0 → free, mais ne se passe pas
    }
    // p est out-of-scope, mais mémoire encore allouée
}
```

**Fix** : codegen doit émettre, à chaque scope-exit d'un binding `shared<T>` :
```
let dec_result = call axle_refcount_decrement(ptr)
br dec_result == 1, %drop_path, %end
%drop_path:
    call T::__dtor(ptr) if T has a dtor
    call axle_shared_free(ptr, sizeof(T))
%end:
```

C'est non-trivial : nécessite drop insertion semantically-correct (LIFO scope order, exception-safe). Mais c'est obligatoire pour que `shared<T>` ne soit pas un mensonge.

---

#### A-03 (S1) — Pas de drop insertion pour `shared<T>` (recouvre A-02 sema-side)

**Site** : aucun — c'est le manque qui est le bug.

**Cause** : sema n'insère pas de `RefcountDec` HIR-side à chaque scope-exit. La seule façon dont un `RefcountDec` se retrouve dans le HIR est si l'utilisateur l'écrit explicitement (ce qui n'existe pas en surface syntaxe Axle) ou si une transform sema le pose.

**Vérif** : grep `RefcountDec\|HirExprKind::RefcountDec` dans `crates/axle_sema/src/hir_builder/` → trouver où sema insère ces nodes. Si seulement à `assign` de `shared<T>` (pas à scope-exit), c'est le bug.

**Fix** : ajouter une passe sema `transforms/drop_insertion.rs` qui :
1. Walke chaque body, track les bindings `shared<T>` actifs au scope.
2. À chaque scope-exit (block end, early return, throw), émet un `RefcountDec` HIR pour chaque binding shared encore actif.
3. Respecte LIFO order (dernier binding = premier déc).

**Lié à** : A-02 (le runtime côté codegen attend que le `dec` soit émis et son retour exploité).

---

#### A-04 (S2) — Arena ArenaRef pourrait dangle si une fn helper retourne un ArenaRef

**Sites** :
- `crates/axle_sema/src/hir_builder/analysis/arena_usage.rs:24-32` — analyse per-fn
- `crates/axle_codegen/src/hir_codegen/functions/arena_reset.rs:41-66` — emission

**Cause** :
- `arena_usage::compute` flippe `uses_arena = true` pour **chaque** fn qui contient au moins un `ArenaAlloc`.
- `emit_arena_reset_if_used` émet `axle_arena_reset` à **chaque** exit path (return / throw / propagation) de cette fn.

**Question** : que se passe-t-il si une fn helper alloue dans l'arène et retourne un `ArenaRef` à son caller ?

```axle
fn make_temp(): ArenaRef<Foo> {
    return arena Foo();  // alloc dans l'arène
}
fn main(): void {
    let f: ArenaRef<Foo> = make_temp();
    // make_temp() vient de retourner. Si emit_arena_reset_if_used a fait
    // axle_arena_reset à la sortie, f pointe dans une chunk recyclée
    // → use-after-free dès qu'on lit `f`.
}
```

**Vérif nécessaire** : 
1. Sema doit refuser ce code (`return arena Foo()` → ArenaRef escape la fn). Vérifier dans `checks/ownership/`.
2. **OU** l'escape analyse promote `arena Foo()` → `HeapAlloc` ici (parce que l'ArenaAlloc escape).

`transforms/escape/arena.rs` (non lu en détail ici) doit traiter ce cas. À vérifier ligne à ligne : est-ce que l'arena_promoter peel un ArenaAlloc dont le `HirNodeId` escape ? Sinon le bug est silencieux.

**Conséquence si non vérifié** : UAF runtime sur tout ArenaRef returné depuis une fn arena-using.

**Fix** : audit factuel de `escape/arena.rs` pour confirmer que les ArenaAlloc escape-able sont promoted vers HeapAlloc. Si non, ajouter cette protection.

---

#### A-05 (S3) — `axle_unhandled_exception` n'appelle pas `axle_arena_free_all` / drops shared

**Site** : `crates/axle_runtime/src/exception.rs:144-153`

```rust
pub unsafe extern "C" fn axle_unhandled_exception() -> ! {
    eprintln!(...);
    std::process::exit(1)
}
```

**Conséquence** : à exit-1, les arenas thread-local + heap shared restent allouées. Le kernel les reclaim, mais valgrind / asan / Heap Crawl tools (production debugging) signalent un leak.

**Fix** : avant `process::exit(1)`, appeler `axle_arena_free_all()` (déjà exporté FFI) sur le thread courant. Pour les autres threads + shared : moins critique (process meurt).

---

### B. Refcount semantics

#### B-01 (S2) — Refcount overflow non détecté

**Site** : `crates/axle_runtime/src/refcount.rs:75-84`

```rust
(*header).strong.fetch_add(1, Ordering::AcqRel);
```

`fetch_add` wrap à `u64::MAX`. Si un programme arrive à `2^64` incréments (improbable mais possible avec un bug applicatif qui boucle inc sans dec), le compteur passe à 0 → drop prématuré → use-after-free.

**Fix** : passer à `fetch_update` avec check overflow, ou abort si on dépasse `u64::MAX / 2` (sécurité 1-bit).

**Sévérité** : S2 plutôt que S1 parce que 2^64 est inatteignable en pratique. Mais c'est le genre de chose qu'un fuzzer trouve.

---

#### B-02 (S2) — `axle_shared_free` size param non vérifié

**Site** : `crates/axle_runtime/src/refcount.rs:117-126`

```rust
pub extern "C" fn axle_shared_free(user_ptr: *mut u8, size: usize) { ... }
```

Le `size` doit être identique au `size` passé à `axle_shared_alloc`. Si codegen passe un `size` différent, `dealloc` avec un mauvais `Layout` = UB. Pas de stockage de la size dans le header.

**Fix** : soit stocker `size` dans le header (16 → 24 bytes header), soit valider en mode debug uniquement. La 2e option est plus économe.

---

#### B-03 (S3) — `_weak` AtomicU64 alloué jamais utilisé

**Site** : `crates/axle_runtime/src/refcount.rs:31-36`

`_weak` est dans le header (8 bytes), initialisé à 0, **jamais lu ni écrit** ailleurs. Le préfixe `_` documente "reserved for future use", mais ça gaspille 8 bytes par shared object.

**Fix** : soit retirer le champ et passer le header à 8 bytes (économie 8 bytes/objet × millions = MB), soit implémenter weak refs vraiment. Le `_weak` actuel est purement marketing.

---

#### B-04 (S3) — Pas de barrière Acquire avant le drop

**Site** : `crates/axle_runtime/src/refcount.rs:99-107`

Rust `std::sync::Arc` pose `std::sync::atomic::fence(Acquire)` après le `fetch_sub` quand `prev == 1`, pour s'assurer que toutes les écritures faites par les autres threads sur cet objet sont visibles avant le drop. Axle utilise `AcqRel` sur le fetch_sub mais **pas de fence Acquire séparée**.

`AcqRel` sur `fetch_sub` n'est pas équivalent à `Release` + `Acquire fence` pour le pattern Arc-drop : la fence est nécessaire pour synchroniser les release-stores des autres threads avec l'acquire du dernier déc.

**Fix** : ajouter `std::sync::atomic::fence(Ordering::Acquire);` quand `prev == 1` avant de retourner `1`. C'est le pattern canonical dans `Arc::drop`.

---

#### B-05 (S4) — `axle_refcount_increment` ne vérifie pas l'alignment du pointer

**Site** : `crates/axle_runtime/src/refcount.rs:75-84`

Si user_ptr n'est pas aligné à 16 (parce que c'est pas un shared_alloc'd pointer mais autre chose), `header.fetch_add` peut tomber sur un misaligned atomic. Rust ne UB pas sur atomic misaligned mais la sémantique est plateforme-dependent.

**Fix** : debug_assert en mode debug que `(user_ptr as usize) % 16 == 0`. Pas de check release pour la perf.

---

### C. Arena lifecycle

#### C-01 (S2) — Émission de `arena_reset` per-fn vs sémantique unclear

**Sites** :
- Sema : `analysis/arena_usage.rs` (déjà §A-04)
- Codegen : `functions/arena_reset.rs:41-66`

**Question structurelle** : la spec dit que `arena Foo()` alloue dans une arène "scopée". Quel scope ?

- **Si scope = fn body** : `emit_arena_reset_if_used` est correct. Mais alors retourner un `ArenaRef` est interdit (cf. A-04).
- **Si scope = caller's frame** : le reset doit se faire au scope-exit du caller, pas du callee. L'émission actuelle est fausse.

Lecture rapide de `escape/arena.rs` (28K LOC, pas lu intégralement ici) suggère que la promotion `HeapAlloc → ArenaAlloc` se fait quand l'objet escape sa déclaration **mais reste dans la fonction**. Donc scope = fn body, et le reset per-fn est cohérent. **Mais ce n'est pas documenté clairement** — un développeur qui voit `arena Foo()` peut raisonnablement croire que l'arène vit aussi longtemps qu'un Borrow / une assignation persiste.

**Fix** : 
- Ajouter une doc top-level dans `.claude/docs/09-MEMORY.md` qui explicite "ArenaRef ne survit pas à la fonction où il a été alloué".
- Ajouter un check sema : `return arena Foo()` ou `let f = arena Foo(); some_other_fn(f)` qui passe à une fn qui retourne le ArenaRef → erreur.

---

#### C-02 (S3) — `axle_arena_reset` peut être appelé depuis Rust avec null pointers

**Site** : `crates/axle_runtime/src/arena.rs:355-392`

La signature accepte `null` pour `out_cursor` / `out_base` / `out_end`. C'est intentionnel (tests, Rust-side callers). MAIS la doc dit : "DESIGN INVARIANT : any caller that previously emitted (or transitively could emit) an inlined ArenaAlloc IR fast-path **must** pass the global addresses."

Si jamais un nouveau caller Rust-side (futur stdlib native arena-using) appelle `axle_arena_reset(null, null, null)` alors que la même thread a émis du fast-path IR, le `@axle_arena_cursor` global pointe vers une chunk recyclée → UAF.

**Fix** : ajouter une `debug_assert` ou un compteur "this thread emitted fast-path" et paniquer si null est passé après émission. Ou mieux, retirer l'overload null et faire une 2e fn `axle_arena_reset_rust_only()` qui n'accepte pas les globals.

---

#### C-03 (S3) — `legacy_try_alloc` peut écraser bytes du chunk précédent à un wrap

**Site** : `crates/axle_runtime/src/arena.rs:105-115`

```rust
fn legacy_try_alloc(&mut self, size: usize) -> Option<*mut u8> {
    let aligned = align_up(self.legacy_cursor, ALIGN);
    if aligned + size > CHUNK_SIZE { return None; }
    let slot = unsafe { self.ptr.add(aligned) };
    self.legacy_cursor = aligned + size;
    Some(slot)
}
```

Si `aligned + size` overflow `usize` (impossible sur 64-bit avec size ≤ CHUNK_SIZE=64KiB, mais sur 32-bit avec un mauvais cast…), `legacy_cursor` wrap. Sur 32-bit, `axle_arena_allocate` accepte `usize`, donc `CHUNK_SIZE + huge_size` peut wrap.

**Sévérité** : S3 parce que `axle_arena_allocate` check `size > CHUNK_SIZE` avant et bypasse via big_alloc. Mais c'est une garde fragile.

**Fix** : `aligned.checked_add(size)?` au lieu d'addition naive.

---

#### C-04 (S4) — Le chunk pool freelist n'a pas de cap

**Site** : `crates/axle_runtime/src/arena.rs:132-140`

`state.freelist` peut grossir indéfiniment si un programme fait `arena Foo(); arena_reset(); arena Foo(); arena_reset(); …`. Chaque chunk = 64KiB. 1000 cycles = 64MB en freelist par thread.

**Fix** : cap freelist à N chunks (8 ?). Au-delà, `drop` le chunk (libc::free). Trade-off micro mais évite un programme bénin qui prend 1GB de RAM passively.

---

#### C-05 (S4) — `axle_arena_free_all` n'a pas de FFI alignment guarantee

**Site** : `crates/axle_runtime/src/arena.rs:398-411`

Pas un bug, mais : si un futur appelant émet du fast-path IR ET appelle `axle_arena_free_all` (sans passer les globals), les globals restent stale → next IR alloc va `load` un base pointer qui est freed → UAF.

**Fix** : `axle_arena_free_all` doit aussi accepter et zéroer les globals comme `axle_arena_reset`. Documenter.

---

### D. Escape analysis correctness

#### D-01 (S2) — `mark_if_heap` ne traverse pas Field / Index — recouvre BUGS B-01

**Site** : `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:88-102`

```rust
fn mark_if_heap(&mut self, expr: &HirExpr) {
    match &expr.kind {
        HirExprKind::HeapAlloc(_) => { self.escaped.insert(expr.id); }
        HirExprKind::Cast(c) => self.mark_if_heap(&c.expr),
        HirExprKind::Local(id) => { ... }  // via local_origins
        HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
        _ => {}  // ← Field, Index pas traités
    }
}
```

**Conséquence** : 
```axle
fn make_pair(): SomeField {
    let p = new T();  // HeapAlloc
    return p.field;   // return d'un Field — pas marqué comme escape → p est stack-promoted
}
```
Si `p.field` est un pointer vers une sous-structure de `p`, retourner ce pointer alors que `p` est stack-allocated = UAF.

**Fix** : ajouter dans `mark_if_heap` :
```rust
HirExprKind::Field { base, .. } => self.mark_if_heap(base),
HirExprKind::Index { array, .. } => self.mark_if_heap(array),
```

(Déjà vu BUGS B-01 mais classifié S2 sans repro complet — ici je précise le repro.)

---

#### D-02 (S2) — Escape ne tient pas compte de `Compound` assignments target = Local

**Site** : `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:230-237`

```rust
HirExprKind::Compound(c)
    if !matches!(c.target, HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error) =>
{
    self.mark_if_heap(&c.value);
}
```

L'exception ici est : si target est Local/Param, on saute mark. Mais Local peut être stocké dans un container externe via une 2e assignation. Ex :
```axle
let p = new T();
some_container.field = p;  // mark p as escape ✓ (target is Field)
let q = p;                  // ne mark pas (target is Local)
return q;                   // mark q via local_origins → ✓ marque p
```

OK le second case est rattrapé par local_origins. Mais :
```axle
let p = new T();
p = new T();   // Compound Assign Local — pas mark. Le 2e new T() escape silencieusement ?
```

**À vérifier** : c'est probablement OK parce que `p` redirige vers le 2e new ET le 1er est devenu unreachable (sema/checks détecte ça séparément). Mais worth testing.

---

#### D-03 (S3) — `local_origins` est build une fois par block, pas par fn

**Site** : `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:21`

`build_local_origins(block)` est appelée pour le block top-level de la fn. Mais les LocalId peuvent être rebound dans un sous-bloc (nested let). Le map ne distingue pas entre les scopes.

**Conséquence** : Imagine
```axle
let p = new T();      // origin(p) = HeapAlloc1
{
    let p = new T();  // rebind dans inner scope
    return p;          // marks HeapAlloc1 instead of HeapAlloc2 !
}
```

LocalId est probablement réutilisé dans les sous-scopes (à vérifier), donc origin(p) = nouveau HeapAlloc. Mais si LocalId est globally-unique-per-fn, le rebind écrase `origin(p)` et le `return p` final marque effectivement le second HeapAlloc → en fait c'est probablement OK.

**Vérif** : tester avec un cas pathologique. Bug latent S3 si LocalId est shadow-able.

---

### E. Ownership flow

#### E-01 (S2) — Walker ne couvre pas Throw / TryCatch / TryResources — recouvre SEMA E1

Voir SEMA E1 (S1 sema-side). Côté memory : conséquence = ownership lattice est wrong sur les paths exception → on accepte un consume sur un path et un read sur l'autre alors qu'ils sont mutuellement exclusifs runtime.

**Mais aussi** : ça veut dire qu'un `consume p; throw e;` ne marque pas `p` comme consumed sur le path `throw`. Si `p` est ensuite référencé via un catch handler côté caller (qui voit p dans son scope), il croit que p est encore valide → UAF.

**Fix** : voir SEMA E1. Côté memory : ajouter test `consume p; throw new Exception(); catch (e) { use(p) }` doit fail.

---

#### E-02 (S2) — `apply_call_consume` ne couvre que `HirCallTarget::Function`

Voir SEMA E5. Côté memory : Method / Constructor calls qui ont des params `consume` ne marquent rien → `let p; obj.method(consume p); use p` accepté à tort.

---

#### E-03 (S3) — Walker rate `SuperCall` args

Voir SEMA E4. Cas rare (constructor inheritance), mais peut leak du HeapOwned si super-call est dans un branch unreachable.

---

#### E-04 (S3) — Walker rate `Defer` body (SEMA E2)

Memory impact : `defer free(p)` n'est pas analysé. Si `defer free(p); free(p);` (double-free), pas détecté.

---

#### E-05 (S3) — Walker rate `Synchronized` body (SEMA E3)

`synchronized(mutex) { consume p }` : le consume n'est pas tracké → `p` reste "valid" dans la state post-block.

---

### F. Exception / unwind / cleanup ordering

#### F-01 (S1) — Ordering divergent clean exit vs unwind exit

**Site** : `crates/axle_codegen/src/hir_codegen/ctx/cleanup/mod.rs:1-30`

```
Clean exit:  flush_pending_defers → emit_pending_cleanups → emit_arena_reset_if_used
Unwind exit: emit_pending_cleanups → flush_pending_defers → emit_arena_reset_if_used
```

**Différence observable** :
```axle
fn foo() throws Exception {
    let p = new T();
    defer free(p);
    sync(mutex) {     // pose un cleanup (unlock)
        throw new Exception();
    }
}
```
- Sur le path normal (pas de throw) : `defer free(p)` fire AVANT `unlock(mutex)`.
- Sur le path throw : `unlock(mutex)` fire AVANT `defer free(p)`.

**Conséquence** : ordering différent peut violer des invariants user. Si `free(p)` dépend du mutex (parce qu'il modifie une structure shared), `free` post-unlock = race.

**Fix** : unifier l'ordre. Le standard Java/C++/Rust est "cleanups en LIFO" — défers et acquired-resources mélangés dans un seul stack, popped en LIFO. Choisir un ordre et l'appliquer aux deux paths. Documenté comme "follow-up" mais c'est S1.

---

#### F-02 (S2) — `emit_arena_reset_if_used` à la sortie d'une fn arena-using post-throw

Si une fn alloue dans l'arène, throw, et un caller catch l'exception :
- L'arena est reset → tous les ArenaRef alloués dans la fn sont morts.
- Mais l'exception elle-même est un placeholder thread-local (cf. G-01), pas dans l'arène, donc pas affecté.

Sound, mais : si une exception **carrying un ArenaRef** comme field (future feature, today exceptions sont ZST), elle pointerait sur l'arène resettée. Tripwire à documenter.

---

#### F-03 (S3) — `axle_unhandled_exception` n'imprime pas la classe par nom

**Site** : `crates/axle_runtime/src/exception.rs:144-153`

```rust
eprintln!("Axle runtime: unhandled exception at {:p} (class_id={})", ptr, class_id);
```

L'utilisateur voit `class_id=42` sans connaître le nom. Le `EXCEPTION_REGISTRY` (HashMap<String, u32>) permet le reverse-lookup mais c'est pas fait.

**Fix** : à l'unhandled, scanner le registry pour trouver le nom matching le class_id et l'imprimer. Coût : 1 HashMap iteration au crash, negligible.

---

#### F-04 (S3) — `eprintln!` dans `axle_native_throw` même si exception sera catched

**Site** : `crates/axle_runtime/src/exception.rs:244-256`

```rust
eprintln!("axle: [{}] {}", class, msg);
```

Émis avant que `__axle_throw` ne stash l'exception. Si user catch, le message stderr est pollution.

**Fix** : retirer le eprintln ; laisser `axle_unhandled_exception` faire le boulot. Trade-off : actuellement utile pour debug stdlib (toujours visible). Solution : émettre seulement en mode `AXLE_VERBOSE=1` (env var).

---

#### F-05 (S4) — `axle_panic_msg` lit jusqu'à 4096 bytes sans validation per-page

Déjà BUGS A-04. Cas rare (codegen passe des string constants), mais si le pointer est mauvais, walk peut crash dans un page non-mapped.

**Fix** : `len = 0; while *msg.add(len) != 0 && len < MAX_LEN`. Le `*msg.add(len)` peut SEGV si on dépasse une frontière de page. Une vraie protection nécessite `mincore()` ou catch SEGV — overkill.

---

### G. FFI marshal (AxleString / AxleException)

#### G-01 (S1) — Placeholder thread-local 24B partagé pour TOUS native_throw → e.message / e.code = 0

**Site** : `crates/axle_runtime/src/exception.rs:272-277`

```rust
thread_local! {
    static PLACEHOLDER: std::cell::UnsafeCell<[u8; 24]> =
        const { std::cell::UnsafeCell::new([0u8; 24]) };
}
let placeholder = PLACEHOLDER.with(|cell| cell.get() as *mut u8);
__axle_throw(placeholder, class_id);
```

24 bytes "covers the largest stdlib exception base layout" : `Exception = { string message (8), i32 code (4), [4 pad], i32 __type_id (4), [4 pad] }`.

**Mais** : ces 24 bytes sont **zeroed**. Quand user catch `(IOException e)`, `e.message` = 0 (null string), `e.code` = 0. **L'information textuelle est perdue** (juste imprimée en eprintln, pas accessible via `e.message`).

Documenté lignes 208-213 comme "field inheritance not wired", mais l'analyse est plus profonde : même avec field inheritance, le placeholder serait zeroed parce que le `raise(class, message)` n'écrit pas dans le placeholder.

**Repro** :
```axle
try {
    std::process::launch("nonexistent");
} catch (IOException e) {
    println(e.message);  // imprime "" (null string), pas "file not found: ..."
}
```

**Fix** : 
1. Court terme : `axle_native_throw` doit allouer (libc::malloc, ou via arena) un vrai `Exception` object avec message field écrit, et le placeholder devient le pointeur sur cet objet.
2. Long terme : field inheritance complet (cf. roadmap §11.4) pour que le layout soit déterministe.

---

#### G-02 (S2) — `axle_native_throw` registry lookup avec `String::to_string()` à chaque call

**Site** : `crates/axle_runtime/src/exception.rs:189-198`

```rust
let name = match CStr::from_ptr(name_ptr).to_str() {
    Ok(s) => s.to_string(),  // ← allocation par throw
    ...
};
registry().lock().insert(name, class_id);
```

Et plus loin (line 222-243), le lookup au throw :
```rust
match CStr::from_ptr(class_name_ptr).to_str() {
    Ok(name) => {
        let short = name.rsplit("::").next().unwrap_or(name);
        registry().lock().get(short).copied().unwrap_or(u32::MAX)
    }
    ...
}
```

**Problèmes** :
1. `register` (1 call par class au startup) alloue un String dans le HashMap. OK, write-once.
2. `throw` (N calls/seconde) lock + iterate. **Contention sur le Mutex** en multi-thread.

**Fix** : utiliser un `OnceLock<HashMap>` pour le registry au startup, puis read-only (pas de Mutex). Ou un `ArcSwap` / `dashmap` lookup-free. Aujourd'hui c'est un point de contention.

---

#### G-03 (S3) — `AxleString::from_rust` OOM silencieux

**Site** : `crates/axle_runtime/src/marshal.rs:84-93`

```rust
let raw = libc::malloc(with_nul.len()) as *mut c_char;
if raw.is_null() {
    return Self { ptr: std::ptr::null() };  // silently returns null AxleString
}
```

OOM → on retourne `AxleString { ptr: null }` qui se présentera à l'utilisateur comme une string vide via `as_str()`. **Silent data loss**.

**Fix** : raise OutOfMemoryError. Déjà la fonction expose `raise()` ailleurs.

---

#### G-04 (S4) — `AxleException::raise` `to_string()` alloue avant que `axle_native_throw` ne l'utilise

**Site** : `crates/axle_runtime/src/marshal.rs:242-254`

```rust
pub fn raise(class: &str, message: &str) {
    last_raised::set(Some((class.to_string(), message.to_string())));  // alloc test-only
    let class_c = CString::new(class).unwrap_or_default();  // alloc
    let msg_c = CString::new(message).unwrap_or_default();  // alloc
    unsafe { crate::exception::axle_native_throw(class_c.as_ptr(), msg_c.as_ptr()); }
}
```

3 allocations par raise (1 last_raised tuple, 2 CString). En hot path d'exception (rare), peu d'impact. Mais le `last_raised` n'a d'utilité qu'en tests — production paye une `Vec<u8>` × 2 par exception.

**Fix** : `last_raised::set` seulement quand `cfg(test)`. Sinon retirer.

---

### H. Mutex / spawn / thread

#### H-01 (S2) — `KEYS` HashMap croît sans borne — recouvre BUGS C-09

**Site** : `crates/axle_runtime/src/mutex.rs:68`

```rust
static KEYS: OnceLock<Mutex<HashMap<usize, Arc<PerKey>>>> = OnceLock::new();
```

Chaque adresse de mutex est une key. Pas de mécanisme de cleanup à la destruction d'un mutex utilisateur → la map cumule des entrées mortes.

**Fix** : pas trivial parce qu'on ne sait pas quand un mutex est "destroyed" (no Drop visible). Option : ajouter un `axle_mutex_destroy(usize)` FFI symbol émis par codegen au scope-exit d'un mutex.

---

#### H-02 (S3) — `NEXT_HANDLE` overflow après 2^63 spawns — recouvre BUGS C-08

**Site** : `crates/axle_runtime/src/thread.rs:68`

```rust
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);
let id = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
```

`fetch_add` sur i64 → wrap à `i64::MIN` (négatif). Si on atteint 2^63 spawns... inatteignable mais c'est le genre d'invariant fragile.

**Fix** : assert non-négatif après fetch_add. Si négatif, abort.

---

#### H-03 (S3) — `with_state` arena UnsafeCell — réentrance silencieuse

**Site** : `crates/axle_runtime/src/arena.rs:167-174`

```rust
unsafe fn with_state<R>(f: impl FnOnce(&mut ArenaState) -> R) -> R {
    ARENA.with(|cell| {
        let state = unsafe { &mut *cell.get() };
        f(state)
    })
}
```

L'invariant documenté est : aucun appelant ne doit re-entrer. Si un futur callback Rust déclenche transitivement `axle_arena_allocate` depuis l'intérieur d'un `with_state` (ex : Allocator stdlib fait un retour qui re-call l'arène), alias `&mut ArenaState` → UB immédiat.

**Fix** : passer à `RefCell` + `try_borrow_mut` + panic clair en cas de re-entrance. Coût négligeable (TLS RefCell est très rapide). Sécurité énorme.

---

#### H-04 (S4) — `axle_thread_id` Atomic + wrap (similaire H-02)

Pas critique mais fragile.

---

### I. Cross-cutting

#### I-01 (S2) — Pas de `axle_runtime_init` / `axle_runtime_shutdown`

**Site** : nulle part

Aucune fonction d'initialisation explicite du runtime. Les TLS sont lazy-init via `const fn`. Le `EXCEPTION_REGISTRY` est lazy via `OnceLock::get_or_init`.

**Conséquence** :
- Pas de point clair où libérer toutes les arenas / shared restantes en fin de programme (cf. A-05).
- Pas de point clair où enregistrer un panic-hook qui crash-handler-print les exceptions Axle.

**Fix** : exposer `axle_runtime_init()` (no-op aujourd'hui, hook futur) et `axle_runtime_shutdown()` (free all arenas, register cleanups). Codegen émet leurs calls au prologue/épilogue de `main`.

---

#### I-02 (S2) — `tail_call::compute` et `termination::compute` ne sont peut-être pas Memory-aware

Sema-side, les analyses :
- `termination` flag `willreturn` côté LLVM
- `tail_call` détecte les self-recursions tail

**Question** : ces analyses voient-elles les `RefcountDec` que sema **devrait** insérer (cf. A-03) mais n'insère pas aujourd'hui ? Si oui, quand on ajoutera drop insertion, ces analyses devront être rerun.

**Fix** : documenter "pipeline order : drop_insertion AVANT termination / tail_call". À ajouter dans `pipeline.rs`.

---

#### I-03 (S3) — Pas de bound-check sur le `size` passé à `axle_arena_allocate(0)`

`axle_arena_allocate(0)` retourne null (line 294). Codegen peut-il émettre une alloc de size 0 ? Si oui, le user code reçoit null → SEGV à la première écriture. Sema n'insère pas de check.

**Fix** : sema vérifie que sizeof(T) > 0 avant émission. T = Unit ne devrait pas être alloué.

---

#### I-04 (S3) — `escape::collector` ne visit pas les bodies des Lambda / Closure

**Site** : `escape/mod.rs:91-108`

```rust
for function in functions.iter_mut() { ... }
for lambda in lambdas.iter_mut() { ... }
```

OK, lambdas sont visitées. Mais quid des **captures** ? Une lambda qui capture un HeapOwned par référence : l'objet capturé escape via la lambda. Vérifier que `mark_if_heap` détecte les captures.

**À vérifier** : grep `Lambda` ou `Closure` dans `collector.rs`. Si l'expr `Lambda(...)` n'est pas dans le match de `visit_expr`, les captures escape silencieusement.

---

## 3. Plan algorithmique des fixes prioritaires

### Phase A — Stop the bleed (LEAKS)

```
P1. AxleString lifecycle
    ├── axle_runtime::marshal::AxleString : add impl Drop
    │       fn drop(&mut self) {
    │           if !self.ptr.is_null() {
    │               unsafe { libc::free(self.ptr as *mut _) }
    │           }
    │       }
    ├── (Alt) axle_runtime: expose axle_string_free(ptr: *const c_char)
    │       + ABI symbol in axle_common
    │       + codegen emission at scope-exit
    └── Tests: roundtrip native fn returning AxleString, verify no leak via valgrind

P2. Shared<T> drop insertion (deepest)
    ├── axle_sema/hir_builder/transforms/drop_insertion.rs (NEW)
    │       walk each block,
    │       at scope-exit (block end, return, throw),
    │       for each binding of HirType::HeapShared,
    │       insert HirExprKind::RefcountDec(local) HIR node
    │       in LIFO order.
    ├── axle_sema/hir_builder/transforms/pipeline.rs:
    │       add drop_insertion AFTER ownership_check
    │       BEFORE termination::run, tail_call::run
    ├── axle_codegen/hir_codegen/alloc/refcount.rs::refcount_dec:
    │       capture i32 return,
    │       emit if returned == 1:
    │           call T::__dtor(ptr) if T has dtor
    │           call axle_shared_free(ptr, sizeof(T))
    └── Tests: shared<T> roundtrip, verify free called via instrumented runtime

P3. axle_runtime_shutdown
    ├── axle_runtime: pub extern "C" fn axle_runtime_shutdown()
    │       call axle_arena_free_all() on current thread
    │       (future: iterate all live threads' arenas)
    ├── axle_codegen/functions/main_prologue.rs:
    │       emit `call axle_runtime_shutdown()` at end of main body
    │       (or in atexit-style)
    └── Tests: valgrind --leak-check=full on tests/samples/.../main.axle
```

### Phase B — Cleanup ordering

```
P4. Unify clean exit and unwind exit ordering
    ├── Choose canonical order: defers + cleanups merged in single LIFO stack
    ├── Refactor ctx/cleanup/mod.rs:
    │       single function emit_exit_chain(kind: ExitKind { Clean, Unwind })
    │       that pops both stacks in true LIFO interleaved order
    │       + arena_reset at the end
    ├── Update 4 callers (throw_stmt, unwind, rethrow, return_stmt)
    └── Tests: equivalent behavior on try { sync { defer x; throw } } vs return
```

### Phase C — Exception data carrying

```
P5. Native throw carries real exception object
    ├── axle_runtime/exception.rs::axle_native_throw:
    │       drop the 24-byte thread-local placeholder
    │       libc::malloc a sized buffer matching the registered class layout
    │       write `message` field as a libc-malloc'd C string
    │       write `code` field if applicable
    │       (or: lazy field, deferred to field inheritance)
    ├── axle_runtime/exception.rs: track allocated payload pointers in a thread-local
    │       Vec<*mut u8> for cleanup at axle_take_exception time
    └── Tests: catch (IOException e) { println(e.message) } → real message
```

### Phase D — Escape analysis & ownership flow gaps

```
P6. Mark Field/Index in escape collector
    ├── escape/collector.rs::mark_if_heap: add Field, Index, ArrayIndex cases
    ├── Tests: return a.field where a = new T() must mark T as escape
P7. Ownership walker covers Throw/TryCatch/Defer/Synchronized/SuperCall
    ├── checks/ownership/flow/walk.rs: extend walk_stmt match
    └── Tests: 6 new compile_fail samples (one per missing stmt kind)
P8. Refine arena_promote vs return-of-arena
    ├── Verify escape/arena.rs handles return-of-ArenaRef
    ├── Add explicit sema check (E0xxx) if ArenaRef escapes the fn
    └── Tests: 1 compile_fail with `return arena Foo()` → E0xxx
```

### Phase E — Refcount hardening

```
P9. Acquire fence before last drop
    ├── refcount.rs::axle_refcount_decrement: add fence(Acquire) when prev == 1
    └── Tests: stress test in concurrent_test/refcount_drop_race.axle
P10. Refcount overflow guard
     └── Replace fetch_add with checked path, abort if > u64::MAX / 2
P11. Drop weak field or implement weak
     └── Decision: drop the field, save 8B per shared object
```

---

## 4. Tests à ajouter

| Test | Type | Cible |
|------|------|-------|
| `tests/samples/compile_pass/memory/string_no_leak.axle` | e2e + valgrind | A-01 fix |
| `tests/samples/compile_pass/memory/shared_dtor_called.axle` | e2e + instrumentation | A-02, A-03 fix |
| `tests/samples/compile_pass/memory/arena_reset_no_leak.axle` | e2e + valgrind | C-04 |
| `tests/samples/compile_fail/memory/return_arena_ref.axle` | compile_fail E0xxx | A-04 fix |
| `tests/samples/compile_fail/memory/escape_field_heap.axle` | compile_fail | D-01 fix |
| `tests/samples/compile_pass/memory/exception_message_preserved.axle` | e2e (assert e.message != "") | G-01 fix |
| `tests/samples/compile_pass/memory/clean_vs_throw_same_order.axle` | e2e behavior check | F-01 fix |
| `tests/samples/compile_pass/memory/refcount_concurrent_drop.axle` | thread stress | B-04 fence |
| `crates/axle_runtime/tests/string_drop.rs` | Rust unit | A-01 |
| `crates/axle_runtime/tests/arena_reentrance.rs` | Rust unit | H-03 |
| `crates/axle_sema/tests/invariants.rs` (extend) | invariant | "every shared<T> binding has a matching RefcountDec at scope-exit" |

---

## 5. Tripwires (à monitorer)

1. **Si quelqu'un ajoute un AxleString-like new type** → vérifier qu'il a aussi un Drop / free path.
2. **Si codegen apprend à lower les Lambdas avec captures** → escape/collector doit voir les captures.
3. **Si on ajoute field inheritance** → G-01 fix peut être simplifié.
4. **Si on ajoute weak refs** → B-03 (`_weak` field) devient utile.
5. **Si LLVM-EH funclets deviennent disponibles inkwell** → F-01 peut être réimplémenté propre.


---

## 6. Patterns AVANT/APRÈS pour les fixes top-5

### 6.1 — AxleString leak (A-01)

**Avant** :
```rust
// crates/axle_runtime/src/marshal.rs

pub fn from_rust(s: String) -> Self {
    // ...
    unsafe {
        let raw = libc::malloc(with_nul.len()) as *mut c_char;
        // ... copy bytes
        Self { ptr: raw }
    }
}
// NO impl Drop
// NO axle_string_free symbol

// Usage côté Axle :
fn main() {
    for i in 0..1_000_000 {
        let s = process::cwd();   // malloc'd, leak chaque iter
    }
    // RSS grossit linéairement
}
```

**Après (option Drop côté Rust)** :
```rust
impl Drop for AxleString {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { libc::free(self.ptr as *mut c_void); }
            self.ptr = std::ptr::null();
        }
    }
}
```

**Après (option FFI symbol — recommandée)** :
```rust
// runtime
#[no_mangle]
pub unsafe extern "C" fn axle_string_free(ptr: *const c_char) {
    if !ptr.is_null() {
        libc::free(ptr as *mut c_void);
    }
}
```
```rust
// axle_common::abi::symbol
pub const STRING_FREE: &str = "axle_string_free";
```
```rust
// codegen — ctx/cleanup at scope exit
for local in current_scope.locals.iter() {
    if matches!(local.ty, HirType::String) && !local.escapes_scope {
        cg.emit_runtime_call(symbol::STRING_FREE, &[local.value]);
    }
}
```

### 6.2 — shared<T> drop chain (A-02 + A-03)

**Avant (état actuel)** :
```rust
// codegen refcount.rs:48-60
pub fn refcount_dec(cg, inner) {
    let val = cg.lower_expr(inner)?;
    RuntimeCall::new(cg, REFCOUNT_DECREMENT, RuntimeReturn::Basic(i32_ty))
        .arg_ptr(ptr)
        .build(...)?;
    Ok(val)  // ← i32 return IGNORED
}
// No HIR-level RefcountDec inserted by sema at scope exit
```

```
LLVM IR émis aujourd'hui :
  %rc = call i32 @axle_refcount_decrement(ptr %p)
  ; %rc ignored → no drop branch → LEAK garanti
  br label %scope.end
```

**Après (sema-side + codegen-side fix)** :

```rust
// sema: NEW transforms/drop_insertion.rs
pub fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        walk_and_insert_drops(&mut f.body);
    }
}

fn walk_and_insert_drops(block: &mut HirBlock) {
    let mut active_shared: Vec<(LocalId, HirType)> = Vec::new();
    let mut i = 0;
    while i < block.stmts.len() {
        match &block.stmts[i].kind {
            HirStmtKind::VariableDecl(v) if is_shared(&v.ty) => {
                active_shared.push((v.local, v.ty.clone()));
            }
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => {
                // Insert RefcountDec for each active shared, LIFO
                for (local_id, _) in active_shared.iter().rev() {
                    insert_dec_before(block, i, *local_id);
                    i += 1;
                }
            }
            HirStmtKind::Block(b) => walk_and_insert_drops(b),
            // ... other recursive cases
            _ => {}
        }
        i += 1;
    }
    // At end-of-block, insert drops for active shared
    for (local_id, _) in active_shared.iter().rev() {
        block.stmts.push(make_dec_stmt(*local_id));
    }
}
```

```rust
// codegen refcount.rs:48-60 fix
pub fn refcount_dec(cg, inner) {
    let val = cg.lower_expr(inner)?;
    let ptr = pointer_or_invariant(val)?;
    let result = RuntimeCall::new(cg, REFCOUNT_DECREMENT, RuntimeReturn::Basic(i32_ty))
        .arg_ptr(ptr)
        .build(...)?
        .expect("refcount_dec must return value");

    let one = cg.context.i32_type().const_int(1, false);
    let is_zero = cg.builder.build_int_compare(
        IntPredicate::EQ, result.into_int_value(), one, "rc.iszero")?;

    let drop_bb = cg.context.append_basic_block(cg.fn_val, "rc.drop");
    let end_bb = cg.context.append_basic_block(cg.fn_val, "rc.end");

    cg.builder.build_conditional_branch(is_zero, drop_bb, end_bb)?;

    // Drop path
    cg.builder.position_at_end(drop_bb);
    let inner_ty = resolve_inner_type(inner);
    if let Some(dtor_fn) = lookup_dtor(cg, inner_ty) {
        cg.builder.build_call(dtor_fn, &[ptr.into()], "dtor")?;
    }
    let size = static_size_of(inner_ty);
    RuntimeCall::new(cg, SHARED_FREE, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .arg_int(size)
        .build("rc.free")?;
    cg.builder.build_unconditional_branch(end_bb)?;

    cg.builder.position_at_end(end_bb);
    Ok(val)
}
```

```
LLVM IR émis après fix :
  %rc = call i32 @axle_refcount_decrement(ptr %p)
  %is_zero = icmp eq i32 %rc, 1
  br i1 %is_zero, label %rc.drop, label %rc.end, !prof !{!"branch_weights", i32 1, i32 100}

rc.drop:                                          ; cold path
  call void @C::__dtor(ptr %p)
  call void @axle_shared_free(ptr %p, i64 24)
  br label %rc.end

rc.end:
```

### 6.3 — Clean exit vs Unwind exit unification (F-01)

**Avant (cleanup/mod.rs current)** :
```rust
// Clean exit (return):
pub fn emit_clean_exit(cg) {
    flush_pending_defers(cg)?;
    emit_pending_cleanups(cg)?;
    emit_arena_reset_if_used(cg)?;
    cg.builder.build_return(...)?;
}

// Unwind exit (throw):
pub fn emit_unwind_exit(cg) {
    emit_pending_cleanups(cg)?;
    flush_pending_defers(cg)?;
    emit_arena_reset_if_used(cg)?;
    cg.builder.build_unreachable()?;
}
// ↑ Different order! Observable difference for `sync(m) { throw }` patterns.
```

**Après** :
```rust
// Single unified path

pub enum ExitKind {
    Clean,
    Unwind,
}

pub enum CleanupItem {
    Defer(HirStmt),       // user-written defer
    Cleanup(BlockId),     // codegen-emitted (unlock, etc)
}

pub fn emit_exit_chain(cg, kind: ExitKind) -> Result<()> {
    // Single LIFO stack - both defers and cleanups in chronological push order
    for item in cg.cleanup_stack.iter().rev() {
        match item {
            CleanupItem::Defer(stmt) => cg.lower_stmt(stmt)?,
            CleanupItem::Cleanup(bb) => cg.emit_block(*bb)?,
        }
    }
    emit_arena_reset_if_used(cg)?;
    match kind {
        ExitKind::Clean => cg.builder.build_return(...)?,
        ExitKind::Unwind => cg.builder.build_unreachable()?,
    }
    Ok(())
}
```

### 6.4 — Exception message preservation (G-01)

**Avant** :
```rust
// crates/axle_runtime/src/exception.rs:272-277
thread_local! {
    static PLACEHOLDER: UnsafeCell<[u8; 24]> = const { UnsafeCell::new([0u8; 24]) };
}
let placeholder = PLACEHOLDER.with(|cell| cell.get() as *mut u8);
__axle_throw(placeholder, class_id);
// ↑ message and code fields are always zero
```

**Après (court terme — vraie alloc)** :
```rust
pub unsafe extern "C" fn axle_native_throw(
    class_name_ptr: *const c_char,
    message_ptr: *const c_char,
) {
    let class_id = lookup_class_id(class_name_ptr);
    let layout = lookup_class_layout(class_id);  // from registry
    let payload = libc::malloc(layout.size) as *mut u8;
    if payload.is_null() {
        // Last resort fallback to placeholder
        eprintln!("axle: OOM in axle_native_throw");
        __axle_throw(std::ptr::null_mut(), u32::MAX);
        return;
    }
    libc::memset(payload as *mut c_void, 0, layout.size);

    // Write message field
    if !message_ptr.is_null() {
        let msg_buf = libc::malloc(strlen(message_ptr) + 1);
        libc::strcpy(msg_buf, message_ptr);
        *((payload.add(layout.message_offset)) as *mut *mut c_char) = msg_buf;
    }
    // Write __type_id field
    *((payload.add(layout.type_id_offset)) as *mut u32) = class_id;

    // Track for cleanup on take
    PENDING_PAYLOAD.with(|p| p.set(Some(payload)));

    __axle_throw(payload, class_id);
}
```

### 6.5 — Arena ArenaRef escape detection (A-04)

**Avant** :
```
fn make_temp(): ArenaRef<Foo> {
    return arena Foo();    // ← compile OK aujourd'hui
}
fn main() {
    let f = make_temp();   // emit_arena_reset_if_used fired in make_temp
                            // → f points to a chunk that's been recycled
    use(f);                 // UAF
}
```

**Après (sema check)** :
```rust
// New transform: transforms/arena_escape_check.rs
pub fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        check_no_arena_escape(f, errors);
    }
}

fn check_no_arena_escape(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    // Walk: for each Return(expr) or block tail expr,
    // if expr resolves to an ArenaAlloc origin → E0xxx
    for stmt in &f.body.stmts {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            if arena_ref_escapes(e) {
                errors.push(SemanticError::ArenaRefEscapesFunction(stmt.span));
            }
        }
    }
}
```

Compile error :
```
error[E0501]: cannot return an ArenaRef<T> from a function
  --> src/main.axle:2:5
   |
 2 |     return arena Foo();
   |     ^^^^^^^^^^^^^^^^^^^
   |
   = note: arena allocations are reset at function exit,
           returning an ArenaRef would result in a dangling pointer.
   = help: use `new Foo()` (HeapOwned) or `shared Foo()` to return.
```

---

## 7. Catégorie J (v2-additional) — Items supplémentaires identifiés

### J-01 (S2) — `axle_shared_alloc` ne checke pas size overflow

**Site** : `crates/axle_runtime/src/refcount.rs:42-46`

```rust
fn layout_for(user_size: usize) -> Layout {
    Layout::from_size_align(HEADER_SIZE + user_size, ALIGN).expect("shared alloc layout is valid")
}
```

**Cause** : `HEADER_SIZE + user_size` peut overflow `usize` sur 32-bit pour des objets ≥ 4 GiB. `.expect` panic alors qu'on devrait OOM-error.

**Fix** :
```rust
let total = HEADER_SIZE.checked_add(user_size)?;
Layout::from_size_align(total, ALIGN).ok()?
```
+ retourner null depuis `axle_shared_alloc` au lieu de panic.

---

### J-02 (S3) — `axle_arena_allocate` (legacy) duplique la logique de `axle_arena_alloc_slow`

**Sites** : `arena.rs:293-326` (legacy) vs `arena.rs:226-273` (slow path)

**Cause** : deux paths d'allocation arena qui se chevauchent. La legacy fait le bump per-chunk, le slow path fait le fast-path-fallback. Ils partagent les chunks via `state.chunks` mais ne synchronisent pas leurs cursors.

**Risque** : si un programme appelle `axle_arena_allocate` (legacy FFI) et le fast-path inline en alternance, les deux cursors divergent → soit double-alloc du même slot, soit gap mémoire.

**Vérif** : `reset_legacy_cursor()` est appelé chaque fois qu'une chunk est prise. OK pour les chunks neuves. Mais quoi si on alterne au milieu d'une chunk ?

**Fix** : unifier les deux en un seul path. Marquer legacy `#[deprecated]` puis retirer.

---

### J-03 (S2) — `axle_runtime_huge_calloc` `_zeroed` est dead

**Site** : `crates/axle_runtime/src/memory.rs` autour de `huge_calloc`

**Cause** : `_zeroed: bool` param est underscore-prefixed = unused. Sur Linux + mmap path, zero garanti. Sur fallback `libc::calloc`, zero garanti. **Mais** : sur fallback `libc::malloc` (chemin pris quand `_zeroed=false` ?), garbage.

**Vérif** : codegen émet `huge_calloc` uniquement pour zero-init. Aujourd'hui safe par convention. **Mais** : si codegen un jour appelle avec `_zeroed=false` pour zero-init manual ailleurs, garbage.

**Fix** : (1) supprimer le param et toujours zeroer ; ou (2) implémenter vraiment le param.

---

### J-04 (S3) — Refcount inc/dec sans alignment check

**Site** : `refcount.rs:75-84, 94-107`

**Cause** : Header doit être 16-byte aligned. `user_ptr.sub(HEADER_SIZE)` doit donc aussi être 16-byte aligned. Si codegen passe un pointer mal-aligné (bug ailleurs), atomic op tombe sur misaligned → portable UB sur ARM.

**Fix** : `debug_assert!((user_ptr as usize - HEADER_SIZE) % 16 == 0)`.

---

### J-05 (S3) — `axle_native_throw` registry lookup peut renvoyer u32::MAX silencieusement

**Site** : `exception.rs:233-243`

**Cause** : si une class n'a jamais été registered (ce qui peut arriver si codegen optimise et drop la registration en cas de dead exception type — futur G.8 HIR_OPT), le lookup retourne `u32::MAX` → dispatch chain skip tous les user catches → unhandled.

**Fix** : log un warning runtime au moment du registry miss : "axle: native throw of unregistered class X — registry not initialized or class dead-coded".

---

### J-06 (S3) — `axle_arena_free_all` ne touche pas les globals IR

**Site** : `arena.rs:398-411`

**Cause** : contrairement à `axle_arena_reset` qui zeroe les globals `cursor`/`base`/`end`, `free_all` ne le fait pas. Si appelé après une émission IR-fast-path, la prochaine alloc essaye de bump dans une chunk freed.

**Fix** : accepter les 3 pointers de globals comme `axle_arena_reset` le fait. Documenter.

---

### J-07 (S2) — Pas d'API pour join multiple threads (memory leaks via threads)

**Site** : `thread.rs`

**Cause** : `spawn_handle.join()` existe mais si l'utilisateur oublie de join, le thread Rust peut être detach → ses TLS arenas leakent jusqu'au process exit.

**Fix** : exposer un `axle_thread_join_all()` ou compteur de threads pending pour debug.

---

### J-08 (S3) — `Mutex::lock` n'a pas de timeout

**Site** : `mutex.rs`

**Cause** : `parking_lot::Mutex::lock` peut deadlock infiniment. Pas de version `try_lock_for(duration)`.

**Fix** : exposer `axle_mutex_try_lock_for(usize, ms)` en FFI pour user code qui veut éviter deadlock.

---

### J-09 (S3) — `axle_panic_msg` n'imprime pas la stack

**Site** : `exception.rs:293-313`

**Cause** : pour debug, une stack trace serait utile. Rust a `std::backtrace::Backtrace` mais ce n'est pas appelé.

**Fix** : appeler `Backtrace::capture()` si var env `AXLE_BACKTRACE=1` est set.

---

### J-10 (S4) — `AxleString::empty()` alloue à chaque appel

**Site** : `marshal.rs:58-60`

**Cause** :
```rust
pub fn empty() -> Self {
    Self::from_rust(String::new())   // malloc 1 byte (just NUL terminator)
}
```
Chaque appel à `empty()` malloc 1 byte + leak (à cause de A-01).

**Fix** : `pub fn empty() -> Self { Self { ptr: std::ptr::null() } }` ou un singleton lazy_static.

---

### J-11 (S3) — Pas de check de cycle pour shared<T>

**Cause** : refcount classique ne gère pas les cycles `a.value = b; b.value = a;` → leak (les counts restent à 1).

**Status** : c'est inhérent au design. Mais aucun warning sema-side. Si l'utilisateur fait ce pattern, leak silencieux.

**Fix futur** : weak refs pour casser les cycles (cf G-05 utiliser le `_weak` field actuellement dead). Ou un cycle collector. Long terme.

---

### J-12 (S3) — `with_or_default` race window (stdlib handles)

**Site** : `axle_stdlib/.../handles.rs`

**Cause** : le pattern `with_handle(id, |val| ...)` lookup un handle dans une registry shared. Si pendant que le closure tourne, un autre thread libère le handle, le closure manipule un objet drop.

**Fix** : tenir un Arc dans le closure pour empêcher le drop.

---

### J-13 (S2) — Arena chunk size = 64 KiB rigide

**Site** : `arena.rs:21` (`CHUNK_SIZE`)

**Cause** : 64 KiB est OK mais rigide. Pour un programme qui alloc beaucoup de petits objets (<128B), 64 KiB est trop gros (peu de chance de hit big-alloc threshold) ; pour un programme qui alloc des structs moyennement gros (~1 KiB), 64 chunks par chunk - fragmentation possible.

**Fix futur** : chunk size dynamique selon profil.

---

### J-14 (S4) — Pas d'inter-thread shared registry

**Cause** : `EXCEPTION_REGISTRY` est process-wide ok. Mais imagine si un user veut share un `shared<T>` cross-thread → aujourd'hui count est atomique mais l'objet lui-même n'a pas de mutex implicite. Donc les méthodes user-side doivent être protégées par l'user.

**Status** : design intentionnel. Documenter.

---

### J-15 (S3) — `axle_runtime_init` / `axle_runtime_shutdown` manquants (I-01 précisé)

Déjà mentionné en I-01. Ajout détails :
- Codegen émet le call à `axle_runtime_init` en début de `main`
- Codegen émet le call à `axle_runtime_shutdown` en fin de `main`
- Pas de hook pour atexit (mais cohérent avec arena_reset)
- Sur `std::process::exit(1)` (unhandled exception), shutdown n'est PAS appelé → leak inevitable

**Fix consolidé** : 
1. Ajouter les 2 fns runtime
2. Codegen émet les calls
3. `axle_unhandled_exception` appelle aussi shutdown avant exit
4. Documenter les invariants dans `.claude/docs/specs/09-MEMORY.md` (à créer)

---

## 8. Comptage v2 final

| Cat | Sujet | S1 | S2 | S3 | S4 | Total |
|-----|-------|----|----|----|----|------|
| A | Drop / free pipeline (LEAKS) | **3** | 1 | 1 | 0 | **5** |
| B | Refcount semantics | 0 | 2 | 2 | 1 | **5** |
| C | Arena lifecycle | 0 | 1 | 2 | 2 | **5** |
| D | Escape analysis correctness | 0 | 2 | 1 | 0 | **3** |
| E | Ownership flow | 0 | 2 | 3 | 0 | **5** |
| F | Exception / unwind | 1 | 1 | 2 | 1 | **5** |
| G | FFI marshal | 1 | 1 | 1 | 1 | **4** |
| H | Mutex / spawn / thread | 0 | 1 | 2 | 1 | **4** |
| I | Cross-cutting | 0 | 2 | 2 | 0 | **4** |
| **J (v2-new)** | **Items supplémentaires** | **0** | **3** | **8** | **4** | **15** |
| | **TOTAL** | **5** | **16** | **24** | **10** | **55** |

**Total v2** : 55 items (vs 38 v1).

---

## 9. Tableau de monitoring (post-fix)

Métriques à collecter après chaque fix pour valider :

| Fix | Métrique | Outil | Baseline | Cible |
|-----|----------|-------|----------|-------|
| A-01 AxleString leak | RSS over 1M iter cwd() | valgrind --leak-check=full | RSS grows linearly | RSS stable |
| A-02/A-03 shared drop | dtor counter vs alloc counter | instrumented runtime | dtor < alloc | dtor == alloc |
| F-01 cleanup order | observable side effect order | runtime trace | divergent | identical |
| G-01 exception data | `e.message != ""` après native throw | e2e assertion | always "" | matches throw msg |
| H-05 Acquire fence | TSAN race detection | ThreadSanitizer | races detected | clean |
| C-09 KEYS unbounded | KEYS.len() after 1M lock/unlock | runtime introspection | grows | bounded |
| C-16 huge_calloc zero | byte sample after fallback | unit test memset check | random | zero |

---

## 10. Roadmap d'exécution proposée

```
T0 — Stop the bleed (1 semaine)
├── Day 1-2 : G-01 exception placeholder fix
├── Day 3-4 : A-01 AxleString Drop / axle_string_free
└── Day 5   : C-16 huge_calloc zero fix + tests valgrind

T1 — Drop pipeline (2 semaines)
├── Week 1  : G-02/G-03 sema drop insertion + codegen branch
└── Week 2  : F-01 unify cleanup ordering + tests

T2 — Hardening (2 semaines)
├── Week 1  : refcount Acquire fence + overflow guard + null check
└── Week 2  : escape Field/Index + arena ArenaRef escape check

T3 — Cross-cutting (1 semaine)
├── Days 1-3 : axle_runtime_init / shutdown
├── Days 4-5 : Mutex KEYS bounded growth + thread accounting
└── Continuous : add monitoring (§9 table)
```

---

## 11. Cross-link avec autres audits

| Item MEMORY | Cross-référence |
|-------------|-----------------|
| A-01 AxleString leak | BUGS G-01 (v2) |
| A-02 refcount_dec ignore | BUGS G-02 (v2) |
| A-03 no drop insertion | BUGS G-03 (v2) |
| F-01 ordering | BUGS H-01 (v2) |
| G-01 placeholder zeroed | BUGS C-04, BUGS G-09 |
| F-02 arena reset post-throw | BUGS H-02 |
| H-01 KEYS unbounded | BUGS C-09 |
| H-02 thread ID overflow | BUGS C-08 |
| H-03 arena reentrance | BUGS C-01, BUGS H-04 |
| B-04 Acquire fence | BUGS H-05 |
| I-01 runtime_init missing | LLVM D-17 (v2) `@llvm.global_ctors` |
| I-03 arena size=0 | SEMA D-? (à valider) |

