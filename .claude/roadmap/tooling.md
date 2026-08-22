# Tooling & infrastructure 🛠️

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Outillage compilateur, LSP, CLI, tests d'infrastructure, benchmarks.*

---

### 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl). See
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

**Known navigation gap.** `await all futures` (the sugar spelling) can never
resolve to `JoinCreate`: sema stamps it with the exact same span as its
wrapping `Await`. Not fixable inside `axle_lsp`; tracked with the root cause in
[`lsp-roadmap.md`](lsp-roadmap.md) §"P1 — Navigation completeness" for
`@architect`/`@dev`.

#### 7.1 Editor distributions

Client-side editor packagings, distinct from the server-side LSP work
(see [`lsp-roadmap.md`](lsp-roadmap.md)).

- **VSCode extension** — `editors/vscode/` with `package.json`,
  TextMate grammar (`syntaxes/axle.tmLanguage.json`), and a thin
  `extension.ts` that spawns the `axle-lsp` binary via
  `vscode-languageclient`. Marketplace publishing once
  syntax-coherence sweep (§15.5) stabilises the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

### 9. CLI / tooling

> Scoping note: the flags below (`--sanitize`, `-g` DWARF, `--no-strip`,
> the valgrind memcheck hook, the musl lib-list) all bottom out in
> **`axle_codegen`** — the linker invocation (`binary/linker.rs`
> `configure_unix_linker`) and the instrumentation / debug-info emitters —
> not in `axle_cli`. They are CLI-*surfaced* but codegen-*owned*, so a
> pure-CLI pass cannot land them without a matching codegen change (add
> the flag to `PipelineOptions`, thread it through `make_compiler`, and
> implement the behaviour in the codegen linker/emitter). Tracked here as
> the driver-side entry points; the mechanism is a codegen item.

#### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`. (codegen: pass
      `-fsanitize` instrumentation + link the sanitizer runtime.)

#### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`). (codegen emitter.)
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
      (codegen: the strip decision is in `binary/linker.rs`, not the CLI.)
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

#### Tests stress (fixtures missing)

- `binary_emit/` end-to-end (compile + run + exit code check)
- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

#### Link-target coverage

- **musl / non-glibc Unix unsupported** — `configure_unix_linker`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

#### Workflow

- The cross-pass invariants suite (23 tests) in
  `crates/2-sema/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

#### Compiler observability + profiling tooling

Source : `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

- **`tracing` migration.** Replace ad-hoc `eprintln!` in compiler
  internals with `tracing` macros + `RUST_LOG`-filtered subscriber,
  so users can selectively enable per-pass / per-crate diagnostic
  output without recompiling.
- **DWARF emission (real impl).** `-g` / `--debug-info` ships as a
  CLI flag but the underlying `DebugInfoBuilder` calls are stubs —
  source-line tables aren't emitted, types aren't described, no
  variable scope info. Needed for gdb / lldb / `perf` symbolisation
  to be useful at all.
- **Hardware-counter collection wrapper.** §10 of the guide
  documents how to read `perf stat` (cache misses, branch
  mispredicts, TLB faults) but provides no tooling to auto-collect
  and correlate with the existing flamegraph harness. A `cargo
  run -p axle_bench -- profile` wrapper is the natural home.

---

### 16. Testing infrastructure

Surfaced by the sprint-01 test-coverage review (folded here; the
snapshot doc is retired).
Beyond the resumption checklist in §12, three coverage gaps need
dedicated infrastructure :

#### 16.1 Concurrency / race fixtures

Zero fixtures today exercising the runtime under multi-thread
load. Need : refcount drop race (1k threads dec'ing the same
ptr), mutex contention (100 threads on one key), spawn-join race
(10k spawn+join cycles), arena re-entrance guard
(`C-01`/`H-04`). Likely under `tests/stress/concurrency/` with
manual `cargo test --release -p axle_runtime`.

#### 16.2 Property-based tests (proptest)

Targets : AST↔HIR roundtrip stable, HIR→LLVM-IR emission
deterministic, `const_fold` idempotent, `escape::collector`
monotone in marking, type-inference deterministic across permuted
input order. ~5–7 days of infrastructure + first targets.

#### 16.3 Snapshot tests (insta) for LSP / diag / IR

