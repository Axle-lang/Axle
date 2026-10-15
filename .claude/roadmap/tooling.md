# Tooling & infrastructure 🛠️

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Outillage compilateur, LSP, CLI, tests d'infrastructure, benchmarks.*

---

### 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC. The
ancillary items that remain are enumerated in
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

**Known navigation gap.** `await all futures` (the sugar spelling) can never
resolve to `JoinCreate`: sema stamps it with the exact same span as its
wrapping `Await`. Not fixable inside `axle_lsp`; tracked with the root cause in
[`lsp-roadmap.md`](lsp-roadmap.md) §"P1 — Navigation completeness" for
`@arch`/`@dev`.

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
> `link_to_executable`, whose Unix link line is assembled by
> `binary/linker/argv.rs::unix`) and the instrumentation / debug-info emitters —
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

- **musl / non-glibc Unix unsupported** — `binary/linker/argv.rs::unix`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

#### Workflow

- The cross-pass invariants suite (14 tests) in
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

Beyond the resumption checklist in §12, two coverage gaps need
dedicated infrastructure :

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

See §15.3 — `crates/axle_fuzz` is its own workspace, and the committed
regression home is `crates/axle_fuzz/regression/<target>/`, not a
`tests/regression/` under this one. Once fuzz lands, this section becomes the
home for cross-referencing.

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

**Four `HirNodeId`-keyed side tables are still double-written.**
`nonneg_values`, `assume_suppressed`, `discharged_faults`,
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
Multi-week. Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions. The target
architecture is Salsa-style: content-hash inputs, per-`FunctionId`
memoization. Phase 0 design is done on paper. Distinct from LSP Phase 5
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
  query/fingerprint layer, unbuilt.
