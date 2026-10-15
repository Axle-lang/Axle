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
Remaining native surface (195 `#[axle_native]` exports across 22 files) and why:

- `native/concurrent/` (locks, channels, atomics, latch, `Async` facade) —
  each shim over a primitive of `axle_runtime::sync`; stays native by
  design.
- `native/net/` (socket, server socket, stream, dns, inet, async socket IO) —
  syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/sys/` (process, subprocess, sys) and its sibling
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

Immediate benefit: `axle_stdlib::native::sys::process.rs`,
`axle_stdlib::native::net::socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

#### 3.5 Lambdas — the captures that are still refused

Les trois formes qui n'ont pas d'environnement sont livrées. Une lambda
non capturante est hissée en `HirFunction` et devient une `FnValue(fid)` ; une
lambda qui capture un scalaire par valeur — ou un `Shared<T>` co-détenu — hisse
son corps et devient un `HirClosure` portant `captures: Vec<Capture>` (source,
mode, `refcount_on_capture`), chaque lecture de capture étant réécrite en
`HirExprKind::EnvCapture` et lue dans la frame créatrice. C'est
`hir_passes::escape` (walker `EscapeCollector`) qui choisit le tier de
l'environnement — pile en alloca, ou tas libéré par `DropClosureEnv` — et
`ClosureEnvLayout` en donne les types de champs à codegen. Ce qui reste refusé
avec un diagnostic pointé : capturer `self` ou imbriquer une closure capturante
(E0700) ; capturer une valeur possédante non scalaire (E0731) ; écrire dans une
capture (E0733) ; faire franchir `spawn` / `await` à une closure capturante
(E0734). La syntaxe `async` des lambdas n'existe pas : le parser pose
`is_async: false` sur toute lambda (`axle_parser::expressions::lambda`), c'est
PROP-068 (§15.5). Les surfaces ci-dessous attendent la fin de cette liste :

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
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
  alternative to `try`/`catch`. `Future<T>` carries `timeout` and `isAlive`
  alone (`expr/dispatch/calls/intrinsics/task_methods.rs`), so the combinator is new
  builtin surface on the async machinery — and a handler that captures
  has to stay live across the `await` the combinator performs, which a
  capturing closure cannot do (E0734, §3.5). The idiom is `try`/`catch`
  around the `await` / `.timeout()`.
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).
- **Cancellation reaches a frame's descriptor-named owned fields, not an
  owned `T[]`** — the open half, its blocker and its guard are §0.0's first
  bullet (`bugs.md`).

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
   an **owned-trait representation** (`own D` / boxed-trait); `String` is
   excluded from box-on-coercion — `classify` admits only a trivially-copyable
   scalar (`is_value_primitive`) or a copy-safe `struct` / `enum` value, and
   `HirType::String` is neither — because an escaping boxed `String` would
   use-after-free its buffer.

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

`resolve_overload` (`hir_builder/expr/dispatch/calls/args/resolution.rs`) now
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
- **La surface `VectorOp` reste entière d'abord.** Les conversions de voies,
  le shuffle à deux sources, `laneMin` / `laneMax` / `abs` / saturants /
  `mulHigh` / `dotPairs` / `leadingZeros` / `popcount` et `storeCompressed`
  sont en place pour les voies entières ; manquent encore :
  - la **négation et la valeur absolue flottantes** par voie (le doc de
    `emit::build_vec` d'`auto_vectorize` note que l'HIR ne porte aucun unaire
    vectoriel flottant, ce qui laisse scalaires les boucles qui en contiennent) ;
  - **`laneMin` / `laneMax` sur voies flottantes** (`llvm.minnum` / `maxnum`,
    avec la règle NaN à choisir) ;
  - la **conversion entier ↔ flottant** par voie (`convert` refuse une voie
    flottante, E0718).
- **Écriture de mots dans un `u8[]`** — à noter au catalogue d'`optimisations.md`
  §1.13 : rien n'écrit un mot de 32 bits dans un `u8[]` ni ne l'inverse d'un
  octet (`bswap` / `movbe` absents de tout binaire du corpus), donc l'ordre
  des octets est recomposé octet par octet.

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
  §83 (un champ typé trait ne porte pas de propriété).
- **Net layer — shipped except the enum.** `class InetAddress`, `HttpClient`
  and its `HttpRequest`/`HttpResponse` builders all ship (`axle/net/http.axle`,
  `axle/net/httpcall.axle`, `axle/net/httpreq.axle`).
  `HttpClient.request(url)` yields an `HttpRequest` whose setters (`header` /
  `query` / `timeoutMillis` / `applying`) chain and whose verbs (`get` / `head`
  / `delete` / `options` / `post` / `put` / `patch` / `postJson` / `putJson` /
  `patchJson`) send it — the verb *is* the method, so there is no
  `enum HttpMethod`-typed builder to modernise. Blocked per §84 (enum
  modernization — native-handle-class declaration-side lowering).
- **Concurrent — partially shipped.** `ReentrantLock` / `Condition` /
  `AtomicI32` / `AtomicI64` / `AtomicBoolean` / `CountDownLatch` ship
  (`axle/concurrent/concurrent.axle`).
  Still missing: `Executors` factory, `AtomicReference<T>` (gated on
  generics + a reference-typed atomic slot).
- **Date / time — `LocalDateTime` shipped, `ZonedDateTime` not started.**
  `LocalDateTime`-equivalent formatting/component/arithmetic functions over
  `i64` millis ship (`axle/time/datetime.axle`, Hinnant's algorithm, no
  chrono dep) — `DayOfWeek` stays deferred (§84, low value vs the 7-branch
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
  (`relational/dataflow/width_stamp.rs`), l'unique variante non-`Unknown` de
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
   `axle_ast::expression::mod.rs`, next to `CatchExpr`).
   Binding power: postfix-tight, the slot `PostIncrement` / `PostDecrement`
   hold, tighter than any infix, so `f()! + 1` captures `f()` only. Reject a `Capture` whose inner cannot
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

The two-backing surface is shipped: `spawn` → `Future<T>` (`await` /
`.isAlive()`), `async fn` → `Future<T>` (same two), `Thread` → `Thread`
(`.join()` / `.isAlive()`), real coroutine
state machines (`hir_passes/concurrency/async_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- **Reactor refinements.** The event loop waits on the OS event queue
  (epoll / kqueue / event ports / IOCP behind `concurrency/coro/io_poller.rs`),
  and the multi-loop substrate is in place (`TaskTable`, `Poller`, `ARMED`
  and `EVENTS` are thread-locals; `spawn` of an `async fn` drives a
  coroutine on the spawned task's own loop). One lever left: a loop can only
  serve the sockets it accepted itself, so an N-core server still needs an
  accept fan-out over `SO_REUSEPORT` or a hand-off channel. (The offload pool's
  ceiling is §139.)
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
  reactor. A stackful task is placed once, before it runs (the injector and
  the deference rule), and a coroutine stays on the loop that minted it; after
  that nothing rebalances: a loop holding the slow connections stays slow while
  a sibling idles. Moving a task that has already run is the second switch the
  carrier model forbids (`carrier_registry::Registry::build`'s doc).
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
- **Cancellation / drop of an unconsumed handle** — a never-consumed handle
  leaks what its backing holds: a coroutine frame, a stackful task's owned
  result (§280), a `Thread`'s table row (§130).
- **Sharpen `may_throw`'s conservative Await taint** — an `await` taints its
  enclosing function with more than the awaited handle can actually raise.
  An exception crossing a handle propagates on its own (the settled row's
  `StashedException`, re-raised at the consume), so the taint is the whole
  residual.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Future<T>`; `lower_async` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them).

