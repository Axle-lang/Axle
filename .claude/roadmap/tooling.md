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

- **VSCode extension — marketplace publishing.** `editors/vscode/`
  ships the extension itself (`package.json`, the TextMate grammar
  `syntaxes/axle.tmLanguage.json`, and `src/extension.ts` spawning the
  `axle-lsp` binary via `vscode-languageclient`) and builds a `.vsix`.
  What is left is publishing it, gated on the syntax-coherence sweep
  (§15.5) stabilising the surface.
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
      `inkwell::debug_info::DebugInfoBuilder`, dont aucun appel n'existe
      encore côté codegen : ni table ligne↔source, ni description de
      types, ni portée de variable). Sans ça la symbolisation gdb /
      lldb / `perf` n'a rien à lire. (codegen emitter.)
- [ ] `--no-strip` — ne pas strip les symboles du binaire final. Le
      mécanisme existe déjà mais n'a pas de surface CLI : la décision est
      prise par `binary/linker/flags.rs::elf_strip_flag`, pilotée par la
      sentinelle d'environnement `AXLE_DEBUG_INFO` que `axle profile`
      pose. Reste à la remonter en drapeau.
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

#### Tests stress (fixtures missing)

- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

#### Link-target coverage

- **musl / non-glibc Unix unsupported** — `configure_unix_linker`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

#### Workflow

- The cross-pass invariants suite (13 tests) in
  `crates/2-sema/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

#### Compiler observability + profiling tooling

Source : `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

- **`tracing` migration.** Replace ad-hoc `eprintln!` in compiler
  internals (≈60 sites across `crates/`, outside tests) with `tracing`
  macros + a `RUST_LOG`-filtered subscriber — `axle_lsp` already
  depends on both — so users can selectively enable per-pass /
  per-crate diagnostic output without recompiling.
- **Hardware-counter collection wrapper.** §10 of the guide
  documents how to read `perf stat` (cache misses, branch
  mispredicts, TLB faults) but provides no tooling to auto-collect
  and correlate with the existing flamegraph harness. A `cargo
  run -p axle_bench -- profile` wrapper is the natural home.

---

### 16. Testing infrastructure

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

The cost of that is measured, not hypothetical. The retired raw-builder gate
reported OK over 68 raw `cg.mcg.builder` calls because it grepped a dotted
chain on one line and rustfmt splits it across three.
`axle_internal_lint` `hir-read-outside-reading-surface` met the same trap on `cg.hir`: a single-line
grep saw 4 accesses where 14 were live, and one of the ten it missed
(`cg.hir` ending a line, the chain continuing below) was invisible to *two*
hand-written greps before the fixture forced the third pattern out.

The rule for closing the gap: a gate earns a fixture pair when it is next
touched, and the `bad` fixture must plant the shape the gate did **not**
previously see — a fixture that only replays what the pattern already caught
proves nothing. Write the pattern against the *rustfmt-formatted* shape of
what it forbids.

Priority order for the remaining gates, by what a blind spot costs: the ones
that answer OK over an empty tree, because those cannot tell "nothing is wrong"
from "nothing was read". `axle_internal_lint` `vestigial-handle`,
`axle_internal_lint` `single-libc-binding` and `check_platform_cross.sh` are what is left of
that list. The CONV-001 / CONV-002 gates and CONV-007 are gone from it because
they are no longer text scanners: they are `axle_internal_lint` passes, tested
against source held in the test, over a corpus whose emptiness is itself a
failure.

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

