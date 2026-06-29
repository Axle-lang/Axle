# Bugs — Stdlib metadata serde & FFI lockstep

**Date:** 2026-06-29

**Lens:** Bug-hunt on the `stdlib_meta.bin` serde pipeline and the `.axle`↔`native/*.rs` FFI-mangling lockstep — the fragile, load-bearing seam between stdlib-build-time and user-compile-time. Hunting for: `decode`/`decode_checked` failure modes that make the compiler unusable on load; schema-version skew that silently mis-decodes (positional bincode); a serialisable HIR field added without a `CURRENT_SCHEMA_VERSION` bump or `#[serde(default)]`; `build.rs` panics on FFI divergence; and silent metadata drift that resolves the wrong stdlib symbol. **Read-only audit — no code edited, no test contract touched.**

Scope read:
- `crates/axle_hir/src/stdlib_metadata/{mod,types,defaults}.rs`
- `crates/axle_stdlib/build.rs` + `build_modules/{metadata,native_scan}.rs`
- `crates/axle_runtime/build.rs` (the sibling `runtime_meta.bin` emitter)
- Production loaders: `crates/axle_cli/src/pipeline/mod.rs`, `crates/axle_lsp/src/stdlib.rs`
- `crates/axle_stdlib/tests/ffi_symbols.rs` (the existing schema tripwire)

---

## Résumé

The codec itself is solid: `encode`/`decode` are a single SSOT pair (`mod.rs:123-143`), `decode` rejects trailing bytes, `decode_checked` rejects a stale `schema_version` loudly via a typed `MetaDecodeError` (`mod.rs:155-164`), and the new serialisable fields (`traits`, `doc`, `is_static`, `ctor_*`, `generic_params`, `method_slots`) all carry `#[serde(default)]`. The CLI production loader fails loud on a corrupt/stale blob (the canonical "binary corrupt — reinstall"), and the LSP degrades instead of crashing. Those are the right shapes.

The exposure is **not** a missing `#[serde(default)]` today — it is the **discipline-only protection around `HirFunctionExport::generic_body: Option<HirFunction>`** (F1) and **two loader paths that decode *unchecked*** where the CLI decodes *checked* (F2, F3). Because the blob is bincode (positional, non-self-describing), a same-numbered schema carrying a changed `HirFunction` shape, or a schema-skewed runtime blob fed to an unchecked `decode`, mis-decodes *plausibly* rather than failing — i.e. silent metadata drift → wrong stdlib symbol / miscompiled generic body. Cargo's rebuild heuristics mask F1 in a clean tree; nothing else does.

No finding rises to a confirmed S1 crash on the current tree. The headline items are latent/robustness (S2-class consequence if triggered) plus several low-severity drift smells. None of this is a regression of an existing watchdog.

Severity legend: 🔴 S1 crash/corruption · 🟠 S2 silent drift/miscompile (latent) · 🟡 S3 robustness/edge.

---

## Findings

### F1 🟠 (latent) — `generic_body` embeds a full `HirFunction`; the only guard against shape-drift is a *manual* `CURRENT_SCHEMA_VERSION` bump

`crates/axle_hir/src/stdlib_metadata/types.rs:280-281` and `:294-295`:

```rust
#[serde(default)]
pub generic_body: Option<crate::HirFunction>,
#[serde(default)]
pub generic_body_refs: Option<GenericBodyRefs>,
```

The doc on these two fields (`types.rs:277-279`, `:290-293`) is explicit and correct: the `#[serde(default)]` here is **only** to keep the derive total — it is **not** a wire-compat mechanism, because the bincode blob is positional. Any change to the serialisable shape of `HirFunction` *or any type transitively reachable from it* (`HirBlock`, `HirStmt`, `HirExpr`, `HirType`, `HirLocal`, `HirParameter`, …) silently changes the on-disk byte layout of `stdlib_meta.bin`. The stated protection is: bump `CURRENT_SCHEMA_VERSION` (`types.rs:13`, currently `7`) so `decode_checked` rejects an older blob.