#### 15.5 Syntax coherence sweep — résidu

Source : [`../audit/design/language/syntax-propositions-ouvertes.md`](../audit/design/language/syntax-propositions-ouvertes.md)
— les propositions encore ouvertes, côté syntaxe comme côté sema.
PROP-068 (async lambda parsing) stays gated on closures.
Le nullable a été **tranché dans l'autre sens** que PROP-002 : il reste
`T | null`, cf.
[`../audit/decisions/axle-syntax-coherence-audit.md`](../audit/decisions/axle-syntax-coherence-audit.md)
§2.

Ce qui reste ouvert du catalogue de cohérence de syntaxe tient en cinq
entrées, chacune reproduite :

- PROP-049 : `?.` sur un **index**. `SafeMethodCall` et `SafeFieldAccess`
  existent (`axle_ast::expression`, construits dans
  `axle_parser::expressions::postfix`) ; `SafeIndexAccess` n'existe pas —
  `Token::SafeNav` ne branche que sur `(` ou un identifiant.
- PROP-047 : un sous-motif littéral dans un variant. `Some(x)` lie, `Some(0)`
  est une erreur de parse.
- PROP-029 : `parse_field_separator` accepte toujours indifféremment `,`, `;`
  ou rien entre deux champs — le corpus a été normalisé, pas la grammaire.
- PROP-057 : un `use` **module-qualifié** est rejeté — seul l'import
  item-par-item est accepté, le binding d'un namespace de module n'est pas
  résolu (`use std::math; math::sqrt(2.0);` ne passe pas, §5.1 chemin 1).
  Surface le binding quand `use <module-path>;` est écrit, en parcourant les
  exports du module pour résoudre `alias::name` (sema).

Each proposition is independent.

#### 15.6 Stdlib Rust→Axle migration — detailed plan

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link(symbol = …)` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/{math,random}`, `sys/{process,subprocess,sys}`, `system/log` —
each migrates onto the §3.4 syscall layer when reached. Permanent-native
(design decision, not pending): `regex`, the Unicode/IEEE boundaries in
`native/text/{text,json,uuid}.rs`, `concurrent/*`, `net` resolution, RNG
global state, `handles.rs` / `errors.rs`.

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
`hir_builder/expr/dispatch/calls/path/free_function.rs`.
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

`is_visible_here`
([`hir_builder/visibility/mod.rs`](../../crates/2-sema/axle_sema/src/hir_builder/visibility/mod.rs))
rend `true` pour tous les barreaux quand `ctx.is_stdlib_module`. Le
drapeau n'est posé que si la **source compilée** est un module du stdlib,
donc il n'accorde rien au code utilisateur — mais à l'intérieur du
stdlib, un champ ne protège personne : aucun des 54 fichiers `.axle` ne
marque un champ d'un barreau restrictif (quatre fichiers `net/` en
marquent quelques-uns `pub`) et un module en lit librement un autre.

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

`hir_checks/ownership/mutate.rs:45` lit `lvalue_write_target`, qui rend une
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
existante le transcrive ; (3) brancher `calls::traits::trait_box::try_box_coercion` au
site de store de champ (`expr/assignment/mod.rs::assign`, entre le lowering du
rhs et `check_assignable`, miroir de `var_decl.rs`) ; (4) le single-free d'un
champ `own` demande la **représentation trait possédée** différée (libérer un
`HeapOwned(User(trait))` exige un destructeur dispatché par RTTI — le même trou
que §5.11.5 diffère), donc la tranche vue-empruntée (fuite acceptée,
memory-safe) passe d'abord et la tranche possédante suit.

**La face « emplacement de tableau » du même trou, observée sur un vrai programme**
(build Voxel `-O2`, 34,7 Mo — le chaînage est `Game.backend : dyn RenderBackend[]` →
`Renderer.backends : dyn GpuBackend[]` → `SoftBackend.meshes : Mesh[]`) : une valeur
fraîche stockée dans un emplacement de `dyn Trait[]` est **abandonnée**. La
classification d'un élément de trait passe par `peel_class_id`, obtient l'id du
*traject*, ne trouve aucun destructeur enregistré et retombe sur
`ArrayElementCleanup::None` : le tampon du tableau est libéré, ses éléments non.
Le symptôme est plus précis que « le dtor manque » et se lit dans l'IR lié : **le
`__dtor` de la classe est synthétisé puis jeté par DCE**, faute d'un seul site
d'appel — `grep Mesh___dtor` = 0 alors que `MeshBuilder_toMesh` et `Mesh_vertex`
sont présents et que la classe possède deux tableaux dynamiques. Deux voisins de la
même crate, sans `drop()` explicite, ont bien leur `__dtor` : la synthèse tourne, ce
c'est l'appel qui n'existe pas.

*Garde proposée* : un gate IR — « toute classe de `owns_heap` ayant au moins un site
de construction atteignable a une définition de dtor ou un site d'appel ». Un
échantillon `compile_pass` peut reproduire la forme (`let xs : dyn Boxed[] =
malloc<dyn Boxed>(1); xs[0] = new Holder();`) mais **ne peut pas porter
`// ALLOC_BALANCED` avant que la fonctionnalité existe** : le manque est réel, et un
marqueur rouge casserait le balayage. Sa place est `tests/samples/pending_features/`,
ou l'échantillon compte-gouttes qui atterrit avec la fonctionnalité. En attendant,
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
  @arch, pas un correctif local.
- **DayOfWeek** (datetime) différé — faible valeur face à la façade int→enum à
  sept branches plus le renommage des shims natifs.
- **Chemin de variante module-qualifié** (`fs::SeekOrigin::END`, où l'espace de
  noms est `fs::SeekOrigin` et non un `SeekOrigin` nu ou importé) : non résolu —
  `scoped_path` (`hir_builder/expr/leaves/scoped_path.rs`) le refuse avec un
  diagnostic qui nomme la forme. Contournement : `use …::SeekOrigin;` puis
  `SeekOrigin::END` nu.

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

## §116 — Un trait générique ne lie pas ses arguments de type, donc `Iterator<T>` n'est pas implémentable 🟡

`trait Iterator<T>` est déclaré et documenté
(`crates/5-stdlib/axle_stdlib/axle/collections/collections.axle`) et **n'a aucun
implémenteur** dans tout le stdlib `.axle`. `.claude/docs/stdlib/collections.md`
classe `Iterator`, `Collection`, `List`, `Map`, `Set` sous **« Reserved
traits »** — des contrats qu'une classe peut nommer, pas une surface qui
fonctionne. La raison est structurelle, pas un oubli du lowering :

