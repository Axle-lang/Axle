# Features ✨

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Capacités langage / stdlib nouvelles. §3 (native→Axle) et §15 (chantiers audit) sont les gros chantiers stratégiques.*

---

### 3. Native → Axle migration (strategic)

The runtime-stability review framed the right line of partition:
**native = OS boundary, Axle = data structures and logic**. Today
native has overshot — collections, StringBuilder, even some
pure-algo modules (checksum, version) live in Rust. The strategic
chantier is bringing those back inside Axle's memory model
(escape analysis, arena, refcount, deterministic free). It is
gated on language extensions that don't exist yet.

#### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

#### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works;
  dynamic-size buffers + grow + memcpy need `axle_arena_allocate`
  / `axle_heap_alloc` callable from `.axle` source. Indexing a raw
  pointer is no longer part of what blocks this — `p[i]` reads and
  writes through `ptr<T>`. What is still missing is producing an
  offset pointer to store or pass: `p + n` is an E0001, and the
  decision behind it is `§70`.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
- **Heap array-local teardown — remaining edges (memory-safe leaks / Phase 2).**
  The nominal case is in place (a heap-backed array local types `HeapOwned<elem>`
  and emits `FreeArray` with the per-slot cleanup, balanced by a `RefcountInc`
  on each `arr[i] = shared` store). Still open:
  - **Huge / header-less `ArrayRepeat` owning-element buffers** keep the
    cleanup-less `DropArray` and leak their elements. `HirStmtKind::DropArray`
    carries `{ ptr, has_header, free_size }` and no per-element disposition; the
    unified tier+header+per-element teardown (add `element_cleanup` to
    `DropArray` and a tier-aware base free over the existing
    `abi::symbol::HUGE_FREE`) is the remaining L effort.
  - **Value-position block tail store** (`{ …; arr[i]=p }`) pops an empty scope
    in `finalize_block_tail` (`walker_ops`) — owning locals in a block-tail
    position are never flushed (pre-existing, any owning local).
  - **`stack`-promoted class with a destructor** (`stack Holder()`) gets no
    `StackDtor`, so its array field + buffer leak (pre-existing).
  - **`removeAt` / `set` / overwrite** of a `Shared` slot needs a paired dec on
    the displaced element (Phase 2); the append path is sound.
- *Remaining surface-safety follow-ups:* (a) a named bounds-checked
  `Buffer` resource over `u8[]`; (b) induction-range bounds-check
  elision for dynamic `T[]` (parity with raw `unsafe` on provable
  loops).
- **`hashCode(t: T)` generic.** Without trait dispatch or
  reflection, hashing arbitrary `T` is impossible from pure Axle.
  Rust impls cheat via `Hash` impl per mono dim; Axle needs an
  equivalent (`trait Hashable { hashCode() }` with required
  implementation, or compiler-synthesised hash by mono dim).

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

#### 3.3 Migration state — what is pure Axle, what stays native

The "no language extension needed" tranche is fully migrated:
`core/{ascii,bits,bytes,checks,util}`, `text/{checksum,version,escape,
hashing,encoding}`, `io/path` (over the `axle_rt_*` fs shims) are pure
`.axle` with no `native/` directory — `std/io` is pure Axle over
`std/ffi/libc/fs` plus the `axle_libc_stdin` runtime shim. Async
socket IO (`Socket.connectAsync/readAsync/writeAsync`, `ServerSocket.
acceptAsync`) lives in `native/net/async_io.rs`; there is no async
*file* IO (`readFileAsync` / `writeFileAsync` are not implemented).
Remaining native surface (~285 `#[axle_native]` exports across 29 files) and why:

- `native/concurrent/` (threads, locks, channels, atomics, latches) —
  OS threads + parking_lot; stays native by design.