- **Cache eviction / GC** — `.axle-cache/` grows one stamp per distinct
  output name; no pruning of stale stamps yet (cheap — a few bytes each —
  but unbounded over a project's lifetime).
- **Measure before sizing.** Every phase split so far is *estimated*, from
  code size and from other compilers. `axle build --timings` exists
  (`axle_common::Profiler`); take a real reading before dimensioning the
  query system.

#### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/design/tooling/FUZZING_18_05_2026.md`.
The base infra shipped. The `crates/axle_fuzz` workspace exists (excluded
from `--workspace`), with eight harnesses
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
que `crates/7-dev/axle_mcp/src/tools/health.rs` utilise déjà pour la fraîcheur du stdlib.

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
code — 21 sites — et cette archive est *liée*, pas fusionnée. Ces libérations ne
sont donc jamais comptées, alors que l'allocation correspondante, faite par le
module, l'est.

Conséquence : le compteur sous-compte systématiquement les `frees`, et
`frees == allocs` **n'est pas un gate correct** aujourd'hui. Mesuré sur 198
échantillons du corpus : 41 équilibrés, 55 en déficit, 102 qui n'allouent rien.
La signature dit que ce ne sont pas 55 bugs distincts — 48 des déficits sont à
delta=1, et tout le sous-système `async` est à `N/0` (`async_fn_basic.axle` :
`allocs=1 bytes=4 frees=0`, le slot de résultat de coroutine que
`coro/types.rs:126` libère avec `libc::free`).

**Remesure requise.** Le partage ci-dessus vient d'une exécution ponctuelle, et le
corpus a grandi depuis : c'est un balayage `--alloc-stats` sur tout le corpus
qu'il faut refaire. Ce que la mesure doit montrer, pour que l'entrée tienne :
`frees == allocs` reste un gate incorrect aujourd'hui, le compte actuel
d'équilibrés / en déficit / sans allocation, et la signature `N/0` du sous-système
`async`.

**Ce que ça bloque.** Un gate d'équilibre sur tout le corpus : c'est la forme
qui nomme une fuite d'elle-même, là où chaque cas a été trouvé en le cherchant
un par un.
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

## §75. La famille de warnings n'est pas déclarée, et rien ne l'émet 🟢

Trois avertissements avaient un code et aucun producteur : code inatteignable
(`W0101`), variable inutilisée (`W0102`), fonction morte (`W0103`). Les codes
vivaient dans le `ErrorCode` d'`axle_diagnostics`, que rien ne lisait hors de la
crate et qui a été retiré — **la famille n'est plus déclarée du tout**, et la
question qu'elle posait reste entière.

La conséquence se mesure ailleurs : un `use` que rien n'utilise ne coûte rien à
personne et ne se voit jamais. Un paramètre nommé `_` ne lie aucun nom et peut
se répéter, mais tant que l'avertissement de paramètre inutilisé n'existe pas,
`_` n'éteint rien : le jour où il existera, c'est `_` qui devra le taire.

**Ce qui le bloque** : rien de conceptuel, mais les trois ne se décident pas au
même endroit — l'atteignabilité et la variable inutilisée demandent le HIR bâti,
la fonction morte le graphe d'appels résolu. Les livrer ensemble n'a aucun
intérêt ; le premier qui part fixe la mécanique d'émission que les deux autres
réutilisent.

## §22.2 — `bincode` est mort : `stdlib_meta.bin` dépend d'un crate non maintenu 🟠

`bincode 3.0.0` n'est pas une version : c'est une pierre tombale. Le crate
publie un `lib.rs` qui ne contient qu'une erreur de compilation volontaire et
un README annonçant l'arrêt du développement. `2.0.1` reste fonctionnel — nous
y sommes — mais plus rien n'arrivera derrière.

Ce qui en dépend chez nous : la sérialisation de `stdlib_meta.bin`
(`axle_hir::stdlib_metadata`, encodé par `axle_stdlib/build.rs`, décodé au
démarrage du CLI) et les round-trips de `axle_hir` (`verdict::abi`,
`stdlib_metadata`, `HirFunction`). Le blob est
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

`concurrency/sync/platform/unix_futex.rs` ne parque un thread que sous Linux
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

---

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

## §114 — `axle new --workspace` écrit un `axle.toml` racine qu'aucune commande ne peut lire

`new_workspace_command` (`crates/6-tools/axle_cli/src/commands/new.rs:125`) écrit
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

**Ce que ça rend inatteignable** : `crates/6-tools/axle_project/src/workspace/builder.rs:127`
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

## §121 — Des sites attendent un enfant hors du watchdog, donc un échantillon qui ne rend pas la main fige encore la suite

`crates/6-tools/axle_cli/tests/integration/run.rs` porte déjà la bonne garde :
`run_under_watchdog(exe, RUN_TIMEOUT)` borne l'attente, draine les deux tuyaux,
tue et récolte l'enfant à l'échéance, et rend un `RunOutcome::TimedOut` distinct
d'un code de sortie. Ce qui manquait n'était donc pas la garde, mais les sites
qui l'ignoraient en attendant l'enfant par un `Command::new(...).status()` ou un
`.output()` nu.

Le mode d'échec a été observé sur `net/http_loopback_chunked` construit en
`-O3` depuis `tbaa_o3.rs` : `utime=0 stime=0`, `wchan=wait_woken`, CPU figé sur
toute la fenêtre d'observation — un interblocage, pas une lenteur. Deux
orphelins du même échantillon, à 8514 s et 6136 s écoulées, établissent que ça
se reproduit. Le silence est le pire des symptômes : un échantillon qui ne
termine pas ne fait pas échouer un test, il fige le binaire d'intégration
entier, sans verdict et sans nommer l'échantillon — exactement ce à quoi
ressemble une suite qui tourne encore.

La cause de *cet* échantillon est `§117`, et c'est ce qui rend cette entrée
nécessaire plutôt que redondante : réparer `§117` ne répare pas la garde. Le
prochain échantillon qui ne rend pas la main reproduit exactement ceci, sur un
sujet sans rapport.

**Repro** : lancer la suite d'intégration avec un échantillon qui ne termine
pas ; elle ne rend jamais la main, et il faut tuer le binaire à la main. Pire,
le processus enfant survivant tient le verrou de `target/`, donc la course
suivante attend un verrou détenu par un test mort — deux pannes pour une.

**Ce qui reste** : les sites qui attendent encore un enfant sans échéance, tous
par `.output()` — `stdlib_uses.rs`, `alloc_stats.rs`, `incremental_workspace.rs`,
`print_nullable.rs`, `gather_prefetch_opt.rs`, `param_ref_attrs_opt.rs`, et
`profile_deadline.rs`. Ce dernier mesure l'écoulé et le compare à `PATIENCE`,
mais l'attente elle-même n'est pas bornée : le `--timeout` qu'il passe va au
binaire mesuré, il ne protège pas le test. La plupart de ces fichiers sont hors
de la suite du *definition of done*, donc le prix d'un blocage y est plus bas
que dans `tbaa_o3.rs` — c'est le même défaut, et il se referme de la même façon.

**La garde qui reste à poser** : router ces sites par `run_under_watchdog` et
faire du repli d'un `TimedOut` un échec qui nomme l'échantillon. Le meurtre n'est
pas un détail de politesse, c'est la moitié de la garde : sans lui l'orphelin
garde le verrou et la course suivante ne démarre pas.

---

## §129 — Un chemin cité hors des racines du gate échappe à `axle_doccheck` 🟡

`axle_doccheck` ne retient comme *claim* un span entre backticks que s'il
commence par l'une des sept racines du dépôt — `crates/`, `tools/`, `tests/`,
`docs/`, `web/`, `.claude/`, `.github/` (`crates/7-dev/axle_doccheck/src/checks/paths.rs:121`).
C'est ce qui rend la vérification **close** : un span qui commence par l'une
d'elles affirme sans ambiguïté qu'un fichier existe, là où `foo/bar` en prose
n'affirme rien.

Le coût est apparu en clair : trois citations d'un fichier qui n'a jamais existé
ont survécu à un run vert — `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/thread/os.rs`, et
`.claude/docs/concurrency/README.md`, toutes nommant `native/net/async_io_sys.rs`
(le vrai découpage est `native/net/async_io.rs` +
`native/net/sys/{sys_unix,sys_windows}/`). Les trois sont corrigées ; rien ne
tient la correction. Repère qui les a laissées passer : aucun de ces spans ne
commence par une racine, donc aucun n'a été examiné.

**L'asymétrie, et c'est elle qui rend le trou surprenant.** Le résolveur sait
déjà lire un chemin relatif à une crate : `paths.rs:43-50` essaie le répertoire
de la crate en second, pour la raison que « a comment inside a crate addresses
its own crate too ». Mais `as_path_claim` refuse ces spans **avant** que le
résolveur les voie — la moitié qui résout accepte ce que la moitié qui détecte
ne reconnaît pas.

**Pourquoi ce n'est pas un simple élargissement.** Admettre tout span qui résout
sous la crate crierait au loup sur la prose module-relative : un commentaire dans
`axle_runtime/src/` qui écrit `concurrency/task.rs` désigne
`src/concurrency/task.rs`, et le gate le signalerait comme absent. C'est
précisément l'échec que la page de doc-integrity dit vouloir éviter — un gate qui
crie au loup est un gate que quelqu'un fait taire.

**Ce qu'il faut trancher avant d'écrire la garde** : quelles formes sont des
claims (une extension de fichier source ? un premier segment qui existe déjà
quelque part dans le dépôt ?) et lesquelles restent de la prose. La garde doit se
voir rouge sur les trois sites ci-dessus, et **verte** sur un commentaire
module-relatif légitime — les deux moitiés, ou elle ne vaut rien.

## §138 — Le garde du contrat de slot ABI ne voit pas une variante classifiée mais absente de sa liste 🟡

`contract_tests.rs` tient le contrat de transport par une liste :
`every_hir_type_variant` rend les trente représentants que les balayages
parcourent. Trois gardes l'entourent : les discriminants doivent être distincts,
chaque représentant doit s'accorder avec la SSOT `HirType::is_handle_portable`,
et le compte rendu doit valoir trente.

**Le trou** : une variante ajoutée à `HirType` et **oubliée** dans la liste. Les
trois gardes restent verts : les trente représentants sont distincts, chacun
s'accorde avec la SSOT — la question n'est posée que sur ceux qui sont là —, et
le compte vaut toujours trente. La variante n'est jamais balayée, et rien ne le
dit.

**Repro** : ajouter une variante à `HirType` en lui donnant ses deux bras
obligatoires — `ty::classify::is_handle_portable`, qui est un `match` total, et
le mapper de types —, ne pas toucher `every_hir_type_variant`, puis
`cargo test -p axle_codegen hir_codegen::concurrency::contract_tests` — vert.

**Ce qui le bloque** : aucun construit stable ne relie la taille de la liste au
nombre de variantes de l'énumération. `core::mem::variant_count` est la réponse
exacte et n'est **pas stable** — vérifié sur la toolchain pinned du dépôt, où le
compilateur Rust rend l'erreur de fonctionnalité instable de la bibliothèque
(`rust-lang/rust#73662`). Une macro qui générerait les deux depuis une source
unique demanderait de capturer un *pattern* et une *valeur* par ligne, et le
`matches!` qui les recollerait est une seconde orthographe à tenir — de la
complexité pour garder un garde.

**Ce qui le fermerait** : l'absence de construit stable ne ferme pas la question,
parce que la mécanique maison du dépôt est la passe `axle_internal_lint`, dont le
corpus contient tous les fichiers, tests compris, et qui parse chaque source une
fois. Une règle d'**égalité d'arité** — les bras du `match` nommant une variante
de `HirType` valent la longueur du `vec!` de `every_hir_type_variant` — rejette le
trou : une variante correctement portée ailleurs mais absente de la liste fait
trente-et-un bras contre trente entrées.

**Garde qui le tiendrait fermé** : la règle d'arité, avec un fixture qu'elle doit
rejeter et un qu'elle doit accepter. Si la transcription doit rester, le littéral
trente avec le commentaire qui dit **pourquoi il n'est pas dérivable** — sans quoi
le prochain lecteur le juge redondant avec `variants.len()` et le supprime, ce qui
retire le seul garde du trou.

---

## §150 — Le garde du seam d'environnement ne voit pas un lecteur qui ne cache pas 🟡

`env_read_is_primed` tient deux moitiés : aucun fichier hors de sa table n'appelle
`os_env::{is_set, read_ascii}`, et `os_thread::spawn` appelle le `prime` de chaque
ligne. Une ligne est une **paire** — le fichier lecteur, et le prime qui répond de
lui — précisément pour qu'on ne puisse pas ajouter l'un sans l'autre.

**Le trou** : une ligne dont le fichier appelle bien `os_env`, dont le `prime` est
bien appelé, et qui **relit** pourtant l'environnement à chaque fois. Les deux
moitiés restent vertes et l'invariant du seam — chaque lecteur cache, puis plus
personne n'interroge l'environnement — est violé : `prime()` force un appel à la
fonction de lecture, il ne force pas cette fonction à cacher.

**Repro** : donner à `host/cpu_count.rs` un `from_env()` qui appelle
`os_env::read_ascii` sans consulter de cache, garder `cpu_count::prime()` dans
`concurrency/thread/os_thread.rs`, puis `cargo test -p axle_internal_lint` — vert. La
première création de fil lit, et chacune des suivantes refait un parcours de
`environ` : la fenêtre de `setenv` que le seam existe pour fermer est rouverte
au moment précis où le processus a le plus de fils.

**Ce qui le bloque** : « cette fonction cache-t-elle ? » est une propriété de
flux, pas de forme. Le proxy structurel — l'appel au seam doit être précédé du
chargement d'un `static` dans le même corps — décrit la forme que les quatre
lecteurs ont aujourd'hui et se tairait sur un cinquième écrit autrement. Un proxy
qui se tait sur une écriture correcte finit par être élargi jusqu'à ne plus rien
dire.

**Ce qui le fermerait** : déplacer la garde de la porte vers la **forme**, comme
le dépôt le fait déjà pour les tables gelées. `os_env` expose une lecture qui rend
la valeur *avec* son cache — `os_env::cached(name, |buf| …)`, le `static` porté par
la fonction elle-même — et le seam cesse d'offrir un `read_ascii` nu. Un lecteur
ne peut alors plus s'écrire sans cache : il n'y a pas d'appel qui le permette.

**Garde qui le tiendrait fermé** : les quatre lecteurs réécrits sur
`os_env::cached`, l'ancien `read_ascii` retiré du seam, et les deux moitiés
d'`env_read_is_primed` inchangées. Supprimer la porte est ce qui rend la règle
tenable, là où une troisième passe ne peut que décrire la forme qu'elle espère.

## §193 — Rien ne refuse une image qui active les piles d'ombre (CET) 🟡

La bascule de tâche est un `ret` sur une pile que le matériel n'a pas vue
appeler : avec les piles d'ombre utilisateur de CET actives, le premier retour
de bascule lève `#CP` et tue le processus. L'invariant est écrit (en-tête de
`stack/switch/mod.rs` : l'image ne doit pas porter `/CETCOMPAT` sur Windows, ni
la propriété `SHSTK` sur Linux), et rien ne le vérifie — le runtime ne sonde
pas, la CLI n'a aucune garde sur sa ligne de lien.