- `HirTypeDef::Trait` est `{ name, methods, extends, span }`
  (`crates/0-base/axle_hir/src/program/type_def.rs`) — **aucun porteur de
  paramètre de type ni d'argument de type**, là où `Class` porte les deux.
- L'écriture `class C : Iterator<i32>` perd le `i32` :
  `crates/2-sema/axle_sema/src/hir_builder/types/resolve_ctx.rs` jette les
  `generic_args` d'un type nommé non-builtin, et
  `hir_builder/type_def/supertypes.rs` ne mémorise que l'id du trait.
- Au round-trip des métadonnées stdlib, `next` revient donc en
  `TypeParam(0)` — non lié — dans toute compilation utilisateur, et la
  conformance (`hir_checks/trait_conformance.rs`) compare un `TypeParam` non
  substitué : un implémenteur réel est rejeté (E0029) au lieu d'être accepté.

**Ce qui est bloqué par là** : la clause de désucrage `for (x of it)` sur un
`Iterator<T>`. Le trait est un protocole à **deux** appels — `hasNext(self) :
bool` puis `next(self) : T` — donc la forme correcte est
`while (it.hasNext()) { let x = it.next(); … }`, réévaluant la garde à chaque
tour (le récepteur est un `self` emprunté, les appels répétés sont légaux). Un
`while (true) { let x = it.next(); … }` ne se termine jamais. Or cette forme a
besoin du type de `x`, c'est-à-dire exactement du `T` que le binding manquant
fournirait : le fait que le désucrage doit lire est le fait absent.

`for (x of ch)` sur un `Chan<T>` garde son échappatoire — une boucle `while`
explicite sur `recv()` — et n'en dépend donc pas.

**Ce que ça demande** : un porteur d'arguments de type sur l'arête classe→trait
(ou sur `HirTypeDef::Trait`), substitué à la conformance **et** au site de
désucrage, plus au moins un implémenteur concret pour que la substitution ait
quelque chose à mordre. C'est une fonctionnalité de traits/génériques, pas une
clause de lowerer — elle appartient à ce propriétaire-là.

À trancher au passage : `.claude/docs/stdlib/collections.md` écrit que la
conformance « enforces the required method set » pour ces traits réservés. C'est
vrai d'un trait non générique (`Closeable`) et non vérifié pour un trait
générique — la page et le code doivent dire la même chose (CONV-035).

**Garde qui le tiendrait fermé** : un sample `compile_pass` qui itère un
implémenteur concret de `Iterator`, avec son homologue `compile_fail`
aujourd'hui.

**Deuxième conséquence, mesurée : la conversion d'erreur par trait est
inexprimable.** Le même manque interdit d'écrire le `impl From<E> for T` dont le
`?` de Rust se sert pour convertir à la propagation (§257, le wrap). Un trait
générique et une implémentation **correcte** de ses méthodes sont refusés :

```axle
trait Wrap<T> { fn w(self, v : T) : i32; }
class A : Wrap<i32> { constructor() { } fn w(self, v : i32) : i32 { return v; } }
```

→ `E0029: method 'w' on class 'A' does not match the signature declared by trait
'Wrap'` : le `i32` a été jeté à l'arête `:`, donc la conformance compare
`w(self, TypeParam)` à `w(self, i32)`. Toute conversion qui passerait par un
trait est donc fermée tant que cette entrée l'est — ce qui est l'argument de la
clause `from(…)` portée par la classe elle-même plutôt que par un trait.

## §117 — Une lecture ou une écriture de fichier bloquante tient le porteur 🟠

**Ce que le runtime possède se gare.** Canal, `synchronized`, `ReentrantLock`,
`ReadWriteLock`, `Semaphore`, `CountDownLatch`, `Thread.join`, les quatre points
d'entrée bloquants de `std/net`, la résolution de nom synchrone, le `sleep(ms)`
du prélude (un timer du porteur, `wait::sleep_in_task`) et `Process.waitFor`
(`blocking::offload_or`) : une tâche s'inscrit sur la file de la primitive
(`concurrency/wait/`), sur un timer, ou remet son appel système au pool
d'offload, et rend son porteur. Tous sont déclarés `@wait(parks)`, donc un
`async fn` qui les atteint est E0767.

**Ce qui reste est le fichier** : une lecture ou une écriture de fichier
bloquante (`FileInputStream`, `BufferedReader`, les écritures de `std/io`). Dans
le corps d'une tâche elle tient le **porteur** jusqu'à son retour, donc aucune
autre tâche de ce porteur ne progresse, et un programme où la tâche sœur est
celle qui mettrait fin à l'attente se fige. Elle se route comme le réseau —
`blocker::hand_off_blocking` — et reçoit alors `@wait(parks)`. Ce qui retient :
le tampon de l'appelant, qu'une tâche démontée en pleine attente pourrait
libérer sous l'ouvrier ; le réseau paie aujourd'hui une copie pour la même
raison.

`Condition.waitFor` / `waitForMillis` est un trait sans implémenteur : sans file
sous lui, un `signal` se perdrait entre la libération du lock et le parcage ; il
reste refusable tant que la paire lock/condition n'est pas adressable.

**Repro** : deux tâches sur un porteur (`AXLE_CARRIERS=1`), l'une qui lit un
FIFO nommé (ou `stdin`) en mode bloquant, l'autre qui y écrit → la seconde ne
court jamais tant que la première attend. **Garde qui manque** : ce sample,
rouge sans le routage du fichier.

**Deux tâches d'un porteur qui veulent un même socket** n'ont toujours aucun
sample : `test_input_stream_read_into_releases_the_socket_lock_while_parked`
(`crates/5-stdlib/axle_stdlib/native/net/stream.rs`) lit l'ordre sur un fil OS
ordinaire, où `may_run_in_place` répond vrai.

## §139 — Le pool d'offload plafonne : au-delà, les orthographes bloquantes s'y mettent en file 🟢

**Le chemin fd ne consomme aucun ouvrier** : `acceptAsync` arme le réacteur sur
le descripteur et la tâche se parque. Ce qui prend un ouvrier, c'est une
orthographe **bloquante** — `accept()`, `connect()`, une lecture, une écriture
sans `Async`, une résolution de nom — et il le garde jusqu'à ce que le noyau
rende la main. Le pool grandit d'un ouvrier quand un job n'en trouve aucun libre
(`coro/offload/pool.rs`), et un ouvrier en surplus resté inactif se retire.

**Ce qui reste est le plafond** `OFFLOAD_POOL_MAX` : au-delà de ce nombre
d'appels bloquants que le noyau ne rend pas — autant d'`accept()` sans client —
le job suivant se met en file et n'est servi que lorsqu'un ouvrier se libère, ce
qui peut ne jamais arriver. `dnsResolveAsync` passe par la même file.

**Repro** : `OFFLOAD_POOL_MAX + 1` tâches, chacune sur son `ServerSocket` avec un
`accept()` bloquant et aucun client → la dernière n'est jamais servie.
**Garde qui manquerait** : un compteur d'occupation du pool exposé par le runtime,
lu par un sample après un délai borné — une file qui croît sans se vider plutôt
qu'un timeout indistinguable d'un blocage légitime. Un programme qui sert plus de
pairs bloquants que le plafond doit donner une tâche `…Async` à chaque connexion.