- `native/net/` (socket, http, dns, inet, timeout) — syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/sys/` (process, env, cli, sys, sysinfo) and its sibling
  `native/system/log.rs` — OS boundary.
- `native/numeric/` (math shims, random) — libm transcendentals ride
  `ffi/libm.axle`; the RNG stream is native state.
- `native/text/` (regex, text, uuid) — `json`'s validator migrated to
  pure Axle (`__jsonParse*` recursive descent over byte indexing in
  `axle/text/json.axle`; only `jsonF64ToString` stays native for exact
  IEEE-754 formatting) — proof that a pure-algorithm parser needs
  neither dynamic alloc nor generics, just recursion (already
  supported, `functions/edge_mutual_recursion_even_odd.axle`). `regex`
  is **not** a parallel case and is permanent-native by design (matches
  §15.6's verdict): `native/text/regex.rs` wraps the Rust
  `regex` crate's full Thompson-NFA engine plus its Unicode
  property/case-folding tables — re-implementing that in Axle is not a
  bounded-buffer recursive-descent problem like JSON's validator, it is
  a second production regex engine, and dynamic alloc + generics alone
  would not make Unicode-correct character classes (`\p{L}`, case-fold
  matching) any less of a from-scratch undertaking. `text`'s remaining
  native primitives are Unicode/IEEE boundaries kept on purpose (see
  §3.3's stdlib-native-to-axle-migration recipe); uuid needs the random
  stream.
- `handles.rs`, `errors.rs` — the handle registry + exception plumbing
  every handle class shares.

Migration recipe (per module, when unblocked): re-implement in
`.axle` over `std/core/bytes` + `std/ffi/*` primitives, drop the
`native/*.rs` file, verify `build.rs::validate_coherence`, run the
module's compile_pass samples.

#### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::system::process.rs`,
`io/file.rs`, `net/socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

#### 3.5 Long-term enabler: lambdas

Estimation d'origine : ~2 semaines. Anonymous fn + closure
capture struct, `captures: Vec<LocalId>` on `HirLambda`, dedicated
`EscapeCollector` walker. Unblocks:

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `Thread.start(runnable)` + `ThreadPoolExecutor.execute(task)`
  (today UOE because the Runnable callback ABI is missing)
- `ArrayList<T>.sort(cmp : (T, T) => i32)` — sort with a **custom comparison
  passed inline as a non-capturing lambda** (TS-style `(a, b) => i32`), instead
  of the default `sort()` order, driving the `compare`-shaped introsort with the
  user comparator. `ArrayList` ships `sort()` / `sortDescending()` /
  `sort(dir : Sort)` and no function-typed overload. The method-overload
  machinery it needs works on a generic stdlib class, and non-capturing lambdas
  compile. Remaining work: thread the comparator through a dedicated comparator
  introsort (the current introsort calls the `compare` builtin directly). A
  comparator that captures `self` or nests a capturing closure still waits on
  the E0700 enabler.

#### 3.7 Pure-Axle (regular/heap) stdlib classes

A field-bearing stdlib class comes in two shapes, decided in
`hir_builder::stdlib_class::synthesize`:

- **Native handle class** — methods are `extern "C" fn` (`is_native`). `new C()`
  lowers to the native factory `__axle_stdlib_<stem>_C_new`, methods to
  `__axle_stdlib_<stem>_C_<m>(handle, …)`, the instance is an `i64` handle.
  (Collections, regex, locks, …)
- **Regular heap class** — at least one method has an Axle body
  (`is_native == false`, compiled into `stdlib.bc`). Not added to
  `stdlib_handle_classes`, so the instance is a heap struct pointer; `new C()`
  runs the standard `lower_alloc` + `invoke_ctor` path, and the ctor is an
  **extern Constructor** (`register_external_ctor`) bound to the `__ctor`
  symbol `stdlib.bc` exports. Methods need no special handling —
  `synthesise_native_fn` already emits the matching mangled extern, which the
  linker resolves against the compiled body. `StringBuilder`
  (`axle/text/text.axle`) is one such class (UTF-8 byte buffer; samples
  `stringbuilder*.axle` cover basic / typed-append / chaining / UTF-8); the
  `io/*` classes are the others.

Two supporting points: (a) `axle_stdlib/build.rs::rewrite_stdlib_names`
mangles a non-generic `Class::__ctor` (`::` separator) through `mangle_method`
so the extern symbol matches; (b) `stdlib_class::type_ref::lower_type_ref`
collapses a doubled `HeapOwned` — a class name already resolves to
`HeapOwned(User)`, so a metadata `HeapOwned<Class>` return type must not stack
a second wrapper (else chained calls see `Class**`).

Caveat (teardown): a raw `i64`/`ptr` buffer field is not freed by
`synth_dtor` (only `T[]`/`HeapShared`), so such a class needs an explicit
`dispose()`/`close()` — same as the native handle it replaces. Generic
regular-heap stdlib classes (collections) are not yet wired — the ctor/method
mangling would need the generic-instance path; non-generic classes
(`StringBuilder`, the `io/*` classes) are supported.

---

### 5. Sema work

(Module-qualified import access — `use std::numeric::math; math::sqrt(2.0)`
— is shipped; closed items live in `git log`.)

#### 5.10 Field reclaim still flow-insensitive 🟢

The owned-**local** reassignment reclaim is flow-sensitive (a per-slot
`Unique`/`Aliased` lattice on the kernel engine
`axle_sema_kernel::dataflow::forward_dataflow` over a HIR→CFG,
`drop_insertion::local_cfg` / `local_flow`). Two follow-ups remain:
- The **field** reclaim (`drop_insertion::field_plan`) is still
  flow-insensitive (whole-program disqualification). A flow-sensitive field
  version could ride the same `forward_dataflow` + a whole-program CFG.
- The ownership `flow` walker (`hir_checks/ownership/flow/walk/`), which
  hand-rolls its own forward-lattice + branch-`meet` + loop fixpoint, is the
  natural second consumer of `forward_dataflow` — migrating it consolidates
  sema's dataflow on the one kernel engine.

#### 5.6 Match exhaustiveness beyond `bool`

Source (folded) : sprint-01 sema checks audit, item C9.

The exhaustiveness checker covers `Bool`, plain enums and enums with data: a
match on an enum scrutinee names each uncovered variant
(`match_not_exhaustive_enum`), a `Nullable<Enum>` scrutinee counts `null` as an
extra obligation (`match_expr::missing_enum_variants`), and payload-binding
`HirPattern::EnumVariant` arms count for coverage. Residual: **sealed class
hierarchies** for exhaustive catch arms — `match_expr` declines class
exhaustiveness outright, and there is no `sealed` keyword; it needs RTTI
dispatch plus a sealed-set closure analysis.

### 112. Un motif de `match` ne couvre ni un tuple ni un littéral flottant 🟢

`axle_ast::pattern::Pattern` porte sept formes — `Variant`, `Literal`,
`Binding`, `Wildcard`, `Or`, `Range`, `Struct` — et ni un produit à N
champs ni un flottant n'en fait partie. Un motif de tuple tombe donc dans
l'arm `_` de `pattern_lower.rs`, un flottant sur l'arm `AstKind::FloatLiteral`
juste au-dessus, et les deux ressortent en `HirPattern::Unsupported` : le
message est celui de `NON_LITERAL_EXPR` dans le premier cas, ce qui nomme
la mauvaise cause.

Ce n'est pas le parsing qui bloque, c'est la sémantique, et les deux moitiés
ont chacune un obstacle nommé :

- **Flottant** — l'interprétation. `-0.0 == 0.0` est vrai et `NaN == NaN`
  est faux, donc `match x { 0.0 => … }` ne veut rien dire tant que la
  question « quelle égalité » n'est pas tranchée. Le stdlib la tranche
  déjà de deux façons incompatibles : `sortKey` et `compare` ne rangent
  pas `-0.0` et `+0.0` du même côté. Un motif flottant forcerait à choisir
  une réponse pour la surface, là où le catalogue d'optimisations a
  explicitement refusé de le faire pour le tri.
- **Tuple** — l'exhaustivité. `TupleShape` existe et porte l'arité et les
  labels (`stmt/destructure.rs`), donc la descente par élément est à
  portée ; ce qui manque est la règle de couverture d'un produit à labels,
  et elle n'est pas locale : `HirPattern::EnumVariant` ne compte pour la
  couverture que par variante, et `missing_enum_variants` n'a pas de
  pendant « produit ». Poser le motif sans la règle donnerait un `match`
  exhaustif d'apparence qui retombe sur `axle_panic_msg`.

Le motif de chaîne, lui, **est** supporté — `HirPattern::StringLiteral`,
avec la nullabilité du scrutinee stampée par sema pour que codegen sache
s'il garde le `null` avant `__stringEquals` ; il n'est mentionné ici que
parce que la page codegen le rangeait avec les deux autres.

#### 5.13 Les flux socket sont des handles, et n'ont pas besoin de l'être

L'échec est désormais lisible : E0610 refuse la paire « un trait qu'un appel
dispatche + un implémenteur à handle », là où la combinaison sortait de
`module.verify()` en nommant un symbole mangé et ni la classe ni le trait. Le
refus est sur la **paire** et pas sur la déclaration, parce que `: Closeable`
sur `Socket` est légitime et porte le contrôle de fuite E0511.

Ce qui reste, c'est de rendre le refus inutile pour les deux classes qui le
provoquent. `SocketInputStream` / `SocketOutputStream` sont classées handle par
`declares_native_instance_method`, et le raisonnement est circulaire : leur
seule méthode d'instance native est `rawHandle`, qui n'existe **que** parce que
la classe est un handle (« a handle class *is* its `i64`, so a body cannot name
its own receiver »). Leurs `read` / `readBytes` / `skip` sont de l'Axle pur.

Ce qu'il faudrait, mesuré sur le code :

1. `close` est l'autre méthode d'instance native — elle passe en fonction libre
   `streamClose(handle : i64)` + une enveloppe Axle, comme `rawHandle` passe en
   `self.handle`.
2. `Socket.getInputStream` est un shim natif qui **rend** la classe
   (`handles::register(SocketInputStream::from_shared(...))`, un `Arc<TcpStream>`
   cloné) : tant qu'il existe, la classe est possédée par le natif. Il devient
   `fn getInputStream(self) : SocketInputStream { return new SocketInputStream(socketInputHandle(self)); }`
   au-dessus d'une fonction libre qui rend l'`i64`.
3. Les classes deviennent des classes tas ordinaires portant `handle : i64`, et
   peuvent alors déclarer `: InputStream` / `: OutputStream`.

**Le piège à traiter en même temps, sinon c'est une fuite silencieuse** : une
classe à handle est démolie par `stdlib_handle_teardowns` (le `close` natif,
appelé par `drop_insertion` en sortie de portée). Une classe tas ordinaire ne
l'est pas — l'entrée du registre fuit si personne n'appelle `close()`. Il lui
faut un destructeur, ou le mécanisme de teardown étendu aux classes qui portent
un handle en champ.

**Les points 1-3 sont implémentables et l'ont été** (patch validé, `socket_streams`
vert). L'obstacle qui les rendait sans gain — un objet construit dans un blob
stdlib portait une étiquette RTTI que le `switch` de l'utilisateur n'avait
jamais vue, et le programme abandonnait sur `vtable drift` — n'existe plus :
l'étiquette est dérivée du nom qualifié de la classe
(`axle_common::abi::rtti::tag_for_name`), donc elle vaut la même chose dans
toutes les unités. Le point 2 — *« `getInputStream` devient un corps Axle
faisant `new SocketInputStream(...)` »* — abaisse ce `new` dans `stdlib.bc` et
le flux qui en sort est dispatchable côté utilisateur, ce que garde
`tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle`.

**Et le teardown n'a qu'une forme.** Un destructeur écrit
en `net.axle` ne marche pas : `HirClassExport` ne porte pas d'emplacement de
destructeur et `class_method_names` ne filtre que `__ctor`. Donc « étendre le
teardown » et « donner un destructeur » sont le **même** changement : `synth_dtor`
gagne une forme de nettoyage — une méthode d'instance réservée non-levante sur
une classe stdlib portant `handle : i64`, résolue par le même `method_tables` qui
résout déjà `CLOSEABLE_RELEASE_METHOD`, et émise en `HirStmtKind::CloseStdlibHandle`,
que `lower_close_stdlib_handle` abaisse génériquement — **codegen ne bouge pas**.
L'idempotence vient du corps Axle (`if (self.handle != 0) { … self.handle = 0; }`),
donc un `close()` explicite et le teardown composent. Le piège : une telle classe
doit être estampée `Finalization::UserEffecting` et non le `FieldRelease` qu'un
dtor synthétisé reçoit par défaut — un `shutdown()` de socket est observable, et
`FieldRelease` autorise un tier à le sauter.

**Et le garde ne peut pas s'écrire comme l'entrée le supposait** : E0511 refuse
déjà « ouvre et lâche un flux sans `close()` » à la compilation, puisque les deux
classes implémentent `Closeable`. Un échantillon de non-fuite de cette forme doit
contourner E0511 (flux tenu en champ, ou paramètre `own`), ce qui change ce qu'il
prouve.

Ce qui n'est **pas** une piste : rendre les classes à handle dispatchables en
général. Il faudrait leur donner un objet portant `__type_id` — c'est-à-dire
faire, pour toutes, ce que les points 1-3 font pour deux, et perdre le tier
handle qui existe pour qu'une instance stdlib soit un index et pas une
allocation.

#### 5.7 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design — the catch-all
`_ => from.is_numeric() && to.is_numeric()` arm in
`assignability/rules.rs`, which sits below the cross-signedness and
float→int refusals but above no narrowing rule of its own.
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the extern "C" fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

#### 5.9 Async — remaining ergonomic & cooperative work

The single-channel exception model is landed: a bare `try`/`catch`
catches across an `await` (E0722 narrowed), and `Future.timeout(ms)`
throws `TimeoutException` on expiry — the only timeout form (no
value-on-expiry `orElseTimeout`). Docs:
[`transforms/async-exceptions.md`](../docs/sema/transforms/async-exceptions.md).
Open follow-ups:

- **`Future.catch(handler)` combinator** (requested). A NodeJS-style
  `.catch(fn)` that swallows a rejection and yields a default, as an
  alternative to `try`/`catch`. Blocked on first-class lambdas/closures
  (the handler is a function value) — see §3.5 lambdas. Until then,
  `try`/`catch` around the `await` / `.timeout()` is the idiom.
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).
- **Cancellation frees owned strings only** — a timed-out / cancelled
  frame frees its `AxleString` fields but not other heap values
  (`coro/consume.rs` teardown). Non-string heap held across a cancellable await
  leaks.

#### 5.11 Trait / generics surface — residual edges 🟢

The type-system refonte wired the trait / generics surfaces (landed work in
`git log`). The residual edges below remain (not blockers); they are kept as
**stable, non-sequential ids** so doc / sample cross-references stay valid.

**Still deferred.** Owned-trait representation (single-free of an escaping boxed
primitive, `String` boxing, `own`/`shared` trait-typed fields parse-only —
§5.11.5) and blanket `impl Self for _` membership in the primitive-conformance
table (§5.11.6).

5. **Primitive→trait coercion — escaping single-free residual.** Box-on-coercion
   is wired at every primitive→trait slot. Residual: an escaping heap box
   reached through a *trait-typed binding* is **conservatively leaked**
   (memory-safe), because a trait-typed binding is a borrow-view neither
   `drop_insertion` nor `synth_dtor` claims. True single-free under escape needs
   an **owned-trait representation** (`own D` / boxed-trait); `String` stays
   excluded from `is_boxable` until then (an escaping boxed `String` would
   use-after-free its buffer).

6. **Blanket `impl Self` branches are outside bound satisfaction.**
   `resolve_impl_self_types` (`type_def/trait_def.rs`) records only exact
   type patterns in `trait_impl_self`, so a primitive covered *only* by an
   `impl Self { _ => … }` / `_ where …` branch fails a `<T: Trait>` bound
   with E0601 (`instantiate/bounds.rs::satisfies` reads exact membership).
   Exact membership is the wrong table for an unbounded covered set; the
   answer is a structural-conformance path for primitives, beside the one
   `satisfies` already runs for classes. Ergonomics, no soundness.

Note: `dyn Trait` is a clarity marker over the RTTI path today (no real
fat pointer); that is a deliberate impl note, not a bug — see
`sema/typing/traits-and-generics.md`.

#### 5.12 Overload resolution — no ambiguity detection 🟢

Source (folded): sprint-11 expr-call-dispatch audit (S3).

`resolve_overload` (`hir_builder/expr/dispatch/calls/resolution.rs`) now
scores candidates (exact `<` numeric-widened) and picks the tightest, but
when two overloads tie on score the **first by declaration order wins
silently** — no ambiguity diagnostic. A genuinely ambiguous call (two
equally-specific overloads both accepting the args) should be an error,
not an order-dependent pick. Deferred: low priority (no shipped code hits
it; the corpus has no type-based overload set), but a real diagnostic gap.
Fix when overloading gets first-class corpus coverage: emit an "ambiguous
call" error when ≥2 candidates share the minimum score.

---

#### 6.12 LLVM-EH stricte (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

### 8. SIMD — follow-ups

Open follow-ups:

- **Runtime kernels beyond floats** — the dispatch-table kernels
  (FMA + `sum`/`max`/`min`) cover `f32x4/f32x8/f64x2/f64x4`; integer
  reductions lower through LLVM intrinsics directly (fine), but a V4
  (AVX-512) kernel tier is unexercised in CI.
- **Un no-alias posé par l'auteur sur une *boucle*** — `@vectorize` /
  `@unroll` ship, et `@noalias` exists on a **parameter**
  (`axle_parser::declarations::functions::match_param_noalias_annotation` →
  `FunctionDecl.noalias`). What is not parsed is a loop-level hint feeding
  `!alias.scope` metadata. Ties into §6.3 A-2.
- **`auto_vectorize` coverage growth** — the pass is gated to affine
  same-index element-wise loops; its not-covered list lives in
  [`simd/auto-vectorize.md`](../docs/simd/auto-vectorize.md).

---

#### 11.2 Stdlib modules outstanding

- **IO — shipped, one gap remains.** `trait InputStream` / `OutputStream`
  (`axle/io/io.axle`) + concretes `File` / `FileInputStream` /
  `FileOutputStream` / `ByteArrayInputStream` / `ByteArrayOutputStream` /
  `BufferedReader` / `BufferedWriter` / `PrintWriter` / `Scanner` all ship;
  a `fn drain(s : InputStream)` dispatches polymorphically against any
  concrete stream today (trait dispatch on a *by-value trait parameter*
  works — the outstanding gap is narrower: **`BufferedInputStream` /
  `BufferedOutputStream`** (wrapping *any* `InputStream`/`OutputStream`,
  not just a file) need a trait-typed `own`/`shared` *field*, blocked per
  §2 "Un champ typé trait ne porte pas de propriété".
- **Net layer — shipped except the enum.** `class InetAddress`,
  `HttpRequest`/`HttpResponse` builders + `HttpClient.send(req)` all ship
  (`axle/net/net.axle`). `HttpRequest.setMethod` still takes a free-form
  `string`, not `enum HttpMethod` — blocked per the "Enum modernization"
  entry above (native-handle-class declaration-side lowering).
- **Concurrent — partially shipped.** `ThreadPoolExecutor` / `Executor`
  trait / `ReentrantLock` / `Condition` / `AtomicI32` / `AtomicI64` /
  `AtomicBoolean` / `CountDownLatch` ship (`axle/concurrent/concurrent.axle`).
  Still missing: `Executors` factory, `AtomicReference<T>` (gated on
  generics + a reference-typed atomic slot), real `Thread.start(Runnable)`
  (gated on closures, §3.5).
- **Date / time — `LocalDateTime` shipped, `ZonedDateTime` not started.**
  `LocalDateTime`-equivalent formatting/component/arithmetic functions over
  `i64` millis ship (`axle/time/datetime.axle`, Hinnant's algorithm, no
  chrono dep) — `DayOfWeek` stays deferred (§2, low value vs the 7-branch
  facade boilerplate). `ZonedDateTime` (timezone-aware) not started.
- **`std/json` — no value/type model.** `validate` is pure Axle
  (`axle/text/json.axle` `__jsonParse*` recursive descent over byte indexing;
  only `jsonF64ToString` stays native for exact IEEE-754 formatting), but a
  `JsonValue` tree needs the same dynamic-alloc + generics enablers as §3.2.
- **Modules à venir** (non démarrés) — `std/crypto`, `std/db`. Une référence
  pendante les attend déjà : `axle/text/checksum.axle` renvoie le lecteur vers
  `std/crypto`.
- **`Result<T, E>`** Rust-like — pas urgent (`T | null` et `T ! E` couvrent
  80 %). Voir §15.1 : ce serait un renversement du modèle livré, pas un ajout.

### 20. Entiers non signés — surface stdlib manquante

Le langage est livré (types, opérateurs, casts, E0037/E0038, lanes SIMD,
génériques). Ce qui manque est de la stdlib et de la perf :

- **`parseU32` / `parseU64`** — n'existent pas.
- **Formatage / parsing par base** — `axle/text/boxing.axle` livre la famille
  complète (`__formatBinary` / `__formatHex` / `__formatOctal`, `parseI32Base` /
  `parseI64Base`, base 2..=36) mais **signée seulement** : aucune variante non
  signée, et la largeur / le remplissage restent des paramètres privés des
  formateurs, non exposés.
- **Constantes nommées** — `axle/numeric/math.axle` livre `i32Max()` / `i64Max()`
  / `i32Min()` / `i64Min()` ; rien d'équivalent pour `u32` / `u64`. Le maximum
  s'écrit `4294967295`, ou `~(0 as u32)`.
- **Une constante non signée au niveau fichier est refusée** — `const SEED : u32 = 7;`
  écrit hors de toute fonction lève E0001 « Top-level global `SEED` is declared
  `value` but its initializer is `integer` », pour `u8`, `u32` et `u64` (vérifié ;
  `i64` passe). Le même `const` local est accepté. Cause :
  `eval_int_literal` (`crates/2-sema/axle_sema/src/hir_builder/passes/global_const_eval.rs`)
  n'a de bras entier que pour `I8` / `I16` / `I32` / `I64`, et `ty_name` ne sait
  nommer aucun non signé — d'où le `value` du message. Repro : les trois lignes
  ci-dessus plus un `fn main` qui lit `SEED`. Garde à écrire : un `compile_pass`
  qui déclare au niveau fichier les quatre largeurs non signées à leurs bornes
  (`255`, `65535`, `4294967295`, `18446744073709551615`) et un `compile_fail` pour
  `const X : u8 = 256;`. Rencontré en écrivant le bench d'un programme md5, dont la
  graine xorshift est pour cette raison un `const` local.
- **`nuw`** — `IntWrapFlags::NUW`
  (`axle_codegen_kernel/src/builder/flags.rs`) n'a de consommateur que ses
  propres tests ; le seul site de production passe `NSW`
  (`hir_codegen/expr/casts.rs`). Le `nuw` de l'induction de boucle passe par un
  mécanisme parallèle (`InductionNuw` + `LLVMSetNUW`, `loops/range/latch.rs`).
  Brancher le premier demande une variante `NarrowingFit::UnsignedValue` et la
  preuve qui va avec.
- **`relational::width_stamp`** — projette vers `NarrowingFit::SignedValue`
  (`relational/width_stamp.rs`), l'unique variante non-`Unknown` de
  `NarrowingFit` (`axle_hir/src/expr/signedness.rs`), et sur une source non
  signée codegen ignore donc le stamp. Un `nsw` perdu sur un aller-retour
  `zext (trunc x)` : gain de perf, pas correction.
- **Divergence de validation des voies SIMD** — `parse_simd_sugar`
  (`axle_parser/src/types.rs`) valide `lanes ∈ {2,4,8,16,32,64}` là où
  `parse_simd_vec_name` (`axle_sema/src/hir_builder/types/names.rs`) valide
  `total_bits ∈ {64,128,256,512}`, donc `i8x2` passe l'une et pas l'autre, et
  `i64x64` l'inverse. Les deux découpent aussi le nom différemment
  (`split_once('x')` contre `rsplit_once('x')`).

### 19. Multi-crate / workspaces — follow-ups

Open follow-ups (none blocking):
- **LSP cross-crate** (Phase 6, deferred): the LSP per-file model
  (`axle_project::unit` / `model::build_unit`) still folds cross-crate
  `use` in with `keep_cross_crate=false` (blanked), so hover/completion
  resolve **within** a crate but not across the boundary. Needs the
  workspace graph + `ExportTable` threaded into the span-preserving unit
  builder. No regression today — cross-crate editor resolution simply
  isn't offered yet.
- **Qualified cross-crate *type* without `use`** (`dep::Type` in type
  position): only the `use dep::Type;` form resolves cross-crate types.
  The gap starts at the parser, not at sema — type position accepts a bare
  identifier and `AxleType::Named` carries a single `name: String` with no path
  segments (`axle_parser/src/types.rs`), so `resolve_named`
  (`hir_builder/types/resolve_ctx.rs`) is never handed a path to resolve.
  Wiring it means a path-shaped type in the AST first, then
  `ctx.resolve_crate_item` when the root is a dep alias.
- **Unknown crate alias — pas de diagnostic dédié** : un `use foo::x` dont la
  racine est inconnue retombe sur le chemin d'import opaque, et un `foo::x()`
  qualifié sur callee-not-callable. Le code `E0026` a depuis été repris par la
  conformité de trait (`class_missing_trait_method`), donc réintroduire ce
  diagnostic demande un code neuf.
- **Stdlib `use` aliases are workspace-global** in a multi-crate build
  (the `base` view is shared): `use std::io::println as p` in crate A
  makes `p` visible in crate B too. Benign (same stdlib everywhere); make
  per-crate if it ever bites.
- **git / registry dependencies**: `Dependency` is path-only; the enum is
  shaped for future `git`/registry sources + SemVer resolution.

> Ownership note : les trous de résolution — type cross-crate qualifié sans
> `use`, l'alias de crate inconnu, les alias `use` de stdlib globaux au
> workspace — sont du travail **sema** (`axle_sema::types::resolve_named` / la
> séparation `base`/`local` de l'`IdTable`), pas `axle_project`. Le seul item
> côté `axle_project` est le lourd : les sources `git`/registry de `Dependency`
> (un fetcher + un résolveur SemVer, pas un patch borné).

---

### 15. Audit-driven strategic chantiers

Large multi-week initiatives surfaced by `.claude/audit/`
that have detailed plans on disk but no implementation yet. Each
bullet is a *chantier*, not a one-off task — pick the audit doc
when starting one for the full algorithmic plan.

> **Sous-chantiers répartis par catégorie** (numéros stables) : **15.1 / 15.4 / 15.5 / 15.6** (features) restent ici ; **15.2 incremental build** + **15.3 fuzzing** → Partie E (Tooling) ; **15.7 LSP taxonomy** + **15.8 sema↔codegen contract** → Partie D (Refactor) ; **15.9 perf catalogue** → Partie C (Perf).

#### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source (retired) : `.claude/audit/ (retiré)`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `!` error set
(consumes the set, so callers don't need their own `!` clause).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

**⚠ Design decision required before any HIR/codegen work — this
chantier contradicts the shipped language model.** `.claude/docs/language.md`
(the Philosophy section) now states the settled position:
`Option` is `T | null` and `Result` is `T ! E`, both **surface
spellings over the polling exception machinery, not first-class value
types** — "no `Result<T, E>` / `Option<T>` types are synthesised by
sema". `expr!`-capture requires the opposite: a real `Result`/`Option`
*value* the outcome is stored into, i.e. new `HirType` value-type
variants. So the chantier is a language-design reversal, not a pure
addition. It must not be implemented until someone re-decides that Axle
grows value-level `Result`/`Option`; if the settled "spellings only"
position holds, this chantier is closed as *won't-do* and the `expr!`
surface stays reserved-and-rejected (below).

**Groundwork landed (parser reserves the surface).** The `expr!`
postfix is now recognised and rejected with a signposted diagnostic
instead of the generic "expected `;`" a bare trailing `!` produced.
Prefix `!` (logical not, consumed in `parse_prefix`) and `!=` (a single
`NotEqual` token) are untouched; a `Token::Not` reaching the postfix
loop is always a trailing `!`.

**Full implementation trace (when/if the design reversal is approved).**

1. **Lexer** — no change. `!`→`Token::Not`, `?`→`Token::Question` already
   exist; `expr!` is a parser-level postfix, not a new token.
2. **Parser** — replace the reservation with real production: in the
   `parse_expression_bp_inner` postfix loop, on a trailing `Token::Not`
   emit `ExpressionKind::Capture(Box<Expression>)` (new AST variant in
   `axle_ast::expression::mod.rs`, next to `TryPropagate`/`CatchExpr`).
   Binding power: postfix-tight (like `?`), tighter than any infix, so
   `f()! + 1` captures `f()` only. Reject a `Capture` whose inner cannot
   throw at sema, not parse (the parser cannot know the error set).
3. **HIR data** — add `HirExprKind::Capture(Box<HirExpr>)`
   (`axle_hir::expr::mod.rs`) and the two value types
   `HirType::Result(Box<HirType>, Box<HirType>)`,
   `HirType::Option(Box<HirType>)` (`axle_hir::ty::mod.rs`). Each new
   `HirType` variant must be threaded through the exhaustive siblings:
   `ty/classify.rs`, `ty/dimension.rs` (layout: a `Result` is a tagged
   `{ i1 tag, union<T,E> }`; an `Option` reuses the `Nullable` layout or
   a `{ i1, T }` tag), `ty/peel.rs`, `ty/tier.rs`, the `HirVisit*`
   walkers, `build/type_id_rewrite.rs`, and — schema-breaking — the
   `stdlib_metadata::HirTypeRef` mirror (append variants at the end,
   bump `CURRENT_SCHEMA_VERSION`, add the `HirType↔HirTypeRef`
   conversions).
4. **Sema** — a new `hir_builder/expr/ctrl/capture.rs` lowerer for
   `ExpressionKind::Capture`: (a) lower the inner expr; (b) read its
   effective error set (the callee's `HirFunction.throws`, or a direct
   `throw`'s class) — reuse the `may_throw` / `throws` plumbing already on
   `HirFunction`; (c) if empty, E-code "capture of an infallible
   expression" (nothing to capture); (d) stamp `expr.ty =
   HirType::Result(inner_ty, error_ty)` where `error_ty` is the join of
   the error set (single family → that class; several → a common
   supertype or a synthesised sum, which is where PROP-045 enums-with-data
   is needed). The capture **consumes** the error set: the enclosing
   function no longer needs those families in its own `!` clause, so the
   E0005 non-silence check (`hir_checks/exception_check.rs`) must treat a
   `Capture` as a catch-scope boundary for its inner families (push the
   captured set, pop after). This is the one shared file with the
   exception-ownership world — coordinate.
5. **Codegen** — `HirExprKind::Capture` gains a dispatcher arm
   (`hir_codegen/expr/dispatcher.rs`, exhaustive) routing to a new
   lowerer that reuses the try/catch landing-pad machinery
   (`hir_codegen/exceptions/**`, owned by another agent): emit the inner
   call under a poll/landing-pad, on the ok-path store `{ tag=Ok, value }`
   into the `Result` slot, on the caught-path store `{ tag=Err, exc }`.
   No re-derivation — the error set and result type are read off the
   stamped `expr.ty` (CONV-001).
6. **Stdlib** — `axle/core/result.axle` + `axle/core/option.axle` giving
   `isOk`/`isErr`/`unwrap`/`map`/…; these need `match` sub-patterns
   (PROP-047) to destructure the tag safely.
7. **Tests** — promote the `compile_fail` reservation sample to
   `compile_pass` capture samples (ok-path value, err-path capture, error
   set consumed so the enclosing fn needs no `!`), a `compile_fail` for
   `Capture` of an infallible expr, and a cross-pass invariant that a
   captured error set no longer triggers E0005.

Overlap: step 4 (E0005 catch-scope) and step 5 (landing-pad) touch the
exception machinery owned by the exception-ownership agent — the shared
files are `hir_checks/exception_check.rs` and `hir_codegen/exceptions/**`.

#### 15.4 Async follow-ups — reactor, scheduler, lifted gates

The two-world surface is shipped: `spawn` → `Task<T>` (`.join()` /
`.isAlive()`), `async fn` → `Future<T>` (`await`), real coroutine
state machines (`hir_passes/async_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- **Reactor refinements.** The event loop waits on the OS event queue
  (epoll / kqueue / event ports / IOCP behind `concurrency/io_poller.rs`),
  and the multi-loop substrate is in place (`TaskTable`, `Poller`, `ARMED`
  and `EVENTS` are thread-locals; `spawn` of an `async fn` drives a
  coroutine on the worker's own loop). Two levers left: the offload pool is
  fixed at 4 workers (`OFFLOAD_POOL_SIZE`) — size it to
  `available_parallelism()`; and a loop can only serve the sockets it
  accepted itself, so an N-core server still needs an accept fan-out over
  `SO_REUSEPORT` or a hand-off channel.
- **Lift the MVP structural gates** as the machine grows: E0721
  awaits-in-loops (needs CFG-level state conversion), E0722
  await-in-try/defer/synchronized (needs suspension-aware cleanup
  scopes).
- **Unbounded awaited-recursion accept loop leaks frames.** The
  documented E0721 workaround (`async fn serve() { await accept();
  ...; await serve(); }`, no base case) never releases a parent's
  frame until its recursive callee resolves — for a real "forever"
  server this is an unbounded frame chain, one per historical
  connection, for the process's lifetime. Needs either a tail-call-style
  frame reuse for self-recursive async fns (mirror of `self_tail_call`
  TRE for the sync world) or an explicit doc caveat against using this
  pattern for a long-running service until measured.
- **No work-stealing across loops.** Each thread owns its `TaskTable` and
  reactor, so N loops partition work at `spawn` time and nothing rebalances:
  a loop holding the slow connections stays slow while a sibling idles. A
  handle cannot migrate either (absent from any other thread's table; E0729
  blocks the static cases). Needs a shareable task entry and a
  handle→owner-loop map; neither is designed.
- **Awaits inside lazy operands** (`&&` / `||` / `??` rhs, ternary /
  match-expression arms): `normalize` deliberately does not hoist
  through short-circuit positions; gate or implement.
- **Eager-IO short-circuit** — when `register_io_eager` resolves an IO
  instantly (loopback sockets, data already buffered), the state machine
  still yields back to the event loop and costs a full extra round before
  state_n+1 can consume the result. Root cause: the codegen always emits
  "call IO, transition to state N+1, return" — it never checks "is the
  IO already done? if so, continue inline". Fix: in `async_lowering`, if
  the IO future handle points to a Done entry at the re-entry guard site,
  elide the yield and fall through to the consuming state. This would
  reduce `await`-overhead from 2 rounds to 0 for instantly-resolved IOs,
  the dominant cost in the HTTP bench (3 IOs per request × 2 rounds = 6
  event-loop rounds that could be 0). Tracked because it requires a
  sema+codegen change, not a runtime change.
- **Liveness-minimised frames** — `async_lowering/frame.rs` hoists
  every local; a first-use..last-use vs await-position interval walk
  shrinks the frame (trait ready: `frame_resident` set).
- **Cancellation / drop of an unconsumed handle** — a never-awaited
  Future leaks its frame, a never-joined Task its join handle (same
  contract; documented).
- **Sharpen `may_throw`'s conservative Await taint** — an `await` taints its
  enclosing function with more than the awaited future can actually raise.
  Exception marshaling across spawn threads propagates on its own (worker→joiner
  via the `StashedException` join payload), so the taint is the whole residual.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **`SOCK_NONBLOCK` is Linux/BSD-only** (`net/async_io_sys.rs`, behind
  `#[cfg(unix)]`): would fail to compile on Apple targets. macOS is not a
  CI target today (Linux + `x86_64-pc-windows-gnu`); when it becomes one,
  switch to `socket(2)` + `fcntl(O_NONBLOCK)` (portable POSIX).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Task<T>`/`Future<T>`; `HirAwaitTimeout` could carry
  an `AwaitRuntime` (it is Future-only today); `lower_async` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them).

#### 15.5 Syntax coherence sweep — résidu

Source : [`../audit/design/language/syntax-propositions-ouvertes.md`](../audit/design/language/syntax-propositions-ouvertes.md)
§9 catalogue. PROP-068 (async lambda parsing) stays gated on closures.
Le nullable a été **tranché dans l'autre sens** que PROP-002 : il reste
`T | null`, cf.
[`../audit/decisions/axle-syntax-coherence-audit.md`](../audit/decisions/axle-syntax-coherence-audit.md)
§2.

Le catalogue a été vérifié proposition par proposition contre l'arbre le
14 septembre 2026 ; quatorze des dix-neuf étaient closes et sont parties.
Ce qui reste ouvert, chacune reproduite :

- PROP-049 : `?.` sur un **index**. `SafeMethodCall` et `SafeFieldAccess`
  existent (`axle_ast::expression`, construits dans
  `axle_parser::expressions::postfix`) ; `SafeIndexAccess` n'existe pas —
  `Token::SafeNav` ne branche que sur `(` ou un identifiant.
- PROP-047 : un sous-motif littéral dans un variant. `Some(x)` lie, `Some(0)`
  est une erreur de parse.
- PROP-029 : `parse_field_separator` accepte toujours indifféremment `,`, `;`
  ou rien entre deux champs — le corpus a été normalisé, pas la grammaire.
- PROP-057 : `use std::math;` puis `math::sqrt(…)` — « Undefined function ».
  Seul l'import item-par-item résout.
- PROP-012 : `volatile` parsé puis ignoré, bloqué faute de canal de warning
  (cf. [`reference.md`](reference.md) §11.2).

Each proposition is independent unless marked otherwise ; the
audit table includes the suggested prompt and tests to touch.

#### 15.6 Stdlib Rust→Axle migration — detailed plan

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link(symbol = …)` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/{math,random}`, `time/{time,datetime}`,
`sys/{cli,env,process,sys,sysinfo}`, `system/log` — each migrates onto the
§3.4 syscall layer when reached. Permanent-native (design decision, not
pending): `regex`, `concurrent/*`, `net` resolution, RNG global state,
`handles.rs` / runtime.

#### 24 Aucune orthographe CLI pour éteindre une feature

`axle build --features <noms>` allume une feature du crate racine, et une
arête `[dependencies]` en demande à sa dépendance — deux ensembles qui
s'unissent quand deux dépendants divergent
([`workspace::builder`](../../crates/6-tools/axle_project/src/workspace/builder.rs),
gardes `test_root_features_flag_does_not_reach_a_dependency` et
`test_dependency_edge_enables_a_feature_and_two_edges_union`).

Le mécanisme sait déjà éteindre : `fold_features(declared, requested)`
lit `requested` avant le défaut déclaré, donc un `false` demandé gagne.
Rien côté CLI ne sait l'écrire — pas de `--no-default-features`, pas de
syntaxe de retrait dans `--features`. Une feature déclarée `true` par
défaut ne peut donc être coupée qu'en éditant le manifeste.

C'est étroit tant qu'aucune feature du corpus ne démarre allumée ; ça
cesse de l'être au premier backend qu'une bibliothèque veut activer par
défaut.

---

## §38 — Un champ `static` est une constante, pas encore du stockage mutable 🟡

`static MAX : i32 = 42;` dans une classe est enregistré comme `HirGlobal` sous
la clé `Class::MAX` et lu par `Class::MAX`. Un `HirGlobal` est **matérialisé au
site d'usage** (`expr/leaves/globals.rs`), donc le champ est une constante de
classe : `Class::MAX = 7` n'a pas de forme.

Ce qu'il manque pour la mutabilité, mesuré et non estimé :

1. `HirGlobal` gagne `mutable: bool`. `false` garde le chemin actuel exact, donc
   les `const` globaux et les `static readonly` ne bougent pas.
2. `HirLValue` gagne `Global(GlobalId)` — il n'a aucune variante pour écrire
   dans un global. **Coût réel : 4 sites d'exhaustivité**, tous dans `axle_hir`
   (`query/local_collect.rs`, `visitor/visit.rs`, `visitor/visit_mut.rs`, plus
   l'import). Les 42 fichiers qui mentionnent `HirLValue` ont déjà un bras
   naturel ; seuls ces quatre doivent trancher.
3. Codegen : définir le global adressable (`get_or_create_internal_global`), la
   lecture devient un load, `HirLValue::Global` donne l'adresse au store.

**Et le piège, qui n'est visible qu'en le cherchant.** `licm::invariance`'s
`ExternalCheck` (`operands_all_external`) a un bras `_ => {}` : une lecture de
global y passe pour **invariante**. Avec un global mutable, LICM hisserait
`Class::counter` hors d'une boucle qui l'écrit — un miscompile silencieux, en IR
valide. CSE pose la même question. La règle sûre est qu'une lecture de global
*mutable* n'est jamais invariante ni CSE-able : ça ne coûte qu'une optimisation
sur une construction rare, et ça ne peut pas être faux.

**Second risque à vérifier avant de poser le codegen** :
`get_or_create_internal_global` rend un global **par module**. À `-O ≥ 1` avec
plusieurs unités de codegen, le site qui lit et celui qui écrit adresseraient
deux mémoires, en IR valide et sans diagnostic. À contrôler sur `--emit=llvm`
d'un programme à deux unités ; si le risque est réel, la linkage doit être
externe avec un nom mangled par classe.

**Concurrence** : aucune synchronisation ne sera insérée — sémantique JS.
`synchronized` est l'outil, et ce serait le seul état mutable partagé du langage,
dans un modèle bâti sur le propriétaire unique. Ça se dit dans la doc au même
endroit que la fonctionnalité.

---

## §70. `ptr<T>` n'est pas un type de première classe 🟡

Deux manques, un seul type, et ils se tiennent.

- **Pas d'auto-déréférencement.** `HirType::peel_class_id`
  (`crates/0-base/axle_hir/src/ty/peel.rs`) s'arrête à `HirType::Ptr` — son test
  `test_peel_class_id_stops_at_a_pointer` le dit — et `resolve_field_or_error`
  (`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs`) l'appelle,
  donc `p.champ` est un **E0016**. `(*p).champ` est obligatoire. Côté écriture,
  `field_access_lvalue` (`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs`)
  gate déjà `unsafe` (E0707) puis échoue sur le même peel.
- **Pas de `p + n`.** `p[i]` est livré (`HirType::peel_indexable` peel
  `Ptr(Some(inner))`, lecture **et** écriture) ; produire un pointeur décalé à
  stocker ou à passer ne l'est pas — `hir_builder/expr/binary/arith.rs` n'a aucun
  bras `HirType::Ptr`, donc **E0001**.

**Ce qui le bloque** : deux décisions non prises, pas du code manquant.

1. *`p.champ` est-il du sucre pour `(*p).champ` ?* Le peel suffit techniquement,
   et le gate E0707 existant couvre déjà l'écriture. Mais accepter le sucre
   retire la propriété « tout déréférencement est visible » — qui n'est écrite
   nulle part aujourd'hui (`.claude/docs/memory/philosophy.md` parle du gate
   `unsafe`, pas de la visibilité de l'étoile). Le sucre est admissible **à
   condition d'écrire** que c'est le `unsafe` qui rend le déréférencement
   visible, pas l'astérisque.
2. *Quelle arithmétique ?* `p + n` mis à l'échelle de `sizeof(T)` fait que deux
   opérandes entiers voisins n'ont plus la même unité ; `p.offset(n)` /
   `p.byteOffset(n)` mettent l'unité dans le nom sans nouvelle grammaire.

**Et la question que les deux traînent** : un `ptr<T>` est **opaque** aux passes
de preuve (`relational`, `bounds`). Chaque octet adressé par arithmétique de
pointeur sort du domaine prouvé, donc élargir la surface pointeur rétrécit ce
que le compilateur sait. À répondre avant de poser la syntaxe, pas après.

## §71. Aucun bloc ne porte de valeur, donc `unsafe` n'est pas une expression 🟡

`Token::Unsafe` n'est traité que dans `parse_statement`
(`crates/1-frontend/axle_parser/src/statements/mod.rs`) → `StatementKind::Unsafe`,
donc `let h = unsafe { … };` est un *unexpected 'unsafe' in expression position*.
Et il n'y a pas non plus d'`unsafe fn` : aucun `is_unsafe` dans `axle_ast` ni
dans `axle_parser`, `unsafe_depth` est strictement porté par
`StatementKind::Unsafe` via `LowerCtx::with_unsafe`
(`.claude/docs/sema/checks/unsafe-gate.md`).

La cause est commune avec l'absence d'`if`-expression : **la grammaire n'a aucun
bloc porteur de valeur**. Le ternaire (`ExpressionKind::Ternary`) couvre le cas
scalaire et existe depuis longtemps ; ce qui manque est un bloc dont la queue est
la valeur.

**Ce qui le bloque** : l'ownership de la valeur de queue. Un bloc-expression
oblige `drop_insertion` à savoir qu'un *tail-store* transfère la propriété —
c'est le trou déjà nommé « value-position block tail store » de `§3.2`, et c'est
lui le chantier, pas le parser. Le périmètre se décide avec : `unsafe` seul est
étroit et laisse une asymétrie de grammaire à expliquer pour toujours ; `if` /
`match` / `unsafe` ensemble est cohérent et touche l'insertion de destructeurs.

## §72. Un appel `extern "C"` n'est pas une opération unsafe 🟡

`extern "C" fn abs(...)` appelé hors `unsafe` compile : aucun gate dans
`hir_builder/expr/dispatch/calls/free_function.rs`.
`.claude/docs/memory/philosophy.md` énumère ce qui est gaté — déréférencement de
`ptr<T>`, cast `i64 ↔ ptr<T>` — et l'appel étranger n'y est pas. C'est un
**silence, pas une décision**.

Et une page le contredit frontalement :
`.claude/docs/language/interop-and-crates.md` affirme que la surface pointeur
brut « stays confined and grep-exhaustive ». Un appel `extern "C"` non gaté rend
cette phrase fausse, et c'est elle que cite le badge « unsafe : OS edge only ».

**Ce qui le bloque** : gater l'appel étranger est une rupture sur **tout** le
corpus `.axle`, stdlib comprise, qui appelle libc partout — donc une migration
et un avertissement d'abord, pas un flip. Trois issues, à trancher comme une
seule question : (a) modèle Rust complet, `unsafe fn` oblige l'appelant et tout
appel étranger est unsafe, la promesse redevient vraie ; (b) `unsafe fn` comme
simple marqueur de corps, sans obligation à l'appel — retire des niveaux
d'indentation, laisse le modèle percé ; (c) statu quo, mais on **écrit** dans
`philosophy.md` que l'appel étranger est délibérément hors gate.

Corollaire à ne pas confondre avec un bug : `unsafe_depth` vit sur `FunctionCtx`
et ne se propage pas aux appelants — c'est documenté et voulu
(`.claude/docs/sema/checks/unsafe-gate.md`).

## §73. Aucune assertion à la compilation 🟢

Zéro occurrence de `static_assert` dans `crates/`, `.claude/docs/` et `docs/`.
Un programme qui veut vérifier une taille ou un décalage le fait à l'exécution.

**Ce qui le bloque** : rien de structurel, et c'est ce qui rend l'entrée
intéressante. Le substrat existe déjà — `SizeOf` et `OffsetOf` sont des nœuds
AST (`crates/0-base/axle_ast/src/expression/mod.rs`) et `hir_builder/int_eval`
évalue déjà des entiers sous une politique de débordement. Ce qui reste à
choisir est le **périmètre const-évaluable** : la même question que `§31` pose
sur `int_eval`, et les deux se répondent ensemble ou l'une contredira l'autre.

## §76. Deux paramètres nommés `_` entrent en collision 🟢

`_` est un identifiant ordinaire : un seul passe, **deux collident** —
`fn f(_: u32, _: u32)` produit deux **E0003** `Duplicate parameter name '_'`
(`crates/2-sema/axle_sema/src/hir_builder/function/lower_param.rs`).

**Ce qui le bloque** : rien. Il suffit d'exempter `_` du contrôle de doublon.
La seule chose à décider avec est de savoir si `_` devient aussi la manière
d'éteindre l'avertissement de paramètre inutilisé — qui n'existe pas encore
(`§75`), donc le silence d'aujourd'hui n'a aucune justification à préserver.

## §77. Pas de surcharge d'opérateurs 🔴

Aucun mot-clé `operator` dans le lexer ni le parser, et aucune trace de la
question dans `.claude/docs/` ni dans le CHANGELOG — ni refus argumenté, ni plan.
Un `Vec3` reste en méthodes nommées.

**Ce qui le bloque** : `§5.12` — la résolution de surcharge **ne détecte aucune
ambiguïté**. Livrer la surcharge par-dessus rend des appels silencieusement mal
résolus, ce qui est strictement pire que l'absence. Fermer `§5.12` est le
préalable, quelle que soit la forme retenue (par trait, cohérent avec la
conformance structurelle déjà en place ; ou membre `operator +` réservé aux
`struct` valeur, périmètre minimal et opt-in).

## §78. Un enum à payload ne peut pas en porter un autre 🔴

`enum_payload_unsupported` est un **E0001**
(`crates/2-sema/axle_sema/src/error/msg/flow.rs`) : « a scalar, a payload-free
`enum`, `string`, owning object, `Shared`/`Weak` reference, or dynamic array
payload is supported … a tuple, vector, or payload-bearing `enum` is not ».

**Ce qui le bloque** : la représentation. L'union étiquetée est **inline**,
dimensionnée à la plus grande variante (`.claude/docs/memory/README.md`) — un
payload récursif n'a donc pas de taille. Trois issues, et deux d'entre elles
touchent une promesse du modèle mémoire : indirection pour le cas imbriqué (met
un `malloc` là où le modèle promet une union inline) ; rester refusé mais le dire
mieux (un code dédié qui nomme le dimensionnement inline et le contournement
`Shared<Inner>`, déjà admis en payload) ; union inline récursive avec plafond de
profondeur (garde la propriété « jamais de tas », coûte une analyse de taille et
un diagnostic de récursion).

## §79. Pas de visibilité de répertoire ni de port 🟡

Aucune orthographe `pub(dir)` / `pub(port)` : la règle « aucun fichier portable
ne nomme un port » est tenue par un script de bibliothèque, pas par le
compilateur.

**Ce qui le bloque** : ce n'est pas un ajout, c'est un **revirement**.
`.claude/docs/overview/ports.md` place explicitement l'invariant côté
bibliothèque, avec son argument. Le rouvrir demande d'écrire pourquoi cette
position change, pas seulement d'ajouter une syntaxe. L'issue intermédiaire — un
`axle ports --check` qui vérifie la propriété sans nouvelle syntaxe de
visibilité — ne contredit rien et se livre seule.

---

*Décisions de langage en attente : aucune n'est un défaut du compilateur, chacune
change ce qu'un programme a le droit d'écrire, et se tranche avec un
`compile_fail` qui fixe la réponse.*

## §27 — La confidentialité des champs s'arrête au seuil du stdlib

`is_field_visible_here`
([`access.rs`](../../crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs))
rend `true` pour tous les barreaux quand `ctx.is_stdlib_module`. Le
drapeau n'est posé que si la **source compilée** est un module du stdlib,
donc il n'accorde rien au code utilisateur — mais à l'intérieur du
stdlib, un champ ne protège personne : les 44 fichiers ne portent aucun
marqueur et un module en lit librement un autre.

Ce n'est pas un trou de sûreté, c'est une dette d'hygiène : le jour où le
stdlib est annoté, le court-circuit se retire et la règle vaut partout.
La marche à suivre pour vérifier que l'annotation est complète est de
retirer l'estampille et de constater que le stdlib compile encore — un
échantillon qui passe **avec** le court-circuit ne prouve rien.

## §28 — Un littéral de struct initialise un champ que le site ne voit pas

`S { champ: … }` n'est pas passé par `lookup_field` : le littéral
construit la valeur entière et pose chaque champ par son nom, sans
consulter le barreau. L'**écriture** à travers une valeur existante est
refusée, la **construction** ne l'est pas.

Refuser la construction mettrait la migration sur le geste le plus
courant du corpus, pour un gain faible : le littéral pose une valeur
neuve, il ne franchit pas une encapsulation déjà établie. À décider
volontairement, pas par omission — d'où cette entrée.

## §29 — `&param` ne compte pas comme une mutation pour E0281 🟢

`hir_checks/ownership/mutate.rs:42` lit `lvalue_write_target`, qui rend une
*destination* et jamais un `ExprWrite::AddrOf` — livrer une adresse nomme un
opérande, pas une destination. Donc `&p` sur un paramètre `borrowed` ne déclenche
pas E0281, alors qu'un store à travers ce pointeur mute exactement ce que le
diagnostic protège.

Ce n'est pas un trou de solidité : la couche mémoire ne s'appuie pas dessus, et
tout ce qui en dépend (LICM, CSE, l'élision de bornes, la preuve de terminaison,
la propriété des `String` FFI, les idiomes tableau) lit `axle_hir_facts::place::addr_taken`.
C'est une question de **complétude de diagnostic**, et donc de langage : élargir
E0281 rejette des programmes acceptés aujourd'hui. À trancher volontairement, avec
un `compile_fail` qui fixe la réponse — pas en effet de bord d'un refactor.

## §21.8 — `T | null` sur un type valeur **possédant une ressource** 🟢

La représentation taguée `{ i1 present, T value }` couvre maintenant les
types valeur, mais seulement ceux qui ne possèdent rien
(`HirProgram::is_inert_value_type`). Un `struct` portant une `string`, un
objet, un handle `Shared`/`Weak` ou un tableau est refusé par
`hir_checks::nullable_repr` avec un message qui nomme la raison.

Ce qui bloque : la libération devrait être **conditionnée au drapeau
`present`**, et `drop_insertion` n'a pas de forme pour un teardown
conditionnel — il émet la libération d'un local possédant, pas « libère si
le flag est vrai ». Tant que cette forme n'existe pas, accepter le type
échangerait un diagnostic clair contre une fuite silencieuse.

Le jour où elle existe : le refus est une seule fonction
(`hir_checks/nullable_repr.rs`), et la représentation est déjà là.

## §0.07 — Narrowing casts — what the proof does not reach yet 🟡

`as` is refused when sema proves no value of the target's width is the
operand (`type_ops::report_provable_truncation`). One shape it cannot reach:

- **An unprovable narrowing is silent, and that is the deliberate half.**
  `(c - first) as i8` with `first` unbounded truncates: refusing it would
  reject every masked and bounded narrowing. The opt-in is
  `narrowChecked<T>(x)`, which traps instead. What is still missing is the
  *warning* — a way to be told which `as` in a file the compiler could not
  prove, without changing any of them. Sema has no warning channel
  (`SemanticError` is always an error; the `W0xxx` codes in
  `axle_diagnostics` have no producer), so that is the work: a severity on
  the diagnostic, a CLI flag to raise it, and a decision about which
  unprovable narrowings are worth naming. Shares its mechanism with §75.

## §83 — Un champ typé trait ne porte pas de propriété 🟡

`source : own InputStream` parse, mais le qualificatif est perdu au lowering : le
parser rabat `own` et `shared` sur le seul booléen `StructField.is_shared`
(`axle_parser/src/declarations/structs/class.rs`), et `type_def::lower_field`
ne lit ni l'un ni l'autre — il construit `HirField { name, ty, span,
visibility }`. Le cas dangereux est refusé plutôt que miscompilé : un champ
dont le trait a un implémenteur de classe réel est rejeté par
`hir_checks::trait_field_gate` (E0709), un champ sans implémenteur par E0605,
un champ à valeur boxée (§5.11.5) est autorisé — memory-safe, fuite
conservatrice — et `compile_pass/oop/primitive_to_trait_value_escaping.axle`
est le garde de ce dernier partitionnement.

**Reste à faire** — la tranche champ possédé / emprunté qui débloque
`BufferedInputStream` / `BufferedOutputStream` (§11.2) :
(1) AST/parser : porter une propriété à trois valeurs sur le champ (`own` /
emprunt simple / `shared`) ; (2) sema `lower_field` : envelopper le type du
champ par tier (`own`→`HeapOwned(User(trait))`, `shared`→`HeapShared(...)`,
simple→`Borrow(...)`), pour que la machinerie champ-pointeur / refcount / drop
existante le transcrive ; (3) brancher `calls::trait_box::try_box_coercion` au
site de store de champ (`expr/assignment/mod.rs::assign`, entre le lowering du
rhs et `check_assignable`, miroir de `var_decl.rs`) ; (4) le single-free d'un
champ `own` demande la **représentation trait possédée** différée (libérer un
`HeapOwned(User(trait))` exige un destructeur dispatché par RTTI — le même trou
que §5.11.5 diffère), donc la tranche vue-empruntée (fuite acceptée,
memory-safe) passe d'abord et la tranche possédante suit. En attendant,
`std/io` garde ses enveloppes texte fichier-seulement (`BufferedReader` /
`BufferedWriter` / `PrintWriter` sur un `FileInputStream` /
`FileOutputStream`, vol de handle).

## §84 — Modernisation des enums : ce qui bloque encore 🟡

Le cast `enum as <int>` et le motif façade (livré pour `LogLevel`) modernisent
proprement un module à fonctions natives, mais deux cas restent bloqués :

- **Méthode builder typée enum sur une classe handle native** (ex.
  `HttpRequest.setMethod(HttpMethod)`). Le discriminant côté synthèse est réglé :
  `stdlib_class::synthesize` choisit « tas régulier vs handle natif `i64` » sur la
  **surface d'instance native** de la classe
  (`declares_native_instance_method` — tout `extern "C" fn m(self, …)`), qui est
  l'ABI du receveur handle elle-même et reste stable quand on ajoute une façade.
  Ce qui bloque encore `HttpMethod` est une couche plus bas : le corps de la
  façade est compilé dans `stdlib.bc` par le build du stdlib, où la classe est
  déclarée localement et `self` est un pointeur de struct — tandis que l'appelant
  utilisateur passe le handle `i64`. Débloquer demande que le lowering côté
  déclaration (`hir_builder::type_def::class`) stampe le même verdict pour que le
  corps de façade compile avec le receveur handle. Cela touche toute classe
  portant un `extern "C" fn`, classes utilisateur comprises — un arbitrage
  @architect, pas un correctif local.
- **DayOfWeek** (datetime) différé — faible valeur face à la façade int→enum à
  sept branches plus le renommage des shims natifs.
- **Chemin de variante module-qualifié** (`fs::SeekOrigin::END`, où l'espace de
  noms est `fs::SeekOrigin` et non un `SeekOrigin` nu ou importé) : non résolu —
  `scoped_path` (`hir_builder/expr/leaves/scoped_path.rs`) le refuse avec un
  diagnostic qui nomme la forme. Contournement : `use …::SeekOrigin;` puis
  `SeekOrigin::END` nu.

## §85 — `ThreadPoolExecutor` : le callback `Runnable` n'a pas d'ABI 🟡

`execute(task : Runnable)` et `Thread.start()` sont déclarés et lèvent
`UnsupportedOperationException` : router une fermeture Axle à travers un
trampoline Rust n'est pas fait. Gaté sur les lambdas (§3.5).

## §86 — `axle_mutex_destroy` n'a pas de producteur 🟢

La FFI runtime, le variant `HirStmtKind::MutexDestroy` et son lowering codegen
existent ; le côté producteur (reconnaître une liaison dont la durée de vie
possède un slot de mutex) est le crochet ouvert. Aucune surface utilisateur ne
produit de telle liaison aujourd'hui — `synchronized (lock)` opère sur des
globales stables ou des champs — donc le registre runtime ne grossit pas. À
câbler le jour où une API utilisateur `Mutex<T>` arrive.

## §4.1 — Des handles dans une classe utilisateur : tag ou génération d'abord 🟢

Un handle de classe stdlib est l'adresse brute d'un `Box` Rust, élargie en
`i64`, sans marque en bande. Pour le stdlib, ce modèle est sain par
construction :

- **Pas de mauvais `T`** : codegen émet le symbole FFI typé par le type
  *statique* du receveur, donc un handle `HashMap` n'atteint jamais une méthode
  d'une autre classe.
- **Pas de double `close` fatal** : `close()` libère la ressource et jamais
  l'enregistrement — il est idempotent, et la libération de la ressource est un
  devoir de l'auteur tenu par E0511 (`hir_checks/closeable_check.rs`).
- **Un seul destructeur du `Box`** : chaque appel de production à
  `handles::release` est un shim `__release`, que `drop_insertion` insère à la
  sortie de portée de l'unique propriétaire. Un handle passé à `spawn`, stocké ou
  rendu est retiré de ce propriétaire.

**Ce qui le bloque** : rien aujourd'hui — aucune surface n'expose un handle à une
classe utilisateur. Le jour où il y en a une, les deux premières garanties ne
tiennent plus (le symbole n'est plus émis par le compilateur), et il faut choisir
avant : un `struct Handle { tag: u16, generation: u16, ptr }` packé dans 64 bits
(un masque par accès, et la détection d'un use-after-free), ou un ensemble
process des handles vivants consulté dans `with` / `with_mut`.

## §89 — Des flux fichiers asynchrones (`readAsync` / `writeAsync`) 🟡

`FileInputStream.readAsync` / `FileOutputStream.writeAsync`, rendant un
`Future<…>` résolu par le worker `Offload` sur le modèle de `Socket.readAsync`.
L'architecture est tranchée — l'async vit sur les flux fichiers concrets, jamais
sur `File` — et rien n'est écrit : ni les méthodes `.axle`, ni les shims natifs.
Aucun commit de l'historique ne les contient.

**Ce qui le bloque** : une question à vérifier avant d'écrire le shim, pas un
défaut constaté. Le chemin async réseau ne passe que des scalaires et des
chaînes à ses `extern "C" fn` d'instance ; un flux fichier doit y passer un
buffer `i8[]`, forme que ce chemin n'a jamais exercée. Le premier pas est un
sample qui passe un `i8[]` à un `extern "C" fn` d'instance d'une classe handle
et relit le buffer après la résolution du `Future`.

## §97 — Une annotation de déclaration mal orthographiée est ignorée sans un mot 🟡

Le parseur accepte n'importe quel `@name(…)` sur une déclaration ; sema ne lit
que les noms de `crates/2-sema/axle_sema/src/hir_builder/annotation.rs` (`target`, `link_name`, `fast`,
`strict`, `upsert`, `packed`) et le HIR n'a aucun stockage d'attribut. Tout autre
nom est donc lu jusqu'à l'AST puis abandonné :

```axle
@fastmath
fn dot(a : f64, b : f64) : f64 { return a * b; }

fn main() : i32 { return dot(2.0, 3.0).truncToInt() as i32; }
```

compile sans diagnostic et produit le comportement par défaut — `@fastmath`
se lit exactement comme un `@fast` honoré.

**Ce que ça demande** : un vocabulaire fermé vérifié en sema (un `E0xxx` sur un
nom de déclaration inconnu, avec la suggestion la plus proche), ou un stockage
d'attribut sur le HIR pour les consommateurs futurs. Le premier suffit tant
qu'aucun outil tiers ne lit d'annotation.

**Garde qui le tiendrait fermé** : ce programme en `compile_fail`, qui attend le
nouveau code.
