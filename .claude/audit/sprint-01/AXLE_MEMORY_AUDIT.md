# Axle — Audit & consolidation du sous-système mémoire

> Périmètre : `axle_sema/hir_builder/{transforms/escape, transforms/drop_insertion, checks/ownership, analysis/{arena_usage,ffi_string_ownership,ctor_init,param_abi_attrs}}`, `axle_codegen/hir_codegen/{alloc, ctx/cleanup_chain, stmt/break_continue, exit, functions/arena_reset, exceptions/unwind}`, `axle_runtime/{refcount,arena,mutex}`, `axle_common/abi/{symbol,fn_name,runtime_fn}`, et `axle_hir/ty/{peel,classify}`.
>
> Objectif : un sous-système mémoire propre, hermétique, sans memory leak, sans bug pointeur, sans use-after-free silencieux, sans double-free, avec chaque transition d'ownership modélisée par construction.
>
> Pas de nouvelle feature. Consolidation pure de l'existant + conception des transitions `own ↔ Shared<T>` (qui ferment des trous d'invariants existants — voir §S1-04 et §S1-05).

---

## 0. Synthèse exécutive

L'architecture mémoire d'Axle est **conceptuellement saine** : modèle 4 tiers (Stack / Arena / Heap / Shared), pipeline HIR-first qui décide le tier en sema et lowering codegen dispatché sur la variante HIR. Plusieurs invariants critiques sont bien posés : tri déterministe des erreurs, header refcount atomique avec récupération de `size` depuis le header, polling-skip pour les callees non-throwing.

**Mais la couverture des chemins de sortie est partielle**. Le `clean exit` (return / tail / throw) traverse bien la chaîne `defers → cleanups → ffi_strings → arena_reset → terminator`. Les chemins `break` / `continue` n'en flushent qu'**une fraction** (synchronized uniquement, pas les defers, pas les FFI strings, pas les `RefcountDec` sema-inserted). Cinq trous garantissent un leak ou un UAF dans des programmes simples qui touchent une boucle, un `defer`, ou un `Shared<T>` aliasé.

| Sévérité | Compte | Résumé |
|---|---|---|
| **S1 — critique (UAF / double-free / leak garanti)** | 7 | Aliasing Shared sans inc, break/continue sans flush, defer walker inversé, drop_insertion fallback silencieux, mutex_destroy non émis, Shared<T>[] gated, double-free sur alias array |
| **S2 — bugs sema/codegen révélés par des chemins moins fréquents** | 6 | Origin map divergent entre escape pass et arena pass, dtor stack non émis, no per-loop arena scope, switch joins partiels, ffi_string break/continue, refcount imbalance non déterministe (déjà tracké) |
| **S3 — duplications structurelles / responsabilités floues** | 9 | `build_local_origins` dupliqué, peel locaux concurrents au lieu de `peel_class_id`, `pointer_or_invariant` dupliqué, `match HirType` à dispatch tier sans enum, allocator dispatch dans heap.rs vs alloc/mod.rs, etc. |
| **S4 — polish, naming, doc** | 8 | `mk_dec_stmt` mal nommé, ordering du pipeline dispersé, hardcoded `HirType::HeapShared(Unit)` fallback, etc. |

**Conséquence pratique** : un programme du genre

```axle
fn loop_with_shared() : i32 {
    let total : i32 = 0;
    for (let i = 0; i < 10; i += 1) {
        let c = new shared Cell(i);
        if (c.n > 5) { break; }                  // ← leak garanti
        total = total + c.n;
    }
    return total;
}
```