## §130 — Un `Thread` qu'on ne joint pas garde sa place de registre pour toujours 🟠

`class Thread` (`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle:54`)
est la **seule** classe stdlib à place de registre qui ne déclare pas son
`extern "C" fn __release(self) : void;` — les huit autres (mutex, canal,
`StringBuilder`, les flux fichiers…) le posent, et le commentaire qui les
accompagne dit d'où il vient : `drop_insertion` l'appelle à la mort de la
liaison. Sans lui, la place que `axle_thread_spawn` / `axle_thread_create` a
prise dans la table de tâches du fil n'est rendue par personne.

**Ce qui fuit, et ce qui ne fuit pas.** `axle_thread_await` (l'entrée Rust que
`Thread.join` du stdlib appelle) fait bien `map.remove(&handle)` sous le même
emprunt qui décide
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:186`) — un
`Thread` **joint** ne laisse rien. Ce qui fuit est le seul chemin que la doc de
la classe présente comme normal : « dropping the handle detaches the thread »
(`concurrent.axle:51`). Un `Thread` dont la liaison meurt sans `join()` garde son
`TaskEntry::Thread(ThreadHandle<ThreadOutcome>)`
(`crates/4-runtime/axle_runtime/src/concurrency/task/table.rs:74`) — donc le
`ThreadHandle`, et le slot — jusqu'à la fin du processus. Un programme qui
détache en boucle croît sans borne.

**Pourquoi rien n'est devenu rouge**, et c'est le nid du motif :
`tools/watchdogs/check_handle_release_is_compiler_owned.sh` tient exactement
cette règle — « a handle class declares `__release` » — mais il la restreint aux
classes `Closeable`, parce que son argument est celui du `Box` : la place d'une
classe à `close()` *est* l'adresse d'un `Box` Rust, et la rendre deux fois est un
double `free`. `Thread` ne ferme rien et sa place est une clé de table de tâches,
pas un `Box` — le gate a donc raison de l'ignorer, et c'est précisément pour ça
que la fuite est passée. Le mécanisme de `Thread` est le même que celui des huit
autres, la preuve qui le couvre ne l'est pas.

**Ce qui bloque la fermeture, et c'est là que l'entrée vaut.** Écrire `__release`
ne suffit pas : il n'y a **aucun symbole runtime à appeler**. La famille
`axle_thread_*` (`crates/0-base/axle_common/src/abi/symbol.rs:381-385`) porte
`THREAD_SPAWN` et `THREAD_CREATE`, pas d'abandon ; et le `handles::release::<T>`
générique des autres classes fait un `Box::from_raw`, qui sur une clé de table de
tâches est un comportement indéfini et non une libération. La fermeture demande
donc **un symbole de plus** (`THREAD_ABANDON` ou équivalent, la contrepartie de
`axle_thread_await` sans le `join()`) et son test de non-vacuité.

**Décision ouverte, et elle est utilisateur.** Le remède peut aussi être
l'acceptation explicite : la place d'un fil détaché est un fil qui tourne encore,
et le coût est borné par le nombre de fils détachés vivants. Ce qui n'est pas
défendable est l'état actuel — la doc promet le détachement, le code fait une
fuite ; l'un des deux ment.

**Garde qui le tiendrait fermé** : un sample qui détache N `Thread` et lit la
taille de la table de tâches du fil (ou, à défaut de porte de lecture, un
compteur d'entrées vivantes exposé par le runtime) — il doit rester borné. Sans
cette porte, la garde est celle de la classe entière. Les `thread_*.axle` de
`tests/samples/compile_pass/concurrency/` exercent la classe, mais aucun ne
détache sans joindre — la fuite reste donc hors de leur portée.

## §127 — L'entrée du programme : la conception est arrêtée, rien n'est construit 🟠

**Ce que S5 a reporté, et qui reste entier.** Le plan à tâches à pile fait de
`spawn` une pile et non un `pthread_create` (S2, livré) ; il lui manque la
pièce qui n'a de sens qu'au premier second fil OS, et cette entrée est la
sienne :

- **`axle_runtime_main`** — « l'entrée devient une tâche sur le fil du
  programme ». Aujourd'hui `main` s'exécute comme `main` : c'est le fil du
  programme, et il *est* le porteur parce qu'une frame non-tâche conduit en
  place (`concurrency/blocker/handoff.rs`, `may_run_in_place`).

**La conception a été arbitrée, et l'arbitrage est le contenu utile de cette
entrée.** Deux formes étaient en lice : **A**, le runtime définit l'entrée et
appelle le programme ; **B**, pas de symbole neuf — des porteurs créés
paresseusement, le fil du programme restant le porteur 0. **A tient, et B est
plus coûteuse qu'elle n'en a l'air.** La raison décisive n'est pas la taille,
c'est que **B réintroduit un symbole d'entrée de toute façon** : l'ABI d'une
tâche est `extern "C" fn(*mut u8) -> i64` tandis que `main` est `i32(void)` ;
poser `main` sur un porteur demande donc cette entrée sous un second symbole
adressable — exactement le renommage qu'A paie déjà.

**À rouvrir avant de construire A** : le pool de porteurs livré est la forme
**B** sans son coût — `carrier_registry::boot` démarre les porteurs
paresseusement au premier `spawn`, le fil qui boote devient le porteur 0, et
`main` reste une trame non-tâche qui conduit la boucle en place
(`concurrency/carrier/mod.rs`, « which is what leaves `main` a carrier without
the runtime taking the entry point over »). L'argument de l'arbitrage qui
citait un invariant de `blocker/mod.rs` (« une tâche reste sur le porteur qui
l'a mintée ») ne tient plus : une tâche migre une fois, avant d'avoir tourné,
vers un pair. Ce qu'A apporterait encore — `main` parquable comme une tâche —
est à justifier par un besoin mesuré, faute de quoi l'entrée se supprime.

**Le renommage n'est pas huit éditions mécaniques, et c'est ce qui trompe.**
`fn_name::MAIN` porte **deux rôles confondus**, et le change les sépare :

| Rôle | Site | Ce qu'il devient |
|---|---|---|
| Le **nom du symbole émis** | `hir_codegen/functions/declare.rs:80` — `let llvm_name = f.link_name.as_deref().unwrap_or(&f.name);` | `axle_runtime_main`, par le mécanisme `link_name` **qui existe déjà** |
| L'**identité** « c'est l'entrée du programme » | `HirFunction::is_program_entry()`, lu par `emit_body.rs:134,161`, `return_policy.rs:26,64`, `declare.rs:65` | inchangé : il teste `f.name`, que le renommage ne touche pas |

C'est ce qui rend A abordable : `declare.rs:80` retombe déjà sur `f.name`, donc
poser un `link_name` sur la fonction d'entrée renomme le symbole **sans qu'un
seul lecteur d'`is_program_entry()` bouge**. Les huit sites qui lisent le
littéral `"main"` ailleurs (`profile_map.rs`, `profile_dump.rs`,
`commands/profile.rs`, `axle_cli/tests/integration/emit.rs`, …) suivent ce
qu'ils cherchent — le symbole, ou l'identité — et aucun ne décide du layout.

**Le site douloureux, et c'est lui qui fixe le prix.** `post_link.rs:54`
(`if f.name() == fn_name::MAIN { continue; }`) garde `main` `External` **par
nom**, pendant que `link_visible_symbols` (`post_link.rs:180`) n'admet que les
`c_export` (`:184`), les définitions possédées par l'unité et l'état partagé.
Le symbole d'entrée n'est aucun des trois : internalisé, il est supprimé par
`globaldce`, et `libaxle_runtime.a` — **une autre unité de traduction**, la
couche Rust n'est pas repliée en bitcode (`axle_runtime/README.md:8`) — ne
trouve plus rien contre quoi résoudre son appel. Il faut donc une quatrième
catégorie dans `link_visible_symbols`, et le commentaire de `post_link.rs:54`
se réécrit dans le même commit (CONV-035 : un commentaire qui contredit le code
est un bug de l'un des deux).

**Réserve à lever avant d'écrire la première ligne** : `libaxle_runtime.a` est
liée à chaque binaire, mais le binaire d'un **consommateur C** de la stdlib
(le cas `c_export`) attend un `main` de la plateforme. Une entrée définie par le
runtime doit donc rester compatible avec ce chemin, ou le chemin doit être
déclaré hors périmètre dans le même commit.

**Sortie prévue** : S8 ne la supprime pas — elle survit à la mort d'`async fn`.
Cette entrée se **supprime** quand `axle_runtime_main` est posé, pas avant.

#### 230. La boucle `for … of` n'exprime pas ce que `while` couvre encore

Toutes les formes de `for` observées dans le corpus se réduisent à
`for (v of 0..n)` / `for (v of 0..x.y)`. Manquent : un pas
(`for (i of 0..n step 2)`), la descente (`for (i of n..0)` ou `.rev()`),
l'itération d'un tableau (`for (v of arr)`) et son index
(`for ((i, v) of arr.enumerate())`). Tant que ces cas ne sont pas couverts, le
code contourne par l'incrément manuel (`x = x + 1`, dont les `i = i + 1` en fin
de `while`) et par le `while` à deux compteurs — la moitié des boucles.

Rien ne bloque techniquement : c'est une **décision de surface** (la grammaire
du `for`) avant d'être un chantier. Le `for` classique (`for (…;;)`) couvre déjà
un pas arbitraire ; ce qui manque est la forme `of`. À trancher avec la question
de syntaxe `for` vs `while` (mot-clé `of`, parenthèses) que §15.5 laisse ouverte.

#### 231. Aucune coercition élargissante implicite

`i32 → i64` et `i32 → f64` sont sans perte, et représentent l'essentiel des
~1 600 casts du corpus : `(w as i64) * (h as i64)` paie trois casts pour une
multiplication. Le mécanisme existe déjà — `i8` / `i16` s'élargissent vers `i32`
dans la concaténation de chaînes, via `CastKind::IntWidening` ; ce qui manque
est de l'admettre en position arithmétique et d'affectation.

Distinct de `§5.7`, qui traite le **relâchement** de `Return` / `CallArgument`
(`i64 → i32` silencieux, direction non sûre) : ici il s'agit de la direction sûre,
et d'une décision de surface (règles d'assignabilité et de coercition
d'opérandes) — pas d'un correctif de site. À trancher avec `§5.7`, dont la
conclusion (« accepter le flou ou migrer le stdlib ») vaut pour les deux.

#### 232. Moteur d'annotations unifié (`axle_attr`) — conception non construite, jamais prise

Trois mécanismes disjoints transportent le même concept — *un fait nommé attaché
à une déclaration* : (A) les annotations de surface (`@derive` désucré depuis une
table, `@link_name` reconnu par comparaison de chaîne, `@vectorize` / `@unroll`
portés par un enum recopié couche par couche) ; (B) les faits compilateur
(~40 champs sur `HirFunction`, câblés à la main) ; (C) les annotations de champ /
de classe — inexistantes. Aucune colonne ne partage une ligne de code avec les
autres : ni type commun « annotation résolue », ni registre qui sache où un nom
s'applique, quels arguments il accepte, qui le traite.

Un premier socle a été posé sous une **autre forme** que le plan
(`axle_sema_kernel::annotation` + la table des sept annotations en sema), ce qui
ferme trois de ses constats ; mais rien n'est porté sur le HIR (`AttrSet`),
`@vectorize` / `@unroll` restent hors du moteur, et `@target` / `@upsert` /
`@derive` y sont en forme `Free`.

**Ce qui le débloque est une décision de langage, pas de consolidation** :
réflexion (`std::reflect`), ORM (`@Entity`), une surface de champ annotée. Les
quatre annotations existantes marchent aujourd'hui — mal, mais elles marchent —
donc rien n'oblige un moteur sinon ce qu'il ouvre. Le préalable déjà posé est la
table d'ordonnancement des analyses (`hir_analyses/schedule.rs`) : le plan ne
doit **pas** re-proposer un ordonnanceur, il doit se raccorder à ce qui existe
(`verdict` / `Stamped`, la porte `read/` de codegen). Reprendre = trancher
d'abord la surface utilisateur.

#### 251. Aucun label de boucle 🟢

`StatementKind::Break` / `Continue` ne portent pas de label
(`crates/0-base/axle_ast/src/statement.rs:104`), et la doc l'énonce sans le
déplorer (« nested loops are swallowed by the inner-most »). Sortir d'une double
boucle s'écrit donc avec un booléen sentinelle relu en tête de boucle externe, ou
en extrayant une fonction — deux formes que le corpus réel emploie.

**Ce qui le bloque** : rien. Un champ dans les deux nœuds AST, un dans le HIR
(ciblage du `BreakStmt` / `ContinueStmt`), un label LLVM par boucle étiquetée.
C'est le plus petit chantier de langage identifié dans ce ledger.

**Garde** : un `compile_pass` à deux boucles imbriquées sortant par
`break outer;`, plus un `compile_fail` sur un label qui ne nomme aucune boucle
enclavante.

#### 252. Un mot réservé est réservé partout, et le diagnostic ne le dit pas 🟢

`KEYWORDS` (`crates/1-frontend/axle_lexer/src/keywords.rs`) est une liste **plate**,
et elle contient `type`, `of`, `malloc`, `free`, `drop`, `super`. Trois d'entre eux
ne sont significatifs que dans **un** contexte : `of` n'a de sens que dans
`for (x of xs)`, et `malloc` / `free` ne sont pas des mots-clés du langage mais des
**builtins** atteints par résolution.

Le refus se paie deux fois — un nom impossible (`BytePool::free()`,
`BitmapFont::of(face)`, tout champ nommé `type`) et un message qui **pointe le nom
sans dire qu'il est pris**, ce qui envoie l'auteur chercher une faute de frappe là
où il y a une collision.

**Pour le fermer** : un diagnostic qui nomme le mot réservé ; un `of` **contextuel**
(seul le parseur d'en-tête de `for` le reconnaît) ; `malloc` / `free` rendus à
l'identifiant, leur appel restant résolu comme builtin — à trancher, parce que la
résolution d'un nom libre contre un builtin n'est pas la même chose qu'un mot-clé.

**Garde** : un `compile_fail` par mot, dont le message le nomme, et un
`compile_pass` qui déclare une méthode `free` sur une classe utilisateur.

#### 253. Aucun paramètre par défaut 🟡

`Parameter` porte `{ name, param_type, ownership, span, noalias }` — **aucun champ
de valeur par défaut**, et le parser n'a aucune branche pour en lire un
(`crates/0-base/axle_ast/src/declaration/function.rs:176`). La stdlib entière
compense par des **familles de noms** — `appendI32` / `appendI64` / `appendF64` /
`appendBool`, `substring` / `substringFrom`, `nextLine` / `nextI32` / `nextI64` —
et le consommateur par le motif *options record*, qui est bon mais **imposé** :
sans défaut de paramètre, une classe qui veut un second chemin de construction
passe par une `static fn` — la surcharge de **constructeur**, elle, est livrée.

**Ce qui le bloque** : rien de structurel. Le champ est à ajouter à `Parameter`,
la règle de remplissage est celle qui existe déjà pour les défauts de `struct`
(**expression constante**, E0760), et les arguments nommés (E0745) fournissent
déjà la liaison argument → paramètre. Le point à trancher est l'**ordre
d'évaluation** quand un défaut suit un argument nommé.

**Garde** : un `compile_pass` sur `fn f(x : i32, scale : f64 = 1.0)` appelé des
trois façons (positionnel complet, tronqué, nommé), et un `compile_fail` sur un
défaut non constant, aligné sur E0760.

#### 254. Aucune découverte automatique des modules 🟢

Un crate doit **lister chacun de ses modules** pour qu'ils soient compilés. Le
corpus réel le fait à la main, et l'oubli d'une ligne est une erreur silencieuse :
le fichier existe, n'est pas compilé, et rien ne le dit. Aucune page ne promet
l'inverse, mais rien n'avertit non plus.

**Pour le fermer** : tout `.axle` sous `src/` — et sous les répertoires du port
actif — fait partie du crate ; le fichier racine ne déclare plus que les
réexports. Le système de ports sait déjà **quelle** racine est active
(`axle.toml`), donc le reste est une énumération de répertoire.

**Garde** : un projet à trois modules dont le fichier racine n'en nomme aucun
compile et atteint le troisième ; plus le cas refusé (deux fichiers du même
répertoire déclarant le même nom de module).

#### 257. Un wrap d'exception perd la cause, et rien ne convertit à la propagation

Les deux gestes qui font vivre un modèle d'erreurs au quotidien manquent, et ils
se cumulent.

**1. Aucun chaînage.** `Exception` n'a que `message` : `cause` n'existe ni dans
la hiérarchie (`axle/lang/lang.axle`, `axle_runtime/axle/`) ni dans le runtime.
L'idiome de wrap documenté est donc une perte volontaire
(`docs/src/errors/error-handling.md` : *« the original `IOException` is not
reachable from the wrapper — carry its message in the new one »*) :

```axle
catch e : IOException {
    throw ConfigParseException(0, "io error: " + e.message);
}
```

**2. Aucune conversion à la propagation.** `?` n'est pas effacé *vers* une
conversion : l'obligation est portée par l'appartenance à l'ensemble, donc
passer d'un `! Io` à un `! App` exige un `try`/`catch` **par frontière** :

```axle
fn read(p : string) : string ! Io { … }
fn f(p : string) : string ! App { return read(p); }
```

→ `E0005: call to read may raise Io, which is neither caught nor declared…`
(mesuré). La forme la plus courte qui existe est d'une ligne —
`return read(p) catch e { throw App(1, "io: " + e.message); };` (mesurée) — mais
elle **remplace** au lieu de convertir, donc elle paie la perte du point 1.

**Ce que ça bloque, et c'est le vrai sujet.** Sans conversion, la seule façon de
ne pas énumérer une erreur jusqu'en haut est d'**élargir** la signature. Les deux
soupapes existent et fonctionnent (mesurées) : `! Exception`, et
`! RuntimeException` qui couvre les neuf classes de la famille d'un seul nom —
mais aucune n'est écrite dans les pages publiques. Un langage dont le modèle
existe pour porter le type de l'échec finit donc par récompenser `! Exception`,
qui le détruit : la perte est dans la signature (le `catch` en aval garde le
type — mesuré), mais c'est la signature qui documente.

**Pour le fermer** : un champ `cause : Exception | null` sur `Exception`, posé
par le constructeur (`super(message, cause)`), **et** une règle de sema qui
signale un `catch` construisant une exception **sans** y passer `e` — sans quoi
un wrap qui transporte le contexte et un wrap qui le détruit restent
indistinguables. La conversion à la propagation (`?` + quelque chose comme
`From`) vient **après** la détection d'ambiguïté de surcharge (§5.12), et c'est
le même préalable que §77.

**Corollaire indépendant, à prendre dans le même lot** : `panicMsg` est
`: void`, et la langue n'a pas de type `Never`, donc une assertion d'invariant ne
peut pas tenir une position de valeur (`let v = ok() catch e { panicMsg(…) };`
est refusé, et un bras de `match` doit fabriquer une valeur bidon).

**Garde** : un `compile_pass` qui wrap et relit la cause sur trois niveaux ; un
`compile_fail` sur un `catch` qui construit sans transmettre `e`.

#### 263. L'échec doit voyager dans le flot de valeurs, plus dans un état par thread 🟠

Le transport en valeur est en place (tag dans le retour, `{ ptr, class id }` dans
un enregistrement qu'appartient à l'appelant, plus d'appel runtime sur ce chemin,
et un `try` qui ne relance rien n'a plus de queue de relance). Ce qui reste, et
qui garde `axle_has_exception` vivant — 99 à 148 appels dans voxel-axle de O1 à
O3, mesurés :

- **Les appelés qui ne peuvent pas porter le tag** : la stdlib (le blob
  bitcode est compilé depuis *son* programme, donc sans le `address_taken` d'un
  binaire ; `has_internal_linkage` le tient hors du transport), ses natifs
  `#[axle_native]` (`process_argAt`, `stringToI64`… dont la signature C ne porte
  pas de tag), les constructeurs, les destructeurs, `await` / `join` / `spawn`,
  les lignes de dispatch et les valeurs de fonction. Chacun garde la sonde de la
  slot ; le passage d'un transport à l'autre se fait à deux endroits
  (`emit_failure_exit`, `FailureSource`).