Today no insta tests. Add for : LSP responses (hover / completion
output), diagnostic ariadne output (one snapshot per E-code), IR
dumps for critical samples (`try_catch_basic.axle` and friends).
Tripwire for refactors that silently change user-visible output.

#### 16.4 Fuzz harness integration

See §15.3 — fuzz/ is its own workspace but the regression promotion
path lands tests in this main workspace's `tests/regression/`.
Once fuzz lands, this section becomes the home for cross-referencing.

#### 16.5 Watchdog fixture coverage

`tools/watchdogs/test_watchdogs.sh` is what separates "this gate found
nothing" from "this gate looks for nothing" — it runs a covered gate against
a fixture it must reject and one it must accept. **Most gates are not
covered.** The uncovered ones are green in CI on the strength of their
pattern never having been shown to fire. The harness prints the ratio it
achieves on every run, so the size of the gap is read off the run rather
than off a number written here, which would rot.

The cost of that is measured, not hypothetical. `check_no_burst_builder.sh`
reported OK over 68 raw `cg.mcg.builder` calls because it grepped a dotted
chain on one line and rustfmt splits it across three.
`check_hir_read_is_confined.sh` met the same trap on `cg.hir`: a single-line
grep saw 4 accesses where 14 were live, and one of the ten it missed
(`cg.hir` ending a line, the chain continuing below) was invisible to *two*
hand-written greps before the fixture forced the third pattern out.

The rule for closing the gap: a gate earns a fixture pair when it is next
touched, and the `bad` fixture must plant the shape the gate did **not**
previously see — a fixture that only replays what the pattern already caught
proves nothing. Write the pattern against the *rustfmt-formatted* shape of
what it forbids.

Priority order for the remaining gates, by what a blind spot costs:
`check_no_unwrap.sh` / `check_no_panic_family.sh` (a surviving panic crosses
the FFI edge), `check_no_kind_match_outside_dispatcher.sh` and
`check_no_hir_walker_in_codegen.sh` (CONV-001 drift — the miscompile class),
`check_no_inline_threshold.sh` (SSOT drift), then the rest.

#### 16.6 Residue of the responsibility campaign

**The seven `HirNodeId`-keyed side tables are still double-written.**
`div_guard_safe`, `loop_invariant_divisors`, `nonneg_values`,
`assume_suppressed`, `inlined_ctor_sites`, `discharged_faults`,
`call_site_unwind_cleanups` all live on `HirProgram` beside the field each
fact now also occupies on its node. Their remaining readers are sema-internal,
which is why they were kept; retiring them is a reader migration, one table at
a time. The hazard is written into `hir_codegen/read/program.rs`: a keyed
entry does not follow a cloned subtree, and `inline_trivial` / generic
instantiation renumber what they copy, so a copied allocation or await loses
its cleanups and every owned local live in the frame leaks on that unwind edge.

**Two sema-lowering findings no lot claimed.** `HirPattern::Unsupported(String)`
— sema knows why a pattern is unsupported and forgets the reason into a string;
a typed reason has to cross the HIR serde boundary, so it needs its own pass
with the `stdlib_meta.bin` tripwire in mind. And a `struct` literal may omit a
pointer field with no diagnostic, which needs an E0xxx and its samples.

---

#### 15.2 Incremental build / function-level cache