leak chaque `Cell` produit avant le break (RefcountDec n'est pas inséré au break path), et fait fuiter la mémoire RAM proportionnellement au nombre d'itérations × taille de l'objet shared. Programme légal, comportement attendu non respecté.

---

## 1. Catalogue des problèmes — S1 (critique)

### S1-01 — `break` / `continue` ne déclenchent ni `RefcountDec` ni `axle_string_free` ni defers

**Fichiers :**
- `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs:111-117`
- `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk/stmt.rs:119`
- `crates/axle_codegen/src/hir_codegen/stmt/break_continue.rs:11-39`

**Preuve.** Dans `drop_insertion.rs::walk_block`, la détection de terminator inclut `Break | Continue` :

```rust
let ends_on_terminator = matches!(
    rewritten.last().map(|s| &s.kind),
    Some(HirStmtKind::Return(_))
        | Some(HirStmtKind::Throw(_))
        | Some(HirStmtKind::Break)
        | Some(HirStmtKind::Continue)
);
```

Mais cette détection sert *uniquement à skipper le fall-through dec* — aucun `emit_exit_decs` n'est appelé sur les bindings owned dans le scope au-dessus du `Break/Continue`. `handle_stmt` ne traite pas explicitement `Break` / `Continue` (ils tombent dans le bras `other => out.push(...)`), donc aucun cleanup n'est inséré au site.

Côté codegen, `lower_break` / `lower_continue` n'appellent que `emit_cleanups_above_depth(target.cleanup_depth)` (les synchronized unlocks). Ils n'appellent NI `flush_pending_defers` NI `emit_owned_ffi_string_frees`. Aucun cleanup ne couvre les `RefcountDec` qu'aurait dû insérer le sema (puisque le sema ne les insère pas).

**Symptôme.** Tout `Shared<T>` / `AxleString` / `defer` introduit dans un body de boucle leak quand le contrôle sort par `break` ou `continue`. Vérifiable sous valgrind sur l'exemple du §0.

**Fix.** Triple correction :
1. **Sema** — étendre `drop_insertion::handle_stmt` pour traiter `Break` / `Continue` comme des terminators au même titre que `Return` / `Throw`, en émettant les decs pour tous les bindings du scope courant (et des scopes au-dessus, jusqu'à la boucle englobante, mais pas au-delà).
2. **Codegen** — `lower_break` / `lower_continue` doivent appeler `flush_pending_defers` (limité au frame de la boucle) et `emit_owned_ffi_string_frees` avant la branche.
3. **Invariant** — ajouter dans `tests/invariants.rs` une assertion qui vérifie qu'aucun `Break` / `Continue` n'est précédé par un `VariableDecl` de type `HeapShared` ou `Array { Dynamic }` dans le même scope sans `RefcountDec` / `Free` intercalé.

---

### S1-02 — `Shared<T>` aliasing : `RefcountInc` jamais inséré au site `let q = p`

**Fichiers :**
- `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs:127-143` (VariableDecl arm — pas de RefcountInc)
- `crates/axle_sema/src/hir_builder/checks/ownership/flow/state.rs:28-32` (LiveShared marqué dead_code)
- `.claude/docs/memory/tiers/shared-refcount.md:73-77` ("Aliasing (`let q = p`) is not yet wired")

**Preuve.** Le `VariableDecl` arm de `drop_insertion::handle_stmt` n'inspecte que `decl.ty` pour décider de l'enregistrement scope, jamais de l'init :

```rust
HirStmtKind::VariableDecl(decl) => {
    if matches!(decl.ty, HirType::HeapShared(_)) || is_heap_array(&decl.ty) {
        self.scopes.last_mut().push(decl.local);
    }
    out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
}
```

Donc `let q = p` (où `p : Shared<Cell>`) enregistre `q` pour cleanup, mais aucun `RefcountInc` n'est inséré sur la valeur initiale. À scope exit, `RefcountDec(q)` ET `RefcountDec(p)` font tomber le count de 1 (la valeur réelle) à -1 (en théorie ; en pratique `axle_refcount_decrement` retourne 1 quand on hit 0, donc le second dec fire la branche drop). Résultat : double-free de l'allocation Shared, payload + header 16 B libérés deux fois, dtor appelé deux fois.

`BindingState::LiveShared` est défini avec `#[allow(dead_code)]` — confirme que la lattice ne distingue pas encore Owned vs Shared dans les transitions.

**Symptôme.** Double-free / SIGSEGV dès qu'un `Shared<T>` est aliasé. Pas reproductible par les samples actuels parce que ni `tests/samples/run_pass/memory/shared_dtor_called.axle` ni les autres ne font de `let q = p` sur un shared.

**Fix.**
1. **Sema** — nouveau pass `transforms/refcount_balance.rs` (ou extension de `drop_insertion`) qui, pour chaque `VariableDecl` dont `init` lit un `HeapShared` (Local / Param read récursif via peel `Cast`), insère `HirExprKind::RefcountInc(Local(src))` comme expression statement avant le decl. Idem pour les `Assign` lvalue `HeapShared` (dec ancien, inc nouveau) et pour le passage en argument quand le param callee est `HeapShared`.
2. **Lattice** — sortir `LiveShared` de `dead_code`, le seeder pour les params `HeapShared`, transitionner sur RefcountInc/Dec, et émettre **E0508** (refcount imbalance) en sortie de fonction si retains ≠ releases sur une binding shared.
3. **Test** — sample `tests/samples/run_pass/memory/shared_alias.axle` : `let p = new shared Cell(1); let q = p; let r = q;`, mutation via les trois alias, valgrind clean.

---

### S1-03 — Defer walker : semantique inversée → faux positifs E0501

**Fichier :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk/stmt.rs:150-153`

**Preuve.**

```rust
HirStmtKind::Defer(inner) => {
    let mut deferred = state.clone();
    walk_stmt(t, inner, &mut deferred);
}
```

Le walker walk le body du defer sur un état cloné `deferred` qui est **immédiatement jeté** (jamais re-merged avec le `state` parent). Sémantique implicite : "les consume du defer body n'affectent pas le reste du scope". C'est **exactement l'inverse** de la sémantique du `defer` : un defer s'exécute à scope exit, donc ses consume / dec / free doivent être *appliqués* à scope exit (après les statements qui suivent).

Côté code source utilisateur :

```axle
fn buggy(own x : Box) {
    defer { consume(x); }       // doit fire à scope exit
    let y = x.value;             // ← lecture valide : x toujours live à ce point
}
```

Le walker actuel passe `state.clone()`, walk `consume(x)` qui marque x comme Consumed dans `deferred`, puis jette `deferred`. La lecture `x.value` qui suit voit toujours `LiveOwned` → pas d'erreur émise.

Cas inverse, **fait apparaître le faux positif** :

```axle
fn other(own x : Box) {
    consume(x);                   // x: Consumed
    defer { Console.println("done"); }
    // x lu plus loin ? non, mais le test interne...
}
```

Si on inverse l'ordre :
```axle
fn ok(own x : Box) {
    defer { consume(x); }         // doit consommer x à scope exit
    consume(x);                    // E0501 attendu : double consume
}
```

Aujourd'hui, comme `deferred` est jeté, le second `consume(x)` voit `x: LiveOwned` (faux négatif → manque le E0501 / E0502).

**Symptôme.** Sema laisse passer des doubles consume quand le premier est dans un `defer`. À l'exécution → double-free silencieux. Reported as `.claude/roadmap/remaining.md` §2 "Defer walker treats body as non-deferred (sprint-02 AUDIT_BUGS BUG-003)".

**Fix.** Modéliser le defer comme exécuté à scope exit :

```rust
HirStmtKind::Defer(inner) => {
    // Enregistrer le defer dans une pile DeferredFrame sur le state.
    // Aucun walk maintenant — le walk arrive au pop du scope englobant.
    state.push_deferred(inner);
}
```

Puis, à `walk_block` fin de scope, après le walk normal des statements, dépiler la `DeferredFrame` LIFO et walker chaque defer body **sur le state à scope exit**, en propageant les transitions.

Cette correction nécessite d'étendre `State` avec un champ `deferred: Vec<&HirStmt>` (ou équivalent via SoA). À ce stade c'est la passe `flow` qui doit modéliser la sémantique deferred, mais `drop_insertion` doit aussi être cohérent (il ne descend pas dans `Defer` aujourd'hui — vérifier que les decs insérés à scope exit *avant* le defer firing soient corrects).

---

### S1-04 — Aliasing trap sur `let a : T[] = b` : double-free sur tableau dynamique

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs:28-34` (commentaire admettant le bug)

**Preuve (commentaire en place dans le code) :**

```rust
//! Aliasing trap: this is a conservative cleanup, not an alias
//! analysis. `let a : T[] = b;` (where `b : T[]`) treats `a` as
//! its own owner — both `a` and `b` will free the same buffer at
//! scope exit, producing a double-free. Today no production code
//! hits this shape ; if it ever does, the analysis needs an
//! origin map (mirroring `transforms::escape::collector`) that
//! collapses `a` onto `b`'s origin so only one cleanup fires.
```

Le bug est connu et documenté inline. Aucun guard sema. Aucun test compile_fail.

Le `VariableDecl` arm enregistre toute binding dont le type est `Array { Dynamic, .. }` :
```rust
if matches!(decl.ty, HirType::HeapShared(_)) || is_heap_array(&decl.ty) {
    self.scopes.last_mut().push(decl.local);
}
```

Donc `let a : i32[] = b;` (où `b : i32[]`) enregistre `a`. À scope exit, `Free(a)` ET `Free(b)` sont émis, lowered en `libc::free(ptr)` deux fois sur le même pointeur.

**Symptôme.** Double-free libc. SIGABRT immédiat sur la plupart des allocateurs (glibc malloc-check, jemalloc, etc.). Pas reproductible aujourd'hui parce qu'aucun sample run_pass ne fait `let a = b` sur tableau dynamique — mais rien n'empêche un utilisateur de l'écrire.

**Fix triple-couche, à appliquer dans cet ordre** :
1. **Garde immédiat** (court-terme, ferme la fuite) — sema rejette `let a : T[] = b;` quand `b` est une binding `T[]` existante, avec un nouveau code **E0526 — array alias not yet supported** (placeholder explicite plutôt que double-free silencieux).
2. **Vrai fix** (moyen-terme) — implémenter l'origin map dans `drop_insertion` : un `HashMap<LocalId, OriginId>` qui collapse les bindings sur la même origine d'allocation. Une seule binding "racine" par OriginId reçoit le cleanup. Mirror `transforms::escape::collector::build_local_origins` mais étendue à toutes les origines (HeapAlloc, malloc<T>(n), etc.).
3. **Une fois (2) en place** — supprimer le garde E0526.

---

### S1-05 — `mk_dec_stmt` : fallback silencieux sur `HeapShared(Unit)` si type local introuvable

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs:242-247`

**Preuve.**

```rust
let local_ty = self
    .local_tys
    .iter()
    .find(|(id, _)| *id == local)
    .map(|(_, ty)| ty.clone())
    .unwrap_or_else(|| HirType::HeapShared(Box::new(HirType::Unit)));
```

Quand un `LocalId` est registered dans `scopes` mais absent de `local_tys`, on **fabrique** un type bidon `HeapShared<Unit>` et on continue à émettre un `RefcountDec` dessus. Codegen le lower vers `axle_refcount_decrement(local_ptr)` — sur une mémoire qui n'a peut-être jamais reçu un header refcount, ou pire un pointeur stack pour un local i32 mal typé.

**Impact :** la branche est, en théorie, inatteignable (un local enregistré dans `scopes` doit être dans `local_tys`, ils viennent tous deux de la même fonction). Mais le `unwrap_or_else` masque un invariant violé. Si une refacto introduit un trou (par exemple un `LocalId` inserted par une passe ultérieure et non backfillé dans `local_tys`), on aura :
- soit un `RefcountDec` sur une mémoire random → SIGSEGV ou corruption silencieuse
- soit un `Free` sur un pointeur invalide → idem

C'est un **vecteur de régression future** plus qu'un bug aujourd'hui. Mais c'est exactement le genre de "merde mémoire" que l'utilisateur ne veut pas.

**Fix.** Remplacer par un `internal_err` explicite via `SemanticError::internal` (à créer si absent) avec span de la fonction. La passe de validation `program.assert_well_formed()` doit en plus vérifier que `scopes` ⊆ `local_tys` avant que `drop_insertion` ne run.

---

### S1-06 — `axle_mutex_destroy` jamais émis : `KEYS` HashMap croît sans borne

**Fichiers :**
- `crates/axle_runtime/src/mutex.rs:120-126` (warning runtime)
- `crates/axle_common/src/abi/symbol.rs:111` (symbole défini, jamais appelé)
- `crates/axle_codegen/src/hir_codegen/runtime/synchronized.rs` (émet `axle_mutex_acquire/release` mais pas destroy)

**Preuve.** Le runtime imprime un warning explicite si plus de 64Ki entries :

```rust
fn register_lock(...) {
    // `lock_ptr` addresses without `axle_mutex_destroy` leaks
    if KEYS.len() > 64 * 1024 {
        eprintln!("mutex registry exceeded 64Ki entries — missing axle_mutex_destroy?");
    }
}
```

Grep `MUTEX_DESTROY` dans codegen → zéro hit. Le symbole est défini en common/abi mais aucun call codegen n'est généré.

**Symptôme.** Un programme long-running qui mint des locks par requête (HTTP server, worker pool) voit sa RAM croître linéairement. Pas un crash, juste un leak. Au 64Ki + 1ème lock, warning stderr ; au delà, leak continu.

**Fix.** Le scaffolding `cleanup_chain` (cf. `ctx/cleanup_chain.rs`) supporte déjà le concept "cleanup à émettre à scope exit". Ajouter un nouveau `Cleanup::MutexDestroy(lock_id)` enum variant et le pousser lors de l'émission de `axle_mutex_create`. `emit_pending_cleanups` le drainera comme les `MutexUnlock`. Pas de changement sema requis — c'est purement codegen.

À tester avec un sample en boucle 100K × `let lock = new Mutex();` et vérifier que RSS reste stable.

---

### S1-07 — `Shared<T>[]` rejeté par E0512 sans fix landé, mais malloc array via `new T[]` accepté pour `T = User<class>`

**Fichiers :**
- `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs` (E0512 gate)
- `crates/axle_codegen/src/hir_codegen/alloc/free.rs:13-31` (lower_free → libc::free direct)
- `crates/axle_codegen/src/hir_codegen/assignment/assign.rs` (store sans hooks)

**Preuve.** `Shared<T>[]` est gated par E0512 — bien. Mais la doc `.claude/docs/memory/README.md` ligne 89-91 admet :

> **Refcounted element walk before `Free(arr)`** — `drop_insertion::mk_dec_stmt` emits a plain `Free(local)` for any `HirType::Array { Dynamic, .. }` regardless of `elem`. The codegen-side `Free` lowering calls libc `free(ptr)` directly with no per-element walk, so a `Shared<T>[]` / `User<T>[]` orphans every non-null slot at scope exit — refcount never reaches 0, dtor never runs.

Vérifié dans `mk_dec_stmt:258` :
```rust
if is_heap_array(&local_ty) {
    return HirStmt::new(HirStmtKind::Free(inner), span);
}
```
Pas de switch sur `elem`. Et `lower_free` :
```rust
let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
RuntimeCall::new(cg, &sym, RuntimeReturn::Void).arg_ptr(arg).build(...)
```
Pas de loop d'éléments.

E0512 ferme le cas `Shared<T>[]`, mais qu'en est-il de `User<T>[]` où `T` a un destructeur ? Vérification : `is_heap_array` retourne true pour tout `Array { Dynamic, .. }` quel que soit `elem`. Le test compile_fail E0512 ne gate que les éléments `HeapShared`. Donc `Box[]` (où `Box` est une classe user avec `~Box()`) accepte la compile, et chaque slot non-null leak son dtor.

**Symptôme.** Tout `Box[]` avec destructeur non-trivial → leak des objets éléments + le dtor n'est jamais invoqué. Reproductible sur :
```axle
class Resource {
    handle: i32,
    constructor(h: i32) { this.handle = h; }
    ~Resource() { Console.println("freed " + this.handle); }
}

fn main() : i32 {
    let arr : Resource[] = new Resource[10];
    for (let i = 0; i < 10; i += 1) {
        arr[i] = new Resource(i);
    }
    return 0;   // libère arr, mais aucun ~Resource() n'est appelé
}
```

**Fix.** Trois actions couplées :
1. `drop_insertion::mk_dec_stmt` doit émettre un walk d'éléments pour `Array { Dynamic, elem }` quand `elem` peel à une classe avec dtor (via `HirType::peel_class_id` + lookup destructors), produisant `for i in 0..len { if arr[i] != null { dtor(arr[i]); free(arr[i]); } }` avant le `Free(arr)`. Pour `elem` shared, émettre `RefcountDec` au lieu de `dtor+free`.
2. `codegen::alloc::free::lower_free` doit accepter la nouvelle forme HIR (par exemple `HirStmtKind::FreeArray { ptr, elem_cleanup: Option<HirBlock> }`) au lieu du `Free(expr)` monomorphe actuel.
3. `assignment/assign.rs::lower_assign` doit, pour `arr[i] = x` avec `elem` refcounté ou owned-with-dtor, émettre `dec/dtor(load(target))` AVANT le store et `inc(value)` APRÈS (jamais de fenêtre où le slot est invalide).

Une fois landé, lever E0512.

---

## 2. Catalogue des problèmes — S2 (bugs révélés par chemins moins fréquents)

### S2-01 — `origin_of` divergent entre escape stack pass et arena pass

**Fichiers :**
- `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:65-80` (`origin_of_init`)
- `crates/axle_sema/src/hir_builder/transforms/escape/arena/mod.rs:139-149` (`origin_of`)

**Preuve.** Deux implémentations distinctes du même concept. Diff de couverture :

| Variante HIR | collector.rs `origin_of_init` | arena/mod.rs `origin_of` |
|---|---|---|
| `HeapAlloc` | ✓ | ✓ |
| `StackAlloc` | ✗ (avant promotion) | ✓ |
| `ArenaAlloc` | ✗ | ✓ |
| `SharedAlloc` | ✗ | ✓ |
| `Cast(c)` | ✓ | ✓ |
| `Local(id)` | ✓ | ✓ |
| `Field/SafeField` | ✓ | **✗** |
| `Index` | ✓ | **✗** |
| `Deref` | ✓ | **✗** |

**La passe arena ne peel pas les projections `Field` / `Index` / `Deref`.** Donc une chaîne `let p = obj.field;` où `obj.field` pointe sur un alloc n'est pas tracée par l'arena pass. Conséquence : un alloc qui devrait rester heap (parce qu'une projection l'expose à un escape ultérieur) peut être incorrectement promu en arena si l'escape n'apparaît qu'à travers une projection.

**Symptôme.** Use-after-free silencieux quand un alloc est promu en arena alors qu'il s'échappe par une projection. Pas reproductible facilement parce que les samples actuels ne testent pas cette interaction. C'est un risque latent.

**Fix.** Voir §S3-01 : helper `OriginMap` unifié.

---

### S2-02 — Destructeurs sur `StackAlloc` ne sont pas émis au frame pop

**Fichiers :**
- `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs:130-143` (VariableDecl arm)
- `crates/axle_sema/src/hir_builder/transforms/escape/promoter.rs` (StackPromoter)
- `.claude/docs/memory/README.md:92` ("Destructors on `StackAlloc` at frame pop")

**Preuve.** Le `VariableDecl` arm enregistre une binding pour cleanup *seulement si* le type est `HeapShared` ou heap-array dynamique :

```rust
if matches!(decl.ty, HirType::HeapShared(_)) || is_heap_array(&decl.ty) {
    self.scopes.last_mut().push(decl.local);
}
```

Aucun cas pour `HirType::User(class_id)` directement (objet stack-promoted). Si la classe a un `~Class()`, il n'est jamais appelé.

`escape/promoter.rs` rewrite `HeapAlloc` → `StackAlloc` mais n'instrumente rien d'autre. Sur :

```axle
class Buffer {
    fd: i32,
    constructor() { this.fd = open_file(); }
    ~Buffer() { close_file(this.fd); }
}

fn read() : i32 {
    let buf = new Buffer();          // promu StackAlloc
    return buf.read();
    // ~Buffer() devrait fire ici → close_file. Ne fire pas.
}
```

Le fd reste ouvert. Sur N appels à `read()`, on accumule N file descriptors leaked.

**Fix.** Étendre `drop_insertion::handle_stmt`'s `VariableDecl` arm pour aussi enregistrer les bindings dont :
- `decl.ty.peel_class_id()` retourne `Some(class_id)` ET
- `class_id` a un destructor enregistré dans `program.destructors`

ET la déclaration vient d'un `StackAlloc` (à inférer via `decl.init` ou via une analyse séparée).

Émettre alors `HirStmtKind::Expression(HirExprKind::CallDtor(local))` (nouveau variant HIR à introduire, ou réutiliser un appel de méthode synthétique). Codegen lower vers `<dtor>(stack_ptr)` SANS `free` derrière (mémoire pile, frame pop suffit).

Aujourd'hui, `RefcountDec` → branche `is_zero` → `dtor + axle_shared_free`. Pour stack, il faut juste le `dtor` sans le free. Donc nouveau lowering distinct.

---

### S2-03 — Pas de per-loop iteration arena scope : 160 MiB peak sur `arena_micro`

**Fichiers :**
- `crates/axle_runtime/src/arena.rs` (pas de `axle_arena_mark` / `reset_to_mark`)
- `tests/bench/arena_micro` (le bench qui exhibe le pic)
- `.claude/docs/memory/README.md:44` (item listé open)

**Preuve.** `axle_arena_reset` existe et reset à la fin de la fonction. Aucun primitive `mark` / `reset_to_mark` n'est exposé par le runtime. Vérifié par grep — aucune occurrence. L'arena pass promeut au niveau function-local, pas loop-iter-local.

**Symptôme.** Un alloc loop-iter-local promu en arena accumule : 5M itérations × ~32 B ≈ 160 MiB peak avant le reset final. Sur un serveur long-running qui fait des requêtes 1-à-1 dans un wrapper function, l'arena peut atteindre des GB.

**Fix.** Quatre étapes :
1. Runtime : exposer `axle_arena_mark() -> u64` (snapshot du cursor + chunk index) et `axle_arena_reset_to_mark(mark: u64)` (rebobine cursor + libère les chunks alloués au-dessus du mark).
2. Common ABI : ajouter `ARENA_MARK` / `ARENA_RESET_TO_MARK` à `symbol.rs` et `fn_name.rs`.
3. Sema : nouvelle analyse `analysis::loop_arena_scope.rs` qui détecte quels `ArenaAlloc` dans un body de boucle ne survivent pas à la fin du body (heuristique : pas d'écriture vers un local déclaré hors-boucle, pas de return inside, pas de retour de valeur de la boucle).
4. Codegen : émettre `mark = axle_arena_mark()` avant le body et `axle_arena_reset_to_mark(mark)` après chaque sortie du body (fall-through, continue, break interceptés). Pour `break`, le reset doit fire AVANT le branch.

C'est une feature en sens fonctionnel, mais elle ferme un cas perf-pathologique réel et utilise des primitives qui devraient exister pour la cohérence. À discuter avec la consigne "no feature" — je classe S2 plutôt que S1 parce que c'est un leak temporaire (auto-récupéré au function exit), pas définitif.

---

### S2-04 — Switch / Try / TryResources : les arms branch-merging ne forget pas les locaux par-arm

**Fichier :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk/stmt.rs:121-138` (TryCatch et Switch)

**Preuve.** Pour `If` :
```rust
let mut then_state = state.clone();
walk_block(t, &i.then_block, &mut then_state);
let mut else_state = state.clone();
if let Some(b) = &i.else_block { walk_block(t, b, &mut else_state); }
*state = then_state.meet(&else_state);
```

Si `i.then_block` déclare un local `b` qui est consommé dans le body, `then_state` aura `Local(b): Consumed`. Le `meet` avec `else_state` qui n'a pas `b` (puisque `b` n'existe pas dans else) donnera `Local(b): Consumed` (cf. lattice `meet` ligne 117-118 "(None, Some(b)) => b").

Conséquence : après le `if`, `state` contient une entry `Local(b): Consumed` pour une binding qui n'est plus en scope. Si une autre fonction réutilise le même `LocalId.0` (peu probable mais théoriquement possible si un compteur de scope est mal incrémenté), on aurait un faux positif.

Plus important : pour `Switch` (ligne 79-82) la même logique s'applique, et pour `TryCatch` (ligne 121-131). Mais surtout `TryResources` (ligne 133-138) walk les resources `r.init` puis le body sans entourer d'un nouveau scope — les resources déclarées (qui sont par construction des locals) restent dans le `state` après le body.

**Symptôme.** Faux positifs E0506 / E0501 dans des cas d'imbrication scope où un local intra-scope est référencé depuis l'extérieur via collision LocalId. Non observé en pratique aujourd'hui, mais l'invariant "le state ne contient que des bindings live à ce point" n'est pas tenu.

**Fix.** Avant chaque `meet`, appeler `state.forget_local_keys(&locals_declared_in_branch)` (la méthode existe déjà, cf. `state.rs:79`). Il faut juste l'appeler systématiquement après chaque walk_block d'une branche.

---

### S2-05 — `emit_owned_ffi_string_frees` non appelé sur `break` / `continue`

Voir §S1-01 — pareil pour les FFI strings owned. Côté codegen, `lower_break` / `lower_continue` n'appellent pas `emit_owned_ffi_string_frees`. Tout `let s = native_call_returning_string(...)` dans une boucle leak son buffer si le break/continue interrompt la boucle.

---

### S2-06 — Refcount imbalance diagnostics non déterministes (déjà tracké)

**Fichier :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/tracker.rs` (`emit_refcount_imbalance`)

**Preuve.** Cf. `.claude/roadmap/remaining.md` §2 :

> **Refcount imbalance diagnostics non-deterministic (sprint-02 AUDIT_BUGS BUG-002).** `emit_refcount_imbalance` unions HashSet keys → iteration order varies between runs. Switch to `BTreeSet` or explicit `(span.start, code)` sort to honour the determinism invariant.

Le `BindingKey` est déjà `Ord` (vu dans `state.rs:18`) avec un commentaire "Ord so `tracker::emit_refcount_imbalance` can collect keys into a `BTreeSet`". Donc la corrige est mécanique : remplacer le HashSet par un BTreeSet dans la fonction concernée.

**Fix.** Mécanique. À faire dans la même PR que les autres petits fixes déterminisme.

---

## 3. Catalogue des problèmes — S3 (duplications structurelles / responsabilités floues)

### S3-01 — `build_local_origins` dupliqué entre escape stack et escape arena

**Fichiers :**
- `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:39-60`
- `crates/axle_sema/src/hir_builder/transforms/escape/arena/mod.rs:108-149`

**Preuve.** Deux définitions de `build_local_origins` (signature identique `fn(&HirBlock) -> HashMap<u32, HirNodeId>`), deux définitions de `origin_of` / `origin_of_init` (sémantiques divergentes — cf. §S2-01).

C'est le doublon le plus voyant de l'audit. Il signale qu'il manque un module partagé entre les passes escape.

**Fix.** Créer `transforms/escape/origin.rs` :

```rust
//! Local-id → originating-alloc map shared by escape passes.

use std::collections::HashMap;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind};
use axle_hir::visitor::{HirVisit, walk_hir_stmt};