- **Le tag est un bit.** Le `switch` sur un tag dense n'est pas fait : un `throw e`
  d'une variable attrapée ne connaît pas sa classe statiquement, donc le
  gestionnaire se choisit par l'identifiant de classe que porte l'enregistrement.
  LLVM transforme la chaîne d'`icmp` en `switch` de lui-même.
- **La frontière C n'abandonne pas encore** : une exception Axle peut traverser une
  frame C et laisser les nettoyages des frames franchies. Non commencé.
- **Les porteurs dynamiques** : l'enregistrement d'une frame de coroutine est un
  `alloca` de la fonction de reprise ; il ne survit pas à une suspension. Le jour
  où un payload devra être tenu à travers un `await`, il lui faut un champ de la
  frame. Non commencé.
- **`await` ou `spawn` dans un `try` force `Possible`** : leur échappée est « sans
  nom », qu'aucune clause ne couvre. Nommer l'ensemble déclaré de l'appelé
  attendu rendrait la queue de relance supprimable là où le code asynchrone en a
  le plus besoin.

**Garde** : par étape, un échantillon qui **compile et s'exécute** — un désaccord
de convention ne se voit pas dans l'IR, il se voit en crash.

---

#### 292. Aucune constante associée à un type

Le langage n'a **aucune constante associée à un type**. Les bornes d'un primitif ne
s'écrivent ni où elles appartiennent (`i32::MIN`), ni comme méthode d'une valeur, donc
`axle/numeric/math.axle` livre `i32Min()` / `i32Max()` / `f64PositiveInfinity()` /
`f64NotANumber()`, et les maxima non signés n'ont **aucun** nom — ils s'écrivent
`4294967295` ou `~(0 as u32)` (même cause racine que la moitié « constantes nommées »
de §20).