The gap: **`decode_checked` can only catch an old blob carrying an *old* schema number** (`mod.rs:157`). It cannot catch a *new* `HirFunction` shape that ships under the *same, un-bumped* schema number — bincode will read the new field bytes from the old offsets and either:
- error out → the CLI's `.expect(...)` (`pipeline/mod.rs:84`) turns it into a hard "binary corrupted — reinstall" panic; **or**
- decode *plausibly* into a structurally-valid but semantically-wrong `HirFunction` → a **miscompiled generic instantiation** of `ArrayList`/`HashMap` with no diagnostic (the costliest drift, per CONV-001's rationale).

This is masked in a clean build because a change to `axle_hir` is a build-dependency of `axle_stdlib`/`axle_runtime`, so cargo re-runs `build.rs` and regenerates the blob in lock-step. It bites when a **stale artifact** meets a **mismatched compiler**: an incremental `$OUT_DIR/stdlib_meta.bin` that cargo failed to invalidate, or a distributed `axle` binary paired with a separately-cached blob.

**The real hole is the missing tripwire.** CONV-026 documents that `HirFunction` *grows analysis-phase fields over time* — exactly the type embedded here. A `@dev` adding a field to `HirFunction` has:
- no compile error (the `#[serde(default)]` keeps the derive total),
- no failing test — `ffi_symbols.rs:227` (`stdlib_meta_deserializes_with_current_schema`) only asserts `meta.schema_version == CURRENT_SCHEMA_VERSION` against the **freshly rebuilt** blob, so it is always trivially green in the same build and *cannot* observe the old-shape/new-shape mismatch,
- only a prose comment two structs away reminding them to bump the schema.

**FIX (no code change made — proposed):** add a mechanical guard so the schema bump is not discipline-only. Options, in order of strength:
1. A test that hashes the structural layout of `HirFunction` (e.g. a `#[test]` asserting a checksum/`size_of` + a hand-maintained field-count constant) and is keyed to `CURRENT_SCHEMA_VERSION`, so adding a field reddens it until the version is bumped. (à confirmer: feasible without reflection — a field-list `const` + a derive-macro-free manual assert.)
2. Stop embedding `HirFunction` wholesale: serialise `generic_body` through a dedicated *export* struct (the same shallow-mirror discipline `mod.rs:14-20` already mandates for `HirType`/`HirFunction`), so the blob layout depends only on types declared *inside* `stdlib_metadata`, not on the evolving compiler HIR. This is the architecturally consistent fix and removes the drift channel entirely.
3. At minimum, document the missing tripwire in `.claude/roadmap/remaining.md` so it is tracked rather than living only in a struct-field comment.

---

### F2 🟠 (latent) — LSP merges the runtime blob with **unchecked** `decode`, while the CLI uses `decode_checked`; a schema-skewed-but-structurally-valid runtime blob is merged as garbage

`crates/axle_lsp/src/stdlib.rs:44-47`:

```rust
fn merge_runtime_modules(meta: &mut StdlibMetadata) {
    let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) else {
        return;
    };
```

Compare the CLI, which is correct (`crates/axle_cli/src/pipeline/mod.rs:95`):

```rust
let runtime = StdlibMetadata::decode_checked(axle_runtime::RUNTIME_METADATA).expect(...);
```

The LSP decodes the runtime blob **unchecked**. The `schema_version` is the first field, so `decode_checked` would catch a skew — but plain `decode` does not look at it. A non-empty `RUNTIME_METADATA` whose schema differs but whose bytes still satisfy bincode's positional reader decodes into a *plausible* `StdlibMetadata`, and `merge_runtime_modules` folds its (mis-decoded) classes into the stdlib view (`stdlib.rs:53-56`). Result: silent wrong class shapes in hover/completion — the "silent metadata drift" the lens targets, even if only on the LSP surface.

This also reads as an inconsistency in intent: the *stdlib* blob in the same LSP function **does** use `decode_checked` (`stdlib.rs:23`) and degrades on mismatch; only the *runtime* arm dropped to unchecked `decode`.

**FIX:** use `StdlibMetadata::decode_checked` in `merge_runtime_modules` and treat a `SchemaMismatch`/`Bincode` error like an empty blob (skip the merge, log via `tracing::error!` + set `LOAD_FAILED`), matching the existing degraded-mode contract (`stdlib.rs:19-31`). Today, an *empty* runtime blob already decodes-Err and is skipped; the change only hardens the *non-empty skewed* case.

---

### F3 🟡 — `build.rs::runtime_metadata()` swallows a corrupt/non-empty runtime blob with `.ok()` → exception roots silently vanish from prediscovery

`crates/axle_stdlib/build.rs:971-981`:

```rust
fn runtime_metadata() -> Option<&'static ...StdlibMetadata> {
    ...
    if axle_runtime::RUNTIME_METADATA.is_empty() {
        return None;
    }
    axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA).ok()
    ...
}
```

A **non-empty** runtime blob that fails to decode (truncation, or a schema skew that `decode` doesn't check — F2's cousin) becomes `None` via `.ok()`. Prediscovery then runs without the runtime base (`build.rs:134`, `prediscover_stdlib_classes(..., None)` path at `:605-608`). The consequence is not a crash but a **misdirected** one: `class IOException extends Exception` (where `Exception`/`Throwable` live in `axle_runtime/axle/lang.axle`) loses its base, and the stdlib module's sema fails later (`parse_axle_file`, `build.rs:526`) with a generic "undefined type Exception" rather than the true cause "embedded runtime metadata is corrupt". The build still fails (good), but the message points at the wrong layer — costly to triage.

**FIX:** distinguish empty (`None`, documented "no runtime classes") from a non-empty decode failure: on the latter, surface a `BuildError`/`cargo:warning=` naming `runtime_meta.bin` as corrupt instead of silently degrading. Prefer `decode_checked` here too, so a schema skew is named explicitly.

---

### F4 🟠 (latent) — `#[serde(skip)] OnceLock` class index + `derive(Clone)` + post-clone mutation of `modules` is an unsound combination if the index is ever warm at clone time

`crates/axle_hir/src/stdlib_metadata/types.rs:17` derives `Clone` on `StdlibMetadata`, whose `class_index` (`types.rs:39-40`) is a `#[serde(skip)] OnceLock<HashMap<String,(usize,usize)>>` caching `(module_idx, class_idx)` pairs into `self.modules` (`mod.rs:237-255`).

`build.rs::prediscover_stdlib_classes` (`:605-608`) does `meta = base.clone()` on the `runtime_metadata()` value, then **mutates** `meta.modules` — `sm.hir.classes.extend(...)` (`:794`) and `meta.modules.push(...)` (`:798`). `OnceLock: Clone` copies the *initialised* value if present. So if `find_class_any_module` were ever called on the runtime base before the clone, the clone would carry a **warm index whose `(module_idx, class_idx)` no longer match the mutated `modules`** → `find_class_any_module` returns the wrong class (silent symbol drift), or an out-of-range `(mi, ci)` that `modules.get(mi)?` turns into a spurious `None`.

On the current tree this is **not triggered**: `runtime_metadata()` returns a freshly-decoded value (cold `OnceLock`) and the only consumer before the clone is the clone itself (à confirmer — no `find_class_any_module` call observed between decode at `build.rs:978` and the clone at `:606`). But the pattern is a latent landmine: any future "look up a runtime class, then extend modules" ordering silently corrupts the index. The same shape exists wherever a decoded `StdlibMetadata` is cloned-then-mutated.

**FIX:** make the cache safe-by-construction rather than safe-by-ordering — either skip-clone the index (a manual `Clone` impl that resets `class_index` to `OnceLock::new()` on clone, so a clone always starts cold), or invalidate it on any `modules` mutation. A manual `Clone` resetting the cell is the smallest correct change and documents the "derived state is never cloned" intent.

---

### F5 🟡 — Shipped blob's `internal_functions` carries ≤3 roles while `defaults.rs` declares 14; production codegen reads `with_defaults()`, so the shipped map is dead/misleading state

`build_modules/metadata.rs:671-679` (`internal_role_for`) maps **only** `__string_concat → StringConcat`, `__array_index_get → ArrayIndexGet`, `__array_index_set → ArrayIndexSet`. Everything else (`StringifyAndConcat`, `RangeExclusive`, `RangeInclusive`, and all runtime-primitive roles `Throw`/`Free`/`Arena*`/`Shared*`/`Refcount*`) returns `None` and is dropped (`metadata.rs:391-400`). So the shipped `stdlib_meta.bin` ships an `internal_functions` map of at most 3 entries.

Meanwhile `stdlib_metadata/defaults.rs:13-28` (`ALL_INTERNAL_ROLES`) and its exhaustive `default_qualified_name` (`:45-71`) guarantee bindings for **all 14** roles, and a test asserts the full coverage (`defaults.rs:101-115`). The two "sources of truth" for internal-role bindings disagree.

This is **not a production crash today** because the only production reader of `internal_functions` is codegen's `AbiResolver::resolve_internal` (`abi_resolver.rs:42`), and the CLI codegen path never injects the shipped blob's map — `make_compiler` (`pipeline/mod.rs:249-265`) sets no metadata, so the Compiler falls back to `StdlibMetadata::with_defaults()` (`compiler/pipeline.rs:32`), which has all 14. And the single production `resolve_internal` call site uses `StringConcat` only (`hir_codegen/.../expr/strings.rs:43`), which the shipped map *does* carry. So the shipped 11-role gap is currently unobservable — the shipped `internal_functions` map is effectively **dead data**.

The risk is forward-looking drift: a future consumer that reads the *shipped* blob's `internal_functions` (rather than `with_defaults()`) — e.g. a fork shipping a custom stdlib, the documented use case at `compiler/mod.rs:30-31` — would silently miss 11 roles and hit the "no binding for {role}" `CodegenError` (`error/msg/runtime.rs:9`), or worse a wrong fallback.

**FIX:** either (a) populate the shipped blob from `with_defaults()` as the base and overlay the prelude `[internal]` overrides (so the blob is self-sufficient and matches `defaults.rs`), or (b) document at `internal_role_for` that the shipped map is intentionally a sparse *override* layer and that consumers must read it merged over `with_defaults()` — and add an assert at the one merge point. (a) is the drift-proof choice.

---

### F6 🟡 — Prediscovery silently swallows lex/parse failures of a module

`build.rs:612-620` (`prediscover_stdlib_classes`):

```rust
let Ok(text) = fs::read_to_string(&m.axle_file) else { continue; };
let Ok(tokens) = axle_lexer::tokenize(&text) else { continue; };
let Ok(program) = axle_parser::parse(tokens) else { continue; };
```

A module that fails to read/lex/parse here is silently dropped from class discovery, so its classes/enums/traits are invisible to *sibling* modules during their sema. The true parse error is still surfaced later by `parse_axle_file` (`build.rs:137-143` pushes it into `issues`), so the build does fail — but a sibling that referenced the dropped module's class can red first with a confusing "undefined type" instead of the root parse error. Low severity (error is not lost, only mis-ordered), but it muddies triage on the FFI-lockstep seam.

**FIX:** acceptable as-is given the downstream gate, but a `cargo:warning=` on the swallowed `Err` arms would name the real failing module immediately.

---

### F7 🟡 (à confirmer) — `ast_type_to_shallow_ref` collapses unmodeled types to `User("")` (empty-named user type)

`build.rs:959-964`:

```rust
// Fall through for everything we don't model precisely yet.
_ => HirTypeRef::User(String::new()),
```

The prediscovery shallow lowering turns any unmodeled `AxleType` into `HirTypeRef::User("")` — a user type with an **empty name**. This feeds the transient prediscovery metadata that *sibling-module sema* consumes (`build.rs:525`, `for_stdlib_with(discovered_meta)`). A field/param typed `User("")` could mis-resolve or shadow during a sibling's name lookup (à confirmer: whether `find_class_any_module`/`lookup_type` can match an empty key — `mod.rs:237-255` would `.entry("".into())` it into the index). The authoritative shipped blob is later re-derived from sema'd HIR (`build_stdlib_metadata`), so this only affects the prediscovery pass, not the final `.bin`. Low / needs a targeted check.

**FIX:** map the fallthrough to a sentinel that cannot be confused with a real lookup key (e.g. skip the field, or a reserved `User("<unmodeled>")` filtered out of the index), or assert the name is non-empty before indexing in `find_class_any_module`.

---

### F8 🟡 — `eval_enum_discriminant` auto-increment wraps silently on `i64` overflow

`build.rs:676`: `next = disc.wrapping_add(1);`. An explicit `Variant = i64::MAX` makes the *next* auto-increment variant wrap to `i64::MIN` with no diagnostic. The comment (`build.rs:870-874`) says this mirrors `axle_sema`'s enum lowering, so the two stay consistent (a cross-module synthesised enum carries the same tags as the owning module) — which is the right invariant. Flagged only because a silent wrap of a discriminant is a latent foot-gun shared by both sides; if sema ever gains an overflow diagnostic, this mirror must follow (CONV-007-style shared-threshold discipline). Low.

---

### F9 — Robustness note: build-script panics are idiomatic, but one path panics where the rest returns `Err`

`build.rs:340-344` (`rewrite_stdlib_names`) `panic!`s on a generic-mangle failure, and `main` `panic!`s on any `run_pipeline` error (`build.rs:81`). For a *build script* this is the idiomatic surface (cargo prints `error:` + the message), and `CONV-023`'s no-panic rule targets the *compiler* crates, not `build.rs`. No action required — noted only because `rewrite_stdlib_names` sits inside an otherwise `Result`-threaded pipeline, so a `BuildError` return would be more consistent with `emit_stdlib_artifacts`'s style (`:237-248`). Informational, not a bug.

---

## Doublons

- **Schema v4 → v7 / `#[serde(default)]` discipline** overlaps the prior memory note *"doc-comments pipeline (metadata schema v4)"*. That note covered the doc fields being added under `#[serde(default)]`; this audit confirms those are correct and instead isolates the *un-guarded* `generic_body` (F1) as the residual hole — a **distinct** concern from the doc-field additions.
- **F4 (OnceLock clone)** touches the general "HIR clone soundness" surface other sprint-11 audits may sweep, but is **specific** to the `#[serde(skip)]` derived-cache pattern on `StdlibMetadata`, not a generic `clone()`-cost finding (G-1). No overlap with the refcount-aliasing false-positive memory.
- **F2/F3 (unchecked `decode`)** are *not* covered by the unwrap/panic-family watchdogs (`check_no_unwrap.sh` / `check_no_panic_family.sh`): the calls are `decode(...).ok()` / `let Ok(...) else`, which those greps pass. This lens (decode-strictness divergence) is orthogonal to the panic-survival sweeps the other 30 audits ran.
- No overlap with the FFI-arity coherence logic in `native_scan.rs`: that path is correct and well-tested (`:255-321`) — the `collect_axle_native_names` `Err`-on-malformed fix (`:355-359`, its regression test at `:271-279`) already closes the "vacuous pass" hole. Audited, clean, **no finding**.

---

## Synthèse priorisée

| # | Sév | Lieu | Essence | Déclenché aujourd'hui ? |
|---|-----|------|---------|--------------------------|
| **F1** | 🟠 latent | `types.rs:280-295` + `ffi_symbols.rs:227` | `generic_body: Option<HirFunction>` embeds the evolving HIR; schema bump is discipline-only, **no tripwire**; same-schema shape change → silent positional mis-decode (miscompiled generic) | Masqué par le rebuild cargo ; mord sur artefact périmé |
| **F2** | 🟠 latent | `axle_lsp/src/stdlib.rs:45` | runtime blob décodé **unchecked** (CLI = `decode_checked`) → blob schema-skew structurellement valide fusionné en garbage | Non (schémas cohérents en build propre), mais divergence réelle de politique |
| **F4** | 🟠 latent | `types.rs:17,39` + `build.rs:606` | `OnceLock` `#[serde(skip)]` + `derive(Clone)` + mutation post-clone des `modules` → index périmé si jamais chaud au clone | Non (index froid aujourd'hui) — landmine |
| **F3** | 🟡 | `build.rs:978` | `decode(...).ok()` avale un runtime blob corrompu non-vide → racines d'exception disparaissent, erreur sema trompeuse | Seulement si blob runtime corrompu |
| **F5** | 🟡 | `metadata.rs:671-679` vs `defaults.rs:13-28` | blob expédié = ≤3 rôles internes vs 14 garantis ; prod lit `with_defaults()` → map expédiée morte/trompeuse | Non observable en prod (codegen ignore la map expédiée) |
| **F7** | 🟡 (à confirmer) | `build.rs:963` | type non-modelé → `User("")` ; clé vide dans l'index de prédiscovery | À confirmer |
| **F6** | 🟡 | `build.rs:612-620` | erreurs lex/parse avalées en prédiscovery (erreur réelle remontée plus tard, mais mal ordonnée) | Erreur non perdue |
| **F8** | 🟡 | `build.rs:676` | wrap silencieux `i64` sur auto-incrément de discriminant (miroir de sema, cohérent) | Cas limite |
| F9 | info | `build.rs:81,340` | panics de build-script idiomatiques (hors périmètre CONV-023) | n/a |

**Recommandation d'action**, par ordre :
1. **F1** — fermer le trou de tripwire : soit un test de stabilité de layout couplé à `CURRENT_SCHEMA_VERSION`, soit (préférable) remplacer `Option<HirFunction>` par une struct *export* shallow comme l'exige déjà la règle de design de `mod.rs:14-20`. C'est le seul item dont la conséquence est une miscompilation silencieuse non couverte par aucun test ni watchdog.
2. **F2** + **F3** — aligner les deux décodeurs runtime non-checkés sur `decode_checked` (LSP : dégrader ; build.rs : nommer le blob corrompu). Petit diff, ferme la dérive de schéma silencieuse côté runtime.
3. **F4** — `Clone` manuel qui réinitialise `class_index` à froid (safe-by-construction).
4. **F5/F6/F7/F8** — drift smells à tracer dans `.claude/roadmap/remaining.md`, pas urgents.

Aucun S1 confirmé sur l'arbre courant ; le risque dominant est une **miscompilation silencieuse d'instanciation générique** (F1) déclenchée par un `stdlib_meta.bin` périmé face à un compilateur de shape différente — exactement la dérive build-vs-embed que `decode_checked` est censé attraper mais ne peut pas quand le numéro de schéma ne bouge pas.