/// Which variants count as alloc origins. Stack pass uses `HeapAlloc` only
/// (others don't exist yet); arena pass uses all four (after stack rewrite).
#[derive(Clone, Copy)]
pub(super) enum OriginVariants {
    HeapOnly,
    AllFour,
}

pub(super) struct OriginMap {
    origins: HashMap<u32, HirNodeId>,
    variants: OriginVariants,
}

impl OriginMap {
    pub fn build(block: &HirBlock, variants: OriginVariants) -> Self {
        let mut m = OriginMap { origins: HashMap::new(), variants };
        m.visit_block(block);
        m
    }
    pub fn resolve(&self, expr: &HirExpr) -> Option<HirNodeId> {
        self.resolve_inner(expr)
    }
    fn resolve_inner(&self, expr: &HirExpr) -> Option<HirNodeId> {
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => Some(expr.id),
            HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_) | HirExprKind::SharedAlloc(_)
                if matches!(self.variants, OriginVariants::AllFour) => Some(expr.id),
            HirExprKind::Cast(c) => self.resolve_inner(&c.expr),
            HirExprKind::Local(id) => self.origins.get(&id.0).copied(),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => self.resolve_inner(&f.receiver),
            HirExprKind::Index(i) => self.resolve_inner(&i.receiver),
            HirExprKind::Deref(inner) => self.resolve_inner(inner),
            _ => None,
        }
    }
}