`::` atteint **déjà** un membre statique (`Color::Red`, `Account::MAX_OVERDRAFT`,
`Async::sleep`). Ce qui manque est la résolution d'un nom sur un **type primitif** — un
chantier de résolution de noms, pas de grammaire.

**Repro** : `let m : i32 = i32::MIN;` échoue ; `math::i32Min()` existe
(`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`, `fn i32Min() : i32`).

**Ce que ça ferme** : une dizaine de fonctions libres du stdlib, et l'écriture des bornes
non signées de §20.

**Garde** : un `compile_pass` sur `i32::MIN` / `u32::MAX` / `f64::NAN`, et les fonctions
libres correspondantes retirées dans le même lot.

---

#### 293. `mut` sur un paramètre porte deux sens

`mut` gouverne deux canaux distincts : la mutabilité du **binding** (`let mut n = 0;`)
et la réassignabilité d'un **paramètre** (`fn f(mut x : Point)` / `fn m(mut self)`). Le
cas piégeux est documenté comme tel : `lower_param` stampe `Mutable` sur **tous** les
paramètres, donc `fn f(x : i32) { x = 7; }` compile alors que `let x = 0; x = 7;` est
**E0004** — deux `x` identiques à l'écriture, deux sémantiques opposées, à une ligne
d'écart.