**Repro** : lier un programme Axle avec `/CETCOMPAT` sur une machine Windows 11
compatible CET (ou, sous Linux, glibc avec SHSTK actif et tous les objets
porteurs de la propriété), puis faire un `spawn` → `#CP` à la première bascule.

**Ce qui bloque** : les deux gardes bon marché sont hors du runtime — (a) un
gate qui vérifie que la CLI ne passe jamais `/CETCOMPAT` ni `-z shstk` ; (b) une
sonde au démarrage du porteur (Windows : `GetProcessMitigationPolicy`,
`ProcessUserShadowStackPolicy` ; Linux : `arch_prctl(ARCH_SHSTK_STATUS)`) qui
abandonne avec un diagnostic nommé — dont les constantes restent à établir.

**Garde** : pour (a), un fixture que le gate doit rejeter (une ligne de lien
avec `/CETCOMPAT`) et un qu'il doit accepter.

## §194 — Aucun test de bout en bout ne voit le `probe-stack` d'un thunk de `spawn` ou de `join` 🟡

`post_link::stamp_stack_probes` pose l'attribut `probe-stack` sur chaque
définition du module après le pliage, décidé par
`TargetSpec::probes_its_own_stack` ; le test de `post_link` le vérifie sur un
module construit à la main. Aucun test ne le vérifie sur les corps que le
compilateur synthétise vraiment — le thunk de `spawn`, la reprise d'un join, les
opérations d'arène — à partir d'une source.

