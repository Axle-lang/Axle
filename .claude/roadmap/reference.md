# Référence 📌

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Pas du travail à faire : contexte, conventions, invariants, checklists, références rapides.*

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
  errors sorted by `(span.start, code)`.
- **cross-pass invariants suite (23 tests) passes** —
  `crates/2-sema/axle_sema/tests/invariants.rs`.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/5-stdlib/axle_stdlib/axle/*.axle`
+ `crates/4-runtime/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

#### 11.1 Conventions consolidées (rappel)

- Pas de factory `xxxNew` — `new IntList()` direct via le ctor
  synthétique routé vers `__axle_stdlib_<mod>_<Class>_new`.
- Dispatch static-style : `Class.method(args)` desugared en
  `(new Class()).method(args)` par sema.
- Handle classes : un champ `handle : i64`. Pas de champ d'état
  autre que le handle.
- Exception classes : zero field, zero method (placeholder).
- Throwing ABI : `(args..., err : *mut AxleException) -> T` avec
  return direct. `err` conservé pour compat ABI mais ignoré
  côté callee. `-> bool` sur natif throws-void = inversé
  (`true` = exception raised, `false` = clean).
- Naming : `handle`, `max` (pas `maximum`), `removeAt(i)` sur
  lists, `remove(arg)` sur sets/maps, `from(s)` pour les
  factories string (`of` reserved).
- Sema enforcement : `throw X(...)` requires `X` descendant
  de `Exception`. In user code every thrown / propagated exception —
  checked *or* unchecked — must be declared in the enclosing `! E`
  return set or caught (E0005, total non-silence); stdlib code is
  lenient. The `throws` keyword was retired — the error set lives in
  the return type (`: R ! E1, E2`).

#### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | `Process.argv()` inclut-il `argv[0]` ? | Garder les deux : `args()` (Java, sans binary name) + `argv()` (TS/Node, avec). Formaliser quand les arrays côté stdlib seront wired. |
| 2 | Optional vs `T?` ? | Coexistence. `T?` favori pour signatures ; `Optional<T>` pour pipelines fonctionnels une fois les lambdas dispo. |
| 3 | `Result<T, E>` ? | Pas urgent. Le set d'erreurs `! E` couvre la majorité. |
| 4 | Boxing wrappers ? | Attendre overload resolution FFI. |
| 5 | `BigInteger` / `BigDecimal` ? | Hors scope tant que primitifs 64-bit suffisent. Dépendance `num` côté FFI si demandé. |

#### 11.4 Known gaps (cosmetic / dependent)

- Ctor-throw with `extends Exception` skips the user ctor body.
  Gated on heap-alloc + cross-module inheritance lowering.
- `std/collections` exception placeholders shadow `std/lang`
  versions (stdlib build sees its own copies). Cosmetic — drops
  when cross-module sema is available at build time.

---

### 12. Resumption checklist

- [ ] `cargo test --workspace` green. Baseline: ≈1174 tests
      across the suites including the 23 cross-pass invariants in
      `crates/2-sema/axle_sema/tests/invariants.rs` and 1 visitor
      post-order regression in `crates/0-base/axle_hir/src/visitor/`.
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
  `BUILTINS` (one declarative `BuiltinSpec` per builtin — name, arity,
  return type, memory/ownership effect) is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/2-sema/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are no longer reserved keywords.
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
   (free function) et `spawn obj.method(args)` (method receiver
   captured in the thunk) sont les shapes supportées.
   `spawn builtin(args)` contre un builtin Axle comme `println`
   est **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

**Patterns to keep watching across future audits**

10. **`.expect()` in prod code** — every new `.expect()` outside
    `#[cfg(test)]` is a tripwire #8 violator. Watchdog grep is
    the long-term fix.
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

(P3c — retraits `auto` / `unset` / `~`-wildcard / `for-in` — et P3e —
compound assigns `??=` / `&&=` / `||=`, clôt PROP-048 — sont landés.)

- **PROP-012 (warning `volatile`)** est bloqué : sema n'a pas de canal
  warning — décision de design préalable. (Les autres items P3d —
  rejet `string + null`, rendu `string` minuscule dans les messages —
  sont landés ; vérifiés par les samples / probes. L'item `abstract class`
  d'origine a depuis été retiré avec le mot-clé `abstract`.)
- **P4 — incremental build** : rien de commencé. Stage 0 = scaffold
  `crates/axle_db` (Query/Db/MemoryCache + détection de cycles), puis
  blockers S (B-04/B-07/B-08/B-11), puis Stage 1 (TokenizeQ/
  ParseModuleQ derrière `AXLE_DB_DISABLED=1`). Plan : §15.2 +
  l'audit INCREMENTAL_BUILD_18_05_2026.md.
- **Review finale du diff `main..dev`** (demandée) : repasse
  anti-conneries restante. La partie sync `.claude/docs`
  (CONV-035/036) est faite, et la chasse aux commentaires en prose
  anglaise prétendument dégradés par un sed `boolean`→`bool` est close
  — aucun tel commentaire n'existe dans `crates/`.
- **U-004 suivi perf** : `__txtFormatDecimal` alloue un `i8[]` de
  20 octets par appel (ex-scratch pile) — à surveiller au prochain
  passage bench ; si chaud, réintroduire un scratch pile sûr.
- **Fuzz généreurs H2/H3** (`ast_gen`/`hir_gen`) : après l'oracle
  d'invariants (landé), valeur réelle — M-L chacun.

### Helpers / factories disponibles (référence)

```rust
// crates/5-stdlib/axle_stdlib/native/handles.rs
// crates/5-stdlib/axle_stdlib/native/diagnostics.rs
pub fn invalid_handle_for(class: &str) -> String;
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(id: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(id: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(id: i64, raise: HandleRaise, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_some_or_raise<T, R>(id: i64, raise: HandleRaise, not_found_msg: &str, default: R, f: impl FnOnce(&T) -> Option<R>) -> R;
pub fn with_locked<T: Send + Sync + 'static, R>(id: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(id: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(id: i64);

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
Exception                                         [runtime/lang, racine]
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
needs a sema/runtime decision, an @architect call, or a repro test before it can
land. This list is now the **only** record of them: the audit blocks it was
extracted from have been pruned, which is what it was written for. Each line is
`severity · file:construct · why deferred`.

Re-verified against the tree on 2026-08-09; three entries were removed as closed
since the extraction — the `DropEnumPayload` owning-field criterion (codegen now
reads `HirType::enum_payload_drop` instead of re-deriving it), the enum drop that
freed only `string` payloads (`EnumPayloadDrop` covers `Shared` / `Weak` /
dynamic arrays), and the duplicated `SPLITMIX64_*` constants (merged into
`axle_common::hashing`). The rest were checked and stand.

- 🟡 S3 · perf codegen/linker — the genuinely-open items surviving the
  `audit/perf/{codegen,linker}/` fiches (`libaxle_stdlib.a`'s
  optional `net` feature inflating the on-disk archive / build time — measured
  to NOT reach the final linked binary, `--gc-sections` already prunes it;
  `stdlib.bc`/`runtime.bc` built at `-O0`; RELR deferred on the glibc floor;
  `.a` runtime `target-cpu=generic` for the residual non-inlined native-IR
  calls; `.eh_frame` on 100%-`nounwind` binaries; `internal_linkage_default`
  default; three under-fed LLVM metadata findings) are tracked with their
  blocking reason in [`optimisations.md`](optimisations.md) §"Sprint-11 perf
  codegen/linker — reste à faire". Everything else in those fiches (function-grain
  sections via `post_link`, ICF `--icf=safe`, `-Wl,-O2`, `--build-id=none`,
  `RelocMode::Static`/`-no-pie` for the final ELF executable, and — landed
  this pass — refcount inc/dec as inline `atomicrmw`, the arena bump-alloc
  fast path, and the `Shared`/`Weak` free/downgrade/upgrade + string
  free/length leaves folding in as `available_externally` via
  `axle_codegen_kernel::NativeIrRegistry`) is landed.
- 🟠 S2 · `codegen/hir_codegen/control.rs:39-60` (`null_coalesce`) + `.../loops/match_expr.rs:104` — mixed-width `match`-arm / branch phi coercion; blocked on the sema policy for arm/branch width unification (question for @architect/sema).
- 🟠 S2 (architectural) · `codegen/alloc` S2-001 residual — letting `FreeArray` carry a *huge* `free_size` so element cleanup **and** huge-tier release compose on one path (today sema keeps huge owning-arrays on `DropArray`, so the matrix hole is closed by routing, not a composing emitter); needs sema-routing + `FreeArray`-variant + runtime coordination. No active bug. (The S1 array-teardown blockers this residual sits on top of are fixed: buffer-free is the single tier-aware `codegen/hir_codegen/alloc/tier_resolver.rs::emit_buffer_free(base, free_size)`, the `FreeArray` loop counter is an entry-block alloca, and the huge base/size are reconciled in `codegen/hir_codegen/alloc/{array_free,free}.rs`.)
- 🟡 S3 (CONV-001, field-surface) · `codegen/alloc/heap.rs` `invoke_ctor` S3-002 — codegen walks the base-class chain to resolve a subclass's inherited ctor; stamping `effective_ctor: Option<FunctionId>` needs a new field on `HirTypeDef::Class` (~100+ construction sites) + a sema pass ordered after the ctor registry. Borderline (reads type-table fields, not `match &kind`), low risk today; deferred.
- 🟡 S3 (design-contraindicated) · `codegen/alloc/free.rs` `lower_free` S3-003 — the audit's proposed E07xx rejection of `free(arr)` on an ownership-bearing array collides with the documented `E0512`-reserved design (owned arrays are *rewritten* to `FreeArray`, no diagnostic). Open question is whether an *explicit* user `free(arr)` correctly routes to `FreeArray` or slips through as a leak — needs a sema drop-insertion/free routing trace, not a diagnostic. Do not add a rejecting E07xx.
- 🟠 S2 (unsound-as-framed) · `codegen/mem/index/gep.rs` S2-002 — `Checked` bounds policy is dropped for a const-count buffer passed as a `HeapOwned<T>` param. The framed fix (`HirParameter.static_buf_count` mirroring `HirLocal`) is **unsound**: a param has no single compile-time count (one callee, many call sites with different N). Sound alternative = sema stamps `Elided` where codegen can't recover the length (bounds-policy pass, no user-visible gain). Not a live memory bug — the GEP shape is correct, the check merely unenforced.
- 🟢 S4 · `codegen/builtins/bits.rs` `lower_abs` F7 — clean delegation to `lower_unary_intrinsic` needs a param-object (call label `LL_ABS` vs `LL_NOOP`, `LLVM_ABS_NO_VALUE` vs `bit_intrinsic_no_value`, width-derivation-from-operand + `bits ∈ {8,16,32,64}` guard vs the fixed-width equality check + poison-arg). Churn/risk exceeds the S4 dedup value; `lower_abs` already lives beside the integer intrinsics in `bits.rs`.
- 🟢 S4 (latent) · `codegen/expr/numeric.rs` OPS S2-01 residual — the width-coercion helpers (`coerce_to_float` always `sitofp`; `match_int_width` `sext` unless `i1`) assume signed scalars and do not receive the per-operand `ScalarSignedness` stamp (the `arith`/`cmp` sites already read it). No active bug (Axle has no unsigned scalar; `char` codepoint `< 2^31` so `sext == zext`). Thread the stamp into `coerce_numeric` the day an unsigned scalar lands.
- 🟡 S3 (@architect) · `codegen/ctx` cache carriers S3-001 — model the per-block caches as named *categories* (`Value` / `Pointer` / `PendingStore`) on `BlockCacheRegistry` so the membership of each cache-clear op lives once (one hand-maintained list remains after the S2-001 delegation landed). A registry-API design change.
- 🟡 S3 (@tests) · `codegen/ctx/cache_api.rs` S3-002 — the cache-invalidation surface has no unit tests; they need a positioned-builder `ProgramCodegen` harness that does not exist in scope, so authoring blind risks a non-compiling test module. Deferred to a harness pass.
- 🟢 S3 (optional/CONV-011) · `codegen/ctx/program_codegen.rs` S3-004 — extract the 3-pass `compile` driver + `should_skip_body_emission` to `ctx/compile.rs` as `compile::run(cg, hir)` (transformation-over-carrier reads as a free function). Not a hard violation — judgment; deferred.
- 🟠 S2 (leak, @concurrency/@architect) · `codegen/concurrency/thunk.rs` `emit_ctor_alloc_call` F-01 — a `spawn new Class()` whose ctor throws leaks the libc-malloc'd `self_ptr`. The result is `HeapOwned(User(id))`, which routes through `widen_value_to_i64` (`build_ptr_to_int`) with **no** exception poll — not the composite `throw_bb` guard the audit first described. A correct fix gates a `symbol::FREE` on `axle_has_exception()` right after the ctor call inside `emit_ctor_alloc_call` (skipping `stamp_tag`): a CFG-diamond change with S1 double-free risk that needs the integration corpus to validate. Deferred.
- 🟡 S2 (contractual) · sema `assignability` F1 — implicit integer narrowing is accepted while `float→int` is rejected (asymmetry); a documented-contract semantic decision to confirm.
- 🟠 S2 · sema `hir_passes` — `array_idioms` alias map misses sub-expression reassignments (potential memcpy-overlap); LICM/CSE/strength-reduce assume non-trapping integer arithmetic; TRE lets owned-heap body locals ride on `drop_insertion` placement — all à confirmer with repro samples.
- 🔴 S1 (à confirmer) · sema `drop_insertion` (`peel_to_local`) F1 — a single-owner backing initialised by field/index projection (`let b = obj.buf`) is not recognised as an alias → potential double-free; needs a compile_pass/integration repro to decide reachability.
- 🟡 S2 · sema `hir_checks/ownership/borrow_escape.rs:132-144` — `is_escapable_ref` omits dynamic `Array`; a `mut` param mutated via method can raise a false E0281 (the two docs disagree); à confirmer what a `borrowed [T]` param lowers to.
- 🟠 S2 (needs @architect/@lsp) · sema `hir_builder/pipeline/orchestrate.rs:100-104` — the `inline_trivial` flag doubles as the LSP-mode proxy across three sites; proposed `AnalysisMode { Codegen, Editor }` touches `AnalyzeOptions`/`LowerCtx`.
- 🟠 S2 (à confirmer) · `codegen/hir_codegen/aggregates/struct_init` F1/F2 — a brace-literal on a class gets `__type_id` tag 0 and omitted fields leave a non-nullable pointer slot null; no sema guard rejecting `Name { … }` on a class was found — needs a sema gate / E0xxx.
- 🟠 S2 (à confirmer) · `codegen/hir_codegen/ops` (shifts) — shift-amount poison/UB not guarded; à confirmer whether sema enforces the shift-range rule.
- 🟡 S2/S3 (à confirmer) · `CONTRACT_TYPE_LAYOUT` F1/F2/F3 — type alias is an opaque newtype not a transparent alias (doc overstates); `HeapWeak<HandleClass>` routes to the `ptr` arm instead of the `i64` handle arm (latent width mismatch); a re-declared `message` on a throwable subclass can move it off physical index 0; each à confirmer for reachability.
- 🟠 S2 · `CONTRACT_EFFECTS_MAY_THROW` F3 — anti-conservative skip-poll polarity: a `false`/missing `may_throw` verdict swallows an exception if the analysis did not run; assert `may_throw` ran before codegen.
- 🟡 S2 (structural drift) · `CONTRACT_ALLOC_TIER` S2-1 — alloc-tier (phase 5) and free-tier (phase 3) are decided by separate stampers/readers; have `alloc_routing` produce the array-buffer drop fact (or add a phase-5 re-classification `debug_assert`) to close the drift channel.
- 🟡 S2 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` (match audit F3) — the match result type is the first NON-`Error` arm's body type (poison-by-Error now fixed); a full **LUB** across arm types (so `match` on sub/super-class arms is order-independent) is still open — needs an `assignability`-driven join, @architect call.
- 🟡 S3 · sema `type_def/enum_.rs::eval_const_int`/`apply_bin` vs `int_eval::try_eval` (types audit F3) — two const-int evaluators (AST-side for enum discriminants, HIR-side for expressions) must stay operator-for-operator in lockstep (e.g. `ShiftRight` → `checked_shr`); no watchdog enforces it. Extraction assessed as net-negative: the two operate on different op-enum shapes (AST `BinaryOp` vs HIR split `ArithOp`/`BitOp`) with deliberately different width policies (enum folds whole-expr in i64; `int_eval` width-checks every intermediate), so a shared table would need an AST/HIR op-bridging layer that adds drift surface rather than removing it. The lockstep is documented in-code (`apply_bin` "same checked discipline as int_eval", `eval_const_int` width-policy doc). Revisit only if a third const-int evaluator appears.
- 🟡 S3 (à confirmer) · sema `hir_builder/expr/coerce/type_ops.rs:146` (coercion audit) — the raw-`ptr` `unsafe` cast gate keys on `HirType::Ptr` only; a `Nullable<prim>` structural reinterpret escapes it. Broadening to `Nullable` is unsafe as-is: `peel_class_id` peels `Nullable`, so a managed `dog? as Animal?` upcast also classifies as `Reinterpret` and would be wrongly forced into `unsafe`. Routing confirmed: managed nullable class casts are caught by `classify_user_cast` (both sides `peel_class_id().is_some()`) *before* `classify_cast`, so the structural hole is isolable — only a pair where at least one side has no class id reaches `classify_cast`'s `is_reinterpretable_ptr` arm. A safe gate would fire on unsafe only when the cast was NOT classified by `classify_user_cast` (a provenance flag) AND `from != to`. Still needs confirming whether `Nullable<prim>` is a constructible *value* (the type resolver accepts `i32?`, but no assignability path was found that wraps a bare primitive into it) before touching the gate — @architect.
- 🟡 S3 · sema `hir_builder/stdlib_class/instantiate/mod.rs` F-10 (stdlib synthesis audit) — a generic instantiation substitutes the field layout twice, independently: `substituted_fields` over `HirTypeDef::Class.fields` and `clone_field_layout` over `naming.sigs.field_layouts`. Both apply the same `substitute(&ty, resolved_args)` but nothing locks them order-for-order/type-for-type; a divergence would give codegen inconsistent GEP offsets between the two reads. No check validating `fields ↔ field_layouts` was found. Reco: derive one from the other, or a single `substitute_layout_pair` producing both from one source.
- 🟡 S4 · sema `hir_builder/expr/ctrl/match_expr/mod.rs` F9/D3 (match-lowering audit) — three near-identical `HirPattern::Or` descent walkers (`pattern_is_irrefutable`, `collect_covered_variants`, `collect_bool_literals`, plus `pattern_covers_null`) each re-roll the branch recursion. A generic `fold_or<T>` was considered but the four differ in shape (two `any`-fold `bool`, two accumulate distinct mutable state), so a single fold fits none cleanly. Left as-is; revisit if a fourth walker or a typed `Exhaustive | MissingEnum | Unknown` verdict lands.
- 🟠 S2 · sema `hir_passes/async_lowering/frame.rs:100-113` + `mod.rs:106` (AS-1) — the async frame teardown list (`async_owned_string_fields`) covers only FFI-string fields; a heap-owned class/array local hoisted onto the frame leaks on `axle_future_cancel` (the frame is a headerless `Struct` with no synthesised dtor, and the arms' drop statements never run on a mid-suspend cancel). Fix = generalize the teardown list to all heap-owned frame fields (codegen, typed by tier) OR reject a heap-owned non-trivially-droppable local live across a suspend in `async_check` (needs a liveness-across-await analysis; a naive gate risks false-positive regressions on legitimate async bodies) — @concurrency/@architect + repro.
- 🟢 S3 · sema `hir_analyses/may_throw.rs:67-107` + `ffi_string_ownership.rs:55-114` (S3-001) — the `(class,method)→FunctionId` + ctor lookup tables are rebuilt independently in ≥3 passes (`may_throw`, `ffi_string_ownership`, `hir_passes::escape`); extract one shared `MethodResolution { method_fids, ctor_by_type }` builder so the `MethodId.0 = index` invariant lives in one place (cross-pass refactor).
- 🟢 S4 · sema `hir_analyses/mod.rs` (S4-002) — stamping passes alternate `compute` vs `run` entry names with no convention; unify to `run` everywhere (a partial rename worsens the split — the 7 `compute` passes outside this scope must move in the same pass).
- 🟢 S3 · sema `hir_checks/trait_conformance.rs` (D-02) — `check_class_against_trait` (error-pushing, one iface) and `class_conforms` (bool, full closure) share the resolve+signature loop; a shared `classify_slot`/`iter_class_trait_violations` helper must **preserve** that the bool path does NOT gate on `impl_throws_within_contract` (else generic-bound structural satisfaction would newly reject throws-beyond-contract — a behaviour change).
- 🟢 S3 · sema `hir_passes/self_tail_call/{mod.rs:200,rewrite.rs:84,rewrite.rs:160}` (S3-3) — the full `HirStmtKind` pass-through arm is enumerated three times in one pass; collapse behind a `classify_stmt → {TailReturn, IfBranch(..), Other}` classifier (TRE-sensitive; the three non-pass-through arms genuinely differ — count vs mutate vs else-if link).
- 🟢 S4 · sema `hir_passes/*/tests` (S3-5/D4) — near-identical fixture builders (`local`/`arith`/`lit`/`param`/`while_loop`) copied across every pass's test module; a shared `hir_passes::test_fixtures` helper shrinks the copy-paste (test-only, no production change).
- 🟢 S3 · sema call-dispatch `hir_builder/expr/dispatch/calls/method.rs` residuals — (a) `value.staticMethod()` drops the value receiver's side effects (`getThing().staticMethod()` loses the `getThing()` eval); needs a language-policy call (reject with a `::` hint vs sequence the receiver as a block-expr) — @architect/@diagnostics; (b) generic subst along `base_chain` for an inherited generic method reordered at `extends B<V,U>` (à confirmer Axle even allows type-param reordering at inheritance); (c) `BuiltinClass::notAMethod()` — emit a targeted `method_not_found` on the builtin class instead of the `lookup_type` fall-through (diagnostic quality). *(The `finish_method_call` extraction that unified the two method-call tails and closed the static-path missing-generic-subst asymmetry landed in this pass.)*
- 🟢 S3 · sema `hir_builder/pipeline/orchestrate.rs:85` (`build` 6 positionals; `multi`/`set_base` positional bools) — group the workspace identity into a `WorkspaceLayout { crates, shape, crate_names, root_bin }` param-object and replace the positional bools with `BuildShape`/`IdView` enums (CONV-013/14/15); sibling of the `AnalysisMode` item above, deferred with it.
- 🟠 S2 (needs @architect) · sema `hir_passes/escape/collector.rs` ↔ `escape/arena/escape.rs` (escape audit S2-02) — the two escape-position walkers enumerate the same HIR positions with different `mark` semantics (stack: `mark_if_heap`; frame: `mark_frame`/`place_child`), parity held by comment not construction. A missed position on the arena side is a UAF (an alloc promoted to arena while it frame-escapes). Fix = extract a shared `EscapePositions` iterator that enumerates once, each pass supplying its `mark` — genuinely @architect-scale (the semantics differ, so the extraction must preserve the stack-vs-frame distinction); a shallow structural parity test would not catch a real divergence, so deferred rather than half-covered.
- 🟢 S3 · sema `hir_builder/ctx/lower_ctx.rs` (LowerCtx audit S2) — `LowerCtx`'s 19 fields span 3 cohesive clusters (`GenericInstState {instances, param_bounds, trait_impl_self, depth}`, `CrateResolution {current, dep_aliases, exports}`, `LowerFlags {is_stdlib_module, inline_trivial, require_main, strict_error_model}`) that should become `Default`-constructible sub-structs so `new()` shrinks per cluster. Deferred: the field accesses spread across `stdlib_class/instantiate/*` and crate-resolution sites (not localizable to `lower_ctx.rs` alone), so it fails the "green + localized" bar and must be staged with the file split (already tracked above).
- 🟢 S3 · sema `hir_builder/stmt/{exceptions,var_decl}.rs` (LowerCtx audit S3) — a `declare_storage_local` carrier method (alloc + `current_locals.push` + `scope.declare`) was proposed to fold the 3 backing-storage-binding sites. Deferred: `push_local` already centralizes the `HirLocal` construction for `lower_catch`/`lower_resource`, while `var_decl` needs a raw push (stamps `static_buf_count`) and `lower_catch` declares inside a `with_scope` closure — the three genuinely diverge, so one helper would cleanly serve at most one site without reducing the triplication the finding targets.
- 🟢 S3 · sema `hir_checks/ownership/flow/walk/stmt.rs:32,116` (ownership audit S3-5) — the flow walk does not truncate at `Return`/`Throw`: statements after a diverging stmt still mutate the lattice, so a `consume` in dead code after a `return` can be flagged (over-reports, the safe side — never a missed escape). Fix = thread a `diverged` flag and skip lattice mutation (still descend for nested-block local collection) past an unconditional diverge; pairs with the deferred E0507 (free-in-unreachable-branch) work, so staged with it.
- 🟢 S3 · sema `hir_passes/drop_insertion/mod.rs` (drop audit F7) — `mod.rs` holds `run` + `rewrite_function` + the full `Walker` struct + shared predicates (CONV-019 says a `mod.rs` is wiring + re-exports). Under the 450 production cap (≈407), so organic: extract the driver into `driver.rs`/`walker.rs`, leaving `mod.rs` the `mod`/`pub use` + shared predicates.
- 🟡 S3 · sema `hir_passes/drop_insertion` (drop audit F8) — a possessing binding declared inside a value-block in a **for-init** (`for (let n = match k {…}; …; …)`) is never passed to `rewrite_value_blocks` (the `ForLoop` arm is a no-op there, and the manual init routing goes straight to `handle_stmt`), so its cleanup is not inserted → rare leak (memory-safe; symmetric with the documented `Synchronized.lock`/`ForOf.iterable` omissions). Fix = rewrite the value-blocks of `s.init` in the `ForLoop` arm of `handle_stmt`, or fold it into the documented omission strategy.
- 🟢 S4 · sema `hir_passes/escape/collector.rs`/`arena/escape.rs` (escape audit S3-03) — `visit_block` marks the queue-expression of *every* nested block as escaping, not just a function-body tail (conservative, sound; costs perf — an alloc that could be stack/arena stays heap when it is an inner `{ … }` tail). Refine only under a measured bench (→ @perf); needs threading an `is_fn_body_tail` bit.
- 🟢 S4 · sema `hir_builder/synth_dtor` (ctor/dtor audit S2-001) — an explicit `drop()` owns all its cleanup (the synthesiser appends no per-field free to an explicit dtor, doc realigned). A heap field a user forgets to release in an explicit `drop()` therefore leaks with no diagnostic; an optional warning/E0xxx ("owned heap field not released in explicit `drop()`") needs a code allocation + diagnostics design — @diagnostics.