Deux issues, à trancher : renommer le préfixe de propriété (le mot `mut` redevient la
seule mutabilité du binding), ou rendre un paramètre non réassignable comme un `let`
(ce qui a un coût : `args[i] = …` sur un paramètre devient illégal).

**Repro** : `fn f(x : i32) { x = 7; }` compile ; `let x = 0; x = 7;` est E0004.

**Garde** : la décision fixée par un `compile_pass` et un `compile_fail` qui l'encodent.

---

#### 294. Le défaut de visibilité d'un membre de `class` est la classe, pas le fichier

L'échelle `(rien) → pub(derived) → pub(file) → pub(crate) → pub` est bien conçue, mais
le défaut d'un membre de `class` est **la classe**, là où celui d'un `struct` est **le
fichier**. Dans une bibliothèque découpée en modules, l'unité de travail est le fichier,
donc presque chaque membre porte un marqueur explicite : smalt écrit **586 restrictions
explicites** (491 `pub(crate)` + 95 `pub(file)`) sur 1 544 marqueurs de visibilité.

Le raisonnement du `struct` (« un struct *est* son état, le cacher du fichier qui l'a
écrit rendrait le littéral inécrivable ») vaut aussi pour une méthode de classe. La
proposition est un **revirement** : défaut au fichier pour les deux formes, `pub(derived)`
reste la règle fine, et « privé à la classe » devient un mot explicite. C'est une
rupture — à mettre dans un lot, pas à faire seule.