Source : `.claude/audit/design/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week.

Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions.
Architecture target : §2 of the audit (Salsa-style queries,
content-hash inputs, per-FunctionId memoization). Phase 0 design
is done on paper. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

**Reste (le vrai chantier §15.2)** :
- **Multi-crate caching** — `build_project_command`'s ≥2-crate branch is
  not wired; its key needs every crate's merged source folded in (and
  ideally per-crate, so editing one crate rebuilds only it).
- **Skip parse/sema too** — the first slice still runs `resolve()`
  (lex+parse of every module) before the key check; only codegen+link
  are skipped. A pre-resolve input-fingerprint (raw file bytes + import
  graph) would skip the front-end as well.
- **Per-`FunctionId` memoization** — the real Salsa-style target: a
  body-only edit recompiles one function, not the whole unit. Needs the
  query/fingerprint layer from the audit's §2, unbuilt.
- **Cache eviction / GC** — `.axle-cache/` grows one stamp per distinct
  output name; no pruning of stale stamps yet (cheap — a few bytes each —
  but unbounded over a project's lifetime).

#### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/design/FUZZING_18_05_2026.md` (trimmed to the
residue — the base infra shipped). The `crates/axle_fuzz` workspace
exists (excluded from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`), the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed. Remaining, genuinely unbuilt:

- **Structured/type-directed generators** (`arbitrary`-based `ast_gen` /
  `hir_gen` / `ty_gen`) — the audit's largest deliverable; the shipped
  harnesses drive raw bytes through the real pipeline instead. (Also
  tracked in §0.2.)
- **`fuzz_roundtrip_source`** — O0-vs-O3 self-differential miscompile
  harness.
- **Triage tooling** (`triage.sh`, `classify.sh`, `update_regression.sh`)
  + auto-promotion of minimised crashes to `tests/regression/`. *Partial:* the
  committed regression home now exists — `crates/axle_fuzz/regression/<target>/`
  (version-controlled, unlike the gitignored `corpus/`), re-seeded into the live
  corpus by `seed_corpus.sh` on every run and replayed on the stable toolchain
  (see the mirrors below). `regression/README.md` documents the
  `tmin` → commit → re-seed promotion flow. The one live crash
  (`fuzz_hir_meta_roundtrip` unstable roundtrip) has a
  reserved slot + drop instructions but **no committed seed yet**: minting one
  requires a fuzz run to reproduce and minimise (an unverified seed is
  decoration — repo doctrine). The auto-`classify.sh` scripts are still unbuilt.
- **Fuller oracle coverage** — only I-SEMA-3/5 and I-CG-3 are enforced today; the
  rest of the §5 invariant catalogue is aspirational.

### 18. Multi-language benchmark infrastructure

Phase C (the benchmark runner) is shipped in-tree as `crates/6-tools/axle_bench/`
(`axle bench --compare cpp,rust`, `axle profile`), and a multi-language
corpus already lives under `tests/bench/` (`mandelbrot`, `nucleotides`,
`arena_micro`, `simd_sort`, …) — `http_server` is a separate, dedicated
cross-language harness under `tests/http_server/` (its own driver +
runners), not part of this per-language-adapter corpus. The standalone
phased plan
was retired: Phases A and D–G assumed a 3-repo **GitLab** topology
(`axle-dev` / `axle-benchmarks` / `axle-website`) that was not adopted —
this repo ships the runner in-tree and uses GitHub Actions. The only live
backlog is **Phase B's named comparable suite** (`matmul_128`,
`primes_sieve`, `string_concat`, `fibonacci_recursive`, `nbody` + the
`ownership_chain` / `exception_polling` / `arena_alloc` micros), which do
not yet exist under those names. The greenfield sister-repo / website
phases below are kept only as the original sketch — treat the GitLab/CI
specifics as obsolete.

Each Phase-B entry is a three-language triple (`<name>.axle` + `.rs` +
`.cpp` under `tests/bench/<category>/<name>/`) plus a `manifest.json`
blurb, and is only landable once all three compile and agree on output —
so it belongs to a session that can build and run, not a no-build infra
pass. Do not commit a bench triple that has not been compiled and shown to
produce identical results across languages (a broken bench is worse than a
missing one: the runner reports it as a language-speed reading).

#### 18.1 Phase A — `axle-benchmarks` repository init

New sister repo next to `axle-dev`. Directory layout
(`benchmarks/<name>/<lang>/`), `bench.toml` per-benchmark
convention (timeout, iterations, compile flags per language),
shared `tools/run.sh` orchestrator, `docs/adding-a-benchmark.md`
contributor guide, LICENSE.

#### 18.2 Phase B — Initial benchmark suite

Ten benchmarks split across the comparable / Axle-only / flame
buckets :

- **Multi-language (5)** : `matmul_128`, `primes_sieve`,
  `string_concat`, `fibonacci_recursive`, `nbody`. Axle / Rust /
  Go / C / Zig / TypeScript-bun implementations.
- **Axle-only (3)** : `ownership_chain` (move semantics
  micro-bench), `exception_polling` (try/catch overhead),
  `arena_alloc` (arena vs heap throughput).
- **Flamegraph targets (2)** : selected from above for
  per-release SVG generation.

#### 18.3 Phase D / E — CI pipeline

- `axle-benchmarks/.gitlab-ci.yml` (or GH Actions equivalent) with
  a **quick** mode (10 runs/lang, ≤ 10 min) on every push to
  trigger the multi-project pipeline, and a **deep** mode (50
  runs + perf-event capture + flamegraph SVG) gated to weekly /
  nightly.
- `axle-dev` ships a `publish_binary` job that pushes the
  newly-built `axle` binary to the bench repo before the deep
  run kicks off, so benchmarks track main without manual sync.

#### 18.4 Phase F — `/performance` dashboard

axle-website route consuming the latest bench output :

- Grouped bar charts (compile time / exec time / binary size)
  per benchmark × language.
- uPlot or Chart.js for client-side rendering.
- Lazy-load SVG flamegraphs (don't bundle MB of SVG into the
  initial page).
- Methodology section + hardware metadata header so numbers stay
  interpretable across hardware refreshes.

#### 18.5 Phase G — Long-tail

- Ratchet : `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses > N% vs the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

---

### 23.1. Volumes de runner résiduels — le disque du VPS se remplit 🟠

Trois fuites étaient **dans le dépôt** et sont fermées (voir le commit qui
porte ce paragraphe) : `test:coverage` cachait `target/` sous une clé statique
en `pull-push`, `fuzz:*` cachait `crates/axle_fuzz/target/` par cible **et** un
corpus qui ne fait que croître, et quatre clés distinctes stockaient le même
registre cargo. Ce qui reste est **côté runner**, hors de portée du dépôt.

Le reste s'accumule à trois endroits, et aucun ne se vide tout seul :

1. **Les couches des anciennes `$CI_REGISTRY_IMAGE/ci:latest`.** Le suspect
   principal. L'image CI est lourde (LLVM 21 + Rust + nightly + cargo-fuzz +
   llvm-tools) et republier `ci:latest` laisse la précédente sur le runner en
   couches non taguées, que rien ne retire. Aucun job du dépôt ne construit
   d'image — elles sont seulement tirées, et jamais élaguées.
   Parade : `docker image prune -af --filter "until=168h"` en cron.