Source : `.claude/audit/design/tooling/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week.

Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions.
Architecture target : §2 of the audit (Salsa-style queries,
content-hash inputs, per-FunctionId memoization). Phase 0 design
is done on paper. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

**Reste (le vrai chantier §15.2)** :
- **Per-crate keying** — the workspace branch *is* wired
  (`build_project_command` → `build_cache::workspace_key`, which folds every
  member's source and its position in the dependency order). What is missing is
  the finer grain: editing one crate still rebuilds the workspace.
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
- **Measure before sizing.** The audit's §0.3 phase split is *estimated*, from
  code size and from other compilers — it was written when nothing instrumented
  the compiler. `axle build --timings` exists now (`axle_common::Profiler`);
  take a real reading before dimensioning the query system by that table.

#### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/design/tooling/FUZZING_18_05_2026.md` (trimmed to the
residue — the base infra shipped). The `crates/axle_fuzz` workspace
exists (excluded from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`) — ten in all, since
`crates/axle_fuzz_kernel` added `fuzz_sema_kernel` / `fuzz_codegen_kernel`,
property oracles for the two L0 kernels — the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed. Remaining, genuinely unbuilt:

- **Structured/type-directed generators** (`arbitrary`-based `ast_gen` /
  `hir_gen` / `ty_gen`) — the audit's largest deliverable; the shipped
  harnesses drive raw bytes through the real pipeline instead. (Also
  tracked in §0.2.)
- **`fuzz_roundtrip_source`** — the O0-vs-O3 differential **oracle exists**
  (`crates/6-tools/axle_cli/tests/integration/opt_floor_equivalence.rs`, exit
  code and stdout compared byte-for-byte across levels, in CI). What is missing
  is feeding it *fuzz-generated* sources instead of the curated corpus — a
  harness wrapper, not an oracle.
- **No sanitizer lane.** `.gitlab/ci/fuzz.yml` has no ASan/UBSan job, which
  blocks every runtime row of the audit's invariant catalogue — those name a
  sanitizer as their check. The heading of this entry promises a "sanitizers
  matrix" that its body never listed.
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

#### 92. L'enveloppe MCP n'a pas d'empreinte déterministe

`crates/7-dev/axle_mcp` rend `verdict` / `summary` / `data` / `truncated` et rien
d'autre. L'empreinte que la spec appelle A2 gate trois comportements annoncés :
`flow.guard` (anti-boucle), un cache adressé par contenu invalidé par la version
du compilateur, et `expect_fingerprint` (un agent qui dit sur quel état il croit
travailler). La brique existe et n'est pas câblée — `axle_stdlib_drift::fingerprint`,
que `tools/health.rs` utilise déjà pour la fraîcheur du stdlib.

Source : [`../audit/design/tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](../audit/design/tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md) §1.

#### 93. Aucune sortie machine sur la CLI

`--format json` ne vit que sur `axle bench` ; `axle check` ne prend que `input` /
`--target` / `--features`, et aucun `--emit` ne sort en JSON. Les diagnostics
typés existent, mais **dans le serveur MCP**, qui lie le compilateur en processus
(`axle_mcp::compile::diag`) — donc le bénéficiaire d'un `axle --format=json`
n'est pas MCP, qui n'en a pas besoin, mais le scripting, la CI et une intégration
éditeur qui ne veut pas lier le compilateur.

---

### 18. Multi-language benchmark infrastructure

The runner is in-tree as `crates/6-tools/axle_bench/`
(`axle bench --compare cpp,rust`, `axle profile`); a multi-language
corpus lives under `tests/bench/` (`mandelbrot`, `nucleotides`,
`arena_micro`, `simd_sort`, …); CI produces `web/bench-input/<name>.json`
from it (`.github/workflows/bench.yml`, `.gitlab/ci/web.yml`) and the
landing site renders it at `/benchmarks`. `http_server` is a separate,
dedicated cross-language harness under `tests/http_server/` (its own
driver + runners), not part of this per-language-adapter corpus.

What is left is the named suite, two dashboard pieces, and the ratchet.

#### 18.2 The named comparable suite

`matmul_128`, `primes_sieve`, `string_concat`, `fibonacci_recursive`,
`nbody` (multi-language), plus the `ownership_chain` (move semantics),
`exception_polling` (try/catch overhead) and `arena_alloc` (arena vs
heap throughput) micros. None exists under those names.