**Repro** : compter les `pub(crate)` d'un crate à plusieurs modules ; `class C { fn f(self)
{} }` est privé à `C` alors que `struct S { f : i32 }` est visible dans tout le fichier.

**Garde** : un `compile_pass` qui atteint `C.f` depuis un autre fichier du même crate
sans marqueur.

---

#### 295. Un littéral de tableau ne décaye pas en position d'argument

`takes([1, 2, 3])` est **E0001** alors que `let t : i32[] = [1, 2, 3]; takes(t);`
compile. Le littéral a un type `T[N]` et le paramètre veut un `T[]` : c'est une
coercition de **décrayage** que le compilateur fait déjà partout ailleurs (au `let`, au
`return`). smalt a dû republier ses tables de glyphes comme **fonctions** pour contourner
le trou (LIMITATIONS §2.15).

**Repro** : `fn takes(a : i32[]) : void {} fn main() : i32 { takes([1, 2, 3]); return 0; }`
→ E0001.

**Garde** : un `compile_pass` qui passe un littéral là où un `T[]` est attendu, et un
`compile_fail` qui garde le refus d'un littéral vers un `T[N]` de taille différente.

---

#### 296. L'initialiseur d'un `static` refuse une constante nommée

L'initialiseur d'un champ `static` doit être un littéral (« un littéral, éventuellement
négatif ») : une constante nommée y est **E0720**, alors que l'expression est évaluée à
la compilation et que c'est exactement le cas d'usage d'un `static` de classe. smalt s'y
est cassé les dents deux fois (LIMITATIONS §2.16).

**Repro** :

```axle
const FIGURE_BYTES : i32 = 32;
class Scratch {
    pub(file) static HEADROOM : i32 = FIGURE_BYTES;   // E0720
}
```

**Pour le fermer** : étendre la liste des initialiseurs acceptés à toute expression
const-évaluable — la même question de périmètre que §73 (`static_assert`) pose à
`int_eval`, et les deux se répondent ensemble.

**Garde** : un `compile_pass` sur l'initialiseur ci-dessus, un `compile_fail` sur un
initialiseur non constant.

---

#### 297. `drop()` nomme le destructeur par le mot de Rust pour « libérer »

`drop()` est un **destructeur utilisateur** : le compilateur synthétise déjà le nettoyage
par champ, et le corps de `drop()` tourne **avant**. Un développeur venu de Rust lit
`drop()` comme « je libère » — ce qui est faux, et dangereux s'il libère à la main ce que
le compilateur libérera aussi.

`constructor` / `destructor` se répondraient et aligneraient le vocabulaire. C'est une
**rupture** de surface (tout le corpus, `tests/samples` compris), donc à faire dans un
lot avec les autres renommages, précédée d'un choix : `destructor`, `destroy()` ou
`finalize()`.

**Repro** : `drop` est dans la liste plate de
`crates/1-frontend/axle_lexer/src/keywords.rs` ; une classe déclare `drop()` pour son
destructeur.

**Garde** : un `compile_pass` sur la nouvelle orthographe et un `compile_fail` sur
l'ancienne, une fois la rupture faite.

---

#### 298. `@upsert` : cinq rôles publics pour une sonde d'idiome

Une optimisation d'idiome (fusionner `getOrDefault` + `put` en une seule sonde de table)
a exigé que le conteneur **déclare cinq rôles** dans sa surface
(`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` : `insert`, `lookup`,
`probe`, `slot_read`, `slot_write`), et le contrat public porte **trois affirmations « sur
parole de l'auteur »** — « `probe` nomme la case que `lookup` aurait lue », « `lookup` /
`probe` ne mutent rien d'observable », « `slot_write` écrit une case occupée » — que rien
ne vérifie. Le gain est une performance, pas une ergonomie : `m.getOrDefault(k, 0)` +
`m.put(k, c + 1)` s'écrit **exactement pareil** avec ou sans.

Trois issues, par ordre de préférence : reconnaître l'idiome **par forme** (comme
`realloc_idiom` replie `alloc; copy; free; publish` sans annotation) ; réserver
l'annotation au stdlib comme `@wait` (refusé dans un programme par E0011) ; ou la garder
en retirant du contrat public les trois affirmations non vérifiées.

**Repro** :
`tests/samples/compile_pass/collections/upsert_fusion_answers_the_same.axle` — une classe
**utilisateur** y déclare les cinq rôles.

**Garde** : si la reconnaissance par forme est retenue, un échantillon qui fusionne la
sonde **sans** les annotations et rend le même résultat.

---

#### 299. La nomenclature des modules du stdlib : bégaiement et fourre-tout

Deux défauts de surface de même famille, mais de mécanismes différents.

**Le bégaiement.** Le module est déjà dans le chemin, et chaque nom le répète :
`json::jsonValidate`, `csv::csvField`, `uuid::uuidV4`, `version::versionCompare`,
`url::urlScheme`, `hashString` / `hashI64`. Le `module::` dit déjà d'où vient le nom ;
le répéter **dans** le nom n'ajoute rien et allonge chaque appel.

**Le fourre-tout.** `std::text` porte `regex`, `csv`, `json`, `encoding`, `escape`,
`uuid`, `url`, `version`, `hashing`, `checksum`, `boxing`, `text` — neuf sujets sans
rapport sous un mot qui veut dire « chaîne de caractères ».

Les deux gestes n'ont pas le même coût : renommer le **stem** change les symboles, donc
c'est une **rupture** à faire dans un lot avec des alias ; **déplacer** un module entre
groupes ne casse **aucun** symbole (le mangling est clé sur le stem, pas sur le groupe)
et peut se faire par petits morceaux.

**Repro** : `git grep -n "fn jsonValidate\|fn csvField\|fn uuidV4"` sous
`crates/5-stdlib/axle_stdlib/axle/`.

**Garde** : pour le déplacement, un échantillon inchangé qui compile après le
déménagement d'un module ; pour le renommage, le stem ancien et son alias coexistant dans
le même build.

---

#### 300. `Thread` absent du prélude

Le prélude rend `Future` visible partout (un type du compilateur, minté par `spawn` et par
un `async fn`) mais pas `Thread` : les deux moitiés du même modèle de concurrence suivent
donc deux règles, et chaque fichier qui joint un thread écrit
`use std::concurrent::Thread;`.

**Repro** : `crates/5-stdlib/axle_stdlib/axle/prelude.toml` — `Thread` doit être importé ;
`tests/programs/smalt` le nomme fichier par fichier.

**Le contre-argument est déjà tranché ailleurs** : `sqrt` / `round` / `pow` / `seed` /
`sin` restent hors du prélude **parce qu'un programme est en droit de les définir** — il
ne vaut pas pour `Thread`, dont le nom n'entre en collision avec aucun nom courant. Le
prix d'un nom de prélude masqué par une crate est connu et suivi (§284) : c'est un coût,
pas un blocage.

**Garde** : un `compile_pass` qui écrit `Thread` sans `use`, et la ligne ajoutée à
`prelude.toml`.

---

#### 301. Les familles d'erreurs « proches du bug » exigent une déclaration

La non-silence est **totale** : `xs.removeAt(i)`, `s.substring(0, 1)`, `argAt`
déclarent `IndexOutOfBoundsException`, donc chaque site d'appel paie un
`! IndexOutOfBoundsException` ou un `try` pour une erreur qui **ne peut pas arriver dans
un programme correct**. C'est la taxe la plus fréquente du langage, et elle porte sur un
bug du programmeur, pas sur une condition.

La proposition est de distinguer **le type d'erreur**, non la classe d'origine :
`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`,
`ClassCastException` ne demandent pas de déclaration ; `IOException` / `ParseException` /
`TimeoutException` / les exceptions utilisateur la gardent. C'est la distinction Java
*checked / unchecked*, posée sur le type — plus simple et plus prévisible.

**Ce qui le bloque** : rien de mécanique — c'est une **décision** qui change la sémantique
de tout programme. Le premier pas, gratuit, est le P2 de §257 : documenter les deux
soupapes (`! RuntimeException` couvre la famille, `! Exception` à une frontière).

**Repro** : `fn f(xs : ArrayList<i32>) : i32 { return xs.removeAt(0); }` → E0005.

**Garde** : un `compile_pass` sur un `removeAt` sans `!`, et un `compile_fail` qui garde
la déclaration obligatoire pour `IOException`.

---

#### 302. Ergonomie de surface : les propositions de la seconde revue

Une seconde revue, indépendante, a relevé sept propositions presque gratuites par rapport
à leur effet, que la première reprend en bloc. Aucune n'est un chantier : ce sont des
décisions de grammaire et de résolution, chacune avec son repro.

| # | Proposition | Effet | Repro |
|---|---|---|---|
| 1 | **Membre implicite `.Variant`** quand le type attendu est connu (`match e.kind { .Quit => … }`) | retire le bruit `Enum::` d'un fichier entier | `match e.kind { .Quit => … }` est une erreur de parse |
| 2 | **`fn main() ! E`** (affiche l'erreur, sort avec 1) | supprime le wrapper `main → try { return run(); } catch …` répété dans chaque exemple | `fn main() ! E` est refusé |
| 3 | **Inférence depuis la cible** (`let l : ArrayList<i32> = new ArrayList();`) | la ligne la plus répétée de la doc | `new ArrayList()` sans argument de type est E0001 |
| 4 | **Littéraux de collection** (`[a, b, c]` → `ArrayList<T>` / `HashMap<K,V>`) | le motif `new` + trois `add` disparaît | `let l : ArrayList<i32> = [1, 2, 3];` échoue |
| 5 | **`using`** (TS 5.2) : `using f = open(p);` | retire des paires `let` / `defer` ; E0511 l'accepte comme preuve | `using` ne parse pas |
| 6 | **`! A \| B`** au lieu de `! A, B` | aligne le séparateur sur `T \| null` et `catch e : A \| B` | `fn f() : i32 ! A \| B` ne parse pas |
| 7 | **Dédup des déclarations `extern "C"`** | supprime les symboles suffixés (`malloc.1`) | deux `extern "C"` du même nom dans un crate |

Deux propositions de la même liste sont **déjà au ledger** et ne sont pas dupliquées :
les paramètres par défaut (§253) et la découverte automatique des modules (§254).

**Garde** : un `compile_pass` par proposition retenue, un `compile_fail` pour la forme
refusée.