impl HirVisit for OriginMap {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            if let Some(init) = &v.init {
                if let Some(origin) = self.resolve(init) {
                    self.origins.insert(v.local.0, origin);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
```

Décision claire : **l'arena pass DOIT peel les projections aussi** (corrige §S2-01 par construction). Le `OriginVariants` ne controle que les variantes d'alloc reconnues, pas le peeling.

Effet : `collector.rs` et `arena/mod.rs` perdent ~50 lignes chacun.

---

### S3-02 — `peel_class` redéfini dans codegen alors que `peel_class_id` existe en HIR

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/alloc/refcount.rs:69-81` (`peel_class`)
- `crates/axle_hir/src/ty/classify.rs:11-40` (`peel_class_id` — déjà disponible)

**Preuve.** Le crate HIR expose `HirType::peel_class_id() -> Option<TypeId>`. La fonction est *quasi-identique* à `peel_class` dans `refcount.rs`. Différence : `peel_class_id` peel aussi `Nullable`, ce qui pour le refcount drop est *correct* (un `Nullable<Shared<T>>` doit aussi décrémenter quand non-null). Le `peel_class` local ne peel pas Nullable → bug latent.

**Fix.** Supprimer la fonction locale, utiliser `inner.ty.peel_class_id()` directement. Pour les autres sites qui font le match HeapShared/HeapOwned/Borrow/ArenaRef à la main (cf. grep §1 du scan), idem : utiliser le helper.

`grep "HeapShared(inner)" crates/axle_sema crates/axle_codegen` retourne ~38 sites. La plupart sont des walkers de substitution (`stdlib_class/instantiate/subst.rs`, `pretty.rs`) qui ont une raison légitime de matcher (ils reconstruisent le wrapper, donc ils en ont besoin). Mais ~10 sites font de la lecture pure et devraient utiliser les helpers `peel_class_id`, `peel_pointer`, `is_pointer_like`, `is_freeable`. À auditer un par un et migrer.

---

### S3-03 — `pointer_or_invariant` dupliqué entre `refcount.rs` et `free.rs`

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/alloc/refcount.rs:32-37`
- `crates/axle_codegen/src/hir_codegen/alloc/free.rs:18-25`

**Preuve.**

```rust
// refcount.rs
fn pointer_or_invariant(val: BasicValueEnum) -> Result<PointerValue, CodegenError> {
    match val {
        BasicValueEnum::PointerValue(p) => Ok(p),
        _ => Err(internal_err(msg::REFCOUNT_OP_NOT_POINTER)),
    }
}

// free.rs (lower_free body, inline)
let arg = match v {
    inkwell::values::BasicValueEnum::PointerValue(p) => p,
    other => {
        return Err(internal_err(msg::free_operand_not_pointer(other.get_type())));
    }
};
```

Et probablement aussi dans `cleanup_chain.rs:89-96` (`emit_owned_ffi_string_frees`) :
```rust
let buf_ptr = match buf {
    inkwell::values::BasicValueEnum::PointerValue(p) => p,
    _ => return Err(crate::error::internal_err(crate::error::msg::FFI_STRING_FREE_NON_PTR)),
};
```

**Fix.** Helper trait sur `BasicValueEnum`, dans `axle_codegen::error::extract` ou `axle_codegen::hir_codegen::ctx::llvm_helpers` :

```rust
pub(in crate::hir_codegen) trait BasicValueExt<'ctx> {
    /// Expect a pointer value; return an internal error with the
    /// caller-supplied site message if the variant is anything else.
    fn expect_pointer(self, site: &'static str) -> Result<PointerValue<'ctx>, CodegenError>;
}

impl<'ctx> BasicValueExt<'ctx> for BasicValueEnum<'ctx> {
    fn expect_pointer(self, site: &'static str) -> Result<PointerValue<'ctx>, CodegenError> {
        match self {
            BasicValueEnum::PointerValue(p) => Ok(p),
            _ => Err(internal_err(msg::expected_pointer_at(site, self.get_type()))),
        }
    }
}
```

Effet : 3 sites convergent vers une syntaxe `cg.lower_expr(e)?.expect_pointer("refcount_dec")?` (ou similaire). La duplication de l'erreur message disparaît aussi (factory unique dans `error::msg`).

---

### S3-04 — Allocator dispatch éparpillé : `lower_alloc` en `heap.rs` + 4 entrées publiques + `arena_inline.rs`

**Fichiers :**
- `crates/axle_codegen/src/hir_codegen/alloc/heap.rs:40-141` (les 4 entrées + dispatch interne)
- `crates/axle_codegen/src/hir_codegen/alloc/stack.rs` (n'existe mais wrapper trivial?)
- `crates/axle_codegen/src/hir_codegen/alloc/arena_inline.rs` (logique inline arena, 316 lignes)

**Preuve.** Le fichier `heap.rs` fait 361 lignes et héberge :
- 4 entrées publiques `heap_alloc`, `stack_alloc`, `arena_alloc`, `shared_alloc`
- 1 enum interne `AllocKind`
- `lower_alloc` (dispatcher)
- `allocate_storage` (sous-dispatcher)
- `emit_arena_alloc` / `emit_shared_alloc` (cabling spécifique)
- `needs_zero_init`, `invoke_ctor`, `stamp_type_id`, `resolve_struct_type`, `is_class`
- `stdlib_handle_new` (spécifique stdlib)

C'est **6+ responsabilités dans un fichier nommé "heap"**, alors que le dossier `alloc/` contient déjà `stack.rs`, `arena_inline.rs`, `refcount.rs`, `free.rs`. La logique d'allocation par tier devrait vivre dans son fichier respectif.

**Fix.** Refactor en :

```
alloc/
├── mod.rs              — dispatch HirExprKind → tier helper, plus rien
├── kind.rs             — enum AllocKind partagé
├── pipeline.rs         — lower_alloc : phase 1 allocate + phase 2 zero + phase 3 ctor + RTTI
├── tier/
│   ├── stack.rs        — alloca dans entry block
│   ├── heap.rs         — build_malloc
│   ├── arena.rs        — emit_arena_alloc (bump-pointer inline) — fusionne avec arena_inline.rs
│   ├── shared.rs       — emit_shared_alloc (axle_shared_alloc + 16B header)
│   └── stdlib_handle.rs — stdlib_handle_new shortcircuit
├── ctor.rs             — invoke_ctor, stamp_type_id, needs_zero_init
├── refcount.rs         — refcount_inc, refcount_dec (déjà existe, garder)
├── free.rs             — lower_free libc (déjà existe, garder)
└── array_free.rs       — NEW : free_array_with_element_cleanup (cf. §S1-07)
```

Chaque fichier < 150 lignes. Responsabilités claires. Ajouter un cinquième tier (par exemple `WeakShared` dans le futur) = créer `tier/weak_shared.rs` + une ligne dans `pipeline.rs::lower_alloc`.

---

### S3-05 — `transforms/` est plat avec 16 entrées au même niveau

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/`

**Preuve.** `ls transforms/` retourne : `abs_idiom.rs`, `array_idioms.rs`, `const_fold.rs`, `dce.rs`, `drop_insertion.rs`, `escape/`, `inline_trivial/`, `mod.rs`, `monotonic_break/`, `peephole.rs`, `pipeline.rs`, `slot_class/`, `strength_reduce.rs`, `uninit_alloc/`.

14 entrées au niveau racine. Aucune hiérarchie thématique.

**Fix.** Regroupement par concern :

```
transforms/
├── mod.rs
├── pipeline.rs           — orchestration, reste racine
├── alloc/                — toutes les passes mémoire structurellement liées
│   ├── mod.rs
│   ├── escape/           — escape analysis (stack + arena) — déjà bien organisé
│   ├── cleanup/          — NEW : remplace drop_insertion.rs
│   │   ├── mod.rs
│   │   ├── chain.rs      — CleanupChain struct
│   │   ├── refcount_dec.rs
│   │   ├── array_free.rs
│   │   ├── string_free.rs
│   │   ├── mutex_destroy.rs   — NEW
│   │   ├── stack_dtor.rs      — NEW
│   │   └── kind.rs       — enum CleanupKind exhaustif
│   ├── refcount_balance.rs    — NEW : insère RefcountInc sur alias
│   └── slot_class/       — déjà ok
├── optim/                — passes purement perf
│   ├── const_fold.rs
│   ├── dce.rs
│   ├── peephole.rs
│   ├── strength_reduce.rs
│   ├── abs_idiom.rs
│   ├── array_idioms.rs
│   ├── monotonic_break/
│   └── uninit_alloc/
└── inline/
    └── trivial/          — déjà bien organisé
```

Effet : nouveau dev demandant "où est la passe X mémoire?" trouve `transforms/alloc/`. Nouveau dev demandant "où optimiser?" trouve `transforms/optim/`. La pipeline reste à plat.

---

### S3-06 — Pas d'enum `Tier` partagé pour la classification storage

**Preuve.** Les 4 tiers (Stack / Heap / Arena / Shared) apparaissent en :
- `axle_codegen::hir_codegen::alloc::heap::AllocKind` (enum local, 4 variants)
- `HirExprKind::{HeapAlloc, StackAlloc, ArenaAlloc, SharedAlloc}` (4 variants top-level)
- `HirType::{HeapOwned, HeapShared, ArenaRef, Borrow}` (4 variants, sémantique différente — wrapper de type)
- Tables et docs implicites

Pas de relation typée entre eux. Ajouter un cinquième tier requiert N modifs synchronisées sans compile-error pour détecter les oublis.

**Fix.** Dans `axle_hir/src/ty/mod.rs`, exposer :

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    Stack,
    Heap,
    Arena,
    Shared,
}

impl HirExpr {
    /// Returns Some(tier) for an allocation expression, None for everything else.
    pub fn alloc_tier(&self) -> Option<Tier> {
        match &self.kind {
            HirExprKind::StackAlloc(_) => Some(Tier::Stack),
            HirExprKind::HeapAlloc(_) => Some(Tier::Heap),
            HirExprKind::ArenaAlloc(_) => Some(Tier::Arena),
            HirExprKind::SharedAlloc(_) => Some(Tier::Shared),
            _ => None,
        }
    }
}

impl HirType {
    /// Returns Some(tier) for a wrapper that pins storage to a tier.
    pub fn type_tier(&self) -> Option<Tier> {
        match self {
            HirType::HeapOwned(_) => Some(Tier::Heap),
            HirType::HeapShared(_) => Some(Tier::Shared),
            HirType::ArenaRef(..) => Some(Tier::Arena),
            HirType::Borrow(_) => None,    // Borrow doesn't pin a tier
            _ => None,
        }
    }
}
```

`codegen::alloc::AllocKind` disparaît, remplacé par `Tier`. Le dispatcher fait `match expr.alloc_tier()`.

---

### S3-07 — Le bras `match HirType` à dispatch pointer est répliqué dans `pretty.rs`, `substitute`, `lower_type_ref`, etc.

Voir grep §1. Les sites légitimes (reconstruction du wrapper, e.g. `substitute`) ne peuvent pas utiliser un helper car ils ont besoin du Box inner pour reconstruire. Mais les sites lecture pure (~10 occurrences) peuvent migrer vers `is_pointer_like()` / `peel_pointer()`.

**Fix.** Audit site-par-site, migrer chaque lecture vers les helpers existants.

---

### S3-08 — `mk_dec_stmt` est un dispatcher non nommé

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs:237-268`

**Preuve.** La fonction s'appelle `mk_dec_stmt` (make-decrement-stmt) mais elle décide en réalité entre :
- `RefcountDec(inner)` si `HeapShared`
- `Free(inner)` si `Array { Dynamic }`
- (manquant) `axle_string_free(inner)` si `owns_ffi_string`
- (manquant) `MutexDestroy(inner)` si `Mutex`
- (manquant) `CallDtor(inner)` si stack-allocated class avec dtor

Le nom suggère que c'est seulement le refcount path. La responsabilité réelle est "produire le cleanup approprié pour ce binding".

**Fix.** Renommer `make_cleanup_stmt`, et le dispatcher devient :

```rust
fn make_cleanup_stmt(&mut self, local: LocalId, span: Span) -> HirStmt {
    let kind = self.classify_cleanup(local);    // -> CleanupKind
    self.emit_for_kind(kind, local, span)
}

enum CleanupKind {
    RefcountDec,            // HeapShared
    LibcFree,               // Array<Dynamic, _> non-refcounted elements
    FreeArrayWithDtorWalk,  // Array<Dynamic, T> where T has dtor — NEW
    FreeArrayWithRefcountWalk,  // Array<Dynamic, Shared<T>> — NEW
    StringFree,             // String with owns_ffi_string flag — NEW
    MutexDestroy,           // Mutex local — NEW
    StackDtor(TypeId),      // User class promoted to stack with ~Class()
}
```

Le `unwrap_or_else(|| HeapShared(Unit))` (cf. §S1-05) disparaît parce que `classify_cleanup` retourne un `Option<CleanupKind>` ou un `Result<CleanupKind, InternalError>`.

---

### S3-09 — `OwnershipKind::retains_argument` n'est pas une méthode

**Fichiers :**
- `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs:120-131` (`callee_keeps_arg`)
- `crates/axle_sema/src/hir_builder/transforms/escape/arena/escape.rs` (logique similaire)
- `crates/axle_sema/src/hir_builder/checks/ownership/flow/state.rs:147-155` (`seed_params`, logique inverse)

**Preuve.** La sémantique "ce kind retient-il l'arg passé ?" (Owned/Shared/unknown → true ; Borrowed/Mutable → false) est dupliquée. Côté `seed_params`, la sémantique "ce kind représente une live binding own ?" (Owned → LiveOwned ; Mutable/Borrowed → LiveBorrow) est aussi inline.

**Fix.** Méthodes sur `OwnershipKind` :

```rust
impl OwnershipKind {
    /// True if the callee may retain the argument past return.
    pub fn retains_argument(self) -> bool {
        matches!(self, OwnershipKind::Owned)
    }
    
    /// Maps to the entry binding state for the flow lattice.
    pub fn entry_binding_state(self) -> EntryState {
        match self {
            OwnershipKind::Owned => EntryState::Owned,
            OwnershipKind::Mutable | OwnershipKind::Borrowed => EntryState::Borrow,
        }
    }
}
```

`callee_keeps_arg` et `seed_params` utilisent les méthodes.

---

## 4. Catalogue des problèmes — S4 (polish, naming, doc)

### S4-01 — Le pipeline mémoire est tissé manuellement dans `hir_builder/mod.rs`

**Fichier :** `crates/axle_sema/src/hir_builder/mod.rs:259-346`

**Preuve.** L'ordre des passes mémoire est :

```
transforms::pipeline::run_pre_check(&mut ctx.program, &pipeline_cfg);   // const_fold, escape
checks::ownership::check(...);
transforms::drop_insertion::run(&mut ctx.program);
checks::exception_check::check(...);
checks::flow::check(...);
// ... 5 checks ...
transforms::pipeline::run_post_check(&mut ctx.program, &pipeline_cfg);  // inline_trivial, slot_class
analysis::may_throw::compute(...);
analysis::tail_call::compute(...);
analysis::purity::run(...);
analysis::termination::compute(...);
analysis::arena_usage::compute(...);
analysis::ffi_string_ownership::compute(...);
analysis::ctor_init::run(...);
analysis::loop_shape::run(...);
analysis::main_signature::run(...);
analysis::param_abi_attrs::run(...);
analysis::inline_decision::run(...);
```

17 lignes d'appels inline dans une fonction de 425 lignes. Mélange entre passes "transform" (modifient HIR), "check" (émettent diagnostics), "analysis" (annotent HIR). Pas d'enum, pas de pipeline déclaratif, pas de phase nommée.

**Fix.** Étendre `transforms::pipeline` pour devenir LE pipeline orchestrator unique (cf. §S4-03), et déclarer les passes mémoire dans un enum :

```rust
pub(super) enum MemoryPass {
    EscapeStackPromote,
    EscapeArenaPromote,
    OwnershipCheck,           // E0281 + E0501-E0508
    RefcountBalance,           // NEW : RefcountInc on aliasing
    CleanupInsertion,          // ex-drop_insertion + extended
    ArenaUsageAnalysis,
    FfiStringOwnership,
    CtorInit,
    ParamAbiAttrs,
}
```

Et un `run_memory_phase(program, cfg)` qui exécute dans l'ordre canonique.

---

### S4-02 — `RefcountDec` vs `HirStmtKind::Free` : deux mécanismes pour libérer, un seul HIR pour signaler

**Preuve.** Le HIR a `HirStmtKind::Free(expr)` ET `HirExprKind::RefcountDec(inner)`. Le premier lower vers `libc::free` direct. Le second lower vers `axle_refcount_decrement + branch + dtor + axle_shared_free`. C'est cohérent. Mais le dispatch dans `mk_dec_stmt` choisit l'un ou l'autre via `is_heap_array` — donc une nouvelle variante (array of shared) n'a pas où aller. Et `Free(arr)` lower trop bêtement (cf. §S1-07).

**Fix.** Introduire un troisième variant `HirStmtKind::FreeArray { ptr, element_cleanup: Option<Box<HirStmt>> }`. Le `element_cleanup`, si present, est emit en loop sur les éléments avant le `libc::free(ptr)` final.

---

### S4-03 — `transforms::pipeline::run` est annoté `#[allow(dead_code)]`

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/pipeline.rs:165`

**Preuve.**
```rust
#[allow(dead_code)] // ad-hoc test convenience wrapper; production paths use run_pre_check / run_post_check
pub(crate) fn run(program: &mut HirProgram, config: &PipelineConfig) {
    run_pre_check(program, config);
    run_post_check(program, config);
}
```

Indication que le pipeline a été coupé en deux moitiés pour intercaler les checks. Légitime techniquement, mais ça veut dire que le concept "pipeline" n'est *jamais appelé en production*, seulement ses morceaux. La fonction porte le nom du concept mais n'est qu'un raccourci test.

**Fix.** Renommer la fonction `_for_tests` ou la déplacer dans `#[cfg(test)] mod test_helpers`. Mais surtout, si le pipeline est split en pré-check et post-check, le pipeline orchestrator devrait être plus haut (cf. §S4-01) et avoir un concept "phase" qui inclut les checks aux bons endroits.

---

### S4-04 — `HirType::is_pointer_like_strict` `#[doc(hidden)]` deprecated

**Fichier :** `crates/axle_hir/src/ty/classify.rs:177-182`

```rust
#[doc(hidden)]
pub fn is_pointer_like_strict(&self) -> bool {
    self.is_pointer_like()
}
```

Dette technique. À supprimer après audit des call sites.

---

### S4-05 — `pipeline.rs::TransformsToggle::for_opt_level` : levels 1-3 sont alias de 0

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/pipeline.rs:74-90`

```rust
pub(crate) fn for_opt_level(level: u8) -> Self {
    match level {
        0 => Self { ... },
        1..=3 => Self::for_opt_level(0),
        _ => Self::for_opt_level(3),
    }
}
```

C'est honnête (rien n'est encore branché sur level 1+) mais ça veut dire qu'il y a une intent non implémentée. À noter explicitement dans le rapport pour qu'on n'oublie pas de brancher refcount élision / per-loop arena scope sur opt-level >= 1 ou 2.

---

### S4-06 — Le sample `shared_dtor_called.axle` ne teste pas l'aliasing

**Fichier :** `tests/samples/compile_pass/memory/shared_dtor_called.axle`

Le sample exerce :
- `let c = new shared Cell(42)` (sans alias)
- `let c : Shared<Cell> = new shared Cell(7)` (annotation, sans alias)
- Loop avec rebind à chaque itération

Mais ne teste **jamais** `let q = p` (cf. §S1-02). C'est pour ça que le bug aliasing n'a jamais été observé.

**Fix.** Ajouter un sample `shared_alias.axle` qui exerce le pattern + valgrind clean.

---

### S4-07 — Documentation interne du flow lattice mentionne `LiveShared` puis le marque dead_code

**Fichier :** `crates/axle_sema/src/hir_builder/checks/ownership/flow/mod.rs:12-13` (doc) + `state.rs:28-32` (impl)

La doc dit :
```
LiveOwned   LiveBorrow  LiveShared
   │           │           │
   └───────────┼───────────┘
               │
            Consumed
```

Mais `LiveShared` est `#[allow(dead_code)]`. Documenter qu'il est réservé pour le futur (déjà fait) suffit pas — il faudrait soit l'implémenter (lié à §S1-02), soit retirer de la doc et noter ailleurs dans le roadmap.

---

### S4-08 — Le panic en `escape/arena/mod.rs:223, 250, 297`

**Fichier :** `crates/axle_sema/src/hir_builder/transforms/escape/arena/mod.rs`

```rust
panic!();
```

Trois sites avec `panic!()` nu dans des tests internes. Acceptable pour tests, mais formellement contraire à `.claude/rules/core.md`. Migrer vers `unreachable!()` au moins, ou `panic!("descriptive message")`.

---

## 5. Architecture cible — schémas ASCII

### 5.1 Pipeline complet AST → HIR → checks → cleanup → analyses → codegen → runtime

```
                                AXLE COMPILATION PIPELINE — MEMORY VIEW
                                ════════════════════════════════════════

                              ┌─────────────────────────────────────┐
                              │            axle_parser               │
                              │     AST (no ownership decisions)     │
                              └──────────────────┬──────────────────┘
                                                  │
                                                  ▼
   ┌─────────────────────────────────────────────────────────────────────────────────┐
   │                                  axle_sema                                       │
   │                                                                                  │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 1.  hir_builder::build (preregister + lower_declarations)               │    │
   │  │     ▶ produces HirProgram with all HirExprKind::HeapAlloc (no tier      │    │
   │  │       decision yet) and HirType::HeapOwned wrappers for non-shared      │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 2.  transforms::alloc::escape  (≡ current transforms::escape)           │    │
   │  │     ┌─ build OriginMap (shared helper)                                   │    │
   │  │     ├─ EscapeCollector  → set of escaping HirNodeId                     │    │
   │  │     ├─ StackPromoter    → HeapAlloc not in set ⇒ StackAlloc              │    │
   │  │     └─ ArenaPromoter    → scope-only escape ⇒ ArenaAlloc                 │    │
   │  │                                                                          │    │
   │  │     Output: each HirExprKind tagged with final tier                      │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 3.  checks::ownership::flow   (E0281, E0501–E0508, NEW E0520–E0526)     │    │
   │  │     ┌─ State lattice over BindingKey (Local|Param)                       │    │
   │  │     ├─ seed_params via OwnershipKind::entry_binding_state()              │    │
   │  │     ├─ walk_block / walk_stmt / walk_expr (full HIR coverage)            │    │
   │  │     ├─ Defer handled via DeferredFrame stack (FIXED: was eaten)          │    │
   │  │     ├─ Switch / TryCatch / TryResources call forget_local_keys(...)      │    │
   │  │     │   on per-arm locals before meet (FIXED: state pollution)           │    │
   │  │     └─ Refcount imbalance emission via BTreeSet (FIXED: deterministic)   │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 4.  transforms::alloc::refcount_balance   (NEW pass)                    │    │
   │  │     ▶ Insert RefcountInc at every `let q = p` / `q = p` /               │    │
   │  │        `f(p)` where source is HeapShared. Pairs with the                 │    │
   │  │        per-scope RefcountDec inserted by cleanup pass below.             │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 5.  transforms::alloc::cleanup   (replaces drop_insertion)              │    │
   │  │     ┌─ CleanupChain manages scope stack + per-frame cleanups            │    │
   │  │     ├─ classify_cleanup(local_ty, owns_ffi_string, slot_class) →        │    │
   │  │     │   CleanupKind (RefcountDec / LibcFree /                            │    │
   │  │     │   FreeArrayWithDtorWalk / FreeArrayWithRefcountWalk /              │    │
   │  │     │   StringFree / MutexDestroy / StackDtor)                           │    │
   │  │     ├─ emit cleanups at:                                                  │    │
   │  │     │   • fall-through end-of-block                                       │    │
   │  │     │   • before Return / Throw     (skip if exit-expr reads binding)    │    │
   │  │     │   • before Break / Continue   (FIXED: previously noop)             │    │
   │  │     │   • inside Defer body          (relocated to scope-exit)           │    │
   │  │     ├─ origin map collapses aliasing T[] / Heap so single free fires    │    │
   │  │     └─ no silent type fallback: classify_cleanup returns                  │    │
   │  │         Result<CleanupKind, InternalError>                               │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 6.  Other checks   (exception_check, return_type, flow, range_check,   │    │
   │  │     double_await, closeable_check, unsupported_features, main_present) │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 7.  transforms::optim::* + transforms::inline::trivial                  │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                  │                                              │
   │                                  ▼                                              │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ 8.  Per-fn analyses                                                      │    │
   │  │     ▶ may_throw, tail_call, purity, termination, arena_usage,           │    │
   │  │       ffi_string_ownership, ctor_init, loop_shape, main_signature,      │    │
   │  │       param_abi_attrs, inline_decision                                   │    │
   │  │       (all read-only HIR, populate HirFunction flags for codegen)       │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   └───────────────────────────────────────┬─────────────────────────────────────────┘
                                            │  HirProgram (frozen,
                                            │   all decisions inline)
                                            ▼
   ┌─────────────────────────────────────────────────────────────────────────────────┐
   │                                axle_codegen                                       │
   │                                                                                   │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ alloc/pipeline::lower_alloc  (HeapAlloc/StackAlloc/ArenaAlloc/Shared)  │    │
   │  │   1. allocate_storage  ─dispatch→  tier/{stack,heap,arena,shared}      │    │
   │  │   2. zero-init (skip if ctor_inits_all)                                │    │
   │  │   3. invoke_ctor (subclass→nearest ancestor) + stamp_type_id (RTTI)     │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                                                                  │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ alloc/refcount::{refcount_inc,refcount_dec}                            │    │
   │  │   refcount_dec emits 4-block pattern:                                   │    │
   │  │     %rc = call i32 @axle_refcount_decrement(ptr %p)                    │    │
   │  │     %z  = icmp eq %rc, 1                                                │    │
   │  │     br %z, label %rc.drop, label %rc.end                                │    │
   │  │   rc.drop: call dtor (if any), call @axle_shared_free                   │    │
   │  │   rc.end:  continue                                                     │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                                                                  │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ alloc/free::lower_free + alloc/array_free::lower_array_free  (NEW)     │    │
   │  │   array_free walks elements with the cleanup HIR sub-block before      │    │
   │  │   the final libc::free(ptr) — supports T[] with dtor or refcounted     │    │
   │  │   elements.                                                             │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   │                                                                                  │
   │  ┌────────────────────────────────────────────────────────────────────────┐    │
   │  │ stmt/break_continue + exit + exceptions/unwind                          │    │
   │  │   All exit paths flow through emit_cleanup_chain():                     │    │
   │  │     1. flush_pending_defers()                                            │    │
   │  │     2. emit_pending_cleanups()        (synchronized + NEW mutex_destroy │    │
   │  │     3. emit_owned_ffi_string_frees()                                     │    │
   │  │     4. emit_arena_reset_if_used()      (or reset_to_mark for loops)     │    │
   │  │     5. terminator (ret / br)                                             │    │
   │  └────────────────────────────────────────────────────────────────────────┘    │
   └───────────────────────────────────────┬─────────────────────────────────────────┘
                                            │  LLVM IR
                                            ▼
   ┌─────────────────────────────────────────────────────────────────────────────────┐
   │                                axle_runtime                                       │
   │                                                                                   │
   │   refcount.rs   axle_shared_alloc / axle_shared_free / axle_refcount_increment   │
   │                 axle_refcount_decrement  — 16 B header (AtomicU64 + u64 size)    │
   │   arena.rs      axle_arena_allocate / axle_arena_reset / axle_arena_free_all      │
   │                 NEW: axle_arena_mark / axle_arena_reset_to_mark                   │
   │   mutex.rs      axle_mutex_create / acquire / release / NEW emit destroy        │
   │   marshal.rs    axle_string_free  (owned AxleString buffer release)              │
   │   exception.rs  unhandled → axle_arena_free_all + exit(1)                        │
   └───────────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 Lattice ownership étendue + transitions `own ↔ Shared<T>`

```
                                                  ╔══════════╗
                                                  ║   Live   ║   (entry state for declared bindings)
                                                  ╚════╦═════╝
                                                       │
                                ┌──────────────────────┼──────────────────────┐
                                │                      │                      │
                                ▼                      ▼                      ▼
                          ┌───────────┐         ┌─────────────┐        ┌─────────────┐
                          │ LiveOwned │         │ LiveBorrow  │        │ LiveShared  │
                          └─────┬─────┘         └──────┬──────┘        └──────┬──────┘
                                │                      │                      │
                                │  consume / move      │  (read-only;         │  RefcountInc on alias
                                │  → consume(own b)    │   never transitions  │  → state stays
                                │  → return b          │   to Consumed)       │  → BUT count tracked
                                │  → free(b)           │                      │
                                │                      │                      │
                                │  wrap to shared      │                      │  unwrap to own
                                │  ◄────────────────────┼─────────────────────┘   (if refcount=1
                                │  Shared::wrap(own b)  │                          provable, else
                                │  emits memcpy +       │                          E0520; runtime
                                │  free(old_heap_buf)   │                          try_unwrap returns
                                │                       │                          Nullable<own T>)
                                ▼                       │
                          ┌──────────────┐              │
                          │  Consumed    │  ← also reached by                ┌──────────────┐
                          │  { at: Span }│    explicit `free(b)` if          │  E0521       │
                          └──────┬───────┘    LiveBorrow → emit E0503        │  (Borrow→    │
                                 │            "free on borrow"               │   Shared     │
                                 │                                            │   forbidden) │
                                 │                                            └──────────────┘
                                 │  any read after Consumed → E0501
                                 │  another consume → E0502 (deferred to flow check)
                                 ▼
                          ┌──────────────┐
                          │   Dropped    │   (explicit free statement)
                          │ { at: Span } │
                          └──────┬───────┘
                                 │
                                 │  any read → E0506 (use after free)
                                 ▼
                          ┌──────────────┐
                          │MaybeConsumed │   (branch join where one path consumed,
                          │ { at: Span } │    other didn't — reached via meet)
                          └──────────────┘
                                 │
                                 │  any read → E0505 (conditional consume)


             Transitions explicitly modeled at sema level:

             A. wrap(own T → Shared<T>)
                ──────────────────────────
                State:   Local(b): LiveOwned   ────────►   Local(b): Consumed
                                                            new local q: LiveShared
                HIR:     HirExprKind::ShareOwned(inner)
                Codegen: axle_shared_alloc(sizeof T) + memcpy(payload) +
                         libc::free(old_heap_ptr) + stamp RTTI tag

             B. try_unwrap(Shared<T> → Nullable<own T>)
                ─────────────────────────────────────────
                Sema:    Local(p): LiveShared                       (no state change here —
                                       │                             returns Nullable<own T>)
                                       │ Shared::try_unwrap(p)
                                       ▼
                         either:  Nullable::Some(own t : T)    (refcount was 1)
                                  → t: LiveOwned
                                  → p: Consumed (alloc dealloc'd)
                         or:      Nullable::None               (refcount was > 1)
                                  → p stays LiveShared
                Compile-time:  if analysis can prove p is non-aliased AND
                               never crossed spawn AND never inserted into
                               collection → fold to a direct unwrap (free
                               header without runtime check).
                               Otherwise: runtime check, returns Nullable.

             C. forbidden: borrow → Shared<T>
                ──────────────────────────────
                Caller pattern:  fn f(x : T) -> Shared<T> { return Shared::wrap(x) }
                Diagnostic:      E0521 — cannot wrap borrowed reference into Shared<T>
                Hint:            "if a copy is intended, call x.clone() first; the
                                  resulting `own T` can then be wrapped"
```

### 5.3 Arbre des modules après refacto — sema + codegen

```
crates/axle_sema/src/hir_builder/
├── mod.rs                           — entry (build_hir_with_opts), now thin
├── analysis/                         — read-only annotators (untouched)
│   ├── arena_usage.rs
│   ├── ctor_init.rs
│   ├── ffi_string_ownership.rs
│   ├── may_throw.rs
│   ├── param_abi_attrs.rs
│   └── ...
├── checks/
│   ├── ownership/
│   │   ├── mod.rs                    — entry: mutate + flow
│   │   ├── mutate.rs                 — E0281
│   │   ├── flow/
│   │   │   ├── mod.rs                — check_function entry
│   │   │   ├── state.rs              — BindingKey, BindingState, State, meet
│   │   │   ├── tracker.rs            — Tracker struct
│   │   │   ├── walk/
│   │   │   │   ├── mod.rs            — walk_block dispatcher
│   │   │   │   ├── stmt.rs           — exhaustive stmt match (FIXED defer)
│   │   │   │   ├── expr.rs
│   │   │   │   └── branches.rs       — loop fixpoint, switch arms, NEW: deferred frames
│   │   │   ├── diagnostics.rs        — key_of, check_readable, etc.
│   │   │   └── transitions.rs        — NEW: own↔Shared transition handlers, E0520-E0526
│   │   └── ...
│   ├── exception_check.rs
│   └── ...
└── transforms/
    ├── mod.rs
    ├── pipeline.rs                   — orchestrator, declares all phases
    ├── alloc/                        — NEW grouping
    │   ├── mod.rs
    │   ├── escape/                   — moved from transforms/escape/
    │   │   ├── mod.rs                — promote_stack_allocations entry
    │   │   ├── origin.rs             — NEW: OriginMap shared by both passes
    │   │   ├── collector.rs          — EscapeCollector (loses build_local_origins)
    │   │   ├── stack_promoter.rs     — renamed from promoter.rs
    │   │   └── arena/
    │   │       ├── mod.rs            — entry (no longer redefines OriginMap)
    │   │       ├── frame_escape.rs   — renamed from escape.rs (clarity)
    │   │       └── promoter.rs       — ArenaPromoter HirVisitMut
    │   ├── cleanup/                  — NEW: replaces drop_insertion.rs
    │   │   ├── mod.rs                — CleanupChain orchestration + run() entry
    │   │   ├── chain.rs              — CleanupChain struct + scope_push/pop methods
    │   │   ├── kind.rs               — enum CleanupKind (exhaustive)
    │   │   ├── classify.rs           — local → CleanupKind dispatcher
    │   │   ├── refcount_dec.rs       — emit RefcountDec stmt
    │   │   ├── array_free.rs         — emit Free / FreeArray-with-walk
    │   │   ├── string_free.rs        — emit axle_string_free stmt
    │   │   ├── mutex_destroy.rs      — NEW: emit axle_mutex_destroy stmt
    │   │   ├── stack_dtor.rs         — NEW: emit ~Class() at frame pop
    │   │   └── origin_collapse.rs    — NEW: alias bindings → single origin (S1-04 fix)
    │   ├── refcount_balance.rs       — NEW: insert RefcountInc on alias (S1-02 fix)
    │   └── slot_class/               — unchanged, just relocated
    ├── optim/                        — NEW grouping (no behavior change)
    │   ├── mod.rs
    │   ├── const_fold.rs
    │   ├── dce.rs
    │   ├── peephole.rs
    │   ├── strength_reduce.rs
    │   ├── abs_idiom.rs
    │   ├── array_idioms.rs
    │   ├── monotonic_break/
    │   └── uninit_alloc/
    └── inline/
        └── trivial/

crates/axle_codegen/src/hir_codegen/
├── alloc/
│   ├── mod.rs                        — re-exports + dispatch on HirExprKind tier
│   ├── kind.rs                       — re-export Tier from axle_hir
│   ├── pipeline.rs                   — NEW: lower_alloc with 3-phase orchestration
│   ├── tier/                         — NEW: per-tier emission helpers
│   │   ├── stack.rs                  — alloca in entry block (was inline in heap.rs)
│   │   ├── heap.rs                   — build_malloc only (slimmed from 361 to ~80)
│   │   ├── arena.rs                  — emit_arena_alloc inline bump (merged from arena_inline.rs)
│   │   ├── shared.rs                 — emit_shared_alloc + 16 B header
│   │   └── stdlib_handle.rs          — i64 registry handle classes
│   ├── ctor.rs                       — invoke_ctor, stamp_type_id, needs_zero_init
│   ├── refcount.rs                   — uses HirType::peel_class_id (S3-02 fix)
│   ├── free.rs                       — libc::free only
│   ├── array_free.rs                 — NEW: free with element walk
│   ├── transitions.rs                — NEW: ShareOwned, TryUnwrap codegen
│   └── ptr_peel.rs                   — NEW: shared helpers for pointer peeling
├── ctx/
│   ├── cleanup_chain.rs              — existing, extended for new cleanup kinds
│   └── ...
├── stmt/
│   ├── break_continue.rs             — FIXED: now flushes defers + ffi strings (S1-01)
│   └── ...
├── exit.rs                           — unchanged
└── exceptions/unwind.rs              — unchanged
```

### 5.4 Table HIR variant → tier → codegen → ABI

| HIR variant                          | Tier   | Sema source pass                | Codegen entry                                | Runtime ABI                                     |
|--------------------------------------|--------|----------------------------------|----------------------------------------------|--------------------------------------------------|
| `HirExprKind::StackAlloc(_)`         | Stack  | `transforms::alloc::escape::stack_promoter` | `alloc::tier::stack::emit_alloca`             | `alloca` LLVM intrinsic (no runtime call)        |
| `HirExprKind::HeapAlloc(_)`          | Heap   | initial from `expr::mem::allocation` | `alloc::tier::heap::emit_malloc`              | `__llvm_malloc` / `__axle_runtime_huge_alloc`    |
| `HirExprKind::ArenaAlloc(_)`         | Arena  | `transforms::alloc::escape::arena::promoter` | `alloc::tier::arena::emit_arena_alloc` (inline + slow path) | `axle_arena_allocate` (slow path only)           |
| `HirExprKind::SharedAlloc(_)`        | Shared | initial `new shared T(...)` from `expr::mem::allocation` | `alloc::tier::shared::emit_shared_alloc`      | `axle_shared_alloc`                              |
| `HirExprKind::RefcountInc(_)`        | —      | `transforms::alloc::refcount_balance` (NEW) | `alloc::refcount::refcount_inc`               | `axle_refcount_increment`                        |
| `HirExprKind::RefcountDec(_)`        | —      | `transforms::alloc::cleanup::refcount_dec` | `alloc::refcount::refcount_dec`               | `axle_refcount_decrement` + `axle_shared_free`   |
| `HirExprKind::ShareOwned(_)` (NEW)   | —      | `expr::mem::transitions` (NEW)   | `alloc::transitions::emit_share_owned`       | `axle_shared_alloc` + memcpy + libc free         |
| `HirExprKind::TryUnwrapShared(_)` (NEW) | — | `expr::mem::transitions` (NEW)   | `alloc::transitions::emit_try_unwrap`         | `axle_refcount_decrement` + memcpy + libc malloc |
| `HirStmtKind::Free(_)`               | —      | `transforms::alloc::cleanup::array_free` | `alloc::free::lower_free`                     | `libc::free`                                     |
| `HirStmtKind::FreeArray { .. }` (NEW)| —      | `transforms::alloc::cleanup::array_free` | `alloc::array_free::lower_array_free`         | walk-then-`libc::free`                           |
| `HirStmtKind::StringFree(_)` (NEW)   | —      | `transforms::alloc::cleanup::string_free` | `cleanup_chain::emit_owned_ffi_string_frees` | `axle_string_free`                               |
| `HirStmtKind::MutexDestroy(_)` (NEW) | —      | `transforms::alloc::cleanup::mutex_destroy` | `cleanup_chain::emit_mutex_destroys`         | `axle_mutex_destroy`                             |
| `HirStmtKind::StackDtor { type, ptr }` (NEW) | — | `transforms::alloc::cleanup::stack_dtor` | `alloc::transitions::emit_stack_dtor`        | direct `<class>::__dtor(ptr)` call                |

Note : les variantes marquées (NEW) sont les ajouts HIR nécessaires pour fermer les S1/S2. Aucune feature de surface — toutes correspondent à des invariants que le compilateur doit déjà respecter mais ne respecte pas aujourd'hui.

---

## 6. Plan algorithmique — arbre d'appel post-refacto

L'arbre suit l'ordre d'exécution. Chaque ligne `fn ...` est nouvelle ou modifiée ; les inchangées ne sont pas listées sauf si elles servent de pivot.

### 6.1 Sema — orchestration

```
hir_builder::build_hir_with_opts(ast, opts) -> Result<HirProgram, Vec<SemanticError>>
└── hir_builder::build_with_ctx(ctx, ast)
    ├── synthesis::synthesize_{prelude,imports,user_class_bases}(ctx, ast)
    ├── passes::preregister_ids(ctx, ast)
    ├── passes::preregister_signatures(ctx, ast)
    ├── passes::lower_declarations(ctx, ast)
    ├── ctx.naming.ids.freeze()
    │
    └── transforms::pipeline::run_full(&mut program, &cfg, &mut errors)
        │
        ├── PHASE A — pre-check transforms
        │   ├── transforms::optim::const_fold::fold_program(p)
        │   ├── transforms::optim::peephole::run(p)
        │   ├── transforms::optim::abs_idiom::run(p)
        │   ├── transforms::optim::array_idioms::run(p)
        │   └── transforms::alloc::escape::promote_stack_allocations(p)
        │       ├── build_lookup_tables(p) -> (CalleeOwnershipMap, MethodFidMap)
        │       ├── for each function: 
        │       │   ├── let origins = alloc::escape::origin::OriginMap::build(
        │       │   │                       &fn.body, OriginVariants::HeapOnly)
        │       │   ├── let escaped = alloc::escape::collector::collect_escaped_block(
        │       │   │                       &fn.body, &origins, &callee_ownership, &method_fids)
        │       │   └── alloc::escape::stack_promoter::run(&mut fn.body, escaped, handle_classes)
        │       └── alloc::escape::arena::promote_arena_allocations(p, &callee_ownership, &method_fids)
        │           ├── classes_with_dtor = collect_destructor_classes(p)
        │           └── for each non-async non-native function:
        │               ├── let origins = OriginMap::build(&fn.body, OriginVariants::AllFour)
        │               │       ── FIXED: now peels Field/Index/Deref like stack pass
        │               ├── let frame_escape = arena::frame_escape::collect(&fn.body, &origins, ...)
        │               └── arena::promoter::run(&mut fn.body, frame_escape, classes_with_dtor)
        │
        ├── PHASE B — ownership checks
        │   └── checks::ownership::check(&program, &mut errors)
        │       └── for each user function:
        │           ├── checks::ownership::mutate::check_function(f, errors)
        │           └── checks::ownership::flow::check_function(&program, f, errors)
        │               ├── seed_state = flow::state::seed_params(&f.params)
        │               ├── tracker = Tracker { program, names, errors, ... }
        │               ├── flow::walk::block::walk_block(&mut tracker, &f.body, &mut state)
        │               │   ├── push_scope
        │               │   ├── for each stmt: flow::walk::stmt::walk_stmt(...)
        │               │   │   ├── VariableDecl: walk init expr, then state.set(Local(id), LiveOwned)
        │               │   │   ├── Free(target): walk + state.mark_dropped_at(key, span)
        │               │   │   ├── Defer(inner): FIXED — state.push_deferred(inner)
        │               │   │   │   (walk deferred body at scope pop, not now)
        │               │   │   ├── If/Switch/TryCatch:
        │               │   │   │   ├── snapshot entry state
        │               │   │   │   ├── walk each branch on cloned state
        │               │   │   │   ├── FIXED — state.forget_local_keys(per-arm locals)
        │               │   │   │   └── meet branch results
        │               │   │   ├── while/for*: walk_loop_body_fixpoint (max 8 iters)
        │               │   │   └── break/continue: no state change, but lattice records
        │               │   │       so emit_refcount_imbalance can read final state
        │               │   └── on scope pop: drain deferred frames, walk each on scope-exit state
        │               └── tracker.emit_refcount_imbalance(f)  ── FIXED — BTreeSet iteration
        │
        ├── PHASE C — refcount balance (NEW)
        │   └── transforms::alloc::refcount_balance::run(&mut program)
        │       └── for each function, walk body:
        │           ├── on VariableDecl whose init reads a HeapShared local:
        │           │   prepend HirExprKind::RefcountInc(Local(src)) as stmt
        │           ├── on Assign lvalue HeapShared:
        │           │   prepend RefcountDec(old_value); RefcountInc(new_value)
        │           └── on Call arg passed to HeapShared param:
        │               prepend RefcountInc(arg_local) IF arg is a Local read
        │
        ├── PHASE D — cleanup insertion (replaces drop_insertion)
        │   └── transforms::alloc::cleanup::run(&mut program)
        │       └── for each non-destructor function:
        │           ├── chain = CleanupChain::new(cursor=&mut program.next_node_id, locals=&fn.locals)
        │           ├── chain.walk_block(&mut fn.body)
        │           │   ├── push_scope
        │           │   ├── for each stmt:
        │           │   │   ├── VariableDecl: 
        │           │   │   │   ├── kind = cleanup::classify::classify(local, ty, owns_ffi_string, slot_class)
        │           │   │   │   │       ── returns Result<CleanupKind, InternalError>
        │           │   │   │   │       ── FIXED: no silent HeapShared(Unit) fallback
        │           │   │   │   ├── chain.register_at_exit(local, kind)
        │           │   │   │   └── chain.emit_origin_collapse_if_alias(local, init)
        │           │   │   │       ── if init resolves to an existing live local with same origin,
        │           │   │   │          mark `local` as alias of `src`; only src receives cleanup
        │           │   │   ├── Return/Throw: chain.emit_cleanups_excluding_read_by(exit_expr)
        │           │   │   ├── Break/Continue: FIXED — chain.emit_cleanups_in_loop_body()
        │           │   │   ├── Defer(inner): chain.register_at_exit_immediate(inner)
        │           │   │   │       ── ordering: defers fire after explicit cleanups
        │           │   │   └── nested loops/blocks: recurse with new scope frame
        │           │   └── pop_scope: emit fall-through cleanups if no terminator
        │           └── chain.commit_to_function(&mut fn.body)
        │
        ├── PHASE E — other checks
        │   ├── checks::exception_check::check(...)
        │   ├── checks::flow::check(...)
        │   ├── checks::return_type::check(...)
        │   ├── checks::range_check::check(...)
        │   ├── checks::double_await::check(...)
        │   ├── checks::closeable_check::check(...)
        │   ├── checks::unsupported_features::check(...)
        │   └── checks::main_present::check(...) if require_main
        │
        ├── PHASE F — post-check transforms
        │   ├── transforms::inline::trivial::run(p)
        │   ├── transforms::optim::strength_reduce::run(p)
        │   ├── transforms::optim::dce::run(p)
        │   ├── transforms::optim::uninit_alloc::run(p)
        │   ├── transforms::optim::monotonic_break::run(p)
        │   └── transforms::alloc::slot_class::run(p)
        │
        └── PHASE G — per-fn read-only analyses
            ├── analysis::may_throw::compute(p)
            ├── analysis::tail_call::compute(p)
            ├── analysis::purity::run(p)
            ├── analysis::termination::compute(p)
            ├── analysis::arena_usage::compute(p)
            ├── analysis::loop_arena_scope::run(p)  ── NEW: per-loop mark/reset (S2-03)
            ├── analysis::ffi_string_ownership::compute(p)
            ├── analysis::ctor_init::run(p)
            ├── analysis::loop_shape::run(p)
            ├── analysis::main_signature::run(p)
            ├── analysis::param_abi_attrs::run(p)
            └── analysis::inline_decision::run(p)
```

### 6.2 Sema — `CleanupChain` (cœur de la passe cleanup)

```
struct CleanupChain<'a> {
    cursor: &'a mut u32,                                         // for fresh HIR ids
    locals: &'a [HirLocal],                                       // type lookup
    scopes: Vec<ScopeFrame>,                                      // LIFO
    origin_map: OriginMap,                                        // alias collapse
    deferred_frames: Vec<Vec<&'a HirStmt>>,                       // defer ordering
    loop_stack: Vec<LoopFrame>,                                   // for break/continue
}

struct ScopeFrame {
    bindings: Vec<(LocalId, CleanupKind)>,
    deferred: Vec<&'a HirStmt>,
}

struct LoopFrame {
    scope_depth_at_entry: usize,       // emit_cleanups_in_loop_body floor
    cleanups_at_entry: usize,
}

impl<'a> CleanupChain<'a> {
    fn new(cursor, locals) -> Self;
    
    fn walk_block(&mut self, block: &mut HirBlock) {
        self.scopes.push(ScopeFrame::default());
        for stmt in &mut block.stmts {
            self.handle_stmt(stmt);
        }
        let frame = self.scopes.pop();
        if !block_ends_on_terminator(block) {
            self.emit_fallthrough_cleanups(frame, block);
        }
    }
    
    fn handle_stmt(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(decl) => self.register_binding(decl),
            HirStmtKind::Return(expr) => self.handle_terminator_with_read(expr, TermKind::Return),
            HirStmtKind::Throw(expr) => self.handle_terminator_with_read(expr, TermKind::Throw),
            HirStmtKind::Break => self.handle_loop_terminator(LoopTerm::Break),
            HirStmtKind::Continue => self.handle_loop_terminator(LoopTerm::Continue),
            HirStmtKind::Defer(inner) => self.register_deferred(inner),
            HirStmtKind::If(s) => { walk_block(&mut s.then); walk_block(&mut s.else_block); }
            ... // recursion exhaustive (no _ => {})
        }
    }
    
    fn register_binding(&mut self, decl: &HirVariableDecl) -> Result<(), InternalError> {
        let kind = classify::classify_cleanup(
            &decl.ty,
            decl.local,
            self.locals,
            self.local_owns_ffi_string(decl.local),
        )?;
        if matches!(kind, CleanupKind::None) { return Ok(()); }
        if let Some(origin) = self.origin_map.resolve(&decl.init?) {
            if let Some(alias_src) = self.find_live_alias(origin) {
                // alias collapse: only alias_src gets cleanup, decl.local
                // is marked as a borrow-view, no cleanup pushed
                return Ok(());
            }
        }
        self.scopes.last_mut().bindings.push((decl.local, kind));
        Ok(())
    }
    
    fn handle_terminator_with_read(&mut self, expr: &Option<HirExpr>, kind: TermKind) {
        let referenced = expr.as_ref().map(collect_locals).unwrap_or_default();
        // 1. defers fire first (Go semantics)
        self.drain_deferred_at_terminator();
        // 2. then bindings (excluding those still read by exit expr)
        for frame in self.scopes.iter().rev() {
            for (local, kind) in frame.bindings.iter().rev() {
                if !referenced.contains(local) {
                    self.emit_cleanup_for(*local, *kind);
                }
            }
        }
    }
    
    fn handle_loop_terminator(&mut self, term: LoopTerm) {
        // FIXED — was a no-op
        let loop_frame = self.loop_stack.last().expect("invariant: in loop");
        // 1. defers in body
        self.drain_deferred_at_terminator_above_depth(loop_frame.scope_depth_at_entry);
        // 2. cleanups for bindings declared inside the loop body
        for frame_idx in (loop_frame.scope_depth_at_entry..self.scopes.len()).rev() {
            let frame = &self.scopes[frame_idx];
            for (local, kind) in frame.bindings.iter().rev() {
                self.emit_cleanup_for(*local, *kind);
            }
        }
    }
}
```

### 6.3 Sema — `cleanup::classify`

```
fn classify_cleanup(
    ty: &HirType,
    local: LocalId,
    locals: &[HirLocal],
    owns_ffi_string: bool,
) -> Result<CleanupKind, InternalError> {
    use HirType::*;
    match ty {
        HeapShared(_) => Ok(CleanupKind::RefcountDec),
        
        Array { size: ArraySize::Dynamic, elem } => {
            match elem.as_ref().peel_class_id() {
                Some(class_id) if has_destructor(class_id) =>
                    Ok(CleanupKind::FreeArrayWithDtorWalk(class_id)),
                _ => match elem.as_ref() {
                    HeapShared(_) => Ok(CleanupKind::FreeArrayWithRefcountWalk),
                    _ => Ok(CleanupKind::LibcFree),
                }
            }
        }
        
        String if owns_ffi_string => Ok(CleanupKind::StringFree),
        
        User(class_id) => {
            // Stack-allocated user class with destructor — emit ~Class() at frame pop
            // (only relevant for StackAlloc; sema knows from init expression)
            if was_stack_promoted(local, locals) && has_destructor(*class_id) {
                Ok(CleanupKind::StackDtor(*class_id))
            } else {
                Ok(CleanupKind::None)
            }
        }
        
        // Borrowed / arena-ref / primitives / etc. — no cleanup
        Borrow(_) | ArenaRef(..) | HeapOwned(_)
        | I8 | I16 | I32 | I64 | F32 | F64 | Bool | Char | Unit
        | Tuple(_) | Function(_) | Future(_) | AsyncFuture(_)
        | Nullable(_) | Range(_) | Vec { .. } | Error | Ptr(_) | TypeParam(_) => {
            Ok(CleanupKind::None)
        }
        
        Array { size: ArraySize::Static(_), .. } => {
            // Static arrays live on the stack inside their parent — no cleanup
            Ok(CleanupKind::None)
        }
        
        String => Ok(CleanupKind::None),  // borrowed string, caller-owned
        
        HeapOwned(_) if /* future: had a dtor and is on heap */ false => {
            // For now HeapOwned without RefcountDec is unusual — internal error
            Err(InternalError::HeapOwnedNoCleanupShape)
        }
    }
}
```

Note : le `match` est **exhaustif**. Pas de wildcard. Ajouter un nouveau `HirType` variant force le compilateur à demander une décision pour la cleanup.

### 6.4 Codegen — orchestration des sites cleanup

```
ProgramCodegen::emit_function_exit(reason: ExitReason)
├── self.flush_pending_defers()
├── self.emit_pending_cleanups()              — synchronized + NEW mutex_destroy
├── self.emit_owned_ffi_string_frees()
├── alloc::tier::arena::emit_arena_reset_if_used(self)
├── close lifetime slots
└── build_return / build_unreachable

stmt::break_continue::lower_break(cg)
├── target = cg.state.scopes.loop_stack.last()
├── cg.emit_cleanups_above_depth(target.cleanup_depth)
├── cg.flush_pending_defers_in_loop_frame()    — NEW: bounded by loop frame
├── cg.emit_owned_ffi_string_frees_in_loop_frame()  — NEW
└── build_unconditional_branch(target.break_block)

stmt::break_continue::lower_continue(cg)
└── same chain as lower_break, branch to target.continue_block

exceptions::unwind::run_unwind_chain(cg)
├── cg.flush_pending_defers()
├── cg.emit_pending_cleanups()
├── cg.emit_owned_ffi_string_frees()
├── alloc::tier::arena::emit_arena_reset_if_used(cg)
└── dispatch to try-scope handler (or propagate up)

alloc::pipeline::lower_alloc(cg, kind, ty, args)  — entry for HeapAlloc/Stack/Arena/Shared
├── st = resolve_struct_type(cg, ty)
├── ptr = tier::dispatch(cg, kind, st)
│       ├── Tier::Stack  → tier::stack::emit_alloca(cg, st)
│       ├── Tier::Heap   → tier::heap::emit_malloc(cg, st)
│       ├── Tier::Arena  → tier::arena::emit_arena_alloc(cg, st)
│       └── Tier::Shared → tier::shared::emit_shared_alloc(cg, st)
├── if needs_zero_init(cg, ty): cg.emit_memset_zero(ptr, st)
├── ctor::invoke_ctor(cg, ty, ptr, args)
└── if is_class(cg, ty): ctor::stamp_type_id(cg, ty, ptr, st)

alloc::refcount::refcount_dec(cg, inner)
├── val = cg.lower_expr(inner)
├── ptr = val.expect_pointer("refcount_dec")?     — uses NEW BasicValueExt trait
├── class_id = inner.ty.peel_class_id()           — uses HIR helper (S3-02 fix)
├── dec_ret = emit dec call, expect i32
├── build conditional branch on `dec_ret == 1`
│   ├── drop_bb: if dtor exists → call dtor; then axle_shared_free
│   └── end_bb: continue
└── return val unchanged

alloc::array_free::lower_array_free(cg, ptr, element_cleanup_block)  — NEW
├── len = load(ptr_to_len_header)                  — array headers carry size
├── for_loop emit:
│   ├── i = 0..len
│   ├── elem_ptr = gep(ptr, i)
│   ├── elem = load(elem_ptr)
│   ├── if elem != null:
│   │   └── lower element_cleanup_block in scope where `it` = elem
│   └── continue
├── libc::free(ptr)

alloc::transitions::emit_share_owned(cg, inner_own)  — NEW
├── src_ptr = cg.lower_expr(inner_own).expect_pointer("share_owned_src")?
├── size = sizeof(inner.ty)
├── shared_ptr = axle_shared_alloc(size)
├── memcpy(shared_ptr, src_ptr, size)
├── stamp_type_id(cg, ty, shared_ptr, ...)         — RTTI migration
├── libc::free(src_ptr)                             — old heap buffer dealloc
└── return shared_ptr

alloc::transitions::emit_try_unwrap(cg, inner_shared)  — NEW
├── shared_ptr = cg.lower_expr(inner_shared).expect_pointer(...)?
├── dec_ret = axle_refcount_decrement(shared_ptr)
├── build conditional branch on `dec_ret == 1`
│   ├── unwrap_bb:
│   │   ├── owned_ptr = libc::malloc(size)
│   │   ├── memcpy(owned_ptr, shared_ptr, size)
│   │   ├── axle_shared_free(shared_ptr)           — release header without dtor
│   │   └── result = Nullable::Some(owned_ptr)
│   └── shared_lives_bb:
│       ├── axle_refcount_increment(shared_ptr)    — undo the speculative dec
│       └── result = Nullable::None
└── phi(unwrap_bb, shared_lives_bb)
```

---

## 7. Plan de migration / chantier

Découpé en sprints d'une à deux semaines chacun, dans l'ordre suggéré.

### Sprint 1 — Fondations (helpers, no behavior change)

- Introduire `OriginMap` dans `transforms/alloc/escape/origin.rs`
- Migrer `escape::collector` et `escape::arena::mod` pour l'utiliser → ferme **§S2-01** par construction
- Introduire `Tier` enum dans `axle_hir::ty`
- Introduire trait `BasicValueExt::expect_pointer` côté codegen → ferme **§S3-03**
- Introduire méthodes `OwnershipKind::{retains_argument, entry_binding_state}` → ferme **§S3-09**
- Remplacer le `panic!()` dans `escape/arena/mod.rs` par `unreachable!("...")` → ferme **§S4-08**

### Sprint 2 — Break/Continue cleanup (S1-01)

- Côté sema : étendre `drop_insertion` (à ce stade encore mono-fichier) pour traiter `Break` / `Continue` comme terminators
- Côté codegen : étendre `lower_break` / `lower_continue` pour appeler `flush_pending_defers_in_loop_frame` et `emit_owned_ffi_string_frees_in_loop_frame`
- Ajouter samples : 
  - `tests/samples/run_pass/memory/break_releases_shared.axle` (S1-01)
  - `tests/samples/run_pass/memory/continue_releases_shared.axle`
  - `tests/samples/run_pass/memory/break_releases_ffi_string.axle`
- Invariant : assertion dans `tests/invariants.rs` que tout `Break`/`Continue` voit ses bindings shared cleanup'd

### Sprint 3 — Shared aliasing (S1-02)

- Introduire `transforms::alloc::refcount_balance` pass
- Étendre la lattice `BindingState::LiveShared` (retirer `dead_code`)
- Étendre `seed_params` et `walk_expr` pour transitionner sur RefcountInc/Dec
- Samples :
  - `tests/samples/run_pass/memory/shared_alias_in_let.axle`
  - `tests/samples/run_pass/memory/shared_alias_in_assign.axle`
  - `tests/samples/run_pass/memory/shared_passed_as_arg.axle`

### Sprint 4 — Defer walker (S1-03)

- Refactor `flow::walk::stmt::Defer` arm → `state.push_deferred(inner)`
- Étendre `State` avec `deferred_frames`
- À `walk_block` pop, dépiler et walker chaque defer body sur l'état à scope exit
- Ajouter samples (compile_fail) :
  - `tests/samples/compile_fail/ownership/defer_double_consume.axle` (E0502)
  - `tests/samples/compile_fail/ownership/defer_then_consume.axle`

### Sprint 5 — Cleanup pass refacto (S1-05, S3-08, S4-02)

- Créer le module `transforms/alloc/cleanup/` avec `chain.rs`, `kind.rs`, `classify.rs`, etc.
- Migrer `drop_insertion.rs` → `transforms/alloc/cleanup/`
- Renommer `mk_dec_stmt` → `classify_cleanup` + helpers spécifiques
- Supprimer le `unwrap_or_else(|| HeapShared(Unit))` (S1-05)
- Aucun nouveau diagnostic ; same behavior, plus propre

### Sprint 6 — Array element walks (S1-07)

- Introduire `HirStmtKind::FreeArray { ptr, element_cleanup }` variant
- Étendre `classify_cleanup` pour les arrays refcounted/with-dtor
- Côté codegen : `alloc::array_free::lower_array_free`
- Lever E0512 (samples qui le triggrent passent en compile_pass)
- Samples :
  - `tests/samples/run_pass/memory/shared_array.axle`
  - `tests/samples/run_pass/memory/user_array_with_dtor.axle`

### Sprint 7 — Alias trap on `T[]` (S1-04)

- Étendre `CleanupChain` avec origin map et `emit_origin_collapse_if_alias`
- Ajouter sample compile_pass : `tests/samples/run_pass/memory/array_alias_no_double_free.axle`
- Optionnellement, ajouter le nouveau code **E0526 — array alias deferred to origin-map fix** comme garde temporaire si l'origin map atterrit en deux temps

### Sprint 8 — Mutex destroy (S1-06)

- Étendre `Cleanup` enum codegen avec `MutexDestroy(lock_ptr)`
- Étendre `emit_pending_cleanups` pour le dispatcher
- Brancher `axle_mutex_create` → push cleanup
- Sample : `tests/samples/run_pass/memory/mutex_loop_no_leak.axle` (loop 100K iter, assert RSS stable via runtime hook)

### Sprint 9 — Stack dtor (S2-02)

- Introduire `HirStmtKind::StackDtor { class, ptr }` variant
- Étendre `classify_cleanup` pour les locals stack-promoted avec dtor
- Côté codegen : `alloc::transitions::emit_stack_dtor`
- Sample : `tests/samples/run_pass/memory/stack_class_dtor_runs.axle`

### Sprint 10 — Transitions own ↔ Shared (conception + impl minimale)

- Choisir syntaxe : `Shared::wrap(own x)` (méthode statique) vs `new shared from x` (mot-clé)
- Recommandation : **`Shared::wrap` / `Shared::try_unwrap`** comme méthodes stdlib pour rester homogène avec Kotlin/TS
- Introduire `HirExprKind::ShareOwned(inner)` et `HirExprKind::TryUnwrapShared(inner)`
- Sema : refuser les patterns invalides (E0521 borrow → shared, E0522 wrap d'un consumed, E0520 unwrap non prouvable)
- Codegen : `alloc::transitions::emit_share_owned` / `emit_try_unwrap`
- Samples :
  - `tests/samples/run_pass/memory/wrap_own_to_shared.axle`
  - `tests/samples/run_pass/memory/try_unwrap_shared.axle`
  - `tests/samples/compile_fail/ownership/wrap_borrow_into_shared.axle` (E0521)
  - `tests/samples/compile_fail/ownership/unwrap_aliased_shared.axle` (E0520)

### Sprint 11 — Restructuration arborescence

- Réorganiser `transforms/` en `transforms/{alloc, optim, inline}/`
- Réorganiser `alloc/` codegen en `alloc/{tier, ctor, transitions, refcount, free, array_free, ptr_peel}/`
- Aucun changement comportement, purement structurel
- Mettre à jour les docs `.claude/docs/memory/*.md` avec les nouveaux chemins
- Mettre à jour les `tools/check_*.sh` (notamment `check_layers.sh` si pertinent)

### Sprint 12 — Per-loop arena scope (S2-03)

- Runtime : `axle_arena_mark` / `axle_arena_reset_to_mark`
- Common ABI : `ARENA_MARK` / `ARENA_RESET_TO_MARK`
- Sema analyse : `analysis::loop_arena_scope`
- Codegen : émettre `mark` au début de body et `reset_to_mark` à chaque sortie
- Bench : valider que `arena_micro` peak RSS chute à ~32 B au lieu de 160 MiB

### Sprint 13 — Polishes (S4-*)

- `is_pointer_like_strict` removal (S4-04)
- `for_opt_level 1..=3` branching réel (S4-05)
- Documentation update : `.claude/docs/memory/ownership/transitions.md` (nouveau)
- Removal du `#[allow(dead_code)]` sur `transforms::pipeline::run` (S4-03)

---

## 8. Tests conservés et invariants à protéger

### Tests qui doivent continuer à passer SANS modification

- `tests/samples/run_pass/**/*.axle` — tous les samples qui passent aujourd'hui doivent toujours passer
- `tests/samples/compile_fail/ownership/*.axle` — les 4 samples actuels (`own_from_borrow`, `conditional_consume`, `loop_consume_outer`, `double_consume_linear`) doivent toujours produire la même erreur
- `crates/axle_sema/src/tests/invariants.rs` — les 9 invariants cross-pass
- `crates/axle_sema/src/tests/error_cases.rs` — error code stability
- `crates/axle_codegen/src/tests.rs` — codegen end-to-end
- `crates/axle_runtime/src/{refcount,arena,mutex}.rs` — runtime unit tests
- `tools/check_no_unwrap.sh`
- `tools/check_no_panic.sh` si présent
- `tools/check_layers.sh`

### Invariants à étendre

- `tests/invariants.rs::no_unmatched_alloc_free` — pour chaque function HIR, le nombre de `RefcountInc` ≥ le nombre de `RefcountDec` sur la même binding sur tous les paths
- `tests/invariants.rs::no_break_continue_without_cleanup` — tout `Break`/`Continue` dans un scope qui contient une binding `HeapShared` / `Array<Dynamic>` / `owns_ffi_string` doit être précédé par le cleanup correspondant
- `tests/invariants.rs::no_silent_type_fallback` — assertion structurelle qu'aucun `unwrap_or_else` n'apparaît dans les fichiers de `transforms/alloc/cleanup/`

### Samples valgrind

Le sprint 11 doit produire un workflow CI qui exécute :

```bash
for sample in tests/samples/run_pass/memory/*.axle; do
    bin=$(axle build "$sample")
    valgrind --leak-check=full --error-exitcode=1 "$bin" || exit 1
done
```

Si le CI valgrind ne tournait pas avant, l'introduire (au moins en nightly).

---

## 9. Résumé décisionnel

| ID    | Sévérité | Effort | Verrou pour autres fixes ? |
|-------|----------|--------|----------------------------|
| S1-01 | Critique | 2 j     | Bloque tout code en boucle avec Shared/string/defer |
| S1-02 | Critique | 4 j     | Bloque tout code qui alias Shared (= probablement tous) |
| S1-03 | Critique | 2 j     | Bloque defer correct |
| S1-04 | Critique | 3 j     | Bloque T[] alias |
| S1-05 | Critique | 0.5 j   | Bloque refactor cleanup safe |
| S1-06 | Critique | 1.5 j   | Bloque programmes serveur long-running avec locks |
| S1-07 | Critique | 4 j     | Bloque Shared<T>[] et User<T>[] avec dtor |
| S2-01 | Bug      | 0.5 j (compris dans S3-01) | — |
| S2-02 | Bug      | 2 j     | — |
| S2-03 | Bug perf | 5 j     | Bloque hot loops with arena |
| S2-04 | Bug      | 1 j     | — |
| S2-05 | Bug      | (compris dans S1-01) | — |
| S2-06 | Bug      | 0.25 j  | — |
| S3-01 | Refacto  | 1 j     | Pré-requis pour S2-01 |
| S3-02 | Refacto  | 1 j     | — |
| S3-03 | Refacto  | 0.5 j   | — |
| S3-04 | Refacto  | 3 j     | — |
| S3-05 | Refacto  | 2 j     | — |
| S3-06 | Refacto  | 1 j     | — |
| S3-07 | Refacto  | 1 j     | — |
| S3-08 | Refacto  | (compris dans S1-05) | — |
| S3-09 | Refacto  | 0.25 j  | — |
| S4-*  | Polish   | 2 j total | — |

**Total estimé : ~33 jours-ingé, ~6-7 semaines à 1 personne.**

À paralléliser : Sprint 1 + Sprint 2 (indépendants). Sprint 4 + Sprint 8 (indépendants). Sprint 10 dépend de S1-02 (Sprint 3) et S1-03 (Sprint 4).

