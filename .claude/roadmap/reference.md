# Référence 📌

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Pas du travail à faire : contexte, conventions, invariants, checklists, références rapides.*

Chaque ligne d'invariant, de tripwire ou de checklist a été confrontée au code à la
date de cette revue : les noms, chemins et constantes cités existent, sauf les
passages marqués **à reconfirmer**, dont le nom ou le chemin n'a pas été retrouvé.
Les numéros sont conservés ; une entrée n'en change pas.

| n | sujet | zone |
|---|---|---|
| 1 | Contexte et règles de base | pipeline HIR, contrats durs, sources de l'API |
| 11.1 | Conventions consolidées | exceptions, nommage, handles, ABI de levée |
| 11.3 | Décisions d'API ouvertes | surface stdlib (`T?`, `Result`, `malloc`, `floorToInt`) |
| 12 | Checklist de reprise | build, tests, clippy, smoke test |
| 13 | Invariants à préserver | HIR, stdlib, builtins, visiteurs, samples |
| 14 | Tripwires | binaires périmés, sérialisation, natifs, passes HIR |
| 0.2 | Reliquat de session | query system (P4), fuzz |
| Helpers | Fabriques de handles et d'exceptions | `axle_stdlib` native, `axle_runtime` marshal |
| Hiérarchie | Arbre des exceptions | `lang.axle` de la stdlib |
| Sprint-11 | Dette différée et ouverte | codegen, sema, runtime |
| 0.06 | Hypothèses latentes, saines aujourd'hui | codegen, runtime, sema |
| Mécanismes décidés | Ce qu'on ne rouvre pas | sema, codegen, kernels |

---

### 1. Context & ground rules

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. Architecture and layering rules (R-01…R-09)
live in `.claude/docs/overview/pipeline.md` +
`.claude/docs/overview/crate-layout.md`.

Hard contracts that must not regress:

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **Errors sorted deterministically.** `analyze_with_opts` returns
  errors sorted by `(span.start, code)` (`crates/2-sema/axle_sema/src/hir_builder/pipeline/support.rs`).
