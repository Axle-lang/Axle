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
`check_no_inline_threshold.sh` (SSOT drift), then the rest. The CONV-001 /
CONV-002 gates are gone from this list because they are no longer text
scanners: they are `axle_internal_lint` passes, tested against source held in the test.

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
`axle_codegen_kernel::redirect::redirect_allocators`, qui réécrit les références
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

---

## §87. Deux tests d'arène partagent l'état du thread et se cassent en parallèle 🟡

`arena::tests::test_finalizers_run_lifo_and_stop_at_the_watermark` et
`arena::tests::test_thread_teardown_runs_finalizers_and_releases_big_allocations`
passent en `--test-threads=1` et échouent dans un `cargo test --workspace`
ordinaire :

```
assertion `left == right` failed: LIFO, ...
  left: [3, 2, 7]
 right: [3, 2]
```

Le `7` vient de l'autre test. Les deux poussent des finaliseurs sur la pile
d'arène du thread courant, `cargo test` place plusieurs tests dans le même
processus, et rien dans le harnais ne dit qu'un test d'arène veut son thread.
La panique qui suit empoisonne le mutex, d'où le `PoisonError` du second.

**Repro** : `cargo test -p axle_runtime --lib arena::tests` (vert) contre
`cargo test --workspace` (rouge).

**Ce qui le bloque** : rien de conceptuel. La forme juste est que chaque test
qui touche la pile de finaliseurs s'exécute dans un `std::thread::spawn` à lui
— l'arène est thread-locale, donc un thread neuf *est* l'isolation — plutôt
qu'un verrou global qui sérialiserait la suite entière.