**Ce qui bloque** : construire à la main le HIR d'un programme avec `spawn` et
`join` est lourd ; la voie raisonnable est un sample.

**Garde** : un `compile_pass` émis en `--emit=llvm` pour une cible Linux, où
chaque ligne `define` porte un groupe d'attributs contenant `"probe-stack"`.

## §195 — Une méthode de classe stdlib portant `@link` échapperait à l'export des attentes 🟢

`build_modules/wait_export.rs` retrouve le propriétaire d'une fonction importée
par `link_symbol ?? mangle(chemin, nom)`. Pour une méthode, l'importeur
synthétise son symbole par `mangle_method` et ignore le `link_symbol` de
l'export : une méthode de classe du stdlib qui porterait `@link` ne serait pas
retrouvée, et son fait `@wait(parks)` ne se propagerait pas à ses appelants. Il
n'en existe aucune aujourd'hui.

**Ce qui le fermerait** : soit une assertion dans `wait_export` qu'aucune
méthode propre ne porte de `link_symbol`, soit la synthèse de méthode native
qui honore le `link_symbol` de l'export.

**Garde** : l'assertion, rouge sur une méthode `@link` ajoutée à un fixture du
build.

## §203 — `fact-write-outside-setter` ne connaît que les setters de `HirLocal` / `HirParameter` / `HirFunction` 🟢