- **the cross-pass invariants suite passes** —
  `crates/2-sema/axle_sema/tests/invariants.rs`; it locks the pass ordering
  end to end, so a reordered pass reddens it rather than a page.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/5-stdlib/axle_stdlib/axle/<group>/*.axle`
+ `crates/4-runtime/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

#### 11.1 Conventions consolidées (rappel)

- Pas de factory `xxxNew` — `new ArrayList<i32>()` direct via le ctor
  synthétique routé vers `__axle_stdlib_<mod>_<Class>_new`.
- Dispatch static-style : `Class.method(args)` desugared en
  `(new Class()).method(args)` par sema.
- Handle classes : un champ `handle : i64`. Pas de champ d'état
  autre que le handle.
- Exception classes : la racine `Exception`
  (`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle`, racine à reconfirmer) porte `message : string`, son
  constructeur et `getMessage()` ; chaque sous-classe est un corps vide
  qui n'ajoute ni champ ni méthode.
- Throwing ABI : pas de paramètre de sortie. Une fonction qui lève laisse
  l'exception dans un emplacement thread-local du runtime, et l'appelant
  émet un poll `axle_has_exception()` après chaque appel qu'il ne sait
  pas non-lançant. Le détail est dans
  [`../docs/codegen/lowering/exceptions.md`](../docs/codegen/lowering/exceptions.md).
- Naming : `handle`, `max` (pas `maximum`), `removeAt(i)` sur
  lists, `remove(arg)` sur sets/maps, `from(s)` pour les
  factories string (`of` reserved).
- Sema enforcement : `throw X(...)` requires `X` descendant
  de `Exception`. In user code every thrown / propagated exception —
  checked *or* unchecked — must be declared in the enclosing `! E`
  return set or caught (E0005, total non-silence); stdlib code is
  lenient. The error set lives in the return type (`: R ! E1, E2`);
  there is no `throws` keyword.

#### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 2 | Optional vs `T?` ? | Coexistence. `T?` favori pour signatures ; `Optional<T>` pour pipelines fonctionnels une fois les lambdas dispo. |
| 3 | `Result<T, E>` ? | Pas urgent. Le set d'erreurs `! E` couvre la majorité. |
| 4 | Boxing wrappers ? | Attendre overload resolution FFI. |
| 5 | `BigInteger` / `BigDecimal` ? | Hors scope tant que primitifs 64-bit suffisent. Dépendance `num` côté FFI si demandé. |
| 6 | `malloc` / `free` sont des mots-clés qui ne décrivent pas ce qu'ils font | `malloc<T>(n)` rend un tableau **borné et possédé** (`HirExprKind::MallocArray`), pas un bloc brut ; et parce que les deux noms sont réservés, la vraie liaison libc doit s'appeler `libc_malloc` / `libc_free` (`docs/src/interop/ffi.md`). Trois issues : garder (rupture nulle, le mot-clé continue de mentir) · ajouter `new T[n]` comme orthographe canonique et déprécier `malloc` · renommer sec (rupture sur tout le corpus, `tests/samples` compris). |
| 7 | `floorToInt` / `truncToInt` / `ceilToInt` rendent `i64` | Cohérent entre eux et documenté (`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`), mais le choix n'est justifié nulle part, et un appelant qui veut un `i32` écrit un `as i32` à chaque site. Trois issues : ajouter `floorToI32` à côté (aucune rupture) · changer le type de retour (**rupture silencieuse** : le code existant compile encore et tronque) · `floor() : f64` plus un cast explicite unique. |

### 12. Resumption checklist

- [ ] `cargo test --workspace` green, including the cross-pass
      invariants in `crates/2-sema/axle_sema/tests/invariants.rs` and the
      visitor post-order regression in
      `crates/0-base/axle_hir/src/visitor/mod.rs`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.

---

### 13. Invariants to preserve

- **HIR is the only codegen path.**
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation.
- **Builtin registry is centralised.** `axle_hir::builtins`
  (`axle_hir/src/tables/builtins/table.rs`) — one declarative `BuiltinSpec`
  per builtin (name, arity, return type, memory/ownership effect) — is
  the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/2-sema/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are not reserved keywords.
- **Errors sorted deterministically.**
- **The cross-pass invariants suite passes.**

---

### 14. Tripwires

For any pass touching HIR / stdlib / runtime :

0. **Deux binaires périmés mentent silencieusement sur ton changement.**
   - Le serveur MCP lance `target/release/axle-mcp.exe` et linke le
     compilateur *in-process*. `cargo build -p axle_mcp` construit le
     **debug** et affiche « Finished » : le serveur continue de répondre
     avec l'ancien compilateur, sans le moindre avertissement. Rebuild
     `--release`, `axle_restart`, reconnecter. Le rebuild échoue en
     `os error 5` tant que le process tient l'exe → sortir le serveur
     d'abord. Signe : l'IR émis contient un symbole que l'arbre a
     supprimé.
   - `target/debug/deps/axle_runtime.lib` est cherché **avant**
     `target/debug/` (le binaire de test vit dans `deps/`). Une copie
     orpheline y fait linker `cargo test -p axle_cli --test integration`
     contre un runtime périmé, et `cargo build -p axle_runtime` ne la
     rafraîchit pas. La supprimer.

   Recoupe toujours avec `cargo run -p axle_cli -- build f.axle
   --emit={hir,llvm}`, qui utilise le code fraîchement compilé.

1. **HIR sérialisable inchangé pour `stdlib_meta.bin`** — nouveaux
   champs doivent être `#[serde(default)]` quand le type dérive
   Serialize/Deserialize.
2. **`#[axle_native]` proc-macro** ne touche pas aux types/return ;
   les helpers `with_or_*` doivent rester *appelables* depuis du
   code annoté `#[no_mangle] pub extern "C"`.
3. **`MethodId.0` indexe directement `HirTypeDef::Class.methods`**
   — tout split du dispatch table doit préserver l'ordre.
4. **`escape::promote_stack_allocations` rewrite `HirExprKind`** —
   si on enrichit `HirExpr`, le promoter doit copier les champs
   metadata.
5. **`HirVisitMut` est exhaustif** — ajouter un champ à une
   variante casse les walkers ; c'est le bon comportement, mais
   il faut accepter que la phase mette N walkers à jour.
6. **Tests de codegen synthétisent souvent des `HirFunction` sans
   passer par sema** — les helpers d'analyse doivent rester
   *pure-fn-callable*.
7. **`build.rs` du stdlib panique sur la moindre divergence FFI**
   — la migration des shims ne peut pas casser le mangling.
8. **Pas de `panic!` / `unwrap` hors tests** (CLAUDE.md) — tout
   helper introduit retourne `Result` ou `Option`.
9. **Decision log — `spawn` argument shapes.** `spawn fn(args)`
   (free function), `spawn obj.method(args)` (method receiver
   captured in the thunk) and `spawn new Class(args)` (the ctor runs
   inside the thunk) sont les shapes supportées.
   `spawn builtin(args)` contre un builtin Axle comme `println`
   est **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

**Patterns to keep watching across future audits**

10. **`.expect()` in prod code** — an `.expect(msg)` is admissible only
    when `msg` states the invariant that makes the panic unreachable
    (CONV-022). `axle_internal_lint`'s `no-panic-family` rejects the empty message;
    the quality of a non-empty one is a review call, not a grep.
11. **Silent `_ => { ... }` fallback in HIR visitors** — escape
    collector, termination walker, ownership walker all used to
    leak this shape. New visitors must be exhaustive ; let the
    compiler flag missing arms.
12. **Return code ignored on `RuntimeCall`** — `refcount_dec`
    was the original offender (closed in G-02). Audit any new
    runtime shim with a non-void return.
13. **Documentation lying about Drop / free** — `AxleString`'s
    doc claimed it freed via `Drop` for years before G-01
    wired the actual scope-exit emission. Cross-check every
    ownership doc against `git grep`.
14. **Thread-local zeroed placeholders** — C-04's exception
    payload was the source. Any new thread-local `UnsafeCell`
    placeholder deserves a payload-class-specific check.

---

### 0.2 — Reliquat de session (ordre de reprise)

- **P4 — query system** : le cache d'artefact entier existe
  (`axle_cli::build_cache`, `.axle-cache/`), pas la couche de requêtes.
  Stage 0 = scaffold `crates/axle_db` (absent de `crates/` à la revue ; Query/Db/MemoryCache + détection
  de cycles), puis Stage 1 (TokenizeQ / ParseModuleQ derrière
  `AXLE_DB_DISABLED=1`). Ce qui reste à cacher est listé en §15.2 ; le
  plan détaillé est dans `.claude/audit/design/tooling/INCREMENTAL_BUILD_18_05_2026.md`.
- **Fuzz généreurs H2/H3** (`ast_gen`/`hir_gen`) : l'oracle d'invariants
  est en place, les générateurs typés non — M-L chacun. Même item que le
  premier point de [`tooling.md`](tooling.md) §15.3.

### Helpers / factories disponibles (référence)

```rust
// crates/5-stdlib/axle_stdlib/native/handles.rs
// crates/5-stdlib/axle_stdlib/native/diagnostics.rs
pub fn invalid_handle_for(class: &str) -> String;
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn register_locked<T: Send + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(handle: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(handle: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(handle: i64, raise: HandleRaise<'_>, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_mut<T: 'static, R>(handle: i64, f: impl FnOnce(&mut T) -> R) -> Option<R>;
pub fn with_locked<T: 'static, R>(handle: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(handle: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(handle: i64);

// HandleRaise factories
HandleRaise::io("File")               // IOException
HandleRaise::illegal_argument("X")    // IllegalArgumentException
HandleRaise::no_such_element("Map")   // NoSuchElementException
HandleRaise::parse("Pattern")         // ParseException
HandleRaise::index_out_of_bounds("X") // IndexOutOfBoundsException

// crates/4-runtime/axle_runtime/src/ffi/marshal/{mod,exception}.rs
impl AxleString {
    pub fn empty() -> Self;
    pub fn from_rust(s: String) -> Self;
    pub fn as_str(&self) -> &str;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
impl AxleException {
    pub fn raise(kind: &str, message: &str) -> Self;
    pub fn io_exception(msg: &str) -> Self;
    pub fn parse_exception(msg: &str) -> Self;
    pub fn no_such_element(msg: &str) -> Self;
    pub fn index_out_of_bounds(msg: &str) -> Self;
    pub fn file_not_found(path: &str) -> Self;
}
```

---

### Hiérarchie d'exceptions (référence rapide)

```
Exception                                         [stdlib lang/lang.axle, racine]
    ├── RuntimeException                          (unchecked)
    │   ├── NullPointerException
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    │
    ├── IOException                               (checked)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    │
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```

---

## Sprint-11 remediation — deferred/open

Findings from the sprint-11 consolidation audits that are **not** closed — each
needs a sema/runtime decision, an @arch call, or a repro test before it can
land. This list is the **only** record of them: the audit blocks they were
extracted from are pruned, which is what it was written for. Each line is
`severity · file:construct · why deferred`.

- 🟡 S3 · perf codegen/linker — the genuinely-open items surviving the
  `audit/perf/{codegen,linker}/` fiches (`libaxle_stdlib.a`'s
  optional `net` feature inflating the on-disk archive / build time — measured
  to NOT reach the final linked binary, `--gc-sections` already prunes it
  (**remesure requise** : c'est une comparaison de deux liens, à refaire — le run
  doit montrer que le binaire lié est inchangé, archive avec ou sans `net`, le
  tronçon ayant été retiré par `--gc-sections` avant d'y arriver);
  RELR deferred on the glibc floor;
  `.a` runtime `target-cpu=generic` for the residual non-inlined native-IR
  calls; `.eh_frame` on 100%-`nounwind` binaries; `internal_linkage_default`
  default; three under-fed LLVM metadata findings) are tracked with their
  blocking reason in [`optimisations.md`](optimisations.md) (titre de section à reconfirmer ; ancien : « Sprint-11 perf
  codegen/linker — reste à faire»). Everything else in those fiches (function-grain
  sections via `post_link`, ICF `--icf=safe`, `-Wl,-O2`, `--build-id=none`,
  `RelocMode::Static`/`-no-pie` for the final ELF executable, and — landed
  this pass — refcount inc/dec as inline `atomicrmw`, the arena bump-alloc
  fast path, and the `Shared`/`Weak` free/downgrade/upgrade + string
  free/length leaves folding in as `available_externally` via
  `axle_codegen_kernel::module::NativeIrRegistry`) is landed.
- 🟠 S2 · `codegen/hir_codegen/expr/control.rs` (`null_coalesce`) + `.../expr/match_expr.rs` — mixed-width `match`-arm / branch phi coercion; blocked on the sema policy for arm/branch width unification (question for @arch/sema).
- 🟠 S2 (architectural) · `codegen/alloc` S2-001 residual — letting `FreeArray` carry a *huge* `free_size` so element cleanup **and** huge-tier release compose on one path (today sema keeps huge owning-arrays on `DropArray`, so the matrix hole is closed by routing, not a composing emitter); needs sema-routing + `FreeArray`-variant + runtime coordination. No active bug. (The S1 array-teardown blockers this residual sits on top of are fixed: buffer-free is the single tier-aware `codegen/hir_codegen/alloc/tier_resolver.rs::emit_buffer_free(base, free_size)`, the `FreeArray` loop counter is an entry-block alloca, and the huge base/size are reconciled in `codegen/hir_codegen/alloc/{array_free,free}.rs`.)
- 🟡 S3 (CONV-001, field-surface) · `codegen/alloc/heap.rs` `resolve_ctor` S3-002 — codegen walks the base-class chain to resolve a subclass's inherited ctor; stamping `effective_ctor: Option<FunctionId>` needs a new field on `HirTypeDef::Class` (beaucoup de sites de construction) + a sema pass ordered after the ctor registry. Borderline (reads type-table fields, not `match &kind`), low risk today; deferred.
- 🟡 S3 (design-contraindicated) · `codegen/alloc/free.rs` `lower_free` S3-003 — the audit's proposed E07xx rejection of `free(arr)` on an ownership-bearing array collides with the documented `E0512`-reserved design (owned arrays are *rewritten* to `FreeArray`, no diagnostic). Open question is whether an *explicit* user `free(arr)` correctly routes to `FreeArray` or slips through as a leak — needs a sema drop-insertion/free routing trace, not a diagnostic. Do not add a rejecting E07xx.
- 🟠 S2 (unsound-as-framed) · `codegen/mem/index/gep.rs` S2-002 — `Checked` bounds policy is dropped for a const-count buffer passed as a `HeapOwned<T>` param. The framed fix (`HirParameter.static_buf_count` mirroring `HirLocal`) is **unsound**: a param has no single compile-time count (one callee, many call sites with different N). Sound alternative = sema stamps `Elided` where codegen can't recover the length (bounds-policy pass, no user-visible gain). Not a live memory bug — the GEP shape is correct, the check merely unenforced.
- 🟢 S4 · `codegen/builtins/bits.rs` `lower_abs` F7 — clean delegation to `lower_unary_intrinsic` needs a param-object (call label `LL_ABS` vs `LL_NOOP`, `LLVM_ABS_NO_VALUE` vs `bit_intrinsic_no_value`, width-derivation-from-operand + `bits ∈ {8,16,32,64}` guard vs the fixed-width equality check + poison-arg). Churn/risk exceeds the S4 dedup value; `lower_abs` already lives beside the integer intrinsics in `bits.rs`.
- 🟢 S4 (latent) · `codegen/expr/numeric.rs` OPS S2-01 residual — the width-coercion helpers (`coerce_to_float` always `sitofp`; `match_int_width` `sext` unless `i1`) assume signed scalars and do not receive the per-operand `ScalarSignedness` stamp (the `arith`/`cmp` sites already read it). No active bug (Axle has no unsigned scalar; `char` codepoint `< 2^31` so `sext == zext`). Thread the stamp into `coerce_numeric` the day an unsigned scalar lands.
- 🟡 S3 (@arch) · `codegen/ctx` cache carriers S3-001 — model the per-block caches as named *categories* (`Value` / `Pointer` / `PendingStore`) on `BlockCacheRegistry` so the membership of each cache-clear op lives once (one hand-maintained list remains after the S2-001 delegation landed). A registry-API design change.
- 🟡 S3 (@dev) · `codegen/ctx/cache/cache_api.rs` S3-002 — the cache-invalidation surface has no unit tests; they need a positioned-builder `ProgramCodegen` harness that does not exist in scope, so authoring blind risks a non-compiling test module. Deferred to a harness pass.
- 🟢 S3 (optional/CONV-011) · `codegen/ctx/program_codegen.rs` S3-004 — extract the 3-pass `compile` driver + `should_skip_body_emission` to `ctx/compile.rs` as `compile::run(cg, hir)` (transformation-over-carrier reads as a free function). Not a hard violation — judgment; deferred.
- 🟠 S2 (leak, @arch) · `codegen/concurrency/thunk.rs` `emit_ctor_alloc_call` F-01 — a `spawn new Class()` whose ctor throws leaks the libc-malloc'd `self_ptr`. The result is `HeapOwned(User(id))`, which routes through `widen_value_to_i64` (`build_ptr_to_int`) with **no** exception poll — not the composite `throw_bb` guard the audit first described. A correct fix gates a `symbol::FREE` on `axle_has_exception()` right after the ctor call inside `emit_ctor_alloc_call` (skipping `stamp_tag`): a CFG-diamond change with S1 double-free risk that needs the integration corpus to validate. Deferred.
- 🟡 S2 (contractual) · sema `assignability` F1 — implicit integer narrowing is accepted while `float→int` is rejected (asymmetry); a documented-contract semantic decision to confirm.
- 🟠 S2 · sema `hir_passes` — `array_idioms` alias map misses sub-expression reassignments (potential memcpy-overlap); LICM/CSE/strength-reduce assume non-trapping integer arithmetic; TRE lets owned-heap body locals ride on `drop_insertion` placement — all à confirmer with repro samples.
- 🔴 S1 (à confirmer) · sema `drop_insertion` (`peel_to_local`) F1 — a single-owner backing initialised by field/index projection (`let b = obj.buf`) is not recognised as an alias → potential double-free; needs a compile_pass/integration repro to decide reachability.
- 🟡 S2 · `axle_hir/src/ty/classify.rs` — `HirType::is_escapable_ref` omits dynamic `Array`; a `mut` param mutated via method can raise a false E0281 (the two docs disagree); à confirmer what a `borrowed [T]` param lowers to.
- 🟠 S2 (needs @arch) · sema `hir_builder/pipeline/orchestrate.rs` — the `inline_trivial` flag doubles as the LSP-mode proxy across three sites; proposed `AnalysisMode { Codegen, Editor }` touches `AnalyzeOptions`/`LowerCtx`.
- 🟠 S2 (à confirmer) · `codegen/hir_codegen/mem/struct_init.rs` F1/F2 — a brace-literal on a class gets `__type_id` tag 0 and omitted fields leave a non-nullable pointer slot null; no sema guard rejecting `Name { … }` on a class was found — needs a sema gate / E0xxx.
- 🟡 S2/S3 (à confirmer) · `CONTRACT_TYPE_LAYOUT` F1/F2/F3 — type alias is an opaque newtype not a transparent alias (doc overstates); `HeapWeak<HandleClass>` routes to the `ptr` arm instead of the `i64` handle arm (latent width mismatch); a re-declared `message` on a throwable subclass can move it off physical index 0; each à confirmer for reachability.
- 🟠 S2 · `CONTRACT_EFFECTS_MAY_THROW` F3 — anti-conservative skip-poll polarity: a `false`/missing `may_throw` verdict swallows an exception if the analysis did not run; assert `may_throw` ran before codegen.
- 🟢 S4 (hypothesis, named) · `axle_hir_facts/src/call/resolve.rs` — every `Builtin` / `VectorBuiltin` call target is one `CallEdge::Intrinsic` arm, filed as neither an edge nor an unresolved site, so the whole builtin table is "never throws" in one stroke. True today (printf wrappers, vector intrinsics); a fallible builtin (checked division, a bounded parse) would inherit the verdict silently, on the graph every interprocedural consumer reads. When one lands, the arm becomes a `builtin id → may_throw` table, and the graph files the throwing ones as edges.
- 🟢 S4 (hypothesis, named) · sema `hir_passes/numeric/peephole/three_way.rs` — the `compare(a, b) <OP> 0 → a <OP> b` fold identifies its subject by `HirCallTarget::Builtin(id)` with `name_for(id) == COMPARE` and arity 2; nothing checks the builtin *is* the 3-way `-1/0/1` compare, because there is exactly one. Held by `test_three_way_non_compare_builtin_is_not_folded` for the "other builtin" side; if `compare` is ever overloaded or reused, the fold needs a semantic tag on the builtin, not a name.
- 🟡 S2 (structural drift) · `CONTRACT_ALLOC_TIER` S2-1 — alloc-tier (phase 5) and free-tier (phase 3) are decided by separate stampers/readers; have `alloc_routing` produce the array-buffer drop fact (or add a phase-5 re-classification `debug_assert`) to close the drift channel.
- 🟡 S2 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` (match audit F3) — the match result type is the first NON-`Error` arm's body type (poison-by-Error now fixed); a full **LUB** across arm types (so `match` on sub/super-class arms is order-independent) is still open — needs an `assignability`-driven join, @arch call.
- 🟡 S3 · sema `type_def/enum_.rs::eval_const_int`/`apply_bin` vs `int_eval::try_eval` (types audit F3) — two const-int evaluators (AST-side for enum discriminants, HIR-side for expressions) must stay operator-for-operator in lockstep (e.g. `ShiftRight` → `checked_shr`); no watchdog enforces it. Extraction assessed as net-negative: the two operate on different op-enum shapes (AST `BinaryOp` vs HIR split `ArithOp`/`BitOp`) with deliberately different width policies (enum folds whole-expr in i64; `int_eval` width-checks every intermediate), so a shared table would need an AST/HIR op-bridging layer that adds drift surface rather than removing it. The lockstep is documented in-code (`apply_bin` "same checked discipline as int_eval", `eval_const_int` width-policy doc). Revisit only if a third const-int evaluator appears.
- 🟡 S3 (à confirmer) · sema `hir_builder/expr/coerce/type_ops.rs` (coercion audit) — the raw-`ptr` `unsafe` cast gate keys on `HirType::Ptr` only; a `Nullable<prim>` structural reinterpret escapes it. Broadening to `Nullable` is unsafe as-is: `peel_class_id` peels `Nullable`, so a managed `dog? as Animal?` upcast also classifies as `Reinterpret` and would be wrongly forced into `unsafe`. Routing confirmed: managed nullable class casts are caught by `classify_user_cast` (both sides `peel_class_id().is_some()`) *before* `classify_cast`, so the structural hole is isolable — only a pair where at least one side has no class id reaches `classify_cast`'s `is_reinterpretable_ptr` arm. A safe gate would fire on unsafe only when the cast was NOT classified by `classify_user_cast` (a provenance flag) AND `from != to`. Still needs confirming whether `Nullable<prim>` is a constructible *value* (the type resolver accepts `i32?`, but no assignability path was found that wraps a bare primitive into it) before touching the gate — @arch.
- 🟡 S3 · sema `hir_builder/stdlib_class/instantiate/mod.rs` F-10 (stdlib synthesis audit) — a generic instantiation substitutes the field layout twice, independently: `substituted_fields` over `HirTypeDef::Class.fields` and `clone_field_layout` over `naming.sigs.field_layouts`. Both apply the same `substitute(&ty, resolved_args)` but nothing locks them order-for-order/type-for-type; a divergence would give codegen inconsistent GEP offsets between the two reads. No check validating `fields ↔ field_layouts` was found. Reco: derive one from the other, or a single `substitute_layout_pair` producing both from one source.
- 🟡 S4 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` F9/D3 (match-lowering audit) — three near-identical `HirPattern::Or` descent walkers (`pattern_is_irrefutable`, `collect_covered_variants`, `collect_bool_literals`, plus `pattern_covers_null`) each re-roll the branch recursion. A generic `fold_or<T>` was considered but the four differ in shape (two `any`-fold `bool`, two accumulate distinct mutable state), so a single fold fits none cleanly. Left as-is; revisit if a fourth walker or a typed `Exhaustive | MissingEnum | Unknown` verdict lands.
- 🟡 S3 · sema `hir_passes/concurrency/async_lowering/frame.rs` + `mod.rs` (AS-1) — `async_frame_drops` releases a frame field typed `String`, `Shared<T>` or `Owned`; an owned `T[]` hoisted across a suspend still gets **no** entry, because `AsyncDropKind` has no arm for a header-bearing array buffer and `async_lowering::release_nulling` emits one only where `drop_insertion` chose a release the runtime has (see the `AsyncDropKind` doc). The frame is a headerless `Struct` with no synthesised dtor and the arms' drop statements never run on a mid-suspend cancel, so the buffer leaks on `axle_future_cancel` — deliberately, since a wrong entry would be a double free. Closing it means a fourth kind plus the runtime's array release (offsets off `ARRAY_*`), or rejecting an array local live across a suspend in `async_check` (needs liveness-across-await; a naive gate risks false-positive regressions on legitimate async bodies) — @arch. No guard forces the pairing: `test_abi_discriminant_is_the_shared_vocabulary` pins the kinds that exist to their `axle_common::abi` discriminants, but a fourth kind reaches `ResultDrop::from_abi`'s unknown-discriminant arm (`Self::None`, a silent leak) unless the runtime arm lands in the same change.
- 🟢 S3 · sema `hir_analyses/memory/ffi_string_ownership/` + `hir_passes/memory/escape/` + `axle_hir_facts/src/ownership/retention.rs` (S3-001) — three readers still resolve `(class,method)→FunctionId` / class→ctor privately instead of through `axle_hir_facts::call` (`resolve_target` / `CtorIndex`), so the `MethodId.0 = index` invariant and the ctor naming convention still have more than one home. `OwnershipFacts` is the awkward one: it keeps a standalone snapshot deliberately, because it outlives a mutable borrow of the program, so converging it means giving the shared resolver an owned form rather than a borrowing one. Two smaller items ride along: `termination/call_edges.rs` now pays a second `HirProgram::fn_id_by_name` scan for its dtor index (coût visible sur `tests/programs/taskman`) because the ctor half moved to the shared index — a `CtorIndex` that can hand back the name index it built would fold it away; and `assume_utility`'s `CallEdge::Ctor` policy arm has no guard, because no real program reaches it (`range::carry` deposits a bound only at `Call` argument positions, and a `new T(...)` carries its arguments on an allocation node).
- 🟢 S4 · sema `hir_analyses/mod.rs` (S4-002) — stamping passes alternate `compute` vs `run` entry names with no convention; unify to `run` everywhere (a partial rename worsens the split — the 7 `compute` passes outside this scope must move in the same pass).
- 🟢 S3 · sema `hir_checks/traits/trait_conformance.rs` (D-02) — `check_class_against_trait` (nom à reconfirmer ; error-pushing, one iface) and `class_conforms` (bool, full closure) share the resolve+signature loop; a shared `classify_slot`/`iter_class_trait_violations` helper must **preserve** that the bool path does NOT gate on `impl_throws_within_contract` (else generic-bound structural satisfaction would newly reject throws-beyond-contract — a behaviour change).
- 🟢 S3 · sema `hir_passes/loops/self_tail_call/{mod.rs,rewrite.rs}` (S3-3) — the full `HirStmtKind` pass-through arm is enumerated three times in one pass; collapse behind a `classify_stmt → {TailReturn, IfBranch(..), Other}` classifier (TRE-sensitive; the three non-pass-through arms genuinely differ — count vs mutate vs else-if link).
- 🟢 S4 · sema `hir_passes/*/tests` (S3-5/D4) — near-identical fixture builders (`local`/`arith`/`lit`/`param`/`while_loop`) copied across every pass's test module; a shared `hir_passes::test_fixtures` helper shrinks the copy-paste (test-only, no production change).
- 🟢 S3 · sema call-dispatch `hir_builder/expr/dispatch/calls/method.rs` residuals — (a) `value.staticMethod()` drops the value receiver's side effects (`getThing().staticMethod()` loses the `getThing()` eval); needs a language-policy call (reject with a `::` hint vs sequence the receiver as a block-expr) — @arch; (b) generic subst along `base_chain` for an inherited generic method reordered at `extends B<V,U>` (à confirmer Axle even allows type-param reordering at inheritance); (c) `BuiltinClass::notAMethod()` — emit a targeted `method_not_found` on the builtin class instead of the `lookup_type` fall-through (diagnostic quality). *(The `finish_method_call` extraction that unified the two method-call tails and closed the static-path missing-generic-subst asymmetry landed in this pass.)*
- 🟢 S3 · sema `hir_builder/pipeline/orchestrate.rs` (`build` 6 positionals; `multi`/`set_base` positional bools) — group the workspace identity into a `WorkspaceLayout { crates, shape, crate_names, root_bin }` param-object and replace the positional bools with `BuildShape`/`IdView` enums (CONV-013/14/15); sibling of the `AnalysisMode` item above, deferred with it.
- 🟠 S2 (needs @arch) · sema `hir_passes/memory/escape/collector/` ↔ `escape/arena/escape.rs` (escape audit S2-02) — the two escape-position walkers enumerate the same HIR positions with different `mark` semantics (stack: `mark_if_heap`; frame: `mark_frame`/`place_child`), parity held by comment not construction. A missed position on the arena side is a UAF (an alloc promoted to arena while it frame-escapes). Fix = extract a shared `EscapePositions` iterator that enumerates once, each pass supplying its `mark` — genuinely @arch-scale (the semantics differ, so the extraction must preserve the stack-vs-frame distinction); a shallow structural parity test would not catch a real divergence, so deferred rather than half-covered.
- 🟢 S3 · sema `hir_builder/ctx/lower_ctx.rs` (LowerCtx audit S2) — three of the four clusters are now `Default`-constructible sub-structs in their own `ctx/` modules (`LoweringOptions`, `GenericsCtx`, `SynthesisGuards`, beside the existing `FunctionCtx`), each carrying the `impl LowerCtx` block that reaches it. What is left is `CrateResolution {current_crate, dep_aliases, exports, current_module}` plus its three methods (`enter_crate`, `resolve_crate_item`, `crate_class_statics`) — tous ses sites d'appel sous `hir_builder/`, so it is localizable and no longer blocked on the file split.
- 🟢 S3 · sema `hir_builder/stmt/{exceptions,var_decl}.rs` (LowerCtx audit S3) — a `declare_storage_local` carrier method (alloc + `current_locals.push` + `scope.declare`) was proposed to fold the 3 backing-storage-binding sites. Deferred: `push_local` already centralizes the `HirLocal` construction for `lower_catch`/`lower_resource`, while `var_decl` needs a raw push (stamps `static_buf_count`) and `lower_catch` declares inside a `with_scope` closure — the three genuinely diverge, so one helper would cleanly serve at most one site without reducing the triplication the finding targets.
- 🟢 S3 · sema `hir_checks/ownership/flow/walk/stmt.rs` (ownership audit S3-5) — the flow walk does not truncate at `Return`/`Throw`: statements after a diverging stmt still mutate the lattice, so a `consume` in dead code after a `return` can be flagged (over-reports, the safe side — never a missed escape). Fix = thread a `diverged` flag and skip lattice mutation (still descend for nested-block local collection) past an unconditional diverge; pairs with the deferred E0507 (free-in-unreachable-branch) work, so staged with it.
- 🟡 S3 · sema `hir_passes/memory/drop_insertion` (drop audit F8) — a possessing binding declared inside a value-block in a **for-init** (`for (let n = match k {…}; …; …)`) is never passed to `rewrite_value_blocks` (the `ForLoop` arm is a no-op there, and the manual init routing goes straight to `handle_stmt`), so its cleanup is not inserted → rare leak (memory-safe; symmetric with the documented `Synchronized.lock`/`ForOf.iterable` omissions). Fix = rewrite the value-blocks of `s.init` in the `ForLoop` arm of `handle_stmt`, or fold it into the documented omission strategy.
- 🟢 S4 · sema `hir_passes/memory/escape/collector/`/`arena/escape.rs` (escape audit S3-03) — `visit_block` marks the queue-expression of *every* nested block as escaping, not just a function-body tail (conservative, sound; costs perf — an alloc that could be stack/arena stays heap when it is an inner `{ … }` tail). Refine only under a measured bench (→ @perf); needs threading an `is_fn_body_tail` bit.
- 🟢 S4 · sema `hir_builder/synth_dtor` (ctor/dtor audit S2-001) — an explicit `drop()` owns all its cleanup (the synthesiser appends no per-field free to an explicit dtor, doc realigned). A heap field a user forgets to release in an explicit `drop()` therefore leaks with no diagnostic; an optional warning/E0xxx ("owned heap field not released in explicit `drop()`") needs a code allocation + diagnostics design — @arch.

### 0.06 — Hypothèses latentes, saines aujourd'hui

Saines, mais portées par un invariant extérieur plutôt que par l'analyse —
aucune n'est atteignable depuis la surface actuelle du langage. Ce ne sont pas
des tâches : ce sont les conditions à relire si l'invariant change.

- **`termination` suppose qu'une feuille sans corps rend la main.** La garde
  d'appel amorce son point fixe avec chaque déclaration `extern "C"` sans corps
  et traite les intrinsèques `Builtin` / `VectorBuiltin` comme retournant.
  Invariant porteur : aucun natif livré dans `axle_runtime` / `axle_stdlib` ne
  boucle indéfiniment sans porter `noreturn`. Les refuser serait sain mais
  retirerait `willreturn` à tout ce qui atteint `Console::println` — c'est-à-dire
  à tout programme réel. À rouvrir si un natif bloquant ou divergent arrive sans
  `noreturn`.
- **Élision du mutex mono-thread** (`concurrency/synchronized.rs`, chemin à reconfirmer). `axle_mutex_lock`
  / `_unlock` prennent l'entrée de registre par clé à chaque appel, sans chemin
  rapide mono-thread. L'élision naïve — la conditionner à un instantané global
  `threads_spawned()` — est **non sûre** : l'instantané est falsifiable par un
  `spawn` *à l'intérieur* du bloc `synchronized` tenu, qui bascule le drapeau
  en pleine section critique ; un thread pair rejoignant la même clé ne trouve
  aucune entrée enregistrée et « acquiert » un mutex neuf non contendu. Une
  élision sûre doit se clefer sur une contention *par verrou* — à construire
  seulement quand ce signal existe.
- **Le reclaim d'un slot libère avant que le RHS ne soit évalué**
  (`codegen`'s `mem::reclaim_slot`). `ReclaimSlot` est stampé *avant* le store
  apparié, donc un RHS qui lirait le slot relâché lirait de la mémoire libérée.
  Invariant porteur : `element_reclaim`'s `store_disposition` n'en stampe un que
  pour un RHS `HirExprKind::Param(_)` — un paramètre du mutateur, calculé avant
  l'appel, qui ne peut pas nommer le slot. À rouvrir si le rewrite s'élargit à
  des RHS-expressions : il faudra alors évaluer le RHS avant le reclaim.
- **Les globales du seed de hachage ne sont pas atomiques**
  (`codegen`'s `builtins::hash`). Un thread créé par `spawn` les lit avec un
  `load` ordinaire. Invariant porteur : écrites une fois, au sommet du prologue
  de `main`, donc avant toute création de thread — après quoi elles sont en
  lecture seule, et un partage read-only derrière le happens-before de la
  création de thread n'est pas une course. À rouvrir le jour où un re-seed
  existe : il faudra des accès atomiques ou un tirage par thread.
- **`RefcountInc` / `RefcountDec` supposent un `inner` pur.** Le lowering le
  passe par `lower_expr` puis rend la valeur lowered, donc un `inner` à effet de
  bord serait évalué deux fois et l'inc porterait sur la seconde évaluation.
  Invariant porteur : sema ne stampe ces nœuds que sur des places (lecture de
  local, de paramètre, de champ). La forme raw-pointeur
  (`emit_refcount_inc_ptr`) n'a pas le problème et est ce qu'il faudrait
  généraliser si un jour un appel pouvait porter l'inc.
- **`phi_seal::seal` ne vérifie pas la complétude des prédécesseurs.** Il refuse
  le φ vide, le φ à types incohérents et le prédécesseur dupliqué à valeurs
  divergentes — pas le φ sous-peuplé, que seul `verify()` rejette. Invariant
  porteur : les joints à arête conditionnellement vivante passent tous par
  `Diamond::seal`, qui raisonne sur `(Option<valeur>, Option<bloc>)` ;
  `phi_seal` n'a qu'un appelant, le φ d'induction de la boucle range. À relire
  si un consommateur neuf fait confiance à `seal()` seul.
- **Un bloc laissé sans terminateur n'est détecté que par `verify()`.** Le
  kernel refuse l'instruction posée *après* un terminateur, jamais l'absence de
  terminateur — elle ne se constate qu'une fois la fonction bâtie. Invariant
  porteur : les fermetures de fall-through (`branch_if_live`, nom à reconfirmer : absent du code à la revue) ferment les blocs intermédiaires et
  `emit_body`'s `emit_default_return` rattrape le bloc courant. Un bloc
  intermédiaire ouvert sur un chemin d'erreur précoce échapperait aux deux ; une
  passe de clôture par fonction nommerait le bloc fautif là où `verify()` donne
  un message générique.
- **La garde de bornes d'un buffer à compte constant compare à la capacité.**
  Pour un `T[]` nu, longueur ≡ capacité ≡ N, donc la garde est exacte. Un
  backing dont la longueur logique serait inférieure à la capacité verrait la
  garde autoriser la lecture des slots au-delà — des cellules nulles plutôt
  qu'une erreur de bornes. Invariant porteur : aucun backing à longueur logique
  séparée ne passe par le chemin `static_buf_count` aujourd'hui.

### Mécanismes gardés hand-rollés : décidé, ne pas rouvrir

- `IdTable` / `ModuleCg` → `FrozenMap` : `naming.ids` est un **champ stocké**,
  threadé par référence — chaque site d'insertion le reçoit, aucun ne s'en voit
  transférer la propriété. Le type-state consume-on-freeze
  exige un transfert de propriété — impossible sur un champ de type fixe sans
  (a) enum runtime (zéro gain compile-time) ou (b) threader deux types dans
  tout le pipeline. L'`assert!` runtime couvre le cas-bord, et les lecteurs
  `&IdTable` ne peuvent déjà pas muter.
- `dataflow` générique pour les deux point-fixes d'escape : leak-critical,
  hand-rollés corrects gardés. `subclass_closure`, lui, **est passé** sur
  `dataflow::propagate` : la contrainte qui l'en écartait est réelle — l'IR de
  dispatch d'exception dépend de l'ordre des descendants, que le `HashSet` de
  `propagate` ne donne pas — mais elle se tient par un tri de l'answer plutôt
  que par un point-fixe à la main (`out.sort_unstable()`, gardé par
  `test_subclass_closure_descendants_are_sorted_by_id`). Le coût qu'elle payait
  était un scan du circuit par parent ; il est désormais en ce que le parent
  atteint.
- `orchestrate` → `pass::Schedule` : `run_recovering` n'est pas une liste de
  passes uniforme (bookkeeping interleavé, deux gates) ; les listes internes
  uniformes (`checks_schedule` / `transforms_schedule`) sont déjà sur
  `Schedule`, l'orchestrateur externe est impératif à dessein.

### §457 — La table des faits sema→codegen (passe 4 GLM, 2026-11-01)

*Pas du travail : l'inventaire des faits estampés, relevé par la passe 4 pour
donner aux audits suivants l'outil que `arch` appelle la table (porteur,
écrivain unique, fenêtre, lecteurs). Fenêtres : **B** build/lowering, **PC**
pre-check, **V** checks bloquants, **As** lower_async, **Po** post-check
(Optimise), **A** analyses, **CG** codegen. Constat structurel vérifié : les
deux gommes (`inline_trivial`, Po ligne 1 ; l'instanciation générique, B)
passent avant la phase A, donc les tables latérale clé-`HirNodeId` sont écrites
après elles — le « clone = clé perdue » tient ; les faits portés par les nœuds
voyagent avec les clones ; `slot_class` en dernière ligne de Po couvre les
locaux mintés par cse/licm/branch_outline.*

| Fait | Porteur | Écrivain (fenêtre) | Lecteurs | Défaut non-couru |
|---|---|---|---|---|
| `may_throw` / `escapes: ErrorMask` | nœud `HirFunction` | `may_throw::compute` (A, deux runs dont `post_fault`) | ctor_init, loop_bounds_hoist, codegen cleanup | not-throwing |
| `CallEffect` (tail_position, preserves_caller_locals, unwind) | nœud `HirCallExpr` | `call_effects` (A, deux runs) | codegen `expr::calls` | No / false / vide |
| `len_source` | nœud Index/LValue/ArrayLen | lowering (dérivé du type) puis `len_source::run` (A) | codegen `gep`/`array_len`, range/bounds | `Unknown` = pas de garde |
| `check: BoundsCheckPolicy` | nœud Index/LValue | `range`/`bounds_dom`/`bounds_redundancy` (A) **et** `loop_bounds_hoist` (A — §449) | codegen `discharge_bounds` | `Checked` |
| `scalar_signedness` / `idx_signedness` | nœud Arith/Index | `scalar_signedness` / `index_signedness` (A) | ops arith/cmp/bit, gep | Signed |
| `access_bytes` | nœud Field/Index/Call | `layout::access_bytes` (A) | mem::field/index/assignment, tbaa, vector_builtins | `Reinterpreted` |
| `strategy: HirAllocStrategy` | nœud alloc ×3 | `alloc_routing` (A) | codegen tier_resolver, malloc_array | omit (erreur) |
| `confinement: FrameConfinement` | nœud `HirMallocArray` | `escape::frame_confinement` (PC) | drop_insertion (V), alloc_routing (A) | `Escapes` |
| `escape` | nœud alloc/closure | `escape_analyse`/`escape_promote` (PC) | drop_insertion, codegen alloc | conservateur |
| `nullability` | nœud `HirLocal`/`HirParameter` | `local_nullability` (V) | refcount_balance, drop_insertion, codegen | `MaybeNull` (garde émise) |
| `slot_class` | nœud local/param | `slot_class` (**Po, dernière ligne**) | codegen `read/local` | `Alloca` |
| `refcount_pair_is_net_zero` | nœud `HirLocal` | `refcount_balance` (V) | refcount_balance, drop_insertion | false |
| `returns_fresh_alloc` | `HirFunction` | drop_insertion (V) ; effacé par async_lowering (As — §453) ; importé (B) | thread_result_release, ffi_string_ownership, codegen noalias | conservative(false) |
| `handover` / `result_release` / `unclaimed_release` | nœud `HirSpawn` | escape::handover (PC) + thread_result_release (A) — §454 | drop_insertion, async_check, codegen spawn | fuite, jamais double release |
| `unwind_cleanups` + `withheld` | nœud porteur | drop_insertion::unwind (V) — décline `carried_body` (§433) | codegen unwind edge | vide = fuite sur chemin levant |
| `nonneg_values` / `loop_guard_ranges` / `discharged_faults` / `tail_call_sites` / `cold_if_arms` / `unpredictable_branches` | **tables latérales clé `HirNodeId`** | range / nonneg_params / relational / tail_call / cold_fn / unpredictable_branch (A) | malloc_check_downgrade, assume_utility, short_trip, fault_lower, call_effects, codegen | absent = conservateur |
| `subclass_closure` / `trait_dispatch_rows` / `rtti_layout` / `field_inline` / `field_layout` / `thread_locality` | tables program clé TypeId | la chaîne `requires` complète (A) | codegen dispatch/rtti/layout | conservateur |
| `uses_arena` / `uses_hash_key` / `uses_exceptions` / `has_buffer_realloc` | program, scalaires | arena_usage, hash_key_usage (A, dernier), builders | prologue `main` de codegen | conservateur sauf `has_buffer_realloc` |

Les trous de contrat trouvés sur cette table vivent en §449–§456
(`refactor.md`) et §433 (`bugs.md`).