2. **Volumes de cache dont le projet ou le slot n'existe plus.** Le
   `config.toml` du runner déclare bien `volumes = ["/cache"]` avec
   `disable_cache = false`, donc les volumes sont **nommés et bornés en
   nombre** (`runner-<token>-project-<id>-concurrent-<slot>-cache-<hash>`,
   soit projets × slots) — ce ne sont pas des volumes anonymes par job. Ce qui
   grossit est leur *contenu*, un zip par clé de cache, ce que les correctifs
   `target/` ci-dessus bornent. Restent ceux devenus orphelins :
   `docker run --rm -v /var/run/docker.sock:/var/run/docker.sock
   gitlab/gitlab-runner-helper:x86_64-latest clear-docker-cache`.
3. **`/var/run/docker.sock` monté dans chaque job.** Aucun pipeline d'ici ne
   s'en sert. Il donne à n'importe quel job un accès root à l'hôte via le
   daemon, et les couches que produirait un *autre* projet du runner tombent
   sur le même disque. À retirer du `config.toml` si rien n'en dépend.
4. **Le répertoire de build** (`/builds/<groupe>/<projet>`), réutilisé entre
   jobs. `GIT_CLEAN_FLAGS` vaut `-ffdx` par défaut, ce qui efface `target/` à
   chaque job ; si quelqu'un l'a mis à `-ffd` ou `none` sur ce runner, `target/`
   y grossit exactement comme il grossissait localement (209 Go mesurés sur
   la machine de dev, dont 66 Go de `incremental` sur 317 592 fichiers).

À faire, dans l'ordre de rendement : relever lequel occupe le disque —
`docker system df -v` puis
`du -sh /var/lib/docker/overlay2 /var/lib/docker/volumes /builds` (overlay2 =
les images, volumes = les caches, /builds = les répertoires de travail) — puis
appliquer le cron. Rien de tout ça n'est versionné ici — d'où cette entrée plutôt qu'un
correctif.