La règle CONV-040 d'`axle_internal_lint` dérive son sujet des méthodes
`set_<fait>` déclarées par un `impl` inhérent sur `NODE_STRUCTS`
(`impl_target_is_node` dans `crates/7-dev/axle_internal_lint/src/passes/hir_fields.rs`),
et ne voit une écriture que sur une expression qu'elle sait être un nœud — un
appel `current_local` / `current_param` / `current_fn` ou un identifiant lié à
l'un d'eux (`is_hir_node_expr` dans
`crates/7-dev/axle_internal_lint/src/passes/confine/walk.rs`). Trois setters existent hors de
ces trois structs : `HirSpawn::set_result` (écrit par
`hir_analyses::thread_result_release`), `HirJoinCreate::set_elem_drop`
(`hir_analyses::join_release`) et `HirProgram::set_uses_arena`
(`hir_analyses::arena_usage`). Une affectation nue `spawn.result = …` hors de
ces passes passerait sans rouge ; seule la relecture la tient.

**Ce qui bloque** : le sujet est un ensemble de **noms de champ**, pas de
couples (struct, champ). Ajouter `HirSpawn` / `HirJoinCreate` / `HirProgram` à
`NODE_STRUCTS` ferait de chaque `.result` / `.elem_drop` / `.uses_arena` un
fait, quel que soit le type du receveur, et élargirait du même coup les deux
autres règles qui lisent cette liste (CONV-001, CONV-004). Et l'ancre ne
reconnaît pas ces nœuds : un `HirSpawn` arrive par un motif
`HirExprKind::Spawn(spawn)`, un `HirProgram` par un paramètre `&mut
HirProgram`, ni l'un ni l'autre par un accesseur. Il faut une table de setters
par struct et une ancre par struct (motif de variante, paramètre typé).

**Garde** : dans `tests/passes.rs`, une source qui écrit `spawn.result = …` sous
`if let HirExprKind::Spawn(spawn) = &mut e.kind` hors du dossier déclarant,
que la règle doit refuser, et la même écriture par `spawn.set_result(…)`
qu'elle doit accepter.

## §204 — Une construction croisée plie le stdlib et le runtime de l'hôte dans le module de la cible 🟡

`stdlib.bc` et `runtime.bc` sont compilés une fois, pour la cible du
compilateur qui les embarque. `axle build --target x86_64-unknown-linux-gnu` sur
un hôte Windows les plie tels quels dans un module Linux : les avertissements de
triplet et de data layout s'affichent, et chaque `@target(os = …)` du stdlib
garde le bras de l'hôte — le `.ll` appelle `@_getpid` sur Linux.