Each entry is a three-language triple (`<name>.axle` + `.rs` + `.cpp`
under `tests/bench/<category>/<name>/`) plus a `manifest.json` blurb, and
is only landable once all three compile and agree on output — so it
belongs to a session that can build and run, not a no-build infra pass.
Do not commit a bench triple that has not been compiled and shown to
produce identical results across languages (a broken bench is worse than
a missing one: the runner reports it as a language-speed reading).

#### 18.4 Dashboard residuals

The `/benchmarks` route
(`web/apps/landing/src/routes/benchmarks/`) renders the per-category
tables from `web/bench-input/`. Still absent:

- Lazy-loaded SVG flamegraphs (don't bundle MB of SVG into the
  initial page) — which also needs a per-release flamegraph target.
- A methodology section + hardware-metadata header, so numbers stay
  interpretable across hardware refreshes.

#### 18.5 Long-tail

- Ratchet : `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses > N% vs the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

---

### 23.1. Volumes de runner résiduels — le disque du VPS se remplit 🟠

Ce qui reste est **côté runner**, hors de portée du dépôt, et s'accumule à
quatre endroits dont aucun ne se vide tout seul :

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


## §25 — Un hôte Windows ne peut pas lier pour Linux

Tout croise **sauf l'édition de liens**. Mesuré sur cette machine :

- le codegen émet de l'ELF x86-64 depuis Windows, sans rien de plus ;
- `cargo build -p axle_stdlib -p axle_runtime --target x86_64-unknown-linux-gnu`
  passe tel quel — ce sont des archives, aucun linker n'est en jeu.
  Les deux `.a` ELF existent.

C'est le driver de liens qui s'arrête, pour deux raisons distinctes dans
[`binary/linker.rs`](../../crates/3-codegen/axle_codegen/src/binary/linker.rs) :

1. `find_on_path` fait `dir.join(name)` sur les noms nus `cc` / `gcc` /
   `clang`. Sur Windows un exécutable est `clang.exe`, jamais `clang` :
   la sonde ne peut structurellement rien trouver, même avec LLVM sur le
   `PATH`. Le message conseille alors `sudo apt install gcc`.
2. La ligne de liens Unix ne porte **ni `--target` ni `--sysroot`** — elle
   suppose que l'hôte *est* la cible. Le fichier le dit lui-même :
   « this code path is gated on `target.is_windows() == false`, which
   never holds on a non-Unix host targeting Unix ».

Ce qu'il faudrait : PATHEXT dans la sonde, un `--target` dérivé de la
cible, et un `--sysroot` que l'utilisateur fournit (ou `zig cc`, qui
embarque la glibc et les CRT). Pour un programme qui nomme des
bibliothèques natives — smalt nomme `X11` et `asound` — il faut de
toute façon les `.so` de la cible : ça reste à la charge de qui croise.

**Ce que ça vaut.** Peu, en pratique : un binaire ELF croisé ne se *lance*
que sous Linux, donc la machine Linux est nécessaire de toute manière, et
là le build natif est une commande. La valeur est ailleurs — un CI qui
produit les artefacts Linux depuis un runner Windows, et un
`axle build --target` qui ne ment pas sur ce qu'il sait faire.

## §26 — R9 ne voit pas ce qu'un `use` lie à travers un seam

R9 ([`ports::surface`](../../crates/6-tools/axle_project/src/ports/surface.rs))
compare un champ et une valeur de haut niveau **seulement** s'ils portent
`pub` : sans la marque, ce sont l'état et les nombres du port, et deux
ports en tiennent de différents par construction.

Pour un champ, l'exclusion est maintenant tenue par sema — un fichier
portable qui lit `seam.champ` non-`pub` prend E0004 sur toutes les cibles
([`sema/checks/visibility.md`](../docs/sema/checks/visibility.md)). Pour
une **valeur**, non : elle se lie par un `use`, que rien ne gouverne à
l'intérieur d'un crate. Un fichier portable qui lie une valeur qu'un seul
port déclare n'est donc pas pré-signalé par R9 ; l'erreur n'arrive qu'au
build de l'autre cible, et c'est précisément l'avance que R9 vend.

Fermer ce reste veut dire comparer les noms réellement importés à travers
le seam — `classify_leaf`
([`use_paths.rs`](../../crates/6-tools/axle_project/src/use_paths.rs)) les
a déjà en main, mais `seams` devrait passer de `BTreeSet<(PathBuf,
String)>` à une carte portant ces noms, à travers `use_paths` → `graph` →
`merge` → `ports::audit` → `ports::surface` et le CLI.

## §42 — Les deux côtés du compteur d'allocations ne couvrent pas les mêmes chemins

`--alloc-stats` redirige `malloc` / `free` via
`axle_codegen::compiler::alloc_stats::redirect_allocators`, qui réécrit les références
**dans le module LLVM**. Or `axle_runtime` appelle `libc::free` depuis son propre
code — 32 sites — et cette archive est *liée*, pas fusionnée. Ces libérations ne
sont donc jamais comptées, alors que l'allocation correspondante, faite par le
module, l'est.

Conséquence : le compteur sous-compte systématiquement les `frees`, et
`frees == allocs` **n'est pas un gate correct** aujourd'hui. Mesuré sur 198
échantillons du corpus : 41 équilibrés, 55 en déficit, 102 qui n'allouent rien.
La signature dit que ce ne sont pas 55 bugs distincts — 48 des déficits sont à
delta=1, et tout le sous-système `async` est à `N/0` (`async_fn_basic.axle` :
`allocs=1 bytes=4 frees=0`, le slot de résultat de coroutine que
`coro/types.rs:102` libère avec `libc::free`).

**Ce que ça bloque.** Un gate d'équilibre sur tout le corpus, qui est ce qui
aurait attrapé §39 et attraperait §41 sans que personne ait à deviner la forme.
Le compteur reste juste en **différentiel** — une forme contre son contrôle sur
le même programme, ce que font les tests d'`alloc_stats` — et c'est la seule
lecture sur laquelle s'appuyer d'ici là.

**Pistes**, non tranchées : rediriger aussi côté runtime (une variante du
staticlib compilée contre les shims), ou faire remonter au compteur les
libérations que le runtime effectue lui-même (un appel explicite aux compteurs
depuis `axle_runtime`, qui les rendrait visibles sans dépendre du linkage).
La seconde ne demande pas de seconde archive et se teste seule.

---

## §74. Pas de `axle test` : un test utilisateur est un exemple à code de sortie 🟡

Les sous-commandes de la CLI sont `New, Build, Run, Check, Ports, Fmt, Bench,
Profile` (`crates/6-tools/axle_cli/src/cli_args.rs`) — il n'y a pas de `Test`.
Un utilisateur qui veut tester sa bibliothèque écrit un programme qui rend un
code de sortie et le compare à la main.

À ne pas confondre avec `§16`, qui est l'infrastructure de test **du
compilateur**. Celle-ci est verte et complète ; c'est l'utilisateur du langage
qui n'a rien.

**Ce qui le bloque** : la forme de la découverte, qui décide de tout le reste.
(a) Attribut + runner intégré (`@test fn …`, découverte par le compilateur,
rapport par nom) : c'est un chantier CLI **et** sema, et il ajoute une surface
de langage. (b) Convention + bibliothèque d'assertions : `tests/*.axle` compilés
et exécutés par la CLI, assertions en stdlib, aucun attribut nouveau — livrable
sans toucher au front-end. (c) Rien, et on écrit que l'exemple-qui-rend-un-code
est la méthode, ce qui est au moins une position plutôt qu'un silence.

## §75. La famille de warnings est déclarée et jamais émise 🟢

`W0101` / `W0102` / `W0103` existent dans
`crates/0-base/axle_diagnostics/src/code.rs` et **aucun site ne les produit**.
Trois avertissements muets : import inutilisé, paramètre inutilisé, convention
de nommage.

La conséquence se mesure ailleurs : un `use` que rien n'utilise ne coûte rien à
personne et ne se voit jamais, et le silence sur un paramètre inutilisé est ce
qui rend `§76` (deux `_` qui collident) sans échappatoire — il n'y a pas
d'avertissement à éteindre, donc pas de raison d'avoir un nom pour l'éteindre.

**Ce qui le bloque** : rien de conceptuel, mais chacun des trois a besoin d'un
producteur à un endroit différent — l'import inutilisé se décide après la
résolution de noms, le paramètre inutilisé après la construction du HIR, la
convention de nommage au parsing. Les livrer ensemble n'a aucun intérêt ; le
premier qui part fixe la mécanique d'émission que les deux autres réutilisent.

## §22.2 — `bincode` est mort : `stdlib_meta.bin` dépend d'un crate non maintenu 🟠

`bincode 3.0.0` n'est pas une version : c'est une pierre tombale. Le crate
publie un `lib.rs` qui ne contient qu'une erreur de compilation volontaire et
un README annonçant l'arrêt du développement. `2.0.1` reste fonctionnel — nous
y sommes — mais plus rien n'arrivera derrière.

Ce qui en dépend chez nous : la sérialisation de `stdlib_meta.bin`
(`axle_hir::stdlib_metadata`, encodé par `axle_stdlib/build.rs`, décodé au
démarrage du CLI) et les round-trips de `axle_hir::facts::*`. Le blob est
régénéré à chaque build, donc un changement de format n'est pas un problème de
compatibilité ascendante — c'est un remplacement mécanique, pas une migration
de données.

Trois successeurs proposés en amont, à trancher :

- **`wincode`** — compatible bincode, donc le moins de friction : le format et
  l'API se transposent presque littéralement.
- **`postcard`** — même esprit, choix de format différents (pensé embarqué).
- **`rkyv`** — désérialisation zero-copy. C'est celui qui changerait quelque
  chose pour nous : `stdlib_metadata()` est sur le chemin de démarrage de
  *chaque* invocation du compilateur, et le décodage y est du travail pur.

Mesurer d'abord ce que coûte le décodage au démarrage : si c'est négligeable,
`wincode` est la réponse et le chantier tient dans un commit ; si c'est
visible, `rkyv` justifie le sien.

## §82 — `tests/http_server/README.md` §"What the numbers show" attend une mesure Linux 🟡

L'agenda de perf de la section — tampon de réponse réutilisable / sur la pile,
frame coroutine mutualisée — repose sur un écart que la seule mesure disponible
ne trouve plus : une exécution Windows (`windows.sh`, `-O3`, les trois serveurs
octet pour octet identiques, 0 erreur) met Axle à parité dans les deux régimes —
`ITERS=1.5M` → 819.6 rps contre C 814.9 / Rust 825.1 ; `ITERS=200k COUNT=10000`
→ 4196.0 rps contre C 4269.0 / Rust 4254.8, soit 1,7 % de C et non 2–3×. La
section porte un bandeau qui dit que l'agenda est une hypothèse, pas une liste de
tâches.

**Ce qui le bloque** : une machine Linux. Rejouer `./linux.sh` et, si la parité
se confirme, réécrire la section sur la position mesurée et supprimer les
paragraphes d'agenda.

## §88 — Codegen multiplateforme (MSVC / ELF / Mach-O) : les tests sont minces 🟡

La génération de code vise Windows MSVC, Linux ELF et macOS Mach-O, mais le
corpus exécuté ne tourne régulièrement que sur une plateforme à la fois.

**Ce qui le bloque** : l'élargissement de la matrice CI. Les écarts connus sont
de ceux qu'une seule plateforme ne voit pas (§25, §57).

## §57 — Sur un unix sans `futex`, l'attente des primitives de synchronisation est une sieste 🟢

Hors des cibles supportées aujourd'hui (Windows, Linux) : à reprendre le jour où
macOS en devient une.

`concurrency/sync/sys_unix.rs` ne parque un thread que sous Linux
(`SYS_futex`). Le repli des autres unix — macOS d'abord — est une sieste de
`FALLBACK_NAP` (200 µs) et un `wake` vide. `Condvar::wait` sans borne revient
donc toutes les 200 µs : les workers du pool d'offload, une fois parqués,
reprennent le mutex de la file, revérifient, et se rendorment, pour toute la vie
d'un programme qui a déchargé une opération une fois. `Pool::wait_for_completion`
et `RawMutex::lock_contended` se dégradent de la même façon.

Le repli juste est `pthread_mutex_t` + `pthread_cond_t` (dans `libc`, sans `std`),
ou `__ulock_wait` / `__ulock_wake` sur Darwin.

**Ce qui le bloque** : macOS n'est pas une cible. Le code du repli n'est compilé
sur aucune plateforme que la CI exerce, donc rien ne peut le vérifier avant
qu'elle en exerce une (§88). Le garde à poser alors : un test du runtime qui
compte les tours de `worker_loop` sur un pool sans travail pendant une durée
fixe, sur la matrice macOS.

### 94. Un symbole étranger lié deux fois, des deux côtés d'une frontière 🟡

`@link(symbol = "s")` déclare que cette fonction **est** `s`. Deux déclarations du
même symbole sont deux signatures que le linker résout vers un seul corps : si
elles divergent sur la largeur d'un paramètre ou sur qui possède le tampon
rendu, la divergence est une miscompilation sans diagnostic d'aucun côté.

Quatre paires existent aujourd'hui. Aucune n'était visible pour
`axle_internal_lint` `single-libc-binding`, qui construisait sa table canonique avec
`canonical[sym]=file` — un doublon *dans* `std/ffi` écrasait donc son propre
prédécesseur — et qui ne lisait que l'arbre de la stdlib.

**Deux signatures différentes, dans `std/ffi` :**

| symbole | `cstr.axle` | `mem.axle` |
|---|---|---|
| `memcpy` | `(dst : ptr, src : string, n : i64) : ptr` | `(dst : ptr, src : ptr, n : i64) : ptr` |
| `strlen` | `(s : string) : i64` | `(s : ptr) : i64` |

Ça ressemble à une commodité typée : passer une `string` là où libc veut un
`char*`. Que ce soit sûr repose sur ce que `string` devient à la frontière — si
elle se réduit au pointeur de son tampon d'octets, les deux émettent le même
appel machine, et sinon l'une des deux passe l'en-tête. **Personne ne l'a
écrit.** La réponse est dans l'ABI, pas dans l'emplacement des déclarations, et
c'est pour ça que ce n'est pas une règle de lint.

**Deux crates, même signature :** `fflush` et `fputs` sont liés à la fois par
`axle_runtime/axle/console.axle` et par `axle_stdlib/axle/ffi/libc/fs.axle`. Les
signatures concordent ici, donc rien ne casse ; ce qui n'est décidé nulle part
est de savoir si les deux surfaces FFI doivent en partager une.

**Repro** : `cargo run -p axle_internal_lint -- --rule single-libc-binding`
après avoir retiré le `CANONICAL_TREE` / `SUBJECT_CRATE` du filtre de
`passes/single_libc_binding.rs` — les quatre paires reviennent.

**La garde à poser une fois tranché** : si la commodité typée est sûre, la règle
gagne une exception nommée (une seconde liaison dont la signature ne diffère que
par `string` contre `ptr`) et un test qui la fixe ; si elle ne l'est pas, la
liaison en trop disparaît et la règle s'élargit à `std/ffi` lui-même.

---

## §113 — `axle run` sur un fichier seul cherche un `lli` que l'installation documentée ne pose pas

`axle run` a deux chemins : un répertoire de projet construit un binaire natif
et l'exécute (`build_project_command` + `Command::new(&bin)`), un fichier `.axle`
nu passe par le JIT — `commands/run.rs` écrit `module.ll` puis
`Command::new("lli")`. Le second est le seul qui spawn `lli`, et c'est le nom
**non versionné**.

Or `docs/src/getting-started/build.md` installe LLVM 21 par le paquet
versionné : `/usr/bin/lli-21` existe, `lli` non. L'alias non versionné
appartient au métapaquet `llvm`, que ces instructions ne demandent pas. Un
utilisateur qui suit la page de build à la lettre obtient donc, au premier
`axle run fichier.axle` :

```
error: Failed to run lli: No such file or directory (os error 2)
```

Le message nomme le symptôme (un binaire absent du `PATH`) et jamais la cause
« vous n'avez pas de JIT LLVM 21 » — alors que le compilateur, lui, sait
exactement quelle version il lui faut : c'est celle contre laquelle il a été
lié.

Le dépôt a déjà résolu ce problème une fois, pour `ld.lld` :
`axle_codegen/src/binary/linker.rs` porte une liste `LD_LLD_CANDIDATES` et un
`find_on_path` qui balaie le `PATH`. `axle_cli` n'a aucun équivalent.

**Ce qui rend `lli` différent de `ld.lld`** — et interdit de recopier la liste
telle quelle : le module `.ll` produit ici est du LLVM **21**. LLD est
indépendant de la version au niveau ELF, un `ld.lld-18` lie correctement un
objet émis par LLVM 21 ; un `lli-18` qui lit de l'IR LLVM 21 est un autre
compilateur, et un `lli-NN` pioché au hasard se tromperait **silencieusement**
là où l'absence de `lli` échoue au moins franchement. La version n'est donc pas
un détail de recherche : c'est un fait à respecter.

**Repro** : sur une machine dont LLVM 21 vient du paquet versionné —
`which lli` ne rend rien, `/usr/bin/lli-21` existe — `axle run hello.axle`
échoue avec le message ci-dessus. Le chemin `--emit` est intact : le même
fichier passe par `axle build hello.axle && ./hello`.

**La garde à poser une fois tranché** : résoudre le JIT au lieu de l'espérer,
dans cet ordre — `$LLVM_SYS_211_PREFIX/bin/lli` (la variable que `build.md`
fait déjà exporter, et qui nomme la bonne version par construction), puis
`lli-21`, puis `lli`. Une résolution qui échoue rend un diagnostic nommant
LLVM 21, jamais le `os error 2` du spawn. Le test qui fixe la règle est un
`locate_lli` qui, sur un `LLVM_SYS_211_PREFIX` pointant vers un faux
`bin/lli` temporaire, rend ce chemin-là.

---

## §114 — `axle new --workspace` écrit un `axle.toml` racine qu'aucune commande ne peut lire

`new_workspace_command` (`crates/6-tools/axle_cli/src/commands/new.rs:119`) écrit
à la racine du projet une seule ligne de manifeste :

```toml
[workspace]
members = ["app", "core"]
```

Or `Manifest` (`crates/6-tools/axle_project/src/manifest.rs:47`) déclare
`pub package: Package` **sans** `#[serde(default)]` — les six champs qui le
suivent en portent un, pas lui, et `Package::name` est requis de la même
façon. Un manifeste sans `[package]` ne se désérialise donc pas.

Le chemin de lecture est court : `load_workspace` →
`builder::assemble(dir, enable)` → `Builder::load(dir)` →
`Manifest::load(dir)`, pour le répertoire racine comme pour n'importe quel
autre. `axle build w` (ou `check`, ou `ports`) sur la racine scaffoldée meurt
donc sur un message serde brut — `missing field 'package'` — et jamais sur un
diagnostic du compilateur.

**Ce que ça rend inatteignable** : `crates/6-tools/axle_project/src/workspace/builder.rs:126`
ne capture `[workspace] members` que sur le **premier** manifeste chargé. Comme
le seul manifeste racine lisible est celui qui porte *aussi* `[package]`, la
table `[workspace]` du scaffold ne sert jamais à rien : le flux documenté par
le scaffold lui-même (`cd w/app && axle run`) ne la lit pas, et le flux qui la
lirait ne démarre pas. Le membre `core` est compilé dans ce flux parce que
`app/axle.toml` le demande par son arête
`[dependencies] core = { path = "../core" }` — pas parce que la racine le
liste.

**Repro** : `axle new w --workspace`, puis `axle build w`. (Non observé
directement : le binaire du dépôt est refusé avant par le garde-fou de stdlib
périmée, `stdlib_guard::ensure_fresh_stdlib`. Le mécanisme ci-dessus est lu
dans le code, pas déduit d'un symptôme.) Le chemin qui marche est celui que le
scaffold imprime : `cd w/app && axle run`.

**Deux résolutions possibles, à trancher** — elles ne se valent pas, d'où
l'entrée plutôt qu'un correctif :

1. **Manifeste racine virtuel.** `package` devient `Option<Package>` et le
   chargeur accepte une racine agrégatrice. Mais `Workspace` a besoin d'une
   crate racine (`assemble` rend `finish(order, root_raw)` : c'est elle qui
   donne le nom de l'artefact), et Axle n'a pas de `-p <membre>` pour la
   désigner. Sans cette option, « virtuel » veut dire « choisir un membre à la
   place de l'utilisateur » — une décision, pas une mécanique.
2. **Racine = la crate binaire.** `--workspace` pose `app` à la racine
   (`w/src/main.axle`, `[package]` + `[workspace] members = ["core"]`) et
   `core/` à côté. Le chargeur actuel l'accepte tel quel, et la table
   `[workspace]` redevient vivante. Coût : le scaffold change de forme, donc
   `new.rs` et les tests qui décrivent l'arbre, et la phrase du README de
   `axle_cli` qui décrit le scaffold.

**La garde à poser** : un test qui branche le texte émis par le scaffold sur le
chargeur au lieu de le laisser à côté — `Manifest::load` sur le manifeste
racine écrit par `new_workspace_command` dans un répertoire temporaire. Il est
rouge aujourd'hui quelle que soit la résolution choisie, et il reste la seule
chose qui empêche la table `[workspace]` du scaffold de redevenir morte la
prochaine fois qu'un des deux côtés bouge.

---

## §115 — une clé `axle.toml` mal orthographiée est ignorée en silence

Aucune table de `Manifest` ne porte `#[serde(default)]`-deny ni
`deny_unknown_fields` : serde ignore une clé qu'il ne connaît pas. Une faute
de frappe dans `axle.toml` n'est donc pas signalée, elle produit simplement un
réglage qui ne fait rien.

Toutes les fautes ne sont pas également coûteuses, et deux le sont beaucoup :

- `[port.x11]` avec `whe = { os = "linux" }` au lieu de `when` laisse un
  `when` vide, qui vaut « s'applique partout ». Un port devient actif sur
  toutes les cibles — ou, avec un second port, `AmbiguousPorts` accuse la
  mauvaise paire ;
- `[fmt]` avec `max_line_with` au lieu de `max_line_width` ne formate pas
  comme demandé, sans un mot.

`dirs` échappe au problème par accident : `PortSection::dirs` vide est refusé
par R1 (`NoDirectories`), donc une faute sur `dirs` remonte. C'est le seul des
réglages dont l'absence est déjà une erreur.

Cargo traite le même cas en avertissant (`unused manifest key`), ce qui est le
comportement à viser : signaler sans refuser, puisqu'un manifeste écrit pour
une version future doit rester lisible par celle-ci.

**Repro** : un `axle.toml` dont une clé est mal orthographiée se charge sans
diagnostic — `axle build` réussit, la clé n'a simplement aucun effet.

**La garde à poser** : `deny_unknown_fields` sur les tables qui ne sont pas
des `#[serde(untagged)]` — `Package`, `WorkspaceSection`, `LinkSection`,
`FmtSection`, `PortSection`, `WhenSection`. Jamais sur `Manifest` ni sur
`Dependency` : un `deny` sur une énumération non étiquetée fait rendre à serde
un « data did not match any variant » qui ne nomme plus la clé fautive, ce qui
perd exactement l'information qu'on veut gagner. Le test qui fixe la règle est
un `Manifest::load` sur un manifeste portant `max_line_with`, attendant une
erreur nommant la clé.