**Repro** : `pidrepro.axle` contenant
`use std::sys::process::pid; fn main() : i32 { if pid() > 0 { return 0; } return 1; }`,
puis `axle build pidrepro.axle --target x86_64-unknown-linux-gnu --emit=llvm` sur
Windows ; le module émis appelle `@_getpid`.

**Ce qui bloque** : un seul blob par build du compilateur. Une construction
croisée demande des blobs par cible, ou une compilation du stdlib par cible.
Refuser un blob dont le triplet n'est pas celui de `--target` dans
`compiler/fold.rs` casserait toutes les constructions croisées d'aujourd'hui.

**Garde** : un test d'émission qui construit pour une `--target` autre que
l'hôte et vérifie que les appels du module plié sont ceux de cette cible.

---

#### 209. La table « les dix plus gros fichiers » de `sema/tree.md` est tenue à la main et ne se régénère pas

`.claude/docs/sema/tree.md` porte le même fait deux fois : une table écrite à la
main (les dix plus gros fichiers de `src/`) et, plus bas, le bloc d'inventaire
généré. Seul le second est vérifié — `stale-inventory` ne lit que les blocs
encadrés, et `axle_doccheck -- --write` ne réécrit que ceux-là. La table avait
donc dérivé sans que rien ne rougisse : `error/code.rs` y portait 631 quand le
fichier en mesurait 649, `async_lowering/segments.rs` y portait un chemin devenu
faux (le fichier est passé dossier), et sa légende affirmait « as the watchdog
measures it » alors qu'elle comptait « les lignes au-dessus du premier module de
test en ligne » — la mesure que l'en-tête de `file_length.rs` décrit
explicitement comme fausse.

**Ce qui a été corrigé** : les dix lignes et la légende, qui dit maintenant
quelle mesure elle rapporte et que l'autorité est le gate.

**Ce qui reste** : rien ne la régénère, donc la même dérive recommencera au
prochain fichier qui grossit. La générer (une seconde passe sur le même registre
que l'inventaire) ou la supprimer au profit du seul inventaire, qui porte déjà
les comptes.

**Garde** : une fois générée, la calibration habituelle de l'inventaire (un
fichier ajouté, une ligne de plus) ; aujourd'hui aucun gate ne lit cette table.

---

#### 210. Le serveur MCP tourne sur le binaire release, et la recette de rebuild documentée construit le debug

`~/.claude.json` lance le serveur `axle` par `./target/release/axle-mcp`. Or
l'outil `axle_restart` documente « Rebuild first (`cargo build -p axle_mcp`) » —
cargo construit alors `target/debug/axle-mcp`, que **personne ne lance**. Le
serveur ne se rafraîchit donc jamais par cette voie : il faut
`cargo build --release -p axle_mcp`.

C'est un piège silencieux, pas une simple tracasse : le compilateur est **lié
dans le binaire**, donc un serveur en retard rend des verdicts qui ont l'air
normaux et sont faux. Constaté de première main — un `axle-mcp` du 2026-09-30
servi alors que HEAD était du 2026-10-06, soit après le commit `one Future<T>` :
le serveur typait `spawn` en `Task<i32>` (nom qui n'existe plus dans l'arbre,
`E0014 Undefined type: Task`) et refusait `await` sur des handles qu'il croyait
être des threads, ce qui faisait « échouer » tout `compile_pass/concurrency/`.
Le CLI, lui, refuse de rendre un verdict quand sa stdlib est périmée (sortie 1,
« built from an older standard library ») — donc la voie MCP est la seule à
mentir en silence.

**Repro** : `ps -eo cmd | grep axle-mcp` montre `./target/release/axle-mcp` ;
`stat -c %y target/release/axle-mcp` contre `git log -1 --format=%ci`.

**Ce qui le fermerait** : que `axle_restart` construise le **release** (ou lise
le chemin réellement lancé depuis la config et reconstruise celui-là), et — la
moitié qui compte — que le serveur **refuse** de répondre quand son binaire est
plus vieux que HEAD, au lieu de rendre un verdict périmé. Un serveur qui se
déclare périmé (`axle_doctor` le détecte déjà pour la stdlib) doit faire échouer
les outils d'analyse, pas les laisser répondre.

**Garde** : un test qui reconstruit un binaire factice en retard et vérifie
qu'`axle_doctor` (ou chaque outil) refuse, plutôt que de répondre.

---

### 234. Une famille d'analyses exposée aux agents : sous-commande `axle` ou outil MCP ?

Le dépôt sert déjà les agents par un **serveur MCP** (`crates/7-dev/axle_mcp/` :
familles `health`, `sandbox`, `compile`, `ir`, plus `axle_facts` / `axle_verify` /
`axle_matrix`). Une spec d'outillage CLI concevait la même capacité en
sous-commandes (`axle tree`, `docs`, `calls`, `types`, `ownership`, `escape`,
`exceptions`, `async`, `simd`, `compare`, `since`, `hotzones`, `whatif`, `reach`,
`dups`, `doc-gen`, `scaffold`…) — **aucune de ces commandes n'existe**. Les deux
surfaces ne se recouvrent pas complètement, mais elles recouvrent la même
intention : rendre à un agent une analyse sémantique du programme.

**L'arbitrage n'a jamais été tranché : une même capacité se sert-elle en
sous-commande CLI ou en outil MCP ?** C'est une **décision de produit**, pas de
conception — une sous-commande est scriptable, sans client ni protocole, et marche
pour un humain comme pour un agent qui a un shell ; un outil MCP est consommé par
un agent sans shell, typé et découvert par le client. Construire les deux garantit
de les faire diverger : chaque famille recodée deux fois, et deux réponses qui
cessent de s'accorder.

**Ce qui la fermerait** : choisir la surface unique, puis y porter les familles
non construites — `search.*` / `api.*` / `docs.*` sont d'ailleurs déjà recensées
comme restées non construites côté MCP. La spec CLI est un draft
([`../audit/design/tooling/AXLE_LLM_TOOLING_SPEC.md`](../audit/design/tooling/AXLE_LLM_TOOLING_SPEC.md)),
dont l'en-tête dit lui-même « recouvrement à trancher avant de reprendre ».

---

## §255 — Le sous-module `smalt` est en retard, et rien ne le dit 🟡

`tests/programs/smalt` est épinglé à un commit du **2026-10-02** quand
`origin/main` est au **2026-10-12** : 21 334 lignes de `.axle` contre 41 598,
**zéro** `let mut` contre 345, sans les exemples GPU. Aucun gate ne compare les
deux et le dépôt ne dit nulle part de quel commit il s'agit.

**Le coût est mesuré, et c'est le pire mode d'échec : une mesure fausse tenue avec
confiance.** Deux relectures du langage faites la même semaine se contredisent sur
le même dépôt — l'une lit le sous-module et conclut que la 0.17 interdit `let mut`
(`0` occurrence), l'autre lit `origin/main` et conclut que la bibliothèque a migré
(`345`) — et la contradiction s'attribue au **langage** au lieu de l'instantané.
C'est la même famille que la dérive de la stdlib (`axle_stdlib_drift`) et du
binaire MCP (§210) : un artefact qui ne dit pas son âge.

**Ce qui le bloque** : le sous-module n'a pas de fetch automatique, donc un gate
local ne peut comparer qu'à un `origin/main` **déjà récupéré** — assez pour
attraper un retard de quinze commits, pas pour garantir la fraîcheur. La version
honnête est donc plus faible qu'un gate : une note qui donne le commit épinglé et
sa date, à l'endroit où le sous-module est utilisé, plus un avertissement quand
`HEAD` a divergé de `origin/main` local. À trancher entre les deux avant d'écrire.

**Garde** : pour l'avertissement, un test qui fabrique un sous-module en retard et
vérifie que le gate le dit — et, pour la note, la date dans le fichier qui cite le
corpus.

## §273 — `dijkstra_heap` lit son tas par un accès qui se tait hors bornes 🟢

`tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` écrit `h.get(i) ?? 0` pour
lire le tas : un index hors bornes rend `0`, c'est-à-dire « distance 0, nœud 0 »,
l'entrée la plus prioritaire possible, et `set` rend `false` hors bornes sans que
le programme regarde. Un tel bug corromprait le résultat au lieu de paniquer. Le
C++ et le Rust équivalents doivent garder la même logique (la mesure compare le
même algorithme) : corriger les trois ensemble. L'empaquetage `packed % SHIFT` /
`packed / SHIFT` sur des signés oblige aussi LLVM à une correction de signe à
chaque `pop` ; `>> 20` et `& 0xFFFFF` disent la même chose sans.

**Garde** : les deux lignes imprimées (nœuds atteints, somme des distances) restent
identiques dans les trois langages après le changement.

## §274 — Les tags `llvm.ident` de rustc survivent dans un module sans code Rust 🟢

Le module émis porte `!llvm.ident = !{!2, !2, !2, !2, !2}` avec « rustc version
1.94.1 » cinq fois : du bitcode du runtime est lié puis éliminé, et ses
métadonnées restent. Sans conséquence ; sale. L'effacer à la finalisation du module
(`post_link`) ou ne pas fusionner la métadonnée.

**Garde** : `grep rustc` sur le module émis ne trouve rien.

## §276 — Le balayage `ALLOC_BALANCED` est rouge à HEAD sur un échantillon « string » 🟢

`alloc_balanced::every_marked_sample_releases_what_it_allocates` échoue sur
`tests/samples/compile_pass/classes/class_string_field_from_own_param_is_released.axle` :
`allocs=1 frees=2 sized_freed_bytes=11`. Le fichier de test **documente déjà** ce
cas — « a string-heavy sample reports more releases than allocations », les deux
compteurs comptant deux populations différentes — et ceux-là sont
délibérément **non marqués** ; cet échantillon porte le marqueur alors qu'il
appartient à cette famille.

Le rouge est **antérieur à la branche de travail courante**, vérifié par A/B :
un arbre de travail sur `HEAD` (87b35c122) donne la lecture identique
(`-O 2` → `allocs=1 frees=2`, `-O 1` → `allocs=1 frees=1`). Le second `free` est
`axle_string_pool_free` — l'IR à `-O 2` montre `Box::__dtor` (le champ `string`)
puis `free` (l'objet) : rien n'est libéré deux fois, c'est l'*allocation* de la
chaîne qui passe par un chemin que la redirection ne compte pas.

**Pour le fermer** — une seule voie : compter, dans un build `--alloc-stats`,
les allocations que le **runtime** fait pour lui-même. Le tampon d'une
concaténation naît dans une `String` Rust de l'archive (donc sous l'allocateur
global, invisible à la redirection du module) et se libère par
`axle_string_pool_free`, que le module appelle : deux populations, un
déséquilibre qui ne veut rien dire. La voie courte — retirer le marqueur de
l'échantillon — est **écartée** : le marqueur est la seule garde du fix qui l'a
posé, puisque ses codes de sortie n'observent pas une fuite (un tampon fuité
garde le bon texte). Il faut donc un drapeau runtime (positionné par un prologue
que codegen émet dans un build instrumenté) lu par l'allocateur global de
`mem/heap/global_alloc.rs` — ~40 lignes, et un chargement plus une branche par
allocation dans les builds ordinaires.

**Garde** : le balayage vert, et un échantillon « string » marqué qui reste
équilibré — sans quoi la voie 2 se vérifie sur du vide.

---

#### 305. `cargo test --workspace` pend sur un test d'`axle_stdlib`, et la porte de fin n'a plus de verdict

Le binaire de test `axle_stdlib` se bloque sous les threads de test parallèles.
Le test qui ne se termine **jamais** est toujours le même :

```
native::concurrent::locks::tests::test_a_waiting_task_holds_the_lock_across_the_owner_release
```

Il passe **seul** (0.00 s) et le binaire entier passe en mono-thread (152/152 en
6.29 s). En parallèle, tous les threads de test finissent en `futex_do_wait` à
0.2 % de CPU : un interblocage de process, pas de l'attente d'I/O. Trois runs sur
six.

**Pourquoi c'est plus qu'un test capricieux** : la definition of done du dépôt
finit par `cargo test --workspace`, et ce run **s'arrête au premier binaire
rouge** — ici il ne rougit pas, il **pend**, et l'espace entier reste inatteint.
Le verdict de fin est donc indisponible, ce qui est le contraire du service qu'on
attend d'une porte : on ne peut plus distinguer « tout est vert » de « on n'est
jamais arrivé ».

**Repro** : `cargo test -p axle_stdlib` (relancer jusqu'à voir le blocage, ≈1
fois sur 2) ; `cargo test -p axle_stdlib -- --test-threads=1` passe.

**Pour le fermer** : établir si le verrou en cause est repris par un chemin
d'annulation (un `Drop` sous le verrou qui réveille un porteur, ou un
`Condvar::wait` sans prédicat lisible par le réveil). Le test nomme précisément
la propriété — un porteur qui attend tient le verrou à travers la libération de
son propriétaire — donc le désaccord est dans la primitive, pas dans le test.

**Garde** : `cargo test -p axle_stdlib` lancé en boucle jusqu'à N passes sans
blocage (N ≥ 20, la panne étant d'ordre 1/2), ou le binaire passé en
mono-thread partout — au choix, mais l'un des deux doit être tenu par la CI.
