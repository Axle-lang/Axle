# Tooling & infrastructure 🛠️

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves to another file. The table that says in which file each id lives
> is in [`README.md`](README.md).

*Compiler tooling, LSP, CLI, infrastructure tests, benchmarks.*

---

## Index

| id | title | severity | category |
|---|---|---|---|
| `§332` | Phase order: perf drain, perf, cleanup, then CLI functions | 🟠 | Upcoming roadmap and CLI surface |
| `§333` | No debugger: neither DWARF (`-g`) nor a DAP adapter | 🟡 | Upcoming roadmap and CLI surface |
| `§334` | No web playground, and no WebAssembly target | 🟡 | Upcoming roadmap and CLI surface |
| `§335` | The docs are neither embedded in the compiler, nor versioned, nor served as `.md` to agents | 🟡 | Upcoming roadmap and CLI surface |
| `§336` | A Windows host must install the system linker by hand (CRT, SDK) | 🟡 | Upcoming roadmap and CLI surface |
| `§337` | The changelogs are not published on the site | 🟢 | Upcoming roadmap and CLI surface |
| `§338` | Language surface announced (macros, annotations, inline IR, JSON, ranges) with no ledger entry | 🟢 | Upcoming roadmap and CLI surface |
| `§23.1` | Leftover runner volumes — the VPS disk fills up | 🟠 | Tests, fuzzing and CI |
| `§X8` | `axle test`: settle §74, and first decide where the tests run | 🟠 | Tests, fuzzing and CI |
| `§877` | `test_find_axle_lib_exhausted_search_reports_every_step` depends on the state of `target/` | 🟢 | Tests, fuzzing and CI |
| `§865` | No `axle fix`: a syntax break is migrated by hand | 🟠 | Upcoming roadmap and CLI surface |
| `§74` | No `axle test`: a user test is an example with an exit code | 🟡 | Tests, fuzzing and CI |
| `§88` | Cross-platform codegen (MSVC / ELF / Mach-O): the tests are thin | 🟡 | Tests, fuzzing and CI |
| `§194` | No end-to-end test sees the `probe-stack` of a `spawn` or `join` thunk | 🟡 | Tests, fuzzing and CI |
| `§X9` | Test profiles: environment, network redirection, servers to start | 🟡 | Tests, fuzzing and CI |
| `§X13` | Agent evaluation suite, with ratchet | 🟡 | Tests, fuzzing and CI |
| `§362` | Two "parked then returned" samples leak at `-O1` | 🟡 | Tests, fuzzing and CI |
| `§471` | The formatter rebuilds comments, blank lines and extents from the bytes | 🟡 | CLI, project and build chain |
| `§16.2` | Property-based tests (proptest) | — | Tests, fuzzing and CI |
| `§16.3` | Snapshot tests (insta) for LSP / diag / IR | — | Tests, fuzzing and CI |
| `§16.5` | Watchdog fixture coverage | — | Tests, fuzzing and CI |
| `§16.6` | Residue of the responsibility campaign | — | Tests, fuzzing and CI |
| `§15.3` | Fuzzing infrastructure (libFuzzer + sanitizers matrix) | — | Tests, fuzzing and CI |
| `§121` | Some sites wait for a child outside the watchdog, so a sample that does not return control still freezes the suite | — | Tests, fuzzing and CI |
| `§305` | A host thread that the runtime did not create becomes carrier 0 if it launches the first task, and dies with whatever others have parked on it | — | Tests, fuzzing and CI |
| `§X12` | Cost and complexity exposed to agents: static facts, measurements, and §42 first | 🟡 | Benchmarks and measurement |
| `§273` | `dijkstra_heap` reads its heap through an access that stays silent out of bounds | 🟢 | Benchmarks and measurement |
| `§307` | Auditing the `.ll` of a program or a corpus: the method exists only in throwaway scripts | 🟡 | Benchmarks and measurement |
| `§18.2` | The named comparable suite | — | Benchmarks and measurement |
| `§18.4` | Dashboard residuals | — | Benchmarks and measurement |
| `§18.5` | Long-tail | — | Benchmarks and measurement |
| `§42` | The two sides of the allocation counter do not cover the same paths | — | Benchmarks and measurement |
| `§492` | No MCP profiling tool: an agent reads a terminal report | 🟡 | Benchmarks and measurement |
| `§493` | What the instrumented tree does not see | 🟡 | Benchmarks and measurement |
| `§494` | `axle profile --sample`: Windows ignores `--frequency` and `--timeout`, the other platforms have nothing | 🟢 | Benchmarks and measurement |
| `§496` | Auditing a program's memory and CPU: plan written, nothing built | 🟠 | Benchmarks and measurement |
| `§X1` | One tool declaration, two facades: settle §234 without doubling the code | 🟠 | MCP server, introspection and tools for agents |
| `§X2` | Tool outputs do not state their age: generalise §92, §210, §255 | 🟠 | MCP server, introspection and tools for agents |
| `§X11` | MCP: anchor families before analysis families | 🟠 | MCP server, introspection and tools for agents |
| `§X20` | Docs and project memory: what can be computed is not written down | 🟠 | MCP server, introspection and tools for agents |
| `§X21` | Effects in public signatures, during the exceptions workstream | 🟠 | MCP server, introspection and tools for agents |
| `§X22` | `view_expanded` and `context_pack`: verbosity on demand | 🟠 | MCP server, introspection and tools for agents |
| `§X25` | Value-flow summaries: the building block of design and performance reviews | 🟠 | MCP server, introspection and tools for agents |
| `§X28` | Performance detectors: cache, vectorization, without compromising quality | 🟠 | MCP server, introspection and tools for agents |
| `§X4` | Taxonomy of exit codes (completes §93) | 🟡 | MCP server, introspection and tools for agents |
| `§X23` | findery × compiler: splitting by the parser, expansion through the graph | 🟡 | MCP server, introspection and tools for agents |
| `§X24` | Designing architecture in Axle: sketches, layers, scenarios, conformance | 🟡 | MCP server, introspection and tools for agents |
| `§X26` | Catalogue of design detectors | 🟡 | MCP server, introspection and tools for agents |
| `§X27` | The improvement loop: convergence conditions | 🟡 | MCP server, introspection and tools for agents |
| `§X29` | Aggregated findings prioritise the compiler's work | 🟢 | MCP server, introspection and tools for agents |
| `§X30` | Split multi-agent work by graph partition | 🟢 | MCP server, introspection and tools for agents |
| `§92` | The MCP envelope has no deterministic fingerprint | — | MCP server, introspection and tools for agents |
| `§93` | No machine output on the CLI | — | MCP server, introspection and tools for agents |
| `§210` | The MCP server can answer from a binary older than the tree, without refusing | — | MCP server, introspection and tools for agents |
| `§234` | A family of analyses exposed to agents: `axle` subcommand or MCP tool? | — | MCP server, introspection and tools for agents |
| `§X3` | Two Salsa layers planned, one too many? (§7 and §15.2) | 🟡 | Language server and editor |
| `§X17` | LSP: positions in UTF-16 units | 🟡 | Language server and editor |
| `§7` | LSP Phase 5 | — | Language server and editor |
| `§7.1` | Editor distributions | — | Language server and editor |
| `§22.2` | `bincode` is dead: `stdlib_meta.bin` depends on an unmaintained crate | 🟠 | CLI, project and build chain |
| `§X5` | Package manager: git sources, lockfile, resolved graph | 🟠 | CLI, project and build chain |
| `§94` | A foreign symbol linked twice, on both sides of a boundary | 🟡 | CLI, project and build chain |
| `§193` | Nothing refuses an image that enables shadow stacks (CET) | 🟡 | CLI, project and build chain |
| `§204` | A cross build folds the stdlib and the host runtime into the target's module | 🟡 | CLI, project and build chain |
| `§X6` | A dependency can bring native code without anything saying so | 🟡 | CLI, project and build chain |
| `§57` | On a unix without `futex`, waiting on synchronization primitives amounts to a nap | 🟢 | CLI, project and build chain |
| `§X7` | Checking a library's semver with the R9 machinery | 🟢 | CLI, project and build chain |
| `§X10` | `build` from an AST (template generation, SaaS) | 🟢 | CLI, project and build chain |
| `§X15` | Reproducible builds | 🟢 | CLI, project and build chain |
| `§X16` | MD5 in the stdlib | 🟢 | CLI, project and build chain |
| `§X18` | Toolchain pinned per project | 🟢 | CLI, project and build chain |
| `§X19` | Project templates from a git source | 🟢 | CLI, project and build chain |
| `§9` | CLI / tooling | — | CLI, project and build chain |
| `§15.2` | Incremental build / function-level cache | — | CLI, project and build chain |
| `§25` | A Windows host cannot link for Linux | — | CLI, project and build chain |
| `§129` | A path cited outside the gate's roots escapes `axle_doccheck` | 🟡 | Documentation and lint gates |
| `§75` | The warnings family is not declared, and nothing emits it | 🟢 | Documentation and lint gates |
| `§195` | A stdlib class method carrying `@link` would escape the expectations export | 🟢 | Documentation and lint gates |
| `§203` | `fact-write-outside-setter` only knows the setters of `HirLocal` / `HirParameter` / `HirFunction` | 🟢 | Documentation and lint gates |
| `§X14` | `llms.txt` and condensed docs, kept true by `axle_doccheck` | 🟢 | Documentation and lint gates |
| `§26` | R9 does not see what a `use` binds across a seam | — | Documentation and lint gates |
| `§209` | The "ten largest files" table of `sema/tree.md` is kept by hand and is not regenerated | — | Documentation and lint gates |
| `§542` | Two codes without a `compile_fail` sample, and two diagnostics that say something other than the rule | 🟢 | Tests, fuzzing and CI |
| `§543` | An editor launched at the `-O0` floor would bring back the transforms that `for_lsp` discards | 🟢 | Language server and editor |
| `§878` | Semantic highlighting: `defaultLibrary` without an origin fact, no operators, no `full/delta`, no keywords when the analysis fails | 🟡 | Language server and editor |
| `§544` | `axle toolchain install` has never been run end to end | 🟠 | CLI, project and build chain |
| `§545` | No artifact shows the IR of the path pruned by `reach` | 🟡 | Tests, fuzzing and CI |
| `§634` | The files of `axle_codegen` and its kernel that the wave of tests did not cover | 🟢 | Tests, fuzzing and CI |
| `§1089` | No Cargo.lock is committed and no workflow builds with --locked | 🟡 | Security and supply chain |
| `§1090` | Third-party GitHub Actions are pinned by a movable tag, release path included | 🟡 | Security and supply chain |
| `§1091` | A pushed release tag still starts a signed release with no protected environment | 🟡 | Security and supply chain |
| `§1092` | The Cloudflare token reaches a wrangler@3 downloaded at run time | 🟡 | Security and supply chain |
| `§1093` | Release artifacts carry unsigned checksums, no provenance, and a missing GPG key only warns | 🟡 | Security and supply chain |
| `§1094` | GitLab caches are read-write for merge requests and share keys with the release build | 🟢 | Security and supply chain |
| `§1095` | Build tools and base images are downloaded without an integrity check | 🟢 | Security and supply chain |
| `§1096` | The GitLab GPG import error path prints key material to the job log | 🟢 | Security and supply chain |
| `§1097` | bench.yml grants contents write to every job and expands the ref name in the shell | 🟢 | Security and supply chain |
| `§1098` | web/pnpm-lock.yaml carries dependency advisories and CI never audits it | 🟢 | Security and supply chain |
| `§1099` | The bincode exemption in deny.toml describes a dependency the tree does not have | 🟢 | Security and supply chain |
| `§1100` | The landing and docs sites ship no CSP or security headers | 🟢 | Security and supply chain |
| `§1101` | axle profile writes its dump to a predictable path in the shared temp directory | 🟢 | Security and supply chain |
| `§1102` | axle toolchain status builds its link probe in a predictable shared temp directory | 🟢 | Security and supply chain |

---

## Upcoming roadmap and CLI surface

The announced work order, and what the CLI and the site do not have yet. The first three phases draw on the other files of the ledger; the fourth is this file.

### §332 — Phase order: perf drain, perf, cleanup, then CLI functions 🟠

Four phases, in this order, each closed before the next:

1. **Perf drain** — drain the remainder of [`perf.md`](perf.md) and the catalogue of
   [`optimisations.md`](optimisations.md) that is already established but not yet shipped: the
   entries whose prerequisite is lifted go first; those that wait on a sema fact
   remain. Exit: no entry of `perf.md` whose blocker is lifted remains.
2. **Perf** — the optimisation phase proper: close the gap with C++ and Rust, then
   surpass it. Measured with `axle bench --compare cpp,rust`, never by eye (§18.2, §18.5). Exit: the named suite of §18.2 exists and the ratchet of §18.5 holds the position
   acquired.
3. **Code cleanup** — [`cleanup.md`](cleanup.md) then [`refactor.md`](refactor.md), at
   constant behaviour. Exit: the workstream of `cleanup.md` closed, its entries deleted.
4. **CLI functions** — the surface of this file: §X4, §93, §X8/§74, §X5, §333 to §337.
   Order proposed by dependency, to be confirmed: §X4 (exit codes, S, unblocks §X5 and §X8) →
   §93 → §X8 → §X5 → §336 → §333 → §334 → §335 → §337.

Why this order: a CLI surface frozen before optimisation freezes formats (`--emit`,
reports, lockfile) that phases 1 to 3 still move; the reverse costs nothing. Cleanup comes
before the functions because it touches the five core crates that every new subcommand
goes through.

> **To reconfirm:** "perf drain" is read here as "drain the remainder of
> `perf.md`"; if the intended sense is another, phase 1 must be redefined.

Where each point of the functional roadmap lives:

| Announced point | Where |
|---|---|
| Close the gap with C++/Rust, then surpass it | phases 1 and 2 ; [`perf.md`](perf.md), [`optimisations.md`](optimisations.md) |
| Unit test system | §X8, §74, §X9 |
| Package manager on a git repository | §X5, §X6, §X19 |
| Debugger | §333 ; `-g` in §9 ; DAP in [`lsp-roadmap.md`](lsp-roadmap.md) |
| Profiler, hardware counters | exists (`axle profile`) ; counters in §9 ; dashboard §18.4 |
| VS Code LSP to consolidate, JetBrains plugin | §7.1, §7, [`lsp-roadmap.md`](lsp-roadmap.md) |
| Web playground, limited WebAssembly target | §334 |
| Embedded, versioned docs, readable by agents | §335, §X14, §X11 |
| Setting up the system linker from Axle | §336, §25, §X18 |
| Changelogs on the site | §337 |
| Macros, annotations, inline IR, JSON, numeric ranges, GPU, dynamic runtime | §338 |

What the roadmap lists as delivered (Windows/Linux compilation, embedded bench
harness, alpha flamegraph, native stdlib then rewritten in Axle, consolidated docs, language
documentation) has no entry: there is nothing open to follow there.

**Where**: this folder; no code.
**Docs**: [`README.md`](README.md).
**Size**: S (the order), the phases carry their own size.
**Depends on**: none.

**What blocks**: nothing to set the order. Each phase closes on its own exits
above, not on a date.

**Guard**: no mechanism; the entry disappears when phase 4 is opened.

### §333 — No debugger: neither DWARF (`-g`) nor a DAP adapter 🟡

No call to `inkwell::debug_info::DebugInfoBuilder` exists on the codegen side (§9): no line↔source table,
no type description, no variable scope. Without DWARF, neither gdb, nor lldb, nor
`perf` has anything to read, and the profiler only symbolises through the executable's symbols.
On the editor side, the VS Code extension contributes no debugger (`package.json` without a `debuggers` section,
see `lsp-roadmap.md`). A debugger is therefore two stacked workstreams: the emission
(codegen) then the adapter (DAP, which launches gdb/lldb or talks to a stub).

**Where**: `crates/3-codegen/axle_codegen/` (debug-info emitter),
`crates/6-tools/axle_cli/src/cli_args.rs` (`-g`), `editors/vscode/package.json`.
**Docs**: `docs/internal/codegen/binary/linker.md` ; [`lsp-roadmap.md`](lsp-roadmap.md).
**Size**: L (DWARF), M (DAP). **Depends on**: §9 (`--no-strip`), §X15 (absolute paths in
the DWARF break reproducibility).

**What blocks**: deciding which sema facts carry the scope of variables, because a local that
inlining or `inline_trivial` makes disappear no longer has a scope to describe; and synthesised
nodes (`Span::RuntimeSynth`) have no source line.

**Guard**: a sample compiled with `-g` whose `llvm-dwarfdump --debug-line` renders a non-empty
table pointing at the `.axle`, and the same sample without `-g` which renders none.

### §334 — No web playground, and no WebAssembly target 🟡

The intended playground assumes being able to target WebAssembly, or compiling server-side. No
wasm target exists: `target.rs` cites `wasm32` only in a comment, the runtimes
(`axle_runtime`, `axle_stdlib`) are native archives, and stacked tasks switch stack through
assembly specific to the architecture (`concurrency/stack/switch/`). Two forms, to
settle:

- **server side**: the site sends the source, a service compiles and runs it in a sandbox.
  No target work, but a surface of arbitrary code execution to isolate;
- **in the browser**: the compiler targets wasm and runs in the page. It needs a
  limited `--target wasm32` target (without stacked `spawn`, without libc FFI) **and** a compiler that
  runs in the browser, which statically linked LLVM 21 makes heavy.

**Where**: `crates/3-codegen/axle_codegen/src/target.rs` (`TargetSpec`),
`crates/4-runtime/axle_runtime/src/concurrency/stack/switch/`, `web/apps/`.
**Docs**: `docs/internal/overview/ports.md` (the target mechanism).
**Size**: L. **Depends on**: §204 (the same target boundary for the blobs), §88.

**What blocks**: the server-or-browser decision, which decides whether the wasm target is a
prerequisite or a second workstream; and what a "limited mode" refuses, which must be a list
of named diagnostics, not a link failure.

**Target detail**: [`wasm.md`](wasm.md) (§585 to §591).

**Guard**: for the target, a `compile_pass` sample that produces a valid wasm module
(`wasm-validate`) and a `compile_fail` per construct refused in limited mode.

### §335 — The docs are neither embedded in the compiler, nor versioned, nor served as `.md` to agents 🟡

`docs/public/` is the source, rendered by `web/apps/docs` (`web/tools/gen-docs.ts` regenerates it at
`prebuild`). Nothing puts it in the binary, nothing keeps a version of it per release, and an agent
without access to the site has only the repository. Three requests, one same gap:

- **embedded**: `axle docs <topic>` serves the page shipped with this binary, whose content is
  that of the version that embeds it, like the stdlib blob;
- **versioned**: the site keeps the pages of each release;
- **available as `.md`**: the sources as they are, without going through rendering.

The embedded form resolves the other two for an agent, and §X11 (`docs.concept`) is its MCP
facade. The trap is the one of §210 and §255: an embedded doc that does not state its version is
an artifact that does not state its age.

**Where**: `crates/6-tools/axle_cli/src/cli_args.rs` (subcommand), `docs/public/`,
`web/tools/gen-docs.ts`, `crates/6-tools/axle_stdlib_drift/` (the fingerprint to reuse).
**Docs**: `docs/internal/overview/doc-integrity.md` ; `docs/public/toolchain/cli.md`.
**Size**: M (embedded), M (versioned). **Depends on**: §X14, §X11, §X2 (the version header).

**What blocks**: the size added to the binary and whether the pages are compressed; and that the
embedded ` ```axle ` blocks are kept by the `doc_blocks` gate, so the shipped copy is a copy
that compiles.

**Guard**: `axle docs` renders, for each page of `docs/public/`, the text of that page and the
binary's version; a build whose embedded doc differs from `docs/public/` fails.

### §336 — A Windows host must install the system linker by hand (CRT, SDK) 🟡

LLD is linked in-process (`axle_codegen_kernel::lld::link`): the user does not install
`lld-link.exe`. What remains is what an MSVC link additionally requires, the C runtime and
Windows SDK libraries, which `docs/public/getting-started/build-windows.md` has the user install by hand through the Visual
Studio Build Tools. Intended: that `axle` fetches them itself (for example by driving `msvc-kit`, a
downloader of the MSVC toolchain without Visual Studio) and writes the paths for the link. The
repository mentions `msvc-kit` nowhere: it is a lead, not a dependency.

**Where**: `crates/3-codegen/axle_codegen/src/binary/linker.rs` and `binary/linker/argv.rs`
(the link line and its `/LIBPATH:`), `docs/public/getting-started/build-windows.md`.
**Docs**: `docs/internal/codegen/binary/linker.md`.
**Size**: M. **Depends on**: §25 (the same toolchain probe), §X18 (pin the version).

**What blocks**: a third-party download that the compiler must not perform without the user
having asked for it (`axle setup`, never `axle build`); and the principle of §X5:
the compiler does no network.

**Guard**: on a host without Visual Studio, `axle setup` then `axle build` of a `hello` yield
an executable that runs; `axle build` alone, without `setup`, refuses with a diagnostic that names
the command to run.

### §337 — The changelogs are not published on the site 🟢

`CHANGELOG.md` is written for the users of the language (Keep a Changelog), and no route of
`web/apps/landing/src/routes/` nor of `web/apps/docs` renders it. It must be **generated** from
the file, never copied (§209): one page per version, the stable anchor.

**Where**: `CHANGELOG.md`, `web/apps/landing/src/routes/`, `web/tools/gen-docs.ts`.
**Docs**: none.
**Size**: S. **Depends on**: none.

**Guard**: the page lists each version of `CHANGELOG.md`; adding one without regenerating
turns the site build red.

### §338 — Announced language surface (macros, annotations, inline IR, JSON, ranges) with no ledger entry 🟢

Announced for after production and absent from [`features.md`](features.md): a Rust-style macro system;
user-defined annotations (Java/TS); writing inline LLVM IR, read and injected by codegen; Ada-style
numeric ranges with a proof required at compile time; a dynamic runtime that imports `.axle` files
at run time. Two others have a trace: the GPU (specified, no code, `docs/internal/gpu/`) and
native JSON (`JsonValue` awaits dynamic allocation and generics, see
`features.md`).

No detailed entry here: these are language changes, which belong to `features.md` and to a
specification (`@planner`) before any line of Rust. This entry only keeps the list until each
has its own.

**Where**: [`features.md`](features.md) ; `docs/internal/gpu/`.
**Docs**: `docs/internal/language.md`.
**Size**: L each. **Depends on**: phase 4 of §332 for what touches the CLI.

**What blocks**: a specification per subject. Numeric ranges additionally require a sema proof (the
bounds analyses of `docs/internal/sema/analyses/lowering-stamps/bounds-and-length.md` are the starting point), inline IR a contract with the optimiser.

**Guard**: none; each subject gets its own when it leaves this list.

---

## Tests, fuzzing and CI

Test infrastructure (properties, snapshots, fuzzing), gate coverage, user test runner and runner volumes.

### §545 — No artifact shows the IR of the path pruned by `reach` 🟡

A binary build removes the bodies that `main` does not reach (`hir_passes::reach`), which
also changes the facts computed over the whole program: fewer callers, fewer writers of a field. All
the inspection outputs (`--emit=llvm`, `llvm-raw`, `asm`, `hir`, `decisions`) on the contrary keep
every body. The binary's IR is therefore visible nowhere, and the IR floors of the benchmarks
(`bench_ir_floor`) measure the unpruned program.
Only the executed corpus exercises the pruned path.

**Repro**: a program in which no one calls one function; `--emit=llvm` shows it, the binary
does not contain it, and nothing lets you read the binary's IR.

**Leads**: an inspection flag (`--emit=llvm --as-linked`, or an environment variable read by the
driver) that requests `UnreachedBodies::Dropped` for a text output; then a second column of IR floors
measured under this flag.

**Where**: `crates/6-tools/axle_cli/src/pipeline/emit.rs` (`EmitKind::unreached_bodies`),
`crates/6-tools/axle_cli/tests/integration/bench_ir_floor.rs`.
**Docs**: `docs/internal/sema/transforms/reach.md`.

**Guard**: an IR test that reads the pruned module of a program with a dead function and finds
only a declaration there.

**Size**: S for the flag, M with the floors.

### §542 — Two codes without a `compile_fail` sample, and two diagnostics that say something other than the rule 🟢

Four gaps between the diagnostics catalogue and what is proven or displayed,
noted while re-reading the pages against the code:

- **E0711** (`spawn` of a stdlib handle-class method,
  `hir_checks/unsupported_features.rs`) has no sample under
  `tests/samples/compile_fail/`: nothing holds the code or the text.
- **E0709** (a field typed by a trait one of whose implementers is a class) has no sample
  either, and `compile_fail/oop/trait_typed_field.axle`, which writes exactly this form,
  expects **E0513**. Either E0513 fires first and E0709 is unreachable for this form, or
  both pages (`errors/codes/unimplemented.md`, `language/traits-and-generics.md`) describe a rule
  that the compiler does not apply. To settle by reducing the case.
- **E0770** also refuses a value type (struct, enum) as an operand of `synchronized`,
  but its hint (`error/msg/async_rules.rs`) does not name them.
- **E0292** says "this machine" whereas the lane ceiling follows `--target`,
  `--target-cpu` and `--target-features` (`axle_cli/src/pipeline/mod.rs`,
  `simd_capabilities`): in cross compilation the text names the wrong machine.

**Repro**: `grep -rl E0711 tests/samples/compile_fail` returns nothing; the first line of
`tests/samples/compile_fail/oop/trait_typed_field.axle` is `// EXPECT_ERROR: E0513`.

**Guard**: one `compile_fail` sample per code (E0711, E0709 or the removal of its line from the
catalogue), one for `synchronized` on a struct, and a test of the E0292 text built with a target
other than the host.

**Where**: `crates/2-sema/axle_sema/src/error/msg/{unsupported,async_rules,simd}.rs`,
`docs/internal/errors/catalogue.md`, `docs/internal/errors/codes/`.
**Size**: S.

### 23.1. Leftover runner volumes — the VPS disk fills up 🟠

What remains is **on the runner side**, out of the repository's reach, and accumulates in
four places none of which empties itself:

1. **The layers of the old `$CI_REGISTRY_IMAGE/ci:latest`.** The main suspect.
   The CI image is heavy (LLVM 21 + Rust + nightly + cargo-fuzz +
   llvm-tools) and republishing `ci:latest` leaves the previous one on the runner as
   untagged layers, which nothing removes. No job in the repository builds
   an image — they are only pulled, and never pruned.
   Countermeasure: `docker image prune -af --filter "until=168h"` in cron.
2. **Cache volumes whose project or slot no longer exists.** The
   runner's `config.toml` does declare `volumes = ["/cache"]` with
   `disable_cache = false`, so the volumes are **named and bounded in
   number** (`runner-<token>-project-<id>-concurrent-<slot>-cache-<hash>`,
   that is projects × slots) — they are not anonymous volumes per job. What
   grows is their *content*, a zip per cache key, which the `target/` fixes
   above bound. What remains are those that have become orphaned:
   `docker run --rm -v /var/run/docker.sock:/var/run/docker.sock
   gitlab/gitlab-runner-helper:x86_64-latest clear-docker-cache`.
3. **`/var/run/docker.sock` mounted in every job.** No pipeline here uses
   it. It gives any job root access to the host through the
   daemon, and the layers that *another* project on the runner would produce land
   on the same disk. To remove from `config.toml` if nothing depends on it.
4. **The build directory** (`/builds/<groupe>/<projet>`), reused between
   jobs. `GIT_CLEAN_FLAGS` defaults to `-ffdx`, which erases `target/` at every
   job; if someone set it to `-ffd` or `none` on this runner, `target/` grows there
   exactly as it grew locally (209 GB measured on the dev machine, of which 66 GB of `incremental`
   across 317 592 files).

**Where**: outside the repository (the runner's `config.toml`, the host's cron). The only image producer
in the repository is `docker/build-and-push.sh`, run by hand
(no job calls it).
**Docs**: none — the entry is on the operations side. `docker/Dockerfile`
for what the image contains.
**Guard**: none on the repository side; the check is the before/after measurement
(`docker system df -v`) taken at each cron run.
**Size**: S. **Depends on**: none.
**What blocks**: root access to the runner; nothing in the repository can do it.

To do, in order of yield: find out which one occupies the disk —
`docker system df -v` then
`du -sh /var/lib/docker/overlay2 /var/lib/docker/volumes /builds` (overlay2 =
the images, volumes = the caches, /builds = the working directories) — then
apply the cron. None of this is versioned here — hence this entry rather than a
fix.

### §865 — No `axle fix`: a syntax break is migrated by hand 🟠

Each recent break was migrated by throwaway scripts that read the diagnostics: `let mut`
→ `var`, the `mut` / `own` marks at call sites (E0798, more than 500 sites in the samples, the tests
Rust and the docs), `copy` (E0799). ludax still has 6 145 `let mut`, 4 703 `mut` parameters whose
calls must write `mut`, and D2 (§866) adds more (`extends`, `enum E as T`, `impl … for`).

**Target**: `axle fix [--check] [paths]` applies the corrections the compiler already knows,
carried by the structured load of the diagnostics (`SemanticErrorData`, already read by the LSP): each
migratable diagnostic declares its replacement (text, extent); `fix` applies them and reruns until a
fixed point. The same corrections become the editor's quick actions.

**Where**: `crates/6-tools/axle_cli/src/commands/`, `crates/2-sema/axle_sema/src/error/diag.rs`
(`SemanticErrorData`), `crates/6-tools/axle_lsp` (quick actions).
**Guard**: a before/after corpus per migratable break, `fix` idempotent (a second pass changes
nothing).
**Size**: M. **Depends on**: §499 (break policy), §866.

### §X8 — `axle test`: settle §74, and first decide where the tests run 🟠

§74 proposes (a) attribute + built-in runner, (b) convention `tests/*.axle` +
assertions in stdlib, (c) nothing. Proposal: **(b) now, (a) later**, with
the same report format. (b) fixes the runner, the JSON report and the exit code
(§X4) without touching the front end; (a) only adds discovery (`@test`, consistent
with `@target` / `@vectorize`).

The decision that conditions both is **the execution model**, and two entries
of this file almost settle it:

- **§305**: a thread that the runtime did not create can become carrier 0, take
  the task of another test, die, and leave a wake-up posted in the inbox of a dead one. A
  runner that ran user Axle tests on threads it creates itself would reproduce
  §305 for the user.
- **The environment cache**: the runtime **caches** the environment at the first thread creation. A
  runner that changed the env between two tests of the same process would not see it.

Both argue for **one process per test (or per profile, §X9)**, run by
`run_under_watchdog` (§121): deadline, pipe draining, kill + reap, and a
`TimedOut` that **names** the test. Cost: one process launch per test — to
measure before optimising it.

**Finding (verified)**: no `axle test` subcommand exists; `run_under_watchdog` (`crates/6-tools/axle_cli/tests/integration/run.rs`) serves only the repository's test harness, not a user.

**Where**: `crates/6-tools/axle_cli/src/commands/` (new subcommand), `crates/6-tools/axle_cli/tests/integration/run.rs` (runner to generalise).
**Docs**: `docs/public/toolchain/cli.md` ; `docs/internal/overview/watchdogs.md`.
**Size**: M.
**First step**: `axle test` that runs each `tests/*.axle` in a process, through convention (b), and renders the exit code of §X4.

**Guard**: a user test that hangs is reported by its name and the suite returns
control; a test that modifies the env does not influence the next one.

### §74. No `axle test`: a user test is an example with an exit code 🟡

The CLI subcommands are `New, Build, Run, Check, Ports, Fmt, Bench,
Profile` (`crates/6-tools/axle_cli/src/cli_args.rs`) — there is no `Test`.
A user who wants to test their library writes a program that renders an
exit code and compares it by hand.

Not to be confused with `§16`, which is the test infrastructure of **the
compiler**. The latter is green and complete; it is the user of the language
who has nothing.

**Where**: `crates/6-tools/axle_cli/src/cli_args.rs` (the subcommand enumeration),
`crates/6-tools/axle_cli/src/commands/` (one file per subcommand).
**Docs**: `docs/public/toolchain/cli.md` (subcommand reference).
**Guard**: an `axle test` subcommand that runs a test file and renders the
verdict by name; a test whose failure must be red without the discovery.
**Size**: S for (b), L for (a). **Depends on**: §X8 (settle the form and
where the tests run).

**What blocks**: the form of the discovery, which decides everything else.
(a) Attribute + built-in runner (`@test fn …`, discovery by the compiler,
report by name): this is a CLI **and** sema workstream, and it adds a language surface
(b) Convention + assertions library: `tests/*.axle` compiled
and run by the CLI, assertions in stdlib, no new attribute — deliverable
without touching the front end. (c) Nothing, and we write that the example-that-renders-a-code
is the method, which is at least a position rather than a silence.

### §88 — Cross-platform codegen (MSVC / ELF / Mach-O): the tests are thin 🟡

Code generation targets Windows MSVC, Linux ELF and macOS Mach-O. The `test` job
of `.github/workflows/ci.yml` runs `cargo test` on ubuntu, macos and windows.
What this matrix does not prove: that the compile-and-run corpus
(`cargo test -p axle_cli --test integration`) runs on all three, and that a
sample exercises Mach-O instead of only compiling it.
> **To reconfirm:** the content of the `test` job beyond `cargo test` (lines 54 to 60 of
> `ci.yml`) has not been read in full.

**Where**: `.github/workflows/ci.yml` (`test` job), `.gitlab/ci/` (the GitLab CI).
**Docs**: `docs/internal/codegen/binary/linker.md`.
**Guard**: a `compile_pass` sample whose execution on macOS and Windows is
compared to the Linux result; red if any of the three diverges.
**Size**: M. **Depends on**: §25, §57.

**What blocks**: widening the matrix to the run corpus. The known gaps are of those that
only one platform does not see (§25, §57).

### §194 — No end-to-end test sees the `probe-stack` of a `spawn` or `join` thunk 🟡

`post_link::stamp_stack_probes` puts the `probe-stack` attribute on each
definition of the module after folding, decided by
`TargetSpec::probes_its_own_stack`; the `post_link` test checks it on a
hand-built module. No test checks it on the bodies that the
compiler really synthesises — the `spawn` thunk, the resumption of a join,
the arena operations — from a source.

**What blocks**: building by hand the HIR of a program with `spawn` and
`join` is heavy; the reasonable route is a sample.

**Guard**: a `compile_pass` emitted with `--emit=llvm` for a Linux target, where
each `define` line carries an attribute group containing `"probe-stack"`.

### §X9 — Test profiles: environment, network redirection, servers to start 🟡

Extends §X8. Define in TOML test contexts: environment variables, network
behaviour, servers (mock or real) to launch.

```toml
[test.profile.unit]
env = { APP_ENV = "test" }
network = "deny"                     # all outgoing traffic refused

[test.profile.integration]
env = { APP_ENV = "test" }
network = "redirect"
[test.profile.integration.net]
default = "127.0.0.1:18080"
hosts   = { "api.payment.example" = "127.0.0.1:18081" }
allow   = ["127.0.0.1", "localhost"]
tls     = { ca = "tests/certs/test-ca.pem" }
[test.profile.integration.server.mock_api]
command = "axle run tests/mock_api"
ready   = { tcp = "127.0.0.1:18080", timeout = "10s" }
```

**Mechanism**: a seam in `std/net`, at the level of DNS resolution and of the
`connect`. Portable, without privilege. Configuration read **at process start-up**
— compatible with the environment cache, and one more reason for the process per
profile of §X8.

**Security invariant**: the hook exists **only in a test image**. A shipped binary
must have no means of redirecting its traffic, otherwise an environment variable is
enough to hijack it.

**Limits to write down**:
- code going through FFI (a C lib that opens its own sockets) bypasses the seam, in
  `redirect` as in `deny`;
- HTTPS to a mock requires a test CA and keeping the host name for SNI;
- UDP, connections on raw IP, keeping or not the original port: to decide;
- `port = 0` with injection of the real address into the env, for parallel
  runs;
- the launched server also goes through `run_under_watchdog`: an orphaned server that
  keeps its port is the exact analogue of the orphan of §121 that keeps the lock on
  `target/`.

**Finding (not searched)**: the presence of a network seam in `std/net` has not been verified; to reconfirm before any estimate.

**Where**: `crates/5-stdlib/axle_stdlib/axle/` (`std/net`), `crates/4-runtime/` for the connect.
**Docs**: `docs/internal/stdlib/` ; `docs/public/recipes/` (network).
**Size**: L.
**First step**: to define after reconfirming the `connect` seam.

**What blocks**: §X8 ; the distinction test image / release image
(equivalent of `cfg(test)`) to verify in the code.

**Guard**: like a `grep rustc` on the emitted module, `nm` / `grep` of the
hook's symbol on a release binary → nothing. And under the `deny` profile, a test that calls an
external host fails with a diagnostic that names the host.

### §X13 — Agent evaluation suite, with ratchet 🟡

Without measurement, "optimising the agent experience" stays an intuition. About fifty
realistic tasks ("add an HTTP endpoint", "fix the Linux port of a seam",
"write the integration test with a mock"), each with an **automatic** success
criterion. Run with and without each MCP tool (ablation); metrics:
success, iterations, tokens, number of invented symbols (counted by `check`).

Same doctrine as §18.2: a task enters only if a **reference solution** is
committed and passes its criterion — a broken task is worse than an absent one, it reads
as a failure of the agent. And the same ratchet as §18.5: CI fails if the success rate
drops by more than N points relative to the reference.

**Finding (to reconfirm)**: no agent evaluation suite has been searched for in the repository; the task schema remains to be written.

**Where**: `tests/` (future task directory), `crates/7-dev/axle_mcp/tests/tools.rs` (tool reference).
**Docs**: `docs/internal/overview/watchdogs.md`.
**Size**: L.
**First step**: ten tasks with a green reference solution, without ablation.

**Guard**: each task has its green reference solution in CI.

### §362 — Two "parked then returned" samples leak at `-O1` 🟡

The `ALLOC_BALANCED` sweep builds at `-O2`, where the optimiser can remove or
merge allocations; at `-O1`, two marked samples release fewer
blocks than they take:
`ownership/scalar_buffer_own_param_parked_then_returned_is_released_once` (4
allocations, 2 releases) and
`ownership/scalar_buffer_parked_in_a_field_then_returned_is_released_once` (2
allocations, 1 release). A buffer stored in a field then returned to the caller is
indeed released once (the marker proves it at `-O2`); at `-O1`, one of the two
releases is missing.

**Repro.** Temporarily, build the sweep at `OptLevel::O1` (one line in
`alloc_balanced::tally_of`) and run
`cargo test -p axle_cli --test integration alloc_balanced`.

**Where.** `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/bindings/parked_locals.rs`,
`returns_fresh.rs`.

**Guard.** The sweep builds at `-O1` and is green.

---

**Measured at a clean `HEAD` (`621c9d41f`, fresh tree, without any working modification).**
The sweep is red on five other marked samples, all from the
`for … of` loop and exceptions, not from the "string" family:

| sample | allocations | releases |
|---|---|---|
| `compile_pass/arrays/concat_chained_rvalue.axle` | 320 | 256 |
| `compile_pass/exceptions/unwind_edge_and_rethrow_tail_release_a_local_once.axle` | 2 | 1 |
| `compile_pass/loops/for_of_iterator_throws.axle` | 2 | 0 |
| `compile_pass/loops/for_of_mutates_collection.axle` | 10 | 17 |
| `compile_pass/loops/for_of_owning_collections.axle` | 14 | 19 |

The first three leak, the last two release more than they allocate (a double
release possible). **Repro**: `cargo test -p axle_cli --test integration alloc_balanced`.

### 16.2 Property-based tests (proptest)

Targets: AST↔HIR roundtrip stable, HIR→LLVM-IR emission
deterministic, `const_fold` idempotent, `escape::collector`
monotone in marking, type-inference deterministic across permuted
input order.

**Where**: `crates/2-sema/axle_sema/src/` (`const_fold`, `escape::collector`),
`crates/0-base/axle_hir/` (AST↔HIR round trip, HIR→IR emission).
**Docs**: `docs/internal/sema/README.md`, `docs/internal/codegen/README.md`.
**Guard**: each property is a test that fails on a permuted input or a
non-idempotent `const_fold`; today `proptest` appears in no `Cargo.toml`.
**Size**: M (infrastructure) + one target per property.
**Depends on**: §15.3 (structured fuzzing would duplicate some targets).

**What blocks**: nothing external; the `proptest` dependency is missing from
`dev-dependencies`, and the choice of targets.

### 16.3 Snapshot tests (insta) for LSP / diag / IR

No insta tests today. Add for: LSP responses (hover / completion
output), diagnostic ariadne output (one snapshot per E-code), IR
dumps for critical samples (`try_catch_basic.axle` and friends).
Tripwire for refactors that silently change user-visible output.

**Where**: `crates/6-tools/axle_lsp/` (hover / completion responses),
`crates/2-sema/axle_sema/src/error/` (ariadne output per code),
`tests/samples/compile_pass/try_catch_basic.axle` (IR).
**Docs**: `docs/internal/lsp/README.md`, `docs/internal/errors/README.md`.
**Guard**: one snapshot per E0xxx code that breaks when the text changes without
an update; today `insta` appears in no `Cargo.toml`.
**Size**: M. **Depends on**: §7 (the LSP responses will change with the memoised
layer).

**What blocks**: nothing; the snapshots must wait for the text of the
diagnostics to be stabilised, otherwise each touch breaks ten files.

### 16.5 Watchdog fixture coverage

`tools/watchdogs/test_watchdogs.sh` is what separates "this gate found
nothing" from "this gate looks for nothing" — it runs a covered gate against
a fixture it must reject and one it must accept. **Most gates are not
covered.** The uncovered ones are green in CI on the strength of their
pattern never having been shown to fire. The harness prints the ratio it
achieves on every run, so the size of the gap is read off the run rather
than off a number written here, which would rot.

**Where**: `tools/watchdogs/test_watchdogs.sh`, `tools/watchdogs/fixtures/` (one folder
per gate), `crates/7-dev/axle_internal_lint/` (the passes that replace the
text scanners).
**Docs**: `docs/internal/overview/watchdogs.md` (§ "Limits / Uncabled").
**Guard**: for each uncovered gate, a `bad/` `good/` pair wired into
`test_watchdogs.sh`, whose `bad/` plants a pattern that the gate did not see
yet. `check_platform_cross.sh` has its fixtures folder under a
`rustup` shim on `PATH` (`fixtures/platform_cross/bin`).
**Size**: S per gate. **Depends on**: §16.6 (the campaign residue is read in the
same gates).

**What blocks**: nothing; the order is read by priority (a gate that answers OK
on an empty tree first).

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

### 16.6 Residue of the responsibility campaign

**Two `HirNodeId`-keyed tables are still double-written.** `nonneg_values`
(`crates/0-base/axle_hir/src/program/mod.rs`) and `discharged_faults` (same
file, written by `set_discharged_faults`) live on `HirProgram` beside the field that the
fact now occupies on its node. Their remaining readers are
internal to sema, which is why they were kept; removing them is a migration of
readers, one table at a time. The danger is written down in
`crates/3-codegen/axle_codegen/src/hir_codegen/read/program.rs`: an indexed entry does not
follow a cloned sub-tree, and `inline_trivial` or generic instantiation
renumber what they copy, so a copied allocation or `await` loses its cleanups, and
every owned local of the frame leaks on that
unwind edge.

> **To reconfirm:** `assume_suppressed` and `call_site_unwind_cleanups` are no
> longer fields of `HirProgram` (the second now appears only as a function
> in `hir_codegen/exceptions/post_call_check.rs`); the initial finding still counted
> them.

**Two sema-lowering findings with no batch.** `HirPattern::Unsupported(String)`
(`crates/0-base/axle_hir/src/pattern.rs`) — sema knows the reason a pattern is not
supported and stores it in a string; a typed reason must cross the serde boundary of the HIR,
so it needs its own pass, with the `stdlib_meta.bin` tripwire at its head.
And a `struct` literal can omit a pointer field without a diagnostic, which calls for an
E0xxx and its samples.
> **To reconfirm:** the second finding has not been verified in the code.

**Where**: `crates/0-base/axle_hir/src/program/mod.rs` (`nonneg_values`,
`set_discharged_faults`), `crates/0-base/axle_hir/src/pattern.rs`
(`HirPattern::Unsupported`), `crates/2-sema/axle_hir_facts/src/cfg/unwind.rs`
(`node_unwind_cleanups`).
**Docs**: `docs/internal/sema/README.md`, `docs/internal/memory/README.md`.
**Guard**: a test of `inline_trivial` or generic instantiation on a copied `await`,
which requires its cleanups to survive the cloning; red on a
keyed table that loses the entry.
**Size**: M per table. **Depends on**: none.
**What blocks**: the remaining readers of each table are sema-internal; the
migration is done one table at a time, each with its proof.

---

### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source: `.claude/audit/proposals/build-and-testing/FUZZING_18_05_2026.md`.
The base infra shipped. The `crates/7-dev/axle_fuzz` workspace exists (excluded
from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`) — ten in all, since
`crates/7-dev/axle_fuzz_kernel` added `fuzz_sema_kernel` / `fuzz_codegen_kernel`,
property oracles for the two L0 kernels — the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed.

**Where**: `crates/7-dev/axle_fuzz/fuzz_targets/` (harnesses), `crates/7-dev/axle_fuzz/seed_corpus.sh`,
`crates/7-dev/axle_fuzz/regression/`, `.gitlab/ci/fuzz.yml` (the `fuzz` job).
**Docs**: `crates/7-dev/axle_fuzz/README.md` (§ "CI"), `crates/7-dev/axle_fuzz_kernel/README.md`.
**Guard**: each facet below must be red without it — a target that
finds an injected crash, or a CI job that fails on a sanitizer that sees the fault.
**Size**: L for the generators, M for the sanitizer lane, S for the wrapper
`fuzz_roundtrip_source`. **Depends on**: §0.2 (generators).

**What blocks**: the typed generators require a design decision
(which AST trees are legal); the sanitizer lane requires an LLVM target and a
sanitizer runtime on the CI side, which `.gitlab/ci/fuzz.yml` does not have (under `.gitlab/`,
the only mention of a sanitizer is in `docker/Dockerfile`).

Remaining, genuinely unbuilt:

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
- **Triage tooling**: `triage.sh`, `classify.sh` and `update_regression.sh`
  do not exist. The promotion of a minimised crash to a replayed regression
  remains to be done; the folder `crates/7-dev/axle_fuzz/regression/` exists and
  `seed_corpus.sh` puts it back in the corpus. The live crash
  (`fuzz_hir_meta_roundtrip`, unstable roundtrip) has **no committed
  seed**: committing one requires a run that reproduces it (an unverified seed
  is decoration).
- **Fuller oracle coverage** — only I-SEMA-3/5 and I-CG-3 are enforced today; the
  rest of the §5 invariant catalogue is aspirational.

### §121 — Some sites wait for a child outside the watchdog, so a sample that does not return control still freezes the suite

`crates/6-tools/axle_cli/tests/integration/run.rs` already carries the right guard:
`run_under_watchdog(exe, RUN_TIMEOUT)` bounds the wait, drains both pipes,
kills and reaps the child at the deadline, and returns a `RunOutcome::TimedOut` distinct
from an exit code. What was missing was not the guard, but the sites
that bypassed it by waiting for the child through a `Command::new(...).status()` or a
bare `.output()`.

The failure mode was observed on `net/http_loopback_chunked` built at
`-O3` from `tbaa_o3.rs`: `utime=0 stime=0`, `wchan=wait_woken`, CPU frozen on
the whole observation window — a deadlock, not a slowdown. Two
orphans of the same sample, at 8514 s and 6136 s elapsed, establish that it
recurs. Silence is the worst of the symptoms: a sample that does not
finish does not fail a test, it freezes the whole integration binary,
with no verdict and without naming the sample — exactly what a suite that is still
running looks like.

The cause of *this* sample is `§117`, and that is what makes this entry
necessary rather than redundant: repairing `§117` does not repair the guard. The
next sample that does not return control reproduces exactly this, on an
unrelated subject.

**Repro**: run the integration suite with a sample that does not
finish; it never returns control, and the binary has to be killed by hand. Worse,
the surviving child process holds the lock on `target/`, so the next run
waits for a lock held by a dead test — two failures for one.

**What remains**: the sites that still run a test binary through a bare
`Command::new(exe).output()`, without a deadline — `incremental_workspace.rs` (the
three `run` calls of the artifact) and `stdlib_uses.rs` (four executions). The other
`.output()` calls of the suite (`alloc_stats.rs`, `profile_deadline.rs`,
`gather_prefetch_opt.rs`, `param_ref_attrs_opt.rs`, `print_nullable.rs`,
`root_extern_lib.rs`) mostly wait for an `axle build`: their status is to be
reconfirmed one by one. `profile_deadline.rs` measures the elapsed time and compares it to `PATIENCE`,
but the wait itself is not bounded: the `--timeout` it passes goes to the
measured binary, it does not protect the test. Most of these files are outside
the *definition of done* suite, so the cost of a block there is lower
than in `tbaa_o3.rs` — it is the same defect, and it is closed the same way.

**The guard still to be put in place**: route these sites through `run_under_watchdog` and
make the fallback from a `TimedOut` a failure that names the sample. The kill is not a
courtesy detail, it is half of the guard: without it the orphan
keeps the lock and the next run does not start.

---

### 305. A host thread that the runtime did not create becomes carrier 0 if it launches the first task, and dies with whatever others have parked on it

The first thread that launches a task builds the pool and binds itself to line 0
(`carrier/registry.rs`, `booting_row` → `bind_current_thread(CarrierId::new(0))`).
A thread that the runtime did not create never reaches `thread_teardown::run` and
**never removes its row**. Yet line 0 also takes the task of **another**
caller: it parks itself, recording the booter's inbox as its home, this thread
ends, and the wake-up is posted into **the inbox of a dead thread**. The task is
never resumed.

This is what was hanging `cargo test -p axle_stdlib` (the test binary runs its tests on
libtest workers). The two tests that launch a task are now marked
`axle_runtime::test_support::stay_outside_the_pool()`: the harness is
covered, the production runtime does not change.

**What remains open**: an embedded program whose first `spawn` comes from a
thread created by a third party (a C library, a host) reproduces the defect. The thread
`main` of an Axle program avoids it, since it lives as long as the process. Deciding
**who has the right to be carrier 0** is a design trade-off, not a
fix, and there are three routes:
- bind line 0 only to a thread that the runtime owns — it then needs a means of
  recognising it, which the `WORKER` flag gives only for threads created
  by the runtime itself;
- reserve line 0 **always**: the thread that boots no longer serves as a task, and
  the pool shrinks to its peers;
- give a destruction glue to the binding of line 0, so that a thread exit removes it
  and redistributes what was parked there.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`
(`booting_row`, `bind_current_thread`, and the test
`test_a_thread_that_is_no_worker_boots_as_carrier_zero`, which freezes the defective behaviour
for a non-worker thread), `crates/4-runtime/axle_runtime/src/test_support.rs`
(`stay_outside_the_pool`).
**Docs**: `docs/internal/concurrency/README.md`, `docs/internal/concurrency/thread-world.md`.
**Size**: M. **Depends on**: none.

**Guard**: a test of the registry that boots the pool from an unmarked thread, lets it
die, and asserts that a task parked by another thread is resumed.

---

### §877 — `test_find_axle_lib_exhausted_search_reports_every_step` depends on the state of `target/` 🟢

Within `cargo test --workspace --no-fail-fast`, the test counted 5 search paths where it expects 6
(`axle_codegen/src/binary/lib_lookup_tests.rs:542`), then passed three times in a row when run on its own
(`cargo test -p axle_codegen --lib -- lib_lookup`). The candidate list therefore depends on what exists
under `target/debug` (the `lib/axle` folder or a link to the binary) at the time of the run. **Repro**: the
full suite right after an interrupted `cargo build -p axle_cli`, blocked by the lock on `axle.exe`.
**Guard**: the test itself, once the expected list is computed from the same probes as the code.
**Size**: S.

---

## Benchmarks and measurement

The multi-language bench lives in `crates/6-tools/axle_bench/` (`axle bench --compare cpp,rust`, `axle profile`) with a corpus under `tests/bench/`; CI produces `web/bench-input/<nom>.json` that the site renders on `/benchmarks`. What is missing: the named suite, two dashboard pieces and the ratchet.

### §X12 — Cost and complexity exposed to agents: static facts, measurements, and §42 first 🟡

Never promise a Big-O: it is undecidable in general, and a wrong answer
given with confidence is worse than no answer for an agent. Two sources,
labelled `"kind": "static_fact" | "empirical_estimate"`:

- **static facts** the compiler already knows: storage tier, escapes,
  refcount operations, allocations in a loop, vectorisation applied or not,
  bounds checks eliminated or not (already summarised in the LSP hover);
- **measurements**: sweep of input sizes through the `bench` machinery (already in
  JSON, already median ± MAD) and fit of a curve.

**Finding (verified)**: the allocation counters exist (`crates/4-runtime/axle_runtime/src/mem/stats/alloc_stats.rs`, `--alloc-stats`); `axle bench --baseline` already renders a bootstrap interval and « not significant » (`crates/6-tools/axle_bench/src/resample.rs`, `consts.rs`). The static tier facts are stamped (`hir_analyses`).

**Where**: `crates/7-dev/axle_mcp/src/tools/` (tool), `crates/6-tools/axle_bench/src/`.
**Docs**: `docs/internal/memory/` ; `docs/internal/overview/introspection.md`.
**Size**: M.
**First step**: expose the single static fact « storage tier » per symbol, without measurement.

**What blocks**: **§42**. The allocation counter is only correct in
**differential** mode. A tool that would expose `alloc_stats` in absolute terms would give an
agent imbalances that mean nothing, with the look of a fact.

**Guard**: the tool refuses absolute mode as long as the `ALLOC_BALANCED` sweep is not
green; only the differential (variant against control, same program) is served.

### §307 — Auditing the `.ll` of a program or a corpus: the method exists only in throwaway scripts 🟡

**The fact.** The audit that produced §308…§319 rests on four readings of LLVM
that no tool in the repository performs:

1. `opt -passes='print<loops>' -disable-output` for the exact membership of
   loops (an « interval of blocks » approximation gets loops with several
   exits wrong).
2. `opt -passes='function(loop-simplify,lcssa,loop-vectorize)'
   -pass-remarks-output=… -pass-remarks-filter=loop-vectorize` for the verdict of the
   vectoriser, loop by loop, with its reason (`CantIdentifyArrayBounds`,
   `TooManyUncountableEarlyExits`, `CantVectorizeLibcall`).
3. Re-run `default<O3>` on the `-O3` output: everything that moves is work
   the first pass left behind (§310).
4. A count per function: instructions, `axle_panic_*` traps, `assume`,
   `align 1` accesses, stores without `!tbaa`, `fptosi.sat`, `inttoptr`.

These readings live in throwaway Python scripts. Two pitfalls already paid for:
counting the traps without an anchor misses the `tail call` of `-O2`/`-O3` (§304), and the
entry block of a `join_resume` is not called `entry`, which fabricates false « alloca outside the entry block ».

**Where.** `crates/6-tools/axle_cli` (`--emit=llvm`), `crates/7-dev/axle_mcp`
(`axle_llvm`), `tools/`. LLVM 21 provides `opt` and `llvm-mca` beside `llc`.

**Missing fact.** A contributor command (`7-dev/`, never a dependency of
`6-tools/`) that renders, for a module and a level, the table per function and per
loop, with the vectoriser's reason; and a « before / after » variant between
two levels or two commits, so that an entry of `perf.md` cites a reproducible delta
rather than a hand-taken reading.

**What blocks.** `opt` is not guaranteed on a contributor's machine (it comes with a full LLVM, not
with `inkwell` alone). The tool must find `LLVM_SYS_211_PREFIX` and refuse clearly otherwise.

**Guard.** A tiny reference module with one vectorised loop and one loop refused
for a known reason; the tool's output names both.

**Depends on.** §X12.

---

### §273 — `dijkstra_heap` reads its heap through an access that falls silent out of bounds 🟢

`tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` writes `h.get(i) ?? 0` to read the heap: an out-of-bounds index returns `0`, that is « distance 0, node 0 », the highest-priority entry possible, and `set` returns `false` out of bounds without the program looking. Such a bug would corrupt the result instead of panicking. The equivalent C++ and Rust must keep the same logic (the measurement compares the
same algorithm): fix all three together. The `packed % SHIFT` /
`packed / SHIFT` packing on signed values also forces LLVM into a sign correction at
every `pop`; `>> 20` and `& 0xFFFFF` say the same thing without it.

**Where**: `tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` (lines 46-47, `h.get(…) ?? 0`),
and its twins `dijkstra_heap.cpp` / `dijkstra_heap.rs`.
**Docs**: `crates/6-tools/axle_bench/README.md`.
**Size**: S. **Depends on**: §18.2 (the same triplet rule).

**Guard**: the two printed lines (nodes reached, sum of distances) stay
identical in the three languages after the change.

### 18.2 The named comparable suite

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

**Where**: `tests/bench/<catégorie>/<nom>/` (none of the eight names exists; only
`tests/bench/euler/euler10_sum_primes_sieve` and `euler27_quadratic_primes` come close),
`crates/6-tools/axle_bench/`.
**Docs**: `docs/public/toolchain/cli.md` (§ `bench`), `crates/6-tools/axle_bench/README.md`.
**Guard**: to write — the runner refuses a triplet whose outputs diverge between
the three languages; a fabricated triplet that diverges must be rejected.
**Size**: M per triplet. **Depends on**: §18.5 (the ratchet reads these references).
**What blocks**: a machine that compiles and runs the three languages; without it,
no triplet is landable.

### 18.4 Dashboard residuals

The `/benchmarks` route
(`web/apps/landing/src/routes/benchmarks/`) renders the per-category
tables from `web/bench-input/`. Still absent:

- Lazy-loaded SVG flamegraphs (don't bundle MB of SVG into the
  initial page) — which also needs a per-release flamegraph target.
- A methodology section + hardware-metadata header, so numbers stay
  interpretable across hardware refreshes.

**Where**: `web/apps/landing/src/routes/benchmarks/` (`+page.svelte`),
`web/bench-input/` (the JSON that CI produces).
**Docs**: `docs/public/toolchain/cli.md` (§ `bench`).
**Guard**: to write — the page renders a methodology section and a hardware header
for each JSON of `web/bench-input/`; today `flamegraph`, `methodology` and
`hardware` appear in no file of the route.
**Size**: S (the methodology), M (the lazy flamegraphs).
**Depends on**: §18.2.
**What blocks**: a flamegraph target per release, which CI does not produce.

### 18.5 Long-tail

- Ratchet: `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses by more than N% against the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

**Where**: `crates/6-tools/axle_bench/src/` (the `ratchet` subcommand does not appear
there: zero occurrences of the word), `web/bench-input/`.
**Docs**: `crates/6-tools/axle_bench/README.md`.
**Guard**: to write — a test that fabricates a published baseline N % faster
and requires that `ratchet` fails; red as long as the subcommand does not exist.
**Size**: M. **Depends on**: §18.2, §18.4.
**What blocks**: a published reference baseline to compare against, and the choice
of the threshold N.

---

### §42 — The two sides of the allocation counter do not cover the same paths

> **To reconfirm:** much of this may be closed. `mem/stats/module_release.rs` is a door that records, in a measured build, the module-allocated blocks the runtime releases itself (a task result, a frame slot, a join buffer, the string recycler), and the `alloc_balanced` sweep holds every sample to as many releases as allocations. What no reading has settled: whether `frees == allocs` is now a sound gate for the `async` subsystem (`N/0` signature) and whether the dependents of this entry (`§X12`, `§X28`, the profile entries) can drop their wait on it.

`--alloc-stats` redirects eleven entries through
`axle_codegen::compiler::alloc_stats::ALLOC_STATS_REDIRECTS` (libc `malloc` / `calloc` /
`realloc` / `free`, the huge trio, `buffer_realloc`, the string recycler pair,
and the exit), via `redirect_allocators`, which rewrites the references **inside the
LLVM module**. What is not covered: a `libc::free` / `libc::malloc` call that the Rust code
of `axle_runtime` makes itself (`coro/types.rs` frees a coroutine's result slot that way). The archive is *linked*, not merged, so these calls are never
counted, whereas the matching allocation, made by the module, is. The
`ALLOC_STATS_REDIRECTS` table and the `introspection.md` page describe this boundary.

Consequence: the counter systematically under-counts the `frees`, and
`frees == allocs` **is not a correct gate** today. Measured on 198
corpus samples: 41 balanced, 55 in deficit, 102 that allocate nothing.
The signature says these are not 55 distinct bugs — 48 of the deficits are at
delta=1, and the whole `async` subsystem sits at `N/0` (`async_fn_basic.axle`:
`allocs=1 bytes=4 frees=0`, the coroutine result slot that
`coro/types.rs:126` frees with `libc::free`).

**Re-measurement required.** The split above comes from a one-off run, and the
corpus has grown since: it is an `--alloc-stats` sweep over the whole corpus
that must be redone. What the measurement must show, for the entry to hold:
`frees == allocs` remains an incorrect gate today, the current count of
balanced / in deficit / allocating nothing, and the `N/0` signature of the
`async` subsystem.

**What this blocks.** A balance gate over the whole corpus: it is the form
that names a leak by itself, where each case was found by looking for it one at a time.
The counter stays correct in **differential** mode — one form against its control on
the same program, which is what the `alloc_stats` tests do — and that is the
only reading to rely on until then.

**Leads**, not decided: also redirect on the runtime side (a variant of the
staticlib compiled against the shims), or report to the counter the
releases that the runtime performs itself (an explicit call to the counters
from `axle_runtime`, which would make them visible without depending on the linkage).
The second does not require a second archive and can be tested on its own.

### §492 — No profile MCP tool: an agent reads a terminal report 🟡

`axle_mcp` exposes 22 tools (`crates/7-dev/axle_mcp/src/tools/mod.rs`) and none of them
measures execution. `axle_trace` is the **compiler**'s profiler
(`axle_common::Profiler`, passes and time); `axle_run` runs under a deadline without
`--profile-hooks`. To find out where a program spends its time, an agent runs
`axle profile` and reads a coloured output made for a human.

The report type is already `Serialize` (`ProfileReport`), but:
- the CLI has no machine output (§93), so no `--json` on `profile`;
- the supervisor is in `axle_bench` and the tree folding in `axle_cli`
  (`profile_dump.rs`, `profile_map.rs`); `axle_mcp` depends on neither of them;
- `self_ns` is not deterministic (§92), whereas `calls` is.

**Proposed shape**: an `axle_profile` tool (verdict first, then the `top` per
function with `calls` first, then `self_ns` and `peak_live`, bounded by
`max`), served by the **same** `Report` as the CLI's `--json` (§X1), so that
there is only one way to fold. The memory part is served only in
differential mode (§X12, §42).

**Where**: `crates/7-dev/axle_mcp/src/tools/mod.rs`, `crates/6-tools/axle_cli/src/profile_dump.rs`,
`crates/6-tools/axle_bench/src/profile/mod.rs`.
**Docs**: `docs/internal/overview/introspection.md` ; `docs/internal/overview/profiler.md` (« Agents »).
**Size**: M. **Depends on**: §X1, §93.

**What blocks**: where the folding lives. Moving it out of `axle_cli` into
`axle_bench` (which by design has no internal Axle dependency) breaks its
rule; putting it in `axle_mcp` creates a second implementation. A shared crate,
or a `Report` of `axle_cli` as a lib consumed by `axle_mcp`, is still to be decided
together with §X1 / §234.

**Guard**: the parity test of §X1 — the CLI facade and the MCP facade render
the same `data` byte for byte on the same dump.

### §493 — What the instrumented tree does not see 🟡

The report says « where the memory went » and names « every frame ». Four
blind spots, of which only one is measured:

1. **Memory in the staticlib**: arena chunks, `Shared<T>` blocks, `spawn`
   argument blocks, coroutine frames, task stacks are not loaded — the memory
   half is a floor (§42). The user documentation says so; the report does not.
2. **Stdlib** (*to reconfirm*): the stdlib is a prebuilt bitcode; if it does not
   carry the hooks, `ArrayList.add` and the like have no frame, and their time is the
   caller's `self_ns`. To establish with `--emit=llvm` on a
   program that calls a collection.
3. **A user `SIGINT` handler** is overwritten by `arm_once`
   (`libc::signal` without chaining to the previous disposition) on unix.
4. **The resumptions of `async fn`** (*to reconfirm*): does each `poll` of a coroutine
   go through `emit_body` and count as a call?

**Where**: `crates/4-runtime/axle_runtime/src/profile/`, `crates/3-codegen/axle_codegen/src/hir_codegen/functions/emit_body.rs`.
**Docs**: `docs/internal/overview/profiler.md` (Limits).
**Size**: S to establish 2 and 4, M for 1.
**What blocks**: 1 waits for §42; 2 and 4 only need a reading of the IR.
**Guard**: for 1, the report prints the floor (« n bytes allocated inside the
runtime are not attributed ») as soon as the staticlib's counter exists; for 2
and 4, a sample whose dump must contain the expected frame.

### §494 — `axle profile --sample`: Windows ignores `--frequency` and `--timeout`, the other platforms have nothing 🟢

`blondie::trace_command` returns control when the child exits: the deadline does not bound
an ETW sampling, and the frequency is not honoured (the kernel samples at its
own rate). Outside Linux and Windows, `profile_program` returns an error. The
hardware counters are collected nowhere (§9 « Compiler observability »).

**Where**: `crates/6-tools/axle_bench/src/profile/windows.rs`,
`crates/6-tools/axle_bench/src/profile/mod.rs`.
**Docs**: `docs/public/toolchain/cli.md` ; `docs/internal/overview/profiler.md`.
**Size**: M. **Depends on**: none (the Windows supervisor can now ask for a stop through a named event).
**What blocks**: `blondie` exposes no stop; the session would have to be stopped
from the supervisor, or the crate replaced.
**Guard**: the same deadline test, run with `--sample`, on an elevated
Windows host.

### §496 — Auditing a program's memory and CPU: plan written, nothing built 🟠

Today an agent can neither bound the memory of a body, nor measure it site by site, nor
read a profile without a terminal. The plan (`.claude/audit/proposals/resource-audit/`, six cards)
proposes two sources that **check each other**: a sema resource analysis
(`lo`/`hi` byte and work ranges per site, with symbols for the dynamic part) and an
extended profiler (sites, series and peak, execution counters, stack), joined by an oracle
« measured ∈ static range », and served by three MCP tools (`axle_cost`, `axle_profile`,
`axle_listing`) plus `axle_matrix stage=cost|profile`, in bounded and deterministic ASCII.

**Absorbs** §492 (the profile MCP tool) and the « first step » of §X12. **Overlaps** §X25
(same store of interprocedural summaries) and §X28 (the detectors read the cost facts).

**Where**: `crates/2-sema/axle_sema/src/hir_analyses/`, `crates/4-runtime/axle_runtime/src/profile/`,
`crates/7-dev/axle_mcp/src/tools/`, `crates/6-tools/axle_cli/src/profile_dump.rs`.
**Docs**: `.claude/audit/proposals/resource-audit/README.md` ; `docs/internal/overview/profiler.md`.
**Size**: L (eight phases, deliverable only one by one).
**First step**: P0 — close §42: a measurement that lies poisons the oracle.

**What blocks**: P0 first; the decision on the `axle_profile` crate (27 crates); the
public `type_sizes` gate of codegen; and §234 / §X1 for the shape of the facades. The seven
decisions that fall to the user are listed at the end of card 06.

**Guard**: the oracle of P4 — the static range contains the measurement on the `ALLOC_BALANCED` corpus
(floor 90), with a non-vacuity ratchet and an analysis mutation that must turn it red.

---

---

## MCP server, introspection and tools for agents

The tools through which an agent queries the compiler: machine outputs, freshness of answers, families of analyses, and the `§X` proposals for an unfolded view, for detectors and for the improvement loop. The `§X` ids are provisional: to be renumbered in the ledger sequence and carried over into the table of `README.md`. Each entry carries its finding, `verified` when the code has been checked, `to reconfirm` otherwise.

### §X1 — One tool declaration, two facades: settle §234 without duplicating the code 🟠

§234 opposes CLI subcommand and MCP tool, on the grounds that « building both
guarantees they diverge ». That is true if each family is **coded**
twice; it is false if both surfaces are **projections** of a single
registry.

Proposal: each analysis is a function `Query -> Report` declared once,
with an input and output schema (serde + JSON Schema). The MCP server exposes
the registry as typed tools. The CLI exposes **the same registry** through a single
generic subcommand (`axle query <tool> --json '…'`), not through ten
hand-written subcommands. The text rendering for a human is a function
of the `Report`, never a second computation.

A useful side effect: §93 (no machine output on the CLI) closes in the same
move for all analyses, since the `Report` is already JSON.

**Finding (verified)**: the registry exists only on the MCP side — `crates/7-dev/axle_mcp/src/tools/mod.rs` holds the `tools/list` catalogue (schemas written by hand in `json!`) and the `tools/call` dispatch. The CLI has no machine facade (§93) nor generic subcommand: a tool is written twice as soon as a CLI facade is added.

**Where**: `crates/7-dev/axle_mcp/src/tools/mod.rs`, `crates/7-dev/axle_mcp/src/tools/handlers/mod.rs`, `crates/6-tools/axle_cli/src/commands/`.
**Docs**: `docs/internal/overview/introspection.md` ; `crates/7-dev/axle_mcp/README.md`.
**Size**: M.
**First step**: extract a serialisable `Report` type (serde) for a single existing tool (`axle_check`), which the MCP and the CLI project from the same call.

**What blocks**: the decision of §234, reworded as « a single surface **or** a
single registry with two facades ». `axle_mcp` already links the compiler in-process
(§93), so the logic exists and is moved rather than rewritten.

**Guard**: for each tool of the registry, a test calls both facades on the
same fixture and compares the `data` field byte for byte. A facade that recomputes
instead of projecting is red.

### §X2 — Tool outputs do not state their age: generalise §92, §210, §255 🟠

Three entries, one same failure mode, named by §255: « an artefact that does not say
its age ». §210 gives its real cost — a lagging MCP server typed `spawn` as
`Task<i32>` and made all of `compile_pass/concurrency/` « fail » with verdicts that looked normal.

Proposal: **every** machine output — JSON diagnostics, MCP reports,
`bench --format json`, a future resolved graph, a future lockfile — carries a header
`{format_version, compiler: {version, commit, fingerprint}, stdlib_fingerprint}`.
The building block exists (`axle_stdlib_drift::fingerprint`). A consumer (agent, CI,
cache) that expects another state refuses: it is `expect_fingerprint` of §92, extended
from the MCP envelope to every format the toolchain emits.

**Finding (verified)**: the source fingerprint exists (`axle_stdlib_drift::fingerprint`, consumed by `crates/6-tools/axle_cli/src/stdlib_guard.rs`), but the MCP envelope (§92) publishes none; `bench` and the JSON diagnostics have no version header.

**Where**: `crates/7-dev/axle_mcp/src/tools/mod.rs` (envelope), `crates/6-tools/axle_stdlib_drift/` (fingerprint).
**Docs**: `docs/internal/overview/watchdogs.md` ; `crates/7-dev/axle_mcp/README.md`.
**Size**: S for the MCP envelope, M for all facades.
**First step**: add `stdlib_fingerprint` to the MCP envelope, read from `axle_stdlib_drift::fingerprint`.

**What blocks**: §92 (wiring the fingerprint into the MCP envelope) first,
since it is the only consumer that already exists.

**Guard**: the stale dummy binary of the guard of §210, extended to each facade:
each one refuses instead of answering.

### §X11 — MCP: anchoring families before analysis families 🟠

§234 notes that `search.*`, `api.*` and `docs.*` remain unbuilt on the MCP side.
They should come **first**. Models have seen very little Axle in training:
their dominant failure is the invented API and the syntax of another language, not the
logic. §210 already shows its form — a lagging server that believes in `Task<i32>`;
a model trained on old docs will do the same without any server at all.

Tools: `api.search`, `api.signature`, `docs.concept`, `error.explain(E…)` (the
catalogue of codes exists), and `idiom.from(rust | cpp | ts, pattern)`.

**Finding (verified)**: no `api.*`, `docs.*`, `error.explain` or `idiom.*` tool exists in `crates/7-dev/axle_mcp/src/tools/`; the tools are all named `axle_*`. The error catalogue exists (`docs/internal/errors/README.md`, `ErrorCode::stable_id`).

**Where**: `crates/7-dev/axle_mcp/src/tools/` (new families), `docs/internal/errors/README.md` (source of `error.explain`).
**Docs**: `crates/7-dev/axle_mcp/README.md`.
**Size**: M for `error.explain` alone, L for the whole family.
**First step**: `error.explain(E…)` that serves the catalogue text by `stable_id`.

**Idea**: the idiom table nearly exists. Each benchmark triple of §18
(`.axle` + `.rs` + `.cpp`, same algorithm, **verified identical outputs**) is an
aligned corpus of idioms already validated. The `idiom` tool can index it rather than
rely on hand-written examples.

**Guard**: each example served by `idiom` / `docs.concept` passes `check` in CI. An
example that no longer compiles is red, so as not to replay §209 (a hand-kept
table that drifts).

### §X20 — Docs and project memory: what can be computed is not written 🟠

A project memory written by hand in `.md` ends up lying, and this file gives
repeated proof of it: §209 (a table that drifts without going red), §129 (citations
of a file that never existed), §255 (a snapshot that does not say
its age). An AI trusts what it reads.

Rule: separate two kinds of knowledge.

- **What can be computed is never written**: call graph, tree, dependencies,
  signatures, effects, metrics. The compiler renders it on demand, exactly.
- **What cannot be computed is written, and anchored**: intent, invariants, decisions,
  rejected alternatives.

Proposed mechanisms:

1. **`AXLE.md` per project, in two halves.** The generated blocks (modules, entry points,
   ports and seams, dependencies, hotspots) are regenerated by the machinery of
   `axle_doccheck -- --write`. The rest is written by hand.
2. **Notes anchored to symbols.** A note carries the symbol's identifier, the fingerprint
   of its content at writing time and its provenance (`human` or `model:<name>, <date>`).
   A `notes_stale` tool lists the notes whose symbol has changed since. This is §129
   extended from paths to symbols.
3. **AI-generated docs: draft, then promotion.** `docs_draft(symbol)` writes in the
   notes zone, with the provenance, and without inventing a « why » (generated docs
   describe the *what*). `docs_promote(symbol)` inserts the doc-comment into the
   source after human review.
4. **Computed facts shown as docs** (« can raise `IoError`, allocates on the heap, 14
   callers »): automatic, exact, never stale.
5. **Lints**: `missing_docs` limited to the `pub` items of libraries, as a warning; and a
   « doc that paraphrases » lint (every word of the doc-comment
   already appears in the name and the parameters).

**The risk that holds all this together**: the amplification loop. An AI documents by
guessing a false intent; the next AI trusts the doc more than the code
and builds on it. Provenance and promotion by a human break this loop.

**Finding (verified)**: no `notes_stale`, `docs_draft` or `docs_promote` tool exists; `axle_doccheck` keeps paths, not symbols.

**Where**: `crates/7-dev/axle_doccheck/`, `crates/7-dev/axle_mcp/src/tools/`.
**Docs**: `docs/internal/overview/doc-integrity.md`.
**Size**: L.
**First step**: `notes_stale` on a single note anchored to a symbol, without generation.

**What blocks**: stable symbol identifiers (§X1); §75 for the
emission mechanics of the warnings.

**Guard**: a note whose symbol changes fingerprint appears in `notes_stale`;
a fixture `/// Gets the user name` on `getUserName` triggers the paraphrase lint,
and a doc-comment that says *why* does not trigger it.

### §X21 — Effects in public signatures, during the exceptions workstream 🟠

An AI that reads a call must know what it can do **without opening the body**. The
exceptions it may raise and the fact « may park » (already computed and propagated, cf. §195
`@wait(parks)`) are the two effects that matter.

Proposal (illustrative syntax):

```
pub fn loadConfig(path : string) : Config throws IoError, ParseError
```

Mandatory and **verified** on `pub` functions, inferred for private functions.
The LSP offers « insert the inferred effects », the human has nothing to type.

« Verbose to read, not to write »: the source stays concise inside the bodies;
it is the public boundary that carries the contracts.

**Finding (verified)**: the surface is written `: R ! E1, E2` (the parser reads `Token::Not` in `crates/1-frontend/axle_parser/src/declarations/functions.rs`); there is no `throws` keyword, the word only serves as an internal field name. The form proposed above is therefore a **new keyword**: to be settled against `! E`. The `may_throw` set is computed by sema (`crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`).

**Where**: `crates/1-frontend/axle_parser/src/declarations/functions.rs`, `crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`.
**Docs**: `docs/internal/language/` ; `docs/internal/errors/README.md`.
**Size**: M.
**First step**: check that a `pub` function does not declare fewer than its `may_throw`.

**What blocks**: nothing, and that is what makes the entry urgent: the exceptions
mechanism is being reworked, this is the moment when the addition costs almost nothing.
After the rework, it is a break in the surface.

**Guard**: a fixture where a `pub` function declares fewer exceptions than it
propagates → error; an exception added in a deep callee turns red the
public signature that does not declare it.

### §X22 — `view_expanded` and `context_pack`: verbosity on demand 🟠

Two tools of the registry (§X1):

- **`view_expanded(symbol)`**: the function with all the implicit made explicit —
  inferred types, effects, memory tier and escapes, number of callers. Part of it
  exists in the LSP hover.
- **`context_pack(symbol, budget_tokens)`**: everything needed to work on a symbol,
  within a budget: expanded view, the most important callers and callees, the tests that
  exercise it, anchored notes (§X20). The agent no longer explores.

This is the implementation of « the heuristic before the AI »: the compiler (free,
exact) does the selection work, the LLM only does what it alone knows how to do.

**Finding (verified)**: no `view_expanded` nor `context_pack` exists; the LSP hover carries part of the summary (`crates/6-tools/axle_lsp/`).

**Where**: `crates/7-dev/axle_mcp/src/tools/`, `crates/6-tools/axle_lsp/src/`.
**Docs**: `docs/internal/lsp/` ; `docs/internal/overview/introspection.md`.
**Size**: M for `view_expanded`, L for `context_pack`.
**First step**: `view_expanded` of a function with its effects and its tier, without budget.

**What blocks**: §X1 (identifiers and registry).

**Guard**: `context_pack` respects its budget to ±5 %; two calls on the same state
render the same packet byte for byte (determinism, §X2).

### §X25 — Value-flow summaries: the building block of the design and performance reviews 🟠

The detectors of §X26 and §X28 all ask the same question: **where does this
value come from, and what is really done with it?** The call graph is not enough.

For each function, a summary per parameter: read (which fields), written, call
receiver, **passed on** (to which callee, which position), stored in a field, returned.
For each argument of each call site, its **provenance**: received parameter, field
of a received parameter, computed value, constant.

Computed bottom-up over the call graph, fixpoint on the strongly connected components.
Same family of algorithm as the escape analysis, already monotone and with a
fixpoint (§16.2 makes it a tested property).

**Finding (verified)**: no per-parameter summary nor argument provenance exists; the only interprocedural computation present is `may_throw` (`crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`), which only propagates a set.

**Where**: `crates/2-sema/axle_sema/src/hir_analyses/effects/` (prior fixpoint), a future analysis module.
**Docs**: `docs/internal/sema/analyses/` (lowering-stamps, effects).
**Size**: L.
**First step**: summarise a single fact (« the parameter is passed on to a callee ») on the strongly connected components, without exposing it.

**What blocks**: deciding where these summaries live (sema or a dedicated analysis pass)
and §X3 (in which query engine they are memoised).

**Guard**: the properties of §16.2 extended — summaries deterministic under permutation
of the input order, monotone, stable under a renaming.

### §X28 — Performance detectors: cache, vectorisation, without a trade-off in quality 🟠

Extend the loop of §X27 to performance, with a hard constraint: **the quality of
the code does not degrade**. It is naturally expressed in the Pareto criterion:
performance becomes one more objective, and no design metric (§X26) may regress
to serve it.

#### Hierarchy of solutions — from best to worst

1. **The compiler does it alone, the source does not move.** Reorder the fields of a
   `struct` not exposed to C to remove padding, separate hot and cold fields
   of a private type that does not leave the crate, choose an SoA layout for a
   private collection. The finding then becomes an **optimisation opportunity for
   the compiler**, not a request made to the developer (§X29).
2. **Refactor that improves quality *and* performance**: the two objectives go
   the same way. Examples:
   - a group of data → `struct`: contiguous values, a single cache line;
   - a stray datum removed → the heap promotion disappears (§X26);
   - a scattered `Shared<T>` → a single owner: no more atomic counter operations,
     no more cache-line bouncing between cores;
   - obsession with primitives → a dedicated type at zero cost.
3. **Performance decision expressed by an annotation**, the shape of the code
   remaining readable: `@layout(soa)` on a collection, `@hot` / `@cold` on fields,
   `@align(cache_line)` against false sharing. The source keeps the « one object = one
   element » shape and the compiler produces the fast layout. This is the key to « without
   trade-off »: the performance decision lives in a declarative fact, verifiable,
   not in the shape of the code. Extends the existing vectorisation annotations.
   🔍 Check what `/vectorisation/annotations` already carries.
4. **Transformation that costs readability** (manual unrolling, hand tiling):
   reported with the measured gain, **never applied automatically**.

#### Detectors

**Cache (L1/L2)** — exact facts of the compiler, weighted by the profile:
- **Size and padding** of a `struct` iterated in a hot loop; an element that
  straddles two 64-byte lines.
- **Hot and cold fields**: which fields are read in the hot loops. A 120-byte type
  whose loop reads only 12 wastes most of each loaded line.
- **Non-unit stride access**: traversal of a 2D array in the wrong order, access to
  a single field of an array of structures (SoA candidate).
- **Pointer chasing**: a collection of class objects (references to the heap)
  traversed in a hot loop, where contiguous values would suffice.
- **False sharing**: two tasks (`spawn`) writing different fields of the same
  cache line. The compiler knows the captures of the tasks.
- **Working set** of a loop nest compared with the L2 size of the target machine
  (`std/sys/sysinfo`): candidate for tiling. As the sizes are often
  dynamic, this detector is **empirical** (see the measurement below).

**Vectorisation** — the compiler knows *why* a loop was not vectorised
(LLVM `loop-vectorize` remarks, own HIR transformations); it must make this readable and link each reason to a remedy:
- **possible aliasing** between two parameters → ownership often proves it absent:
  pass the fact on to LLVM;
- **early exit** or data-dependent control flow → branch-free form;
- **non-inlinable call** in the body;
- **AoS layout** → SoA (annotation, point 3);
- **bounds checks not eliminated** → iteration by a range of known length (cf.
  `/optimisations/bounds-checks`);
- **floating reduction** blocked by associativity → explicit annotation granting
  permission to reassociate;
- **mixed types** in the loop → conversions moved out of the loop.

**Allocations and counters in hot loops**: allocations (escape facts),
per-iteration clones of `Shared<T>`, atomics.

#### Measurement: the convergence condition specific to performance

A design metric is exact; a performance measurement is **noisy**. A
loop that accepts a 2 % improvement within the noise does a random walk.

- Every performance proposal is **weighted by the profile** (`axle profile` already gives
  the hot functions with file and line). Without a profile, no proposal touches the source: optimising cold code degrades quality for nothing.
- Acceptance **only if the gain is significant**: `axle bench --baseline` already renders
  a 95 % interval and « not significant ». This is the acceptance threshold of the
  loop.
- Hardware counters (L1/L2 cache misses, branch mispredictions) to explain *why* a gain
  happens: this is the `perf stat` wrapper that §9
  « Compiler observability » describes as unbuilt. Available under Linux
  only; to be stated.
- **Hardware metadata** attached to each measurement (§18.4): the L2 size varies
  from one machine to another, a decision taken on the dev machine does not hold for the
  target.
- Allocations: **differential only** as long as §42 is not closed.

**Finding (verified)**: `axle bench --baseline` renders the bootstrap interval and « not significant » (`crates/6-tools/axle_bench/src/resample.rs`); `axle profile` exists (`crates/6-tools/axle_bench/README.md`). The hardware counters are not wired up.

**Where**: `crates/6-tools/axle_bench/src/`, `crates/6-tools/axle_cli/src/commands/`.
**Docs**: `docs/internal/overview/introspection.md` ; `docs/public/recipes/` (profiling).
**Size**: L.
**First step**: a hot-fields detector on a single struct, weighted by `axle profile`.

**What blocks**: §X25 and §X27 ; the hardware-counter wrapper (§9) for the
explanatory part ; the layout annotations (point 3) are a language decision.

**Guard**: each detector has its pair of fixtures (e.g. a `struct` of 120 bytes read
on 12 in a hot loop → flagged; the same read in full → silent) ; a proposal
whose measured gain is not significant is refused and recorded as such ; a
performance proposal that degrades a metric of §X26 is refused by the Pareto
criterion, whatever its gain.

### §X4 — Taxonomy of exit codes (completes §93) 🟡

Today: `0` success, `1` for any user error. An agent or a CI cannot
tell « your code does not compile » from « your toolchain is
inconsistent ». The case already exists: the CLI refuses with exit `1` when its stdlib
is stale (§210) — an agent that reads `1` fixes its code instead of rebuilding.

Proposal:

| Code | Meaning |
|------|------|
| 0 | success |
| 1 | diagnostics on the user code |
| 2 | CLI usage (invalid option, file not found) |
| 3 | dependencies / resolution / lockfile (§X5) |
| 4 | failing tests (§X8) |
| 5 | inconsistent toolchain (stale stdlib, fingerprint refused §X2) |
| 101 | internal compiler error |

`axle run`: the program's exit code must remain distinguishable from a build failure —
mechanism to decide (reserved code, or status in the machine output).

**Finding (verified)**: `crates/6-tools/axle_cli/src/commands/run.rs` (`exit_code_of`) returns the program's code or `1` on signal; no code table for `axle build` was found. The `1` of the inconsistent toolchain remains to be reconfirmed.

**Where**: `crates/6-tools/axle_cli/src/commands/run.rs`, `crates/6-tools/axle_cli/src/stdlib_guard.rs`, `crates/6-tools/axle_cli/src/main.rs`.
**Docs**: `docs/public/toolchain/cli.md` (user surface) ; `docs/internal/overview/introspection.md`.
**Size**: S.
**First step**: an `enum ExitKind` with five variants in `axle_cli`, used by the only exit function.

**What blocks**: a breaking change for whoever tests `!= 0` with a precise meaning ;
to be announced.

**Guard**: the table as SSOT (an `enum`), and a test per code that provokes the
situation and reads the output.

### §X23 — findery × compiler: splitting by the parser, expansion by the graph 🟡

findery (`ChocolatMilka/findery`) does hybrid search (vectors + BM25) and
today splits Rust and Markdown.

1. **Axle splitting by the real parser**: one chunk per function, class or method,
   key = the compiler's symbol identifier; the computed facts (exceptions,
   parking, allocations) as filterable metadata.
2. **Search then expansion**: `search_code` returns symbol identifiers,
   the `expand` tool of the Axle MCP adds exact callers and callees. Two separate
   servers; their contract is the identifier format.
3. **`findery drift`**: for each passage of `.md` that cites a symbol whose
   fingerprint has changed since the last modification of the passage (git), list
   that passage and the semantically close passages. An LLM checks the contradiction
   only on this short list.

**Finding (to reconfirm)**: findery is a tool external to the repository; no `expand` tool was seen in `axle_mcp`. What lives on the Axle side is limited to the `axle_*` tools.

**Where**: `crates/7-dev/axle_mcp/src/tools/` (machine output of the symbols, to create).
**Docs**: `docs/internal/overview/introspection.md`.
**Size**: M.
**First step**: a JSON output of a file's symbols, without search.

**What blocks**: a machine output of the symbols (`axle query symbols`, §X1).

**Guard**: a function rename does not change the chunk's key (identifier tracked
by the LSP rename), so it triggers no re-embedding — consistent with findery's promise of
« free re-sync ».

### §X24 — Designing architecture in Axle: sketches, layers, scenarios, conformance 🟡

Architecture is written **in the language**, like a `.d.ts` in TypeScript, not in a
separate format (DSL, PlantUML) that would have to be translated and would drift.

1. **`todo()` of type « never »**, accepted everywhere, to compile an incomplete body.
2. **Skeleton bodies**: the body of a sketched function contains only its calls.
   The call graph is computed as on real code, and the skeleton body of an
   entry point is a sequence diagram. The effects (§X21) already propagate:
   one sees from the sketch where a `DbError` must be translated.
3. **Layers declared in `axle.toml`** (`[architecture] layers`, `limits`), checked
   by `axle check`: a layer depends only on those declared before it.
   ⚠️ Vocabulary: « port » is already taken (per-OS backends); a hexagonal pattern will
   have to use another word.
4. **Scenarios**: is a declared use case achievable by a path of the graph,
   from an entry point down to the necessary effects?
5. **Metrics**: fan-in, fan-out, instability, abstraction, distance from the main sequence
   (R. C. Martin), cycles, cohesion (LCOM), interface width; plus the
   metrics specific to Axle: `Shared<T>` crossing boundaries, exceptions not
   translated at layer boundaries, parking in the low layers.
6. **`axle arch freeze`** then **conformance** check in CI: a new
   dependency absent from the reference, a layer climbed, a limit exceeded must
   be accepted explicitly.

Tools: `arch_check`, `arch_score`, `arch_scenario`, `arch_diff`, `arch_render`
(Mermaid, classes and sequences), `arch_conformance`.

**Finding (to reconfirm)**: no `todo()` of type « never » was looked for in the language; Rust's `todo!` are banned from production code (CONV-023), which is not the same thing.

**Where**: `crates/1-frontend/axle_parser/`, `crates/2-sema/axle_sema/`.
**Docs**: `docs/internal/language/` ; `docs/internal/sema/`.
**Size**: M.
**First step**: a `todo()` expression accepted by the parser and typed « never ».

**What blocks**: `todo()` in the language ; §X1.

**Guard**: a sketch fixture with an import that climbs a layer → red; the
same graph without the import → green; a scenario without a path → reported with the
missing link.

### §X26 — Catalogue of design detectors 🟡

Each detector is a pure function over the facts (§X25, graph, escapes, git).

| Detector | Signal | Proposal | Usual name |
|---|---|---|---|
| Stray data | passed through N levels, never read | supply it where it is used | *tramp data* |
| Derivable argument | at all sites, `b` is `a.x` while `a` is passed | remove `b` | *redundant parameter* |
| Fan-out to children | a handler passes the same value to many of its components | store it in the handler or inject it at construction | — |
| Parameter that should be a field | same value to almost all the methods of an instance | injection through the constructor | *constructor injection* |
| Data clump | values always together in the signatures (support, order, provenance) | a `struct` | *data clump* |
| Primitive obsession | same validation redone on a primitive with several entries | a dedicated type | *primitive obsession* |
| Feature envy | a method reads more fields of another class than of its own | move the method | *feature envy* |
| Message chain | `a.b().c().d()` repeated | a method that hides the path | Demeter |
| Middle man | a class that only delegates | remove it | *middle man* |
| Flag argument | a boolean that chooses between two behaviours | two functions | *flag argument* |
| Dead or constant parameter | never read, or same value everywhere | remove it | — |
| Promotion due to structure | a value promoted to the heap only because it crosses a chain of passings | fix the chain; gain measured by escape | — |
| Scattered `Shared<T>` | a reference counter that crosses many boundaries | a single owner and borrows | — |
| Modification coupling | two entities modified together in most commits with no visible dependency | bring closer or make explicit | *shotgun surgery* |

**The detectors contradict each other, by nature.** The derivable argument proposes passing
`order`; the Law of Demeter proposes passing `customer`. And the most
« efficient » way to satisfy both stray data and data clump is a
`Context` object passed everywhere: a god object. No detector decides alone (§X27).

Each finding is a structured object: detector, confidence (certain structural fact
or suggestion), proof (call sites that can be consulted), scope (functions, sites,
crates), risk (`pub` API break), quantified gain, proposal (with a type name
proposed by the LLM — this is where it is better than the compiler).

**Finding (verified)**: no design detector exists; `axle_doccheck` and `axle_internal_lint` are conformity guards, not design detectors.

**Where**: future analysis crate under `crates/7-dev/` (no location chosen).
**Docs**: `docs/internal/overview/crate-layout.md` (where to place a new crate).
**Size**: L, one detector at a time: S.
**First step**: a single detector (« dead parameter ») on the summaries of §X25.

**What blocks**: §X25.

**Guard**: the doctrine of §16.5 — each detector has a pair of fixtures, a case
it must flag and a **neighbouring** case it must keep silent (e.g. passing `customer`
separately to respect Demeter does not trigger « derivable argument » when `Order`
comes from another layer). And the refusal rate in review is measured per detector: beyond
a threshold, recalibrate or disable. A detector that cries wolf is a detector
that gets silenced (§129).

### §X27 — The improvement loop: convergence conditions 🟡

« Several loops, and it tends to improve » is true only with four guards.

1. **Pareto criterion**: a proposal is **simulated** (applied in the overlay
   of the query engine, all the detectors re-run) and kept only if the global
   objective goes down **and** no metric degrades beyond a
   tolerance. This is what refuses the `Context` object.
2. **Memory of refusals**: a refused proposal is recorded with its reason,
   anchored to the fingerprint of the symbols. It returns only if that code changes. Without it,
   two detectors would make and undo the same transformation indefinitely.
3. **Preservation of behaviour**: `axle test` + the differential oracle `-O 0` against
   `-O 3` (`opt_floor_equivalence.rs`, already in CI). Mechanical transformations
   (dead parameter, struct extraction) can be proved safe by construction.
4. **Stop**: gain per iteration below a threshold, maximum number of iterations, or token
   budget.

With these guards, the objective strictly decreases at each accepted iteration and cannot
oscillate.

**Three modes, one engine**:
- **design**: on the sketches (§X24), before implementation;
- **PR review**: only the **delta** (findings introduced or worsened);
- **evolutionary**: debt tracked over time with a **ratchet** (as §18.5).

**Application**: automatic for the transformations proved safe, human validation
for the rest. To be decided.

Tools: `design_findings(scope, since?)`, `design_simulate`, `design_apply`,
`design_reject(finding, reason)`, `design_trend`.

**Finding (verified)**: no `design_findings` / `design_simulate` loop exists; the query overlay depends on §X3 (Salsa not built).

**Where**: future tool of the registry `crates/7-dev/axle_mcp/src/tools/`.
**Docs**: `docs/internal/overview/introspection.md`.
**Size**: L.
**First step**: `design_reject` alone, with memory anchored to the symbol's fingerprint.

**What blocks**: §X26 ; the query engine overlay (§X3).

**Guard**: a fixture where two detectors contradict each other produces no oscillation
over 20 iterations ; a refused proposal does not return as long as the symbol keeps
its fingerprint.

### §X29 — Aggregated findings prioritise the compiler's work 🟢

The level-1 findings of §X28 (« the compiler could do it alone ») are not
requests made to users: they are **missing optimisations**. Aggregated over the corpus
(`tests/samples`, `tests/bench`, smalt), they say which to implement first:
« automatic reordering of fields: 41 types concerned,
of which 9 in hot loops ».

The same principle for the most frequent reasons for non-vectorisation: they
designate the HIR transformation that would pay off most.

**Finding (to reconfirm)**: no aggregated report exists; the aggregation depends on §X28.

**Where**: `tests/samples/`, `tests/bench/`, `crates/6-tools/axle_bench/src/`.
**Docs**: `docs/internal/overview/watchdogs.md`.
**Size**: S after §X28.
**First step**: count, over `tests/samples/`, the types with unordered fields.

**Guard**: the aggregated report is regenerated, never kept by hand (§209).

### §X30 — Splitting multi-agent work by graph partition 🟢

Several agents in parallel (the current flow launches up to eight) that receive files
step on each other and each conclude on their own side. Proposal: the
compiler partitions the call graph into communities (strongly linked among themselves,
weakly linked to the others); each agent receives a community and its `context_pack`
(§X22); a final step confronts the conclusions and surfaces **the disagreements**.

They all query the same MCP, so §210 (stale server) is a prerequisite: eight agents
on a lagging binary are eight false verdicts confirming each other.

**Finding (to reconfirm)**: no partitioning of the call graph exists; the MCP server serves the release binary (§210).

**Where**: `crates/7-dev/axle_mcp/src/tools/` (future partition tool).
**Docs**: `docs/internal/overview/introspection.md`.
**Size**: L.
**First step**: partition a single module (strongly connected) and render it as JSON.

**What blocks**: §210, §X2, §X22.

**Guard**: two runs on the same state produce the same partition.

---

### 92. The MCP envelope has no deterministic fingerprint

`crates/7-dev/axle_mcp` returns `verdict` / `summary` / `data` / `truncated` and nothing
else. The fingerprint that the spec calls A2 gates three announced behaviours:
`flow.guard` (anti-loop), a content-addressed cache invalidated by the compiler
version, and `expect_fingerprint` (an agent that says which state it believes it
works on). The building block exists and is not wired up — `axle_stdlib_drift::fingerprint`,
which `crates/7-dev/axle_mcp/src/tools/health.rs` already uses for the freshness of the stdlib.

Source: [`../audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](../audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md) §1.

**Where**: `crates/7-dev/axle_mcp/src/tools/health.rs` (consumer),
`crates/6-tools/axle_stdlib_drift/src/lib.rs` (the building block, `fingerprint` included via `#[path]`).
**Docs**: `docs/internal/overview/introspection.md`.
**Size**: M. **Depends on**: §X11, §X2.

### 93. No machine output on the CLI

`--format json` lives only on `axle bench`; `axle check` takes only `input` /
`--target` / `--features`, and no `--emit` outputs JSON. The typed diagnostics exist, but **in the MCP server**, which links the compiler in-process
(`axle_mcp::compile::diag`) — so the beneficiary of an `axle --format=json`
is not MCP, which does not need it, but scripting, CI and an editor integration that does not want to link the compiler.

---

### 210. The MCP server can answer from a binary older than the tree, without refusing

`~/.claude.json` launches the `axle` server through `./target/release/axle-mcp`. The rebuild recipe shown by `axle_restart` is now the release one: `REBUILD_COMMAND`
is `cargo build --release -p axle_mcp` (`crates/7-dev/axle_mcp/src/tools/health.rs`,
tested in `tests/tools.rs`). What remains is the half that a recipe does not fix: a
lagging server keeps answering.

It is a silent trap, not a mere nuisance: the compiler is **linked
into the binary**, so a lagging server returns verdicts that look
normal and are false. Observed first-hand — an `axle-mcp` from 2026-09-30
served while HEAD was from 2026-10-06, that is, after the `one Future<T>` commit:
the server typed `spawn` as `Task<i32>` (a name that no longer exists in the tree,
`E0014 Undefined type: Task`) and refused `await` on handles it believed
to be threads, which made all of `compile_pass/concurrency/` « fail ».
The CLI, for its part, refuses to return a verdict when its stdlib is stale (exit 1,
« built from an older standard library ») — so the MCP route is the only one
that lies in silence.

**Repro**: `ps -eo cmd | grep axle-mcp` shows `./target/release/axle-mcp` ;
`stat -c %y target/release/axle-mcp` against `git log -1 --format=%ci`.

**Where**: `crates/7-dev/axle_mcp/src/tools/health.rs` (`REBUILD_COMMAND`,
`source_drift` and the `Degraded` verdict), `crates/6-tools/axle_cli/src/stdlib_guard.rs`
(the equivalent refusal of the CLI).
**Docs**: `docs/internal/overview/introspection.md`.
**Guard**: a test that fabricates an `axle-mcp` binary lagging behind HEAD and
requires that the analysis tools refuse, not only `axle_doctor` which goes to
`Degraded`; red today, since `health.rs` compares only the stdlib source.
**Size**: M. **Depends on**: §92 (the fingerprint that would say which binary answers).

**What blocks**: the binary / HEAD comparison has no reliable source — the
current drift only reads the stdlib source. The CLI already refuses (exit 1, « built from
an older standard library »); the server only reports.

---

### 234. One family of analyses exposed to agents: `axle` subcommand or MCP tool?

The repository already serves agents through an **MCP server** (`crates/7-dev/axle_mcp/`
families `health`, `sandbox`, `compile`, `ir`, plus `axle_facts` / `axle_verify` /
`axle_matrix`). A CLI tooling spec designed the same capability as subcommands
(`axle tree`, `docs`, `calls`, `types`, `ownership`, `escape`,
`exceptions`, `async`, `simd`, `compare`, `since`, `hotzones`, `whatif`, `reach`,
`dups`, `doc-gen`, `scaffold`…) — **none of these commands exists**. The two surfaces
do not overlap completely, but they share the same
intention: giving an agent a semantic analysis of the program.

**The trade-off was never settled: is one capability served as a CLI subcommand
or as an MCP tool?** It is a **product decision**, not a design one.
A subcommand is scriptable, needs no client or protocol, and works for a human
as well as for an agent that has a shell; an MCP tool is consumed by an agent
without a shell,
typed and discovered by the client. Building both guarantees they diverge:
each family recoded twice, and two answers that stop agreeing.

**Where**: `crates/7-dev/axle_mcp/src/tools/mod.rs` (registry of MCP tools),
`crates/6-tools/axle_cli/src/cli_args.rs` (subcommands).
**Docs**: `docs/internal/overview/introspection.md`.
**Guard**: to write after the trade-off — a test that fails when one family
exists in both surfaces.
**Size**: S for the trade-off, L for the port. **Depends on**: §X1, §X11.

**What would close it**: choose the single surface, then port the families not yet built
— `search.*` / `api.*` / `docs.*` are, moreover, already listed as left unbuilt on the MCP side.
The CLI spec is a draft
([`../audit/proposals/agent-tooling/AXLE_LLM_TOOLING_SPEC.md`](../audit/proposals/agent-tooling/AXLE_LLM_TOOLING_SPEC.md)),
whose header itself says "overlap to be settled before resuming".

---

### Dependencies between the additions and the existing work

| Addition | Blocked by | Unblocks |
|---|---|---|
| §X1 single registry | decision §234 | §93, §X11, §X12 |
| §X2 fingerprints | §92 | §X5 (lockfile), §X13 |
| §X3 single Salsa | @arch decision before §15.2 Phase 1 | LSP (§7), §X1 |
| §X4 exit codes | — | §X5, §X8, §X18 |
| §X5 packages | §X4, virtual root of `axle new --workspace` (decision to make) | §X6, §X7, §X19 |
| §X8 `axle test` | §74 (shape), §121 (runner), §305 (model) | §X9, §X13 |
| §X9 test profiles | §X8 | — |
| §X10 build from AST | format of `--emit ast`, formatter | SaaS |
| §X11 MCP anchoring | §X1 | §X13 |
| §X12 cost | §42 | — |
| §X16 MD5 | — | — |

---

### Dependencies (continued)

| Addition | Blocked by | Unblocks |
|---|---|---|
| §X20 docs and memory | §X1, §75 | §X22, §X23 |
| §X21 effects in signature | rework of exceptions (window in progress) | §X22, §X24 |
| §X22 unfolded view, context_pack | §X1 | §X30, §X13 |
| §X23 findery × compiler | §X1 | §X20 (drift) |
| §X24 architecture sketches | `todo()`, §X1 | §X26 in design mode |
| §X25 flow summaries | §X3 | §X26, §X28 |
| §X26 design detectors | §X25 | §X27 |
| §X27 loop | §X26, overlay (§X3) | §X28 |
| §X28 performance detectors | §X25, §X27, §9 (counters), §42 | §X29 |
| §X30 multi-agent | §210, §X2, §X22 | — |

---

## Language server and editor

The detailed scope of the server is in `lsp-roadmap.md`; here, the architecture decisions and positions that run through it.

### §543 — An editor launched at the `-O0` floor would get back the transformations that `for_lsp` drops 🟢

`SemaPipeline::build` chooses `PipelineConfig::for_lsp()` when no code is emitted, then,
if the optional passes are switched off, replaces **the whole** table with
`TransformsToggle::floor()`. The floor keeps every `Lower`-tier transformation, and
three of them (`CtorInline`, `FactoryInline`, `SelfTailCall`) are in the list
`SPAN_REWRITING` that `for_lsp()` disables because the editor's position index cannot
follow them. The page `docs/internal/sema/pipeline/config.md` says that the editor at the
floor "drops both sets"; the code does the opposite for those three.

Latent: `axle_lsp` never switches off the optional passes. On the day an editor option
allows it, hover and go-to-definition resolve to nodes that
the user did not write.

**Repro**: a test in `hir_passes/pipeline.rs` that builds the configuration for
(no code emitted, optional passes switched off) and checks that no transformation of
`SPAN_REWRITING` is active.

**Where**: `crates/2-sema/axle_sema/src/hir_builder/pipeline/orchestrate.rs` (`build`),
`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs` (`SPAN_REWRITING`, `floor`). Also
to settle: is a `Lower` transformation that the editor disables really mandatory,
or is its tier wrong?

**Guard**: the repro test. **Size**: S.

### §878 — Semantic highlighting: four known gaps 🟡

The legend announces the `defaultLibrary` modifier and the server never emits it. The three
other gaps:

- **`defaultLibrary`**: sema stamps an origin only for a class
  (`ClassFacts.origin`, `StdlibValue` / `StdlibHandle`). A trait, an enum, a
  struct and a standard library function carry none; deducing one from the source of the span
  would be a heuristic, not a fact. **Repro**: hover over `ArrayList`
  (class) then over a stdlib trait, and read what each says about its origin.
- **Operators**: no token exists for `+`, `==`, `?.`, `=>`, `::`; the TextMate grammar
  colors them on its own. The lexer already separates them; the legend decision (`operator`) is missing.
- **`semanticTokens/full/delta`**: not served, the full vector is sent on every keystroke.
- **Missing analysis**: when `report.analysis` is `None`, `semantic_tokens::build` returns an
  empty vector, so no keyword is colored, although the lexical layer needs only the
  text. **Repro**: a file whose declaration fails before sema returns a HIR.

**Where**: `crates/6-tools/axle_lsp/src/semantic_tokens/` (`mod.rs`, `lexical.rs`, `legend.rs`).
**Docs**: `docs/internal/lsp/semantic-tokens.md`.
**Guard**: for the last point, a test that requests the tokens of a document without analysis
and expects its keywords. **Size**: M.

### §X3 — Two Salsa layers planned, one too many? (§7 and §15.2) 🟡

§15.2 says: "Distinct from LSP Phase 5 (LSP has its own Salsa layer)". Two
query engines on the same front end are two definitions of "what has
changed", two families of invalidation bugs, and a MCP / a future public AST API that
will have to choose which one to rely on.

**To unify**: the only visible structural difference is that the LSP needs an overlay
of unsaved buffers (documented limitation: a change in another file is seen only on
save). It is one more **input**,
not one more engine.
**Against**: the batch will want to persist its memos to disk, the LSP will not; different memory
profiles; the schedule gap (§7: 1-2 weeks, §15.2: multi-week).

**Finding (verified)**: no Salsa layer exists in the code; the only trace is `.claude/roadmap/lsp-roadmap.md` ("P0 — Phase 5: Salsa incremental layer", not built).

**Where**: `crates/6-tools/axle_lsp/`, future batch module under `crates/6-tools/axle_cli/`.
**Docs**: `docs/internal/lsp/`; `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` (design §15.2).
**Size**: decision S (write the ADR), implementation L.
**First step**: a decision page by `@arch` comparing the two specifications, without code.

**What blocks**: reading the LSP spec §6-10 and the §15.2 design side by side,
an `@arch` decision. Phase 0 of §15.2 exists only on paper: this is the cheapest moment to
decide.

**Guard** (if unified): the same query asked by an LSP test and a batch test
sees the same invalidation on a body-only edit.

### §X17 — LSP: positions in UTF-16 code units 🟡

Documented limitation: semantic tokens shift on a line containing multi-byte
characters. Probable cause: by default, LSP positions are in
**UTF-16 code units**, not bytes. Negotiate `positionEncoding: "utf-8"`
(LSP 3.17) with the clients that support it, and convert to UTF-16 for the others.

**Finding (verified)**: the UTF-16 column ↔ byte conversion exists (`crates/0-base/axle_diagnostics/src/source.rs`, `column_utf16_to_bytes` / `span_to_lsp_range`); the shift of semantic tokens has not been reproduced, **to reconfirm**.

**Where**: `crates/6-tools/axle_lsp/src/conversions.rs`, `crates/0-base/axle_diagnostics/src/source.rs`.
**Docs**: `docs/internal/lsp/`; `.claude/roadmap/lsp-roadmap.md`.
**Size**: S.
**First step**: reproduce the shift on a line with `é` before any change.

**What blocks**: check that this is not already tracked in `lsp-roadmap.md`; if
yes, merge this entry there.

**Guard**: snapshots (§16.3) of semantic tokens on lines with `é`, an emoji
(outside the BMP: two UTF-16 units) and CJK.

### 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC. The
remaining ancillary items are listed in
[`lsp-roadmap.md`](lsp-roadmap.md).

**Where**: `crates/6-tools/axle_lsp/src/analysis.rs` (`analyze_once`, which reruns
the pipeline from start to finish), `crates/6-tools/axle_lsp/src/dispatch.rs` (the
document store that receives each `didChange`).
**Docs**: `docs/internal/lsp/README.md` (§ "Limits / Uncabled").
**Guard**: to write — a re-analysis test that counts the passes rerun after
a `didChange` on a file of more than 1 kLOC; red as long as `analyze_once`
rebuilds everything, green once the queries are memoised.
**Size**: L. **Depends on**: §X3 (decide whether there is only one Salsa layer,
the LSP's or the front end's), §15.2.

**What blocks**: nothing external. The work is a design to settle
(which Salsa layer, which memoised queries) plus a rewrite of
`analysis.rs`.

**Known navigation gap.** `await all futures` (the sugar spelling) can never
resolve to `JoinCreate`: sema stamps it with the exact same span as its
wrapping `Await`. Not fixable inside `axle_lsp`; tracked with the root cause in
[`lsp-roadmap.md`](lsp-roadmap.md) §"P1 — Navigation completeness" for
`@arch`/`@dev`.

### 7.1 Editor distributions

Client-side editor packagings, distinct from the server-side LSP work
(see [`lsp-roadmap.md`](lsp-roadmap.md)).

- **VSCode extension — marketplace publishing.** `editors/vscode/`
  ships the extension itself (`package.json`, the TextMate grammar
  `syntaxes/axle.tmLanguage.json`, and `src/extension.ts` spawning the
  `axle-lsp` binary via `vscode-languageclient`) and builds a `.vsix`.
  What remains is publishing it, gated on the syntax-coherence sweep
  (§15.5) stabilizing the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

---

## CLI, project and build chain

Subcommands, project model, dependencies, cross-compilation, incremental cache and linking.

### §22.2 — `bincode` is dead: `stdlib_meta.bin` depends on an unmaintained crate 🟠

**Where**: `crates/0-base/axle_hir` (`stdlib_metadata`), `crates/5-stdlib/axle_stdlib/build.rs`.
**Guard**: `stdlib_metadata()` must decode the blob after the replacement (an existing round-trip test).
**Size**: S if `wincode`, M if `rkyv`. **Depends on**: §7 tripwire (`CURRENT_SCHEMA_VERSION`).
> **To reconfirm:** the exact version of `bincode` in the workspace `Cargo.toml`.

`bincode 3.0.0` is not a version: it is a tombstone. The crate
publishes a `lib.rs` that contains only a deliberate compile error and
a README announcing the end of development. `2.0.1` remains functional — we
are there — but nothing more will come after it.

What depends on it in our code: the serialization of `stdlib_meta.bin`
(`axle_hir::stdlib_metadata`, encoded by `axle_stdlib/build.rs`, decoded at
CLI startup) and the round-trips of `axle_hir` (`verdict::abi`,
`stdlib_metadata`, `HirFunction`). The blob is
regenerated at each build, so a format change is not a backward-compatibility
problem — it is a mechanical replacement, not a migration
of data.

Three successors proposed upstream, to be decided:

- **`wincode`** — bincode-compatible, so the least friction: the format and
  the API carry over almost literally.
- **`postcard`** — same spirit, different format choices (designed for embedded).
- **`rkyv`** — zero-copy deserialization. It is the one that would change
  something for us: `stdlib_metadata()` is on the startup path of *every* compiler
  invocation, and decoding there is pure work.

Measure first what decoding costs at startup: if it is negligible,
`wincode` is the answer and the work fits in one commit; if it is
visible, `rkyv` justifies its own.

### §544 — `axle toolchain install` has never been run end to end 🟠

`axle toolchain install` launches `axle-toolchain` (linked against `xwin`), which downloads from
Microsoft the import libraries of the Windows SDK and of the MSVC runtime, then verifies and
sets up the sysroot. The tests cover everything that does not touch the network; the
download itself has been run by no one: it requires accepting the licence
from Microsoft, which a test or an agent does not do on the user's behalf.

Three things to check on a clean machine (Windows Sandbox), in this order:

1. **Does `axle.exe` start?** The symptom reported after installing the MSI is "nothing
   happens, no message", which a refused link does not explain: LLD writes its
   report. If it does not start, the cause is elsewhere (a missing DLL, the PATH) and
   comes before the rest.
2. **Does the package filter hold?** Only `CrtLibs`, `SdkLibs` and `Ucrt` are requested
   from `xwin`, so as not to download the headers. If its layout step assumes a
   header package, the installation fails: removing the filter (`serves_a_link`) is the
   fallback, at the cost of volume.
3. **Is the sysroot produced complete?** `axle toolchain install` refuses and names
   what is missing if the layout does not contain the ten libraries.

**Repro**: on an image without Visual Studio, install the MSI, then
`axle toolchain install` and `axle toolchain status`.

**Where**: `crates/6-tools/axle_toolchain/src/fetch.rs`,
`crates/6-tools/axle_cli/src/commands/toolchain/install.rs`,
`packaging/windows/axle.wxs.in`.
**Docs**: `docs/internal/codegen/binary/system-libs.md`,
`docs/public/getting-started/install.md`.

**Guard**: the repro sequence ends with "Link probe ok". To automate on the day
a CI job installs a package and compiles with it.

**Size**: S for the verification; M if the filter has to change.

### §X5 — Package manager: git sources, lockfile, resolved graph 🟠

Dependencies by path only, neither a remote source nor a lockfile.

Principles:

- **The compiler never does network access.** The manager resolves, fetches,
  verifies, writes `axle.lock` and a **resolved graph** (path, activated features,
  edges per crate). Compiler, LSP and MCP read only this graph.
- **The contract before the implementation**: formats of `axle.toml` (git sources),
  `axle.lock` and of the resolved graph, versioned (§X2). The implementation
  language becomes reversible.
- **Generic git source** (`git = "…"`, `tag` / `rev` / `branch`), not tied to one host:
  companies have internal servers. First
  version: call the `git` binary (no git protocol or TLS to write).
- **Lockfile**: exact commit + **SHA-256** of the content + resolved features. In text
  (TOML), never in an internal binary format — §22.2 shows what a dying serialization
  dependency costs, and a lockfile is read by different versions
  of the tool.
- The key of `build_cache::workspace_key` (§15.2) must **fold in the lockfile**: a
  dependency whose commit changes must rebuild.
- `--locked` (refusal if the lockfile would have to change, mandatory in CI) and `--offline`.

**Decisions taken**:
1. **`axle build` fetches what the lock names and nothing else.** It downloads the
   commits already recorded in `axle.lock` if they are missing, and never re-resolves:
   resolution happens only on `axle deps add` / `update`. `--locked` and `--offline`
   remain.
2. **One version of a package per build.** Two incompatible requesters are an
   error naming both. Duplication can be added later; the reverse would
   break published packages.
3. **Written in Rust**, in a crate beside `axle_project`. The compiler, the LSP and the
   MCP read only the lock and the resolved graph.
4. **The subcommands live under `axle deps`** and nowhere else: `add`, `remove`,
   `update`, `fetch`, `tree`, `outdated`, `vendor`, `fork`. None of them mixes with `build`,
   `run` or `check`.

**Chosen form**:

```toml
[dependencies]
mathx = { path = "../mathx" }
smalt = { git = "https://github.com/x/smalt", version = "^0.3" }   # range, resolved on the tags
json  = { git = "ssh://git@git.corp/libs/json.git", tag = "v1.4.2" }
fast  = { git = "…", rev = "a1b2c3d" }
edge  = { git = "…", branch = "main" }
```

- **Ranges**: the grammar of the `[package] axle` pin (`0.19`, `>=0.19.3`, `=0.19.0`), plus
  `^` and `~`.
- **Version versus commit**: a version is a `vX.Y.Z` tag of the repository. The resolver lists
  the tags, takes the highest that satisfies the range, and records in the lock the commit
  exact commit and the SHA-256 of the content. A tag moved by the author is detected and refused.
- **Compiler required by a dependency**: its `[package] axle` is read at resolution.
  An unmet requirement is an error naming both versions; in range resolution
  the highest version compatible with the current compiler is
  preferred, with a note.
- **`axle deps vendor`** copies the sources into `vendor/` for an offline build.
  **`axle deps fork <nom>`** clones the dependency into `vendor/<nom>` as a real git repository
  (`origin` = the fork, `upstream` = the original) and switches the manifest to it.
- **Storage**: one global cache per user, one checkout per commit.

**Finding (verified)**: dependencies are by path only (`docs/public/toolchain/manifest.md`, `path` key required); no `axle.lock` nor git source resolution exists. `axle new --workspace` exists (`crates/6-tools/axle_cli/src/commands/new.rs`), so the scaffolded root is a starting point, and its reader is still to be decided.

**Where**: `crates/6-tools/axle_project/src/` (project model and `axle.toml`), `crates/6-tools/axle_cli/src/commands/new.rs`.
**Docs**: `docs/public/toolchain/manifest.md`; `docs/internal/overview/crate-layout.md`.
**Size**: L.
**First step**: write the contract of `axle.lock` (TOML text, without network resolution) and have `axle_project` read it.

**What blocks**: the virtual root of `axle new --workspace` and the absence of `-p <member>`; a package manager needs it (`axle add -p core foo`). It leans toward virtual root + `-p`, a decision to take before writing the lockfile.

**Guard**: `--locked` on an out-of-date lockfile → exit 3; two resolutions of one
same lockfile → same commits; altered content → checksum refused, named.

### 94. A foreign symbol bound twice, on both sides of a boundary 🟡

`@link(symbol = "s")` declares that this function **is** `s`. Two declarations of the
same symbol are two signatures that the linker resolves to a single body: if
they diverge on the width of a parameter or on who owns the returned
buffer, the divergence is a miscompilation with no diagnostic on either side.

Three pairs exist today (the fourth, `memcpy`, has disappeared: `libc_memcpy`
is now declared only once, in `libc/mem.axle`). None was visible to
`axle_internal_lint` `single-libc-binding`, which built its canonical table with
`canonical[sym]=file` — a duplicate *inside* `std/ffi` therefore overwrote its own
predecessor — and which read only the stdlib tree.

**Two different signatures, in `std/ffi`:**

| symbol | `libc/cstr.axle` | `libc/mem.axle` |
|---|---|---|
| `strlen` | `(s : string) : i64` | `libc_strlen(s : ptr) : i64` |

> **Status:** the `memcpy` line no longer exists as a pair: only
> `libc_memcpy(dst : ptr, src : ptr, n : i64) : ptr` is declared, in `libc/mem.axle`.

This looks like a typed convenience: passing a `string` where libc wants a
`char*`. Whether that is safe depends on what `string` becomes at the boundary — if
it reduces to the pointer to its byte buffer, both emit the same
machine call, and otherwise one of the two passes the header. **Nobody has
written it down.** The answer is in the ABI, not in where the declarations sit, and
that is why it is not a lint rule.

**Two crates, same signature:** `fflush` and `fputs` are bound both by
`axle_runtime/axle/console.axle` and by `axle_stdlib/axle/ffi/libc/fs.axle`. The
signatures agree here, so nothing breaks; what is decided nowhere
is whether the two FFI surfaces should share one.

**Where**: `crates/5-stdlib/axle_stdlib/axle/ffi/libc/cstr.axle`,
`crates/5-stdlib/axle_stdlib/axle/ffi/libc/mem.axle`,
`crates/5-stdlib/axle_stdlib/axle/ffi/libc/fs.axle`,
`crates/4-runtime/axle_runtime/axle/console.axle`,
`crates/7-dev/axle_internal_lint/src/passes/single_libc_binding.rs` (`CANONICAL_TREE`).
**Docs**: `crates/5-stdlib/axle_stdlib/axle/ffi/README.md`, `docs/public/interop/ffi.md`.
**Guard**: the fixture in `tests/passes.rs` that must reject a second binding of
`fflush` outside `std/ffi`, and the one that must accept the canonical binding alone.
**Size**: S. **Depends on**: none.

**Repro**: `cargo run -p axle_internal_lint -- --rule single-libc-binding`
after removing `CANONICAL_TREE` / `SUBJECT_CRATE` from the filter of
`passes/single_libc_binding.rs` — the four pairs come back.

**The guard to add once decided**: if the typed convenience is safe, the rule
gains a named exception (a second binding whose signature differs only in
`string` versus `ptr`) and a test that pins it; if it is not, the
superfluous binding disappears and the rule widens to `std/ffi` itself.

---

### §193 — Nothing refuses an image that enables shadow stacks (CET) 🟡

The task switch is a `ret` on a stack the hardware did not see
being called: with CET's user shadow stacks active, the first switch return
raises `#CP` and kills the process. The invariant is written (header of
`stack/switch/mod.rs`: the image must not carry `/CETCOMPAT` on Windows, nor
the `SHSTK` property on Linux), and nothing checks it — the runtime does not probe
it, the CLI has no guard on its link line.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/mod.rs`,
`crates/3-codegen/axle_codegen/src/binary/linker/argv.rs` (link line).
**Docs**: `docs/internal/runtime/modules/concurrency.md` ("What the switch does not carry").
**Size**: S for the gate (a), M for the probe (b). **Depends on**: §194.

**Repro**: link an Axle program with `/CETCOMPAT` on a CET-capable Windows 11
machine (or, on Linux, glibc with SHSTK active and all the objects
carrying the property), then do a `spawn` → `#CP` at the first switch.

**What blocks**: the two cheap guards are outside the runtime — (a) a
gate that checks the CLI never passes `/CETCOMPAT` nor `-z shstk`; (b) a
probe at the carrier's startup (Windows: `GetProcessMitigationPolicy`,
`ProcessUserShadowStackPolicy`; Linux: `arch_prctl(ARCH_SHSTK_STATUS)`) that
aborts with a named diagnostic — whose constants remain to be established.

**Guard**: for (a), a fixture the gate must reject (a link line
with `/CETCOMPAT`) and one it must accept.

### §204 — A cross build folds the host's stdlib and runtime into the target's module 🟡

`stdlib.bc` and `runtime.bc` are compiled once, for the target of the
compiler that embeds them. `axle build --target x86_64-unknown-linux-gnu` on
a Windows host folds them as they are into a Linux module: the warnings about
triple and data layout are shown, and each `@target(os = …)` of the stdlib
keeps the host's arm — the `.ll` calls `@_getpid` on Linux.

**Repro**: `pidrepro.axle` containing
`use std::sys::process::pid; fn main() : i32 { if pid() > 0 { return 0; } return 1; }`,
then `axle build pidrepro.axle --target x86_64-unknown-linux-gnu --emit=llvm` on
Windows; the emitted module calls `@_getpid`.

**Where**: `crates/3-codegen/axle_codegen/src/compiler/fold.rs` (the folding of the blobs),
`crates/0-base/axle_hir/src/stdlib_metadata/mod.rs`, `crates/5-stdlib/axle_stdlib/build.rs`.
**Docs**: `docs/internal/overview/ports.md`.
**Size**: M. **Depends on**: §25 (the same target boundary).

**What blocks**: a single blob per compiler build. A cross build
requires blobs per target, or a compilation of the stdlib per target.
Refusing a blob whose triple is not that of `--target` in
`compiler/fold.rs` would break every cross build of today.

**Guard**: an emission test that builds for a `--target` other than
the host and checks that the calls of the folded module are those of that target.

---

### §X7 — Check a library's semver with R9's machinery 🟢

`ports::surface` already compares the public surface of two ports of one seam. The
same question arises **between two versions** of a library: a `pub` function
removed or whose signature changes requires a major version. Proposal:
`axle api-diff <rev>` (or a tool of the registry §X1) that extracts the public surface —
`pub` **and** reachable from the closure of `lib.axle` — at two revisions and
classifies the gap (patch / minor / major).

**Finding (verified)**: `crates/6-tools/axle_project/src/ports/surface.rs` compares the surface of ports of one same seam (arity included), not two revisions of a library.

**Where**: `crates/6-tools/axle_project/src/ports/surface.rs` (the comparison to extract).
**Docs**: `docs/internal/overview/ports.md`.
**Size**: M.
**First step**: extract the surface comparison function out of `ports/`, without changing it.

**What blocks**: extracting the surface comparison from its "seam" context;
§26 already shows its limit on values bound by `use`, which holds here too.

**Guard**: fixture that removes a `pub` function with a minor bump → red.

### §X10 — `build` from an AST (template generation, SaaS) 🟢

Use case: a SaaS interface builds a program from templates and
requests a binary without going through source text. Surface: `axle build --from-ast
<file.json | ->`.

- **Public format distinct from the internal format.** `stdlib_meta.bin` and the HIR
  round-trips (§22.2) may change at every build; a public input format, no. Versioned JSON,
  tolerant of unknown fields.
- **Full sema**: the AST received is not a trusted source. A malformed AST
  gives a diagnostic, never an ICE.
- **Traceability**: optional field `origin` (`{template, slot}`) reported in the
  diagnostics, otherwise an error points nowhere.
- **AST → source round-trip** through the formatter's printer, to re-read and replay any
  generated build.
- **Multi-tenant SaaS**: `[link]`, `extern "C"` and `@link` disabled or allow-listed;
  compiler resource limits.
- **Alternative to compare**: generate text source and call `axle build`. Simpler and
  debuggable. Building from AST is justified for structural validity by
  construction or the cost of parsing at large scale.

**Finding (verified)**: no AST JSON input exists; `axle_ast` (`crates/7-dev/axle_mcp/src/tools/handlers/mod.rs`) is only a filtered view of a source.

**Where**: `crates/6-tools/axle_cli/src/commands/` (new option), `crates/0-base/axle_ast/` (format to freeze).
**Docs**: `docs/public/toolchain/cli.md`.
**Size**: L.
**First step**: a `--emit ast` round-trip to versioned JSON, without accepting it as input.

**What blocks**: the current format of `--emit ast` (debug dump or stable format?);
a tree that keeps comments for the printer.

**Guard**: the property of §16.2 ("AST↔HIR roundtrip stable") extended to the fixed point
source → AST JSON → source → AST JSON; a `fuzz_ast_json` harness next to the ten
existing ones (§15.3).

### §X15 — Reproducible builds 🟢

The lockfile (§X5), the cache (§15.2) and the agents all assume "same input, same
binary". the
`-g` of §9 will bring absolute paths into the DWARF; timestamps and the
iteration order are the usual suspects.

**Finding (to reconfirm)**: no reproducibility test has been looked for; the `llvm.ident` leak is closed (`rename_producer` in `compiler/pipeline.rs`), and no other is known in the inputs.

**Where**: `crates/6-tools/axle_cli/src/pipeline/` (binary output), `tools/watchdogs/`.
**Docs**: `docs/internal/overview/watchdogs.md`.
**Size**: M.
**First step**: a script comparing fingerprints of two builds in two directories.

**Guard**: build twice, in two different directories, and compare the
fingerprints of the binaries. Prerequisite for a cache shared between machines and for
trust in the lockfile.

### §X16 — MD5 in the stdlib 🟢

A local MD5 implementation, announced as faster than the C++ and
Rust implementations. To be admitted under the doctrine of §18.2: a triple `md5.axle` / `.rs` /
`.cpp` with identical outputs (the digests), a `manifest.json`, and **optimised**
references — OpenSSL (dedicated assembler), `md-5` crate (RustCrypto) — with equivalent flags and
`--target-cpu`, on several sizes (64 B, 4 KB, 1 MB, 100 MB).

Identify where the gain comes from: MD5 is sequential per block (Merkle–Damgård), a single
stream vectorises poorly; a strong gain generally comes from the overhead on small messages
or from **multi-buffer** (several messages in parallel in SIMD). That says in which cases
it holds.

Doc: MD5 is **cryptographically broken**. Legitimate uses: ETag, deduplication,
non-adversarial cache keys, compatibility. **Never** for the lockfile (§X5), a
signature or a password.

**What blocks**: check what `std/text/hashing` and
`std/text/checksum` already carry.

**Finding (verified)**: `std/text/hashing` is FNV-1a (`docs/public/recipes/strings-text.md`); no MD5 in `crates/5-stdlib/`. An MD5 exists only as a user program (`tests/programs/md5/`, not versioned).

**Where**: `crates/5-stdlib/axle_stdlib/` (new module `std/text/`), `tests/programs/md5/` (comparison base).
**Docs**: `docs/internal/stdlib/`; `docs/public/recipes/strings-text.md`.
**Size**: M.
**First step**: an `md5` module in pure Axle, verified on the vectors of RFC 1321.

**Guard**: RFC 1321 vectors; triple with identical outputs; a perf reading
published only from a CI run, never from a dev machine.

### §X18 — Toolchain pinned per project 🟢

In a team, everyone must compile with the same `axle`. A pinning file at the root
(equivalent of `rust-toolchain.toml`) and an installer that respects it. The CLI already
knows how to refuse a stale stdlib; it would likewise refuse a version different from the one
pinned, with the exit code 5 of §X4.

**Finding (verified)**: no pinning file for a user project exists; `rust-toolchain.toml` pins only the repository's own toolchain (`CLAUDE.md`, §4).

**Where**: `crates/6-tools/axle_cli/src/` (reading of the pin), `crates/6-tools/axle_project/src/` (manifest).
**Docs**: `docs/public/toolchain/manifest.md`.
**Size**: S.
**First step**: an `axle = "<version>"` field read by `axle_project` and refused by the CLI with the code of §X4.

**What blocks**: multi-platform distribution (§88; macOS is not a
target, cf. §57; unsigned Windows MSI).

**Guard**: a project pinned to another version refuses with a message naming
both versions.

### §X19 — Project templates from a git source 🟢

`axle new --template <git source>` reuses the fetching of §X5, and also serves as the
foundation for the SaaS templates (§X10).

**Finding (verified)**: `axle new` exists (`crates/6-tools/axle_cli/src/commands/new.rs`, `new_command`, `scaffold_crate`), without a `--template` option or git fetching.

**Where**: `crates/6-tools/axle_cli/src/commands/new.rs`, `crates/6-tools/axle_project/src/`.
**Docs**: `docs/public/getting-started/projects.md`.
**Size**: S after §X5, M otherwise.
**First step**: `axle new --template <local directory>` that copies and then rereads the manifest.

**Depends on**: §X5 for the git source.

**Guard**: a scaffold whose text is never reread by the loader. Plug the text emitted by the scaffold into the loader
(`Manifest::load` on the result in a temporary directory), for each template
of the official repository.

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
>
> **Where**: `crates/6-tools/axle_cli/src/cli_args.rs` (surface),
> `crates/3-codegen/axle_codegen/src/binary/linker.rs`,
> `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs` and
> `binary/linker/flags.rs` (`elf_strip_flag`, `LINKER_STRIP_DEBUG`).
> **Docs**: `docs/internal/codegen/binary/linker.md`, `docs/public/toolchain/cli.md`.
> **Guard**: each sub-entry below must be red without its feature
> (a sample that fails without the flag, or a test of the pure selector).
> **Size**: S for `--no-strip` (the mechanism exists), M for `--sanitize`, L for `-g`.
> **Depends on**: §74 for the test hooks, §16.5 for the gates.

##### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`. (codegen: pass
      `-fsanitize` instrumentation + link the sanitizer runtime.)

##### Debug info & assertions

- [ ] `-g` / `--debug-info` — emit DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`, of which no call exists
      yet on the codegen side: neither a line↔source table, nor a description of
      types, nor a variable scope). Without it, symbolication by gdb /
      lldb / `perf` has nothing to read. (codegen emitter.)
- [ ] `--no-strip` — do not strip the symbols of the final binary. The
      mechanism already exists but has no CLI surface: the decision is
      taken by `binary/linker/flags.rs::elf_strip_flag`, driven by the
      environment sentinel `AXLE_DEBUG_INFO` that `axle profile`
      sets. What remains is to lift it to a flag.
- [ ] Macro `debug_log(msg)` or `@Debug` annotation, no-op in release.
- [ ] Native `assert(cond, msg)` syntax.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` when
      `arena_reset` for valgrind.

##### Stress tests (fixtures missing)

- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

##### Link-target coverage

- **musl / non-glibc Unix unsupported** — `binary/linker/argv.rs::unix`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

##### Workflow

- The cross-pass invariants suite (14 tests) in
  `crates/2-sema/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

##### Compiler observability + profiling tooling

Source: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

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

### 15.2 Incremental build / function-level cache

Source: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week. Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions. The target
architecture is Salsa-style: content-hash inputs, per-`FunctionId`
memoization. Phase 0 design is done on paper. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

**Where**: `crates/6-tools/axle_cli/src/build_cache.rs` (`workspace_key`,
`build_project_command`), `crates/6-tools/axle_cli/tests/integration/incremental_workspace.rs`.
**Docs**: `crates/6-tools/axle_cli/README.md` (§ "Build cache (`--incremental`)").
**Guard**: the integration test `incremental_workspace.rs` holds the existing
cache; the workstream adds a test that modifies the body of a single function and
requires that the others are not re-emitted — red today.
**Size**: L. **Depends on**: §7 (do not pay twice for the query layer),
§X3.

**What blocks**: the fine grain does not exist — the key is per workspace and
the front end runs before the key check. A layer of
fingerprints per `FunctionId` is needed before sizing anything.

**Remainder (the real §15.2 workstream)**:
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

### §25 — A Windows host cannot link for Linux

Everything crosses **except linking**. Measured on this machine:

- the codegen emits x86-64 ELF from Windows, with nothing more;
- `cargo build -p axle_stdlib -p axle_runtime --target x86_64-unknown-linux-gnu`
  passes as is — these are archives, no linker is involved.
  Both ELF `.a` files exist.

It is the link driver that stops, for two distinct reasons in
[`binary/linker.rs`](../../crates/3-codegen/axle_codegen/src/binary/linker.rs):

1. `find_on_path` does `dir.join(name)` on the bare names `cc` / `gcc` /
   `clang`. On Windows an executable is `clang.exe`, never `clang`:
   the probe can structurally find nothing, even with LLVM on the
   `PATH`. The message then advises `sudo apt install gcc`.
2. The Unix link line carries **neither `--target` nor `--sysroot`** — it
   assumes that the host *is* the target. The file says so itself:
   "this code path is gated on `target.is_windows() == false`, which
   never holds on a non-Unix host targeting Unix".

**Where**: `crates/3-codegen/axle_codegen/src/binary/linker.rs` (`find_on_path`,
`locate_ld_lld`), `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs`.
**Docs**: `docs/internal/codegen/binary/linker.md`.
**Guard**: a test of `find_on_path` with a Windows extension (`clang.exe`) and an
expected Unix link line with `--target`; the existing test covers only the absence.
**Size**: M. **Depends on**: §X18 (pinned toolchain), §X6.

What is needed: PATHEXT in the probe, a `--target` derived from the
target, and a `--sysroot` that the user supplies (or `zig cc`, which
embeds the glibc and the CRTs). For a program that names native
libraries — smalt names `X11` and `asound` — the `.so` files of the target are
needed in any case: that remains the burden of whoever cross-builds.

**What it is worth.** Little, in practice: a cross-built ELF binary only *runs*
under Linux, so the Linux machine is needed in any case, and there the native build
is one command. The value lies elsewhere — a CI that produces the Linux artifacts
from a Windows runner, and an
`axle build --target` that does not lie about what it can do.

---

## Documentation and lint gates

`axle_doccheck`, `axle_internal_lint` and the watchdogs: what they do not yet see.

### §75. The warnings family is not declared, and nothing emits it 🟢

**Where**: `crates/6-tools/axle_lsp/src/lints.rs` (only emission of an unused warning,
`axle.unused` / `axle.unused-mut`, editor side);
`crates/2-sema/axle_sema/src/hir_builder/stmt/block.rs` (E0021 `unreachable_code`).
**Docs**: `docs/internal/lsp/lints.md`.
> **To reconfirm:** `.claude/roadmap/docs.md` (§17) asserts that sema's `ErrorCode`
> still carries `W0101…` "never emitted"; the removal described below must be
> checked against this fact before touching the code.
**Size**: M. **Depends on**: none.

Three warnings had a code and no producer: unreachable code (`W0101`), unused
variable (`W0102`), dead function (`W0103`). The codes
lived in the `ErrorCode` of `axle_diagnostics`, which nothing read outside the
crate and which has been removed — **the family is no longer declared at all**,
and the question it raised remains entire.

The consequence is measured elsewhere: an unused `use` costs nothing to
anyone and is never seen. A parameter named `_` binds no name and can
repeat, but as long as the unused-parameter warning does not exist,
`_` silences nothing: the day it exists, it is `_` that will have to be silenced.

**What blocks**: nothing conceptual, but the three are not decided in the
same place — reachability and the unused variable require the HIR built,
dead function the resolved call graph. Delivering them together has no
interest; the first one to go fixes the emission mechanics that the other two
reuse.

### §203 — `fact-write-outside-setter` only knows the setters of `HirLocal` / `HirParameter` / `HirFunction` 🟢

**Where** : `crates/7-dev/axle_internal_lint/src/passes/hir_fields.rs`,
`crates/7-dev/axle_internal_lint/src/passes/confine/table.rs`.
**Docs** : `.claude/rules/CONVENTIONS.md` (CONV-040).
**Guard** : `tests/passes.rs`, a source to reject and a source to accept (below).
**Size** : S. **Depends on** : none.

The CONV-040 rule of `axle_internal_lint` derives its subject from the
`set_<fact>` methods declared by an inherent `impl` on `NODE_STRUCTS`
(`impl_target_is_node` in `crates/7-dev/axle_internal_lint/src/passes/hir_fields.rs`),
and it only sees a write on an expression it knows to be a node: a call to
`current_local` / `current_param` / `current_fn`, or an identifier bound to one
of them (`is_hir_node_expr` in
`crates/7-dev/axle_internal_lint/src/passes/confine/walk.rs`). Three setters exist
outside these three structs: `HirSpawn::set_result` (written by
`hir_analyses::thread_result_release`), `HirJoinCreate::set_elem_drop`
(`hir_analyses::join_release`) and `HirProgram::set_uses_arena`
(`hir_analyses::arena_usage`). A bare assignment `spawn.result = …` outside
these passes would pass without going red; only a review holds it.

**What blocks** : the subject is a set of **field names**, not pairs
(struct, field). Adding `HirSpawn` / `HirJoinCreate` / `HirProgram` to
`NODE_STRUCTS` would make every `.result` / `.elem_drop` / `.uses_arena` a
fact, whatever the type of the receiver, and would at the same time widen the
two other rules that read this list (CONV-001, CONV-004). And the anchor does
not recognise these nodes: a `HirSpawn` arrives through a
`HirExprKind::Spawn(spawn)` pattern, a `HirProgram` through a `&mut
HirProgram` parameter, neither through an accessor. It takes a table of setters
per struct and an anchor per struct (variant pattern, typed parameter).

**Guard** : in `tests/passes.rs`, a source that writes `spawn.result = …` under
`if let HirExprKind::Spawn(spawn) = &mut e.kind` outside the declaring folder,
which the rule must refuse, and the same write through `spawn.set_result(…)`,
which it must accept.

### §X14 — `llms.txt` and a condensed doc, held by `axle_doccheck` 🟢

An `llms.txt` and a condensed version of the doc, meant to be loaded into an
agent's context. **Generated**, never maintained by hand (§209), with examples
compiled as in §X11, and checked by the same generated-block mechanics as
`axle_doccheck -- --write`.

**Finding (verified)** : no `llms.txt` nor condensed doc exists; `axle_doccheck` checks the cited paths (`crates/7-dev/axle_doccheck/`), not a generation.

**Where** : `crates/7-dev/axle_doccheck/`, `docs/`.
**Docs** : `docs/internal/overview/doc-integrity.md`.
**Size** : S.
**First step** : generate `llms.txt` from the headings of `docs/public/`, checked by `axle_doccheck`.

**Guard** : adding a doc page without regenerating turns red, like the inventory does.

### §26 — R9 does not see what a `use` binds across a seam

R9 ([`ports::surface`](../../crates/6-tools/axle_project/src/ports/surface.rs))
compares a field and a top-level value **only** if they carry
`pub`: without the mark, they are the port's state and numbers, and two
ports hold different ones by construction.

For a field, the exclusion is now held by sema: a portable file that reads a
non-`pub` `seam.field` gets E0004 on every target
([`sema/checks/visibility.md`](../../docs/internal/sema/checks/visibility.md)). For a
**value**, it is not: it is bound by a `use`, which nothing governs
inside a crate. A portable file that binds a value declared by only one
port is therefore not flagged in advance by R9; the error only arrives at the
build of the other target, which is precisely the advance that R9 sells.

Closing this remainder means comparing the names actually imported across the
seam — `classify_leaf`
([`use_paths.rs`](../../crates/6-tools/axle_project/src/use_paths.rs)) already
has them in hand, but `seams` should go from `BTreeSet<(PathBuf,
String)>` to a map carrying those names, through `use_paths` → `graph` →
`merge` → `ports::audit` → `ports::surface` and the CLI.

**Where** : `crates/6-tools/axle_project/src/ports/surface.rs` (`seam_surface_gaps`,
`seams`), `crates/6-tools/axle_project/src/ports/audit.rs` (`seam_coverage`),
`crates/6-tools/axle_project/src/use_paths.rs` (`classify_leaf`).
**Docs** : `docs/internal/overview/ports.md`, `docs/internal/sema/checks/visibility.md`.
**Repro** : a portable file that binds a value (a `use` of a name that only one port
declares) — compilation passes on that port's target and fails on the other, without
R9 flagging it beforehand.
**Guard** : a test of `seam_surface_gaps` with this `use` in one port only; red
as long as the `use` is not compared across the seam.
**Size** : M. **Depends on** : none.
**What blocks** : nothing; the signal is already carried by `classify_leaf`, what is missing is
the `seams` map going from `BTreeSet` to a type that keeps the names.

### 209. The « ten largest files » table of `sema/tree.md` is maintained by hand and is not regenerated

**Where** : `docs/internal/sema/tree.md`, `crates/7-dev/axle_doccheck` (`--write`, `stale-inventory`).
**Size** : S. **Depends on** : none.

`docs/internal/sema/tree.md` carries the same fact twice: a table written by
hand (the ten largest files of `src/`) and, further down, the generated
inventory block. Only the second is checked — `stale-inventory` reads only the framed
blocks, and `axle_doccheck -- --write` rewrites only those. The table had
therefore drifted with nothing turning red: `error/code.rs` showed 631 where the
file measured 649, `async_lowering/segments.rs` showed a path that had become
false (the file became a folder), and its legend claimed "as the watchdog
measures it" while it counted "the lines above the first inline test
module" — the measure that the header of `file_length.rs` explicitly describes
as false.

**What was fixed** : the ten lines and the legend, which now says which measure it reports
and that the authority is the gate.

**What remains** : nothing regenerates it, so the same drift will recur at the
next file that grows. Either generate it (a second pass over the same registry
as the inventory) or delete it in favour of the inventory alone, which already carries
the counts.

**Guard** : once generated, the usual calibration of the inventory (one file added, one line more);
today no gate reads this table.

---

### §418 — The native scan of `build.rs` only checks the name and the arity: neither parameter types, nor order, nor return type

`extract_axle_native_symbols` only retrieves the number of parameters and the
number of `*mut AxleException`; `arity_issue` only compares counts. A
shim `f(a : i64, b : i32)` against a declaration `f(a : i32, b : i64)` passes:
same arity. A shim returning `i32` for a declaration `: i64` returns the
uninitialised high half of the register to the caller; a null pointer return for an `AxleString` is seen
nowhere. An unreflected `own`/`borrow` is likewise
invisible — the contract of `handles::with` rests entirely on
the trust placed in codegen. The build.rs panics (a known mangling guard),
but the mangling does not carry the types.

**Where** : `crates/5-stdlib/axle_stdlib/build_modules/native_scan.rs` (`RustSig` = `{ param_count, exc_ptr_count }`, `arity_issue`).

**What blocks** : the parameter types are readable in the shim's `.rs` file
(syn: `syn::ReturnType`, `Pat::Type`) and in the `.axle` declaration that the
scan already parses — the way in is to extend `RustSig` with the list of types and
compare it. The null pointer return requires a policy (`Option<NonNull>`
or a doc guard).

**Guard** : a reversed fixture (`i32`/`i64` swapped) that the build must refuse
— today it passes.

**Depends on** : §417 (the other missing guard on the same boundary).

---

### §471 — The formatter rebuilds comments, blank lines and extents from the bytes: the AST does not carry them

`axle_fmt` re-scans the source for comments (`Trivia`), steps back over the bytes to
find the start of a member (`decl_start` / `prev_boundary` /
`lead_start`), and a declaration's extent was not in the AST:
`Declaration.span` is a zero-width marker, so a trailing comment
was attached only when the marker fell on its line. Any
declaration that a layout rule expands (a `use`, a function)
then lost its comment on the second pass — seven files of the corpus
were no longer a fixed point.

**Where** : `crates/6-tools/axle_fmt/src/{comments,source}.rs`,
`crates/6-tools/axle_fmt/src/lower/decls/member_span.rs`,
`crates/0-base/axle_ast/src/declaration/mod.rs`,
`crates/1-frontend/axle_parser/src/declarations/mod.rs`.

**Docs** : `docs/internal/fmt/ast-trivia.md` (the three-phase design).

**Status** : phase 1 done — `Declaration.extent` and the spans of
`FunctionDecl` / `ConstructorDecl` / `DestructorDecl` are set by the parser,
and `member_span.rs` is now only three accessors: `decl_start`,
`method_start`, `prev_boundary`, `lead_start` and their byte scanners are
removed. Phase 2 remains, the trivia stream carried by `Program`.

**Guard** : `tests/preserves_the_program.rs` (fixed point over the repository
corpus) and the per-rule format tests.

**Size** : M.

---

### §501 — The corpus sweeps redo the same compilations 🟠

Three tests of the integration binary go through the 1,730 samples with
`EXPECTED_EXIT` one after another, over several minutes: the equivalence between
one and four codegen units (`codegen_unit_equivalence`), the one between `-O0`,
`-O1` and `-O2` (`opt_floor_equivalence`), the allocation count
(`alloc_balanced`). They are `#[ignore]` so that `--test integration` stays
fast, but together they still weigh the largest part of a full run.

**Measured** (Windows host, 24 logical cores): the full binary takes 532 s, and
86 s without those three. A sweep occupies only about a fifth of the machine
(the measured average load hovers around 22 %); process creation
caps at a few hundred per second and only gains a factor of 4 to 5 from 8 to 24
threads. Outside the process, a sample costs ~50 ms of compilation and linking and
~35 ms of execution; a release binary of the compiler gains no more than 4 %,
so the cost is not in the Rust code.

**What is redone** : per sample, six compilations with linking and about ten
executions, including the `-O1` compilation with one unit, identical in three
places (the execution corpus, the optimisation floor, the unit equivalence).

**What blocks** : `compile_sample_to_exe_with` returns an owned `ScratchExe`,
deleted when it drops, and its comment says why: two builds that share a
path run each other. Memoising a compilation across suites requires deciding
who owns the executable and when it disappears; the repetitions of
`opt_floor_equivalence` serve to detect unstable samples, so reducing them
changes the coverage.

**Where** : `crates/6-tools/axle_cli/tests/integration/{support,parallel,codegen_unit_equivalence,opt_floor_equivalence,alloc_balanced}.rs`.

**Docs** : `.claude/skills/axle-guide-tests/SKILL.md`.

**Repro** : `cargo test -p axle_cli --test integration -- --ignored`, compared with
the same command on just one of the three.

**Guard** : the time of `-- --ignored`, measured before and after.

**Size** : M.

---

---

### §550 — No profile of a real program without administrator rights 🟡

**The fact.** On Windows, `axle profile --sample` requires an Administrator shell, and the
instrumented profile makes the program unrecognisable: every small method (`Vec3.plus`, an accessor)
becomes a counted call, and the report ranks at the top functions that no longer exist in the
`-O 3` binary. On the Ludax game, this cost half a day: three wrong hypotheses in a row about
"what costs 400 ns per ray underwater" (the height of the fluid, the length of the ray,
the uniform sections), settled only by adding counters by hand in the loop
(115 iterations per ray, 13 passes through the slow path), then removing them.

**What is needed.** A sampler that runs inside the process itself, without elevation (a thread
that suspends the others at a fixed interval and reads their ordinal counter, resolved through the
symbol table the compiler already writes), output by `axle run --sample`; or, failing that, on-demand loop
counters (`@count` on a loop, reported on output) that do not change
the inlining.

**Guard.** On `tests/bench/game_numerics/gap_dda`, the report names the loop of `walk` and gives
more than 80 % of the samples to its lines, without special rights.

**Depends on.** §494.

### §567 — The `--emit decisions` journal names neither the function nor the line of a verdict 🟡

**The fact.** `axle build --emit decisions` on the `games/blockland` set of Ludax writes 91,865
verdicts (`axle 0.20.0-dev cc52237`, `-O 3`). Each is identified by a number:

```text
inline_decision [inline] function 138 declined(BodyTooLarge) — shrink the body, or mark the function `inline` to ask anyway: expanded body is 51 statement(s)
loop_unroll [trip count] node 19900 applied(GatherBodyLatencyBound): a cheap call-free body with a non-affine read overlaps its cache misses
loop_bounds_hoist [bounds check] node 2675 declined(LoopContainsCall) — hoist the call, or accept the per-iteration guard: a call that can free or reallocate the array
```

Neither a function name, nor a file, nor a line: only 145 of the 91,865 records cite a name, in
their message. During the IR audit of 2026-11-12 (`perf.md`), three questions therefore stayed
unanswerable from the journal: why `McTracer.resolve` is not inlined in the walking loop
(`perf.md` §547), which verdict applied `unroll.count 8` to the four loops of
`McLight.copyNibble` (`optimisations.md` §2.3), and which of the 1,280 loops declined by
`LoopContainsCall` are the rendering ones. Moreover no pass journals the inc/dec pair
of a `Shared` alias (`perf.md` §565): the journal has `param_rc_convention` and `thread_locality`,
nothing for `refcount_pair_is_net_zero`.

**What is needed.** The qualified name of the function and `file:line` on each text
record, and a filter (`--emit decisions=McTracer.trace`, or an option of the subcommand); a
verdict for the refcount pair of an alias, with the missing premise.

> **To reconfirm:** `perf.md` §6.8 says that `decision_json` prints "both locators";
> if the JSON output already carries the name and the line, the gap shrinks to the text journal and the filter.

**Guard.** A CLI test: on a sample with two functions, each line of the journal
contains the name of its function and a line number.

**Depends on.** §307 (the `.ll` audit method), `perf.md` §565, §547.

### §634 — The files of `axle_codegen` and its kernel that the test wave did not cover 🟢

A wave of tests covered 46 files of the two crates (`ops/`, `alloc/`, `types/`, `read/`,
`mem/`, `loops/`, `binary/` on the codegen side; `builder/`, `attributes/`, `metadata/`, `cond_branch/`
on the kernel side). The same survey (120 lines or more, fewer than one test per 60 lines) still lists
the families `exceptions/`, `concurrency/`, `builtins/`, `ctx/`, `expr/`, `assignment/`,
`vector_builtins/`, `stmt/` and `labels/`. For the kernel, the per-file survey is misleading: its tests
live in `src/tests/`, and it is coverage per gate that has to be read.

The shared IR readers (`function_body`, `block_text`, `defining_line`, `position_of`,
`compile_errors`) are in `hir_codegen::test_support`; `alloc/arena_inline.rs`,
`alloc/arena_ops.rs`, `alloc/shape_tests.rs` and `aggregates/array/concat.rs` keep a
local copy of them, and program fixtures (a bare `ProgramCodegen`, a one-field class) are still
rebuilt per module.

**Repro** : for each `.rs` of the two crates, the number of lines against the number of `#[test]`.

**Where** : `crates/3-codegen/axle_codegen/src/hir_codegen/`,
`crates/3-codegen/axle_codegen_kernel/src/`.

**Leads** : one wave per family, in a neighbouring `<nom>_tests.rs`; the local copies of the
IR readers replaced by those of `test_support`; a shared program fixture.

**Guard** : each test turns red under a one-line mutation of the code it tests.

**Size** : L.

### §771 — The network test of the closed port fails when another test takes the port 🟢

`native::net::sys::tests::test_connect_to_a_closed_port_is_an_error`
(`crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs`) opens a listener on port 0, reads the
assigned port, closes the listener, then expects a connection to that port to fail. Between the closing and the
connection, another test of the same binary can receive that port: the connection succeeds and the test
fails ("a closed port must refuse the connection"). Seen once in `cargo test --workspace`;
5 runs alone, 5 green.

**Leads** : keeping the listener open with a zero backlog is not portable; rather target an
address with no guaranteed listener (a port reserved by the test, or `127.0.0.1` from another loopback
prefix on Linux), or serialise the network tests of the binary.

**Guard** : the test green 50 times in a row under `cargo test -p axle_stdlib --lib` in parallel.

### §825 — One hundred and seventy-eight internal rustdoc links do not resolve, and no gate sees it 🟡

`cargo doc -p axle_hir -p axle_sema -p axle_hir_facts -p axle_sema_kernel --no-deps
--document-private-items` prints 178 `warning: unresolved link` (2026-11-22). `axle_doccheck`
resolves the paths cited in a comment, not its rustdoc links in brackets: a link to a
deleted method (`CtorFieldInit::report_missing`, fixed) or to a moved field
(`HirProgram::sharing_witnesses`, fixed) passes every gate.

| Example | Where |
|---|---|
| `HirProgram::nonneg_values`, `extend_nonneg_values`, `loop_guard_ranges` | `axle_sema` |
| `MAX_INHERITANCE_DEPTH`, `is_assignable`, `ProvenRange::ProvenButInert` | `axle_sema` |

**Intended fix** : correct the 178, then make `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links"
cargo doc --no-deps --document-private-items` a line of the definition of done and of the CI.

**Guard** : the CI line, seen red on a deliberately broken link.

**Size** : M.

### §857 — The O2 IR floor of the benchmarks is held only on Windows 🟡

`bench_ir_floor::test_bench_ir_o2_stays_at_the_floor` only runs on a Windows host
(`#[cfg(windows)]`). With the same offline native leaves (`NativeLeaves::OutOfLine`), the O2 module
on a Linux host differs from the table: the inliner there reaches the runtime bitcode
(`RUNTIME_BITCODE`), compiled for the machine that built the compiler. The O1 floor and the
O1/O2 traps test run everywhere.

**Lead** : measure without the blobs compiled on the host, or keep a table per host, measured on
each, then make the test run on all hosts.

**Guard** : the O2 test without its `#[cfg(windows)]`, green on the Linux CI and under Windows.

**Size** : S.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §880 — Informational wording-conformance report for the sema diagnostic factories 🟢

The sema factories (`SemanticError::*`, minted by `def_error!`) phrase their messages in several ways: "cannot X", "X is not allowed", "X rejected", with or without a subject, with different final punctuation. The style guide in `docs/internal/errors/README.md` states the pattern, but nothing reports the messages that deviate from it. The message-construction rules (CONV-008, CONV-009) are checked by `axle_internal_lint` (`diag-message-inline`), not the wording.

Repro: `grep -rn '"cannot ' crates/2-sema/axle_sema/src/error/msg/` lists messages in a phrasing outside the pattern; a message starting with a capital letter breaks the style guide's first rule.

MISSING FACT: a listing of the factories whose wording deviates from the style guide. It is informational: no CI gate, and no mass rewrite is asked for.

**Guard**: a fixture pair for the report script (a deviating message is listed, a conforming one is not), and the report exits 0 in CI.
**Where**: `crates/2-sema/axle_sema/src/error/msg/*.rs`, `crates/2-sema/axle_sema/src/error/diag.rs` (`def_error!`), `docs/internal/errors/README.md` (style guide), `crates/7-dev/axle_internal_lint/src/passes/diag_message_inline.rs`.
**Size**: S
**Source**: `.claude/audit/diagnostics/AXLE_DIAGNOSTICS_QUALITY_ERRORCODE_COVERAGE_2026-06-19.md`, section 1.

### §910 — `--emit=ownership` flow view and the `strict-ownership` lint (move and tier visibility) 🟡

REPRO: a class moved into an `own` parameter or a field (`h.w = mine;`) gives `mine`'s buffer away silently; the move is reported only at the next use as E0501, on the later line. No emit kind shows the transfer lines or the tier of each allocation: `grep 'emit=ownership'` finds nothing in `crates/` and `.claude/roadmap/`; the `--emit` kinds are the ones of `CLAUDE.md` §4 (`ast, hir, llvm, …`). The lint `strict-ownership` (per-file, `axle.toml`) does not exist (grep `strict-ownership` in `crates/`: empty).

**Guard**: an `axle build --emit=ownership` golden on a two-line move sample (the output names both the move line and the use line), and an E0501 diagnostic that points at both lines; red before the emit kind is added.

**Where**: `crates/6-tools/axle_cli/src/commands/` (emit kinds), `crates/2-sema/axle_sema` ownership flow (E0501 labels), `crates/6-tools/axle_cli` manifest for the lint.

**Size**: M

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.4 (leaks 2 and 3, remedies 2 and 3). The `--emit=ownership` view is cited by the review's section 0 row 5.

### §945 — Two codegen watchdogs guard the single unwind chain and the single refcount release 🟢

Nothing forces `return`, `throw` and loop exits to read the same cleanup chain, nor forces the last-drop diamond (`icmp eq …, 1` + `SHARED_FREE`) to be produced by `alloc/refcount/dec.rs::emit_refcount_dec_with_drop` alone. The plan proposes `check_single_unwind_chain.sh` and `check_refcount_release_single.sh`, each with a reject and an accept fixture under `tools/watchdogs/fixtures/<gate>/`, wired into `test_watchdogs.sh`.

Repro: a second copy of the diamond written in `alloc/array_free.rs` would pass every test today.

**Guard**: the two gates themselves, each proven red on its reject fixture before being trusted.

**Where**: `tools/watchdogs/check_single_unwind_chain.sh` and `tools/watchdogs/check_refcount_release_single.sh` (new); `tools/watchdogs/lib/test_boundary.sh`; `tools/watchdogs/test_watchdogs.sh`.

**Size**: S

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (new watchdogs).

### §961 — The MCP envelope publishes no deterministic fingerprint, so the anti-loop guard and the content-addressed cache cannot exist 🟡

The envelope carries `verdict`, `summary` and `truncated` but no fingerprint of `(normalised input + compiler version)`. Three things depend on it: `flow.guard` (detecting an agent that re-emits the same call), a content-addressed cache whose invalidation is `compiler_version = hash(binary + stdlib metadata)`, and the conditional write `expect_fingerprint` on mutating tools. The building block already exists: the stdlib content stamp `STDLIB_SOURCE_FINGERPRINT`, checked at CLI startup and used by the build cache (`crates/6-tools/axle_cli/src/build_cache.rs`); it is not wired into the MCP envelope.

Repro: two identical `axle_check` calls in one session return two envelopes with no common key, so no guard can say they are the same call.

**Guard**: a test that the same input gives the same fingerprint across two runs and changes when the compiler version changes; a test that `expect_fingerprint` refuses a stale write.

**Where**: `crates/7-dev/axle_mcp/src/` (the envelope and the tools that mutate); `crates/6-tools/axle_cli/src/build_cache.rs` (the stamp to reuse).

**Size**: M

**Source**: `.claude/audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md` (§1).

### §962 — The MCP read parameters `format`, `select`, `cursor`, `depth` are not implemented 🟢

Only `budget` exists on some tools. Without `select` an introspection tool returns either too much or too little, and without `format` the verdict cannot be asked alone (axiom A1: verdict first, data on demand).

Repro: `axle_hir` returns the whole dump of a function; there is no argument to project a field or to paginate it.

**Guard**: a test per parameter on one introspection tool, asserting that the default answer is the verdict only and that `select` returns exactly the requested fields.

**Where**: `crates/7-dev/axle_mcp/src/tools/` and the argument types of the handlers.

**Size**: M

**Source**: `.claude/audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md` (§2).

### §963 — `axle check` has no `--format json`; only `axle bench` does 🟢

The spec asked for `axle --format=json` (diagnostics and `--emit` in JSON) as the reliability condition of the tooling. The CLI does not have it: `axle check` takes only `input`, `--target`, `--features`. The MCP server does not need it (it links the compiler in-process), so the beneficiary is scripting, editor and CI integration.

Repro: `axle check file.axle --format json` is refused by the argument parser.

**Guard**: a CLI integration test that `axle check --format json` prints one JSON diagnostic per error and nothing else on stdout.

**Where**: `crates/6-tools/axle_cli/src/cli_args.rs`; the command `crates/6-tools/axle_cli/src/commands/`.

**Size**: S

**Source**: `.claude/audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md` (§4).

### §965 — The three `fuzz_runtime_*` targets are not wired into a CI job 🟢

`fuzz_runtime_arena`, `fuzz_runtime_refcount` and `fuzz_runtime_exception` build
and run locally, but `.gitlab/ci/fuzz.yml` defines jobs only for the front-end
targets (`fuzz:lexer`, `fuzz:parse`, `fuzz:sema`, `fuzz:codegen`,
`fuzz:hir_meta_roundtrip`). The missing fact is a job per runtime target, gated
like the others (`$CI_PIPELINE_SOURCE == "schedule"` or `$RUN_FUZZ == "true"`),
so an arena or refcount regression is seen by the scheduled run.

**Guard**: a scheduled `fuzz:runtime_*` job that goes red on an injected arena or refcount fault.
**Where**: `.gitlab/ci/fuzz.yml`.
**Size**: S.
**Source**: `crates/7-dev/axle_fuzz/README.md:L100-L104` ("The three `fuzz_runtime_*` targets are buildable locally but not wired into a CI job yet").

### §974 — The agent-tooling programme is unbuilt: doc generation, scaffolding, the project graph and the Architecture Guard exist only in draft specs 🟡

`axle doc-gen` (six subcommands) and `axle scaffold` (five subcommands, plus `status`) are not built: there is no `UnimplementedError`, no `SCAFFOLD` marker and no `doc-gen` string in `crates/`, `docs/` or `docs/internal/`. Their design lives only in `AXLE_LLM_TOOLING_SPEC.md` §6 and §7. The subcommand-family question is ledger §234 (its arbitration), not this entry.

- **Repro (absent)**: `axle doc-gen plan src/` and `axle scaffold --from x.scaffold.tree` are unknown subcommands (the binary exposes `new`, `build`, `run`, `check`, `ports`, `fmt`, `bench`, `profile`).
- **Guardrails to keep (the design, in order)**: `--dry-run` by default, `--write` explicit; an `anchor_hash` check between `pack` and `apply`, mismatch skips with `!`; re-parse of the file in memory before writing, a failing patch is rejected; per-file atomicity; a backup under a timestamped folder with `rollback`; refusal on files not under version control (`--force` overrides); a size limit on an inserted doc (default 30 lines); idempotence of a second `apply`.
- **Scaffold grammar to keep**: the kinds `fn`, `field`, `const`, `let`, `class`, `struct`, `enum`, `trait`, `exception`, `import`, `constructor` (mandatory, not inferred); inheritance inline on the class line; enum variants inline when they fit in 80 columns, a tree otherwise; `*.scaffold.tree` file conventions; stubs `throw UnimplementedError(...)` so that `axle build` succeeds at once; the `// SCAFFOLD: implement this` marker read by `axle status`.
- **Open decisions of the draft (not settled)**: D4 file order in a scaffold (declared order or alphabetical); D6 where a serialised HIR per commit is stored (`.axle/cache/hir/<sha>.bin`) and how it is evicted; D7 whether `project_style` comes from `.axle/docstyle.toml`, statistics, or both.
- **Project-intelligence items, not started (`AXLE_PROJECT_INTELLIGENCE_SPEC.md`)**: a compiler export of facts with a schema version and provenance (§5.2); an Architecture Guard reading a declared `[architecture.layers]` table with `may_depend_on` rules and `ARCH-*` diagnostics (§4.1, §4.2) — the internal `tools/watchdogs/check_layers.sh` checks the compiler's own crates, not a user project; a relational graph store with edges carrying provenance and resolution status (§3, §6.4); snapshots and symbol identity across renamings (§11, §18.1); `what-if`, semantic diff and hotzones over HIR snapshots (§7.4, §14).
- **Repro (absent)**: `graph_query`, `analyze_architecture` and `project_overview` are not MCP tools; the MCP registry (`crates/7-dev/axle_mcp/src/tools/mod.rs`) holds `health`, `sandbox`, `compile`, `ir`, `axle_facts`, `axle_verify`, `axle_matrix`.
- **Guard**: a test that `axle scaffold --dry-run` on the example tree lists the 8 files and 23 entities; a test that `apply` refuses on an `anchor_hash` mismatch; for the Architecture Guard, a fixture where a layer-0 module imports a layer-3 symbol must produce one `ARCH-*` diagnostic and a fixture that respects the layers must produce none.
- **Where**: `crates/6-tools/axle_cli/src/cli_args.rs`, `crates/6-tools/axle_cli/src/commands/` (no file yet); manifest reading in `crates/6-tools/axle_project/src/manifest.rs`.
- **Size**: L.
- **Source**: `.claude/audit/proposals/agent-tooling/AXLE_LLM_TOOLING_SPEC.md` §6.6, §7.2, §7.3, §9.3 (D4, D6, D7); `.claude/audit/proposals/agent-tooling/AXLE_PROJECT_INTELLIGENCE_SPEC.md` §3 to §7, §11, §14, §18.

### §977 — Codegen is split per unit, not per function, and `mcg.functions` is keyed by index 🟡

Missing fact: the bitcode of one function cannot be cached, because `emit_body` writes into the module of its unit, and `ModuleCg::functions` is indexed by `FunctionId.0`. The unit split (`axle_codegen/src/units.rs`, `compiler/parallel.rs`, `--codegen-units`) already gives one LLVM context per unit; it is not the per-function granularity the cache needs.
Static reading (not run): `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/module_cg.rs` (private `functions: Vec<Function<'ctx>>`, written only by `declare_function`, frozen after pass 2); `hir_codegen/functions/emit_body.rs`.
Minimal repro to write: a build with `--codegen-units 2` whose unit boundary moves when one body grows; the object of the other unit must be byte-identical (to check).

**Guard**: the byte-identity test `crates/6-tools/axle_cli/tests/integration/codegen_unit_equivalence.rs` stays green; a new test checks that a per-function bitcode is identical across two builds of an untouched function (to write).
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/{module_cg,program_codegen}.rs`, `hir_codegen/functions/{declare,emit_body}.rs`, `crates/3-codegen/axle_codegen/src/units.rs`.
**Size**: L (the most invasive of the blockers; depends on §975 for stable keys).
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-05, B-09; see also `.claude/roadmap/tooling.md` §15.2.

### §988 — `AXLE_SAMPLE_FILTER` filters nothing in the integration suite 🟡

`AXLE_SAMPLE_FILTER=globals cargo test -p axle_cli --test integration` ran 544 tests: no filter applied. The non-vacuity guard described in the session memory did not show.

MINIMAL REPRO: the command above, counting the tests run.

**Guard**: the integration harness asserts that a non-empty filter selects at least one sample and fewer than all.
**Where**: `crates/6-tools/axle_cli/tests/integration/` (the sample filter).
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§6, §7 item 7)

### §989 — Six `control_flow/` samples have no `EXPECTED_EXIT`, so their exit code is not held 🟡

`defer_println`, `defer_with_throw`, `synchronized_body`, `synchronized_early_return`, `try_catch_basic` and `try_catch_polymorphic_runtime` run without a declared exit code.

**Guard**: the watchdog (or the harness) rejects a sample that carries no `EXPECTED_EXIT`, with a fixture it must reject.
**Where**: `tests/samples/control_flow/`, `tools/watchdogs/` (fixtures).
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§6, §7 item 7)

### §1023 — A misspelt top-level manifest table is ignored without a diagnostic 🟡

`Manifest` carries no `deny_unknown_fields` at the top level, for forward compatibility. REPRO: `[dependecies] mathx = { path = "../mathx" }` in `axle.toml` builds clean, then fails on an unresolved import. Same for `[profle.dev]`.

**Guard**: a manifest test that a table within edit distance 2 of a known table name is refused or warned, and that an unrelated unknown table still loads.
**Where**: `crates/6-tools/axle_project/src/manifest.rs`.
**Size**: S
**Source**: scout hunt of the CLI tools.

### §1024 — `axle_mcp`: a stdin write failure is invisible, the protocol version is echoed, and the sandbox root is shared by every user 🟡

(a) The stdin writer in `exec.rs` ignores `write_all` errors, so a child that exits before reading reports as if it had read everything. (b) `initialize_result` answers with whatever `protocolVersion` the client sent instead of one the server implements; the supported set and what a newer client does with an older answer need a decision. (c) The sandbox root `<tmp>/axle-mcp` is shared across users and `sandbox_list` without a session lists every session.

**Guard**: a `tests/tools.rs` case that a program closing stdin early reports the short write in its envelope; (b) an `initialize` test with an unknown version; (c) a per-user root test.
**Where**: `crates/7-dev/axle_mcp/src/{exec,protocol,sandbox}.rs`.
**Size**: M
**Source**: scout hunt of the language server and dev tools.

### §1025 — `axle_lsp` re-analysis does redundant work on every settle 🟢

`axle_project::discover` runs on every debounced keystroke with filesystem reads and no cache (`docs/internal/lsp/project-model.md` says so), `reanalyze_open_documents` spawns one analysis per open document without coalescing, and `position_to_offset` allocates the whole line on every call, on the inlay-hint, token and rename loops.

**Guard**: a server test counting `discover` calls across a burst of edits, red until the model is cached by manifest path and mtime and invalidated by `did_change_watched_files`.
**Where**: `crates/6-tools/axle_lsp/src/server/{dispatch,server}.rs`, `src/session/conversions.rs`.
**Size**: M
**Source**: scout hunt of the language server and dev tools.

### §1026 — No lint holds the stdout discipline of `axle_lsp` or the identifier-span choice of its handlers 🟢

`docs/internal/lsp/tree.md` says both are held by review. REPRO: a `println!` in `crates/6-tools/axle_lsp/src/server/server.rs` corrupts the protocol stream and `axle_internal_lint` reports nothing; a hover handler reading `expr.span` paints the whole expression.

**Guard**: two `axle_internal_lint` rules, each with a fixture it must reject and one it must accept.
**Where**: `crates/7-dev/axle_internal_lint/src/passes/`.
**Size**: M
**Source**: scout hunt of the language server and dev tools.

### §1027 — Ledger ids collide across files, and a heading form defeats lookup by `§` 🟢

`cleanup.md` and `reference.md` both head a `0.2`; `optimisations.md` headings `3.4`, `3.5`, `5.6`, `5.7`, `5.8`, `5.9` reuse ids the table assigns to `features.md` and `perf.md`. About thirty headings are written `### 5.13` or `### 22.4.` instead of `### §N.M`, so a search for the `§` form misses them.

**Guard**: a watchdog that every heading id in the ledger is unique across files, with a fixture it must reject.
**Where**: `.claude/roadmap/{cleanup,optimisations,reference,perf,features}.md`, `tools/watchdogs/`.
**Size**: S
**Source**: scout hunt of ledger sync.

### §1028 — `axle_own` reports a `StringBuilder` binding with no release 🟡

TO CONFIRM. REPRO: `use std::text::StringBuilder;` then a `main` with `let mut sb : StringBuilder = new StringBuilder();`, a loop of `sb.appendI32(i); let s : string = sb.toString();`; `axle_own` with `unreleased: true` lists one binding `own$discard$<n>` of type `StringBuilder*`, `released: false`, while the `toString()` result `s` is released. Whether the builder is truly leaked at scope end or the pass misreports a discarded temporary is not settled.

**Guard**: `axle build f.axle -O 0 --alloc-stats` run to compare allocations and releases, then a sample with `ALLOC_UNBALANCED` if it leaks, or a fix of the report if it does not.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`StringBuilder`), `crates/2-sema/axle_sema/src/hir_passes/memory/`.
**Size**: S
**Source**: scout hunt of ledger sync.

## Security and supply chain (review of 2026-12-07)

### §1089 — No Cargo.lock is committed and no workflow builds with --locked 🟡

`.gitignore:7` lists `Cargo.lock`, and `.gitignore` also carries `*.lock` (session locks). `git ls-files` holds no `Cargo.lock`. Every CI and release build therefore resolves the whole dependency graph (about 310 crates in a local lock) from the registry at build time. No `cargo build`, `cargo test`, `cargo nextest`, `cargo deb` or `tools/scripts/build-libs.sh` line passes `--locked`; only `cargo install --locked <tool>` lines do. The web side is the contrary case: `pnpm install --frozen-lockfile` is used and `web/pnpm-lock.yaml` is committed.

**Guard**: A workflow step that runs `cargo metadata --locked` and fails when `Cargo.lock` is absent or stale; a pull request that edits a manifest without the lock goes red.
**Where**: `tools/scripts/build-libs.sh`, `web/pnpm-lock.yaml`, `.github/workflows/{ci,build,release,nightly,bench,fuzz}.yml`, `.gitlab/ci/*.yml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1090 — Third-party GitHub Actions are pinned by a movable tag, release path included 🟡

Every `uses:` in `.github/` names a tag or branch, none a commit SHA. First-party: `actions/checkout@v4`, `upload-artifact@v4`, `download-artifact@v4`, `cache@v4`, `setup-node@v4`, `setup-java@v4`. Third-party: `dorny/paths-filter@v3` (`ci.yml:79`), `taiki-e/install-action@v2` (`ci.yml:442,482`, `nightly.yml:101,128`), `mozilla-actions/sccache-action@v0.0.9` (`setup-rust/action.yml:45`, `fuzz.yml:82`), `Swatinem/rust-cache@v2` (`setup-rust/action.yml:55`, `web.yml:68`), `dtolnay/rust-toolchain@1.94.1` (a tag named like a version, still a tag), `docker/{setup-buildx,login,build-push}-action`, `pnpm/action-setup@v4`, `gradle/actions/setup-gradle@v4`. The release workflow uses `actions/*`, `gradle/actions` and, through `setup-rust`, the sccache and rust-cache actions. There is no `dependabot.yml` or Renovate config.

**Guard**: The watchdog fails on a workflow with `@v4` and passes on the pinned tree.
**Where**: `.github/`, `ci.yml`, `nightly.yml`, `setup-rust/action.yml`, `fuzz.yml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1091 — A pushed release tag still starts a signed release with no protected environment 🟡

`.github/workflows/release.yml` triggers on `push` of `v[0-9]+.[0-9]+.[0-9]+` and on manual dispatch. Before that commit, nothing checked that the tagged commit was on the default branch. Commit `0394f0b410` changed that: the `resolve` job now checks out with `fetch-depth: 0` and runs `tools/scripts/check-release-tag.sh`, which refuses the tag unless it has the `vX.Y.Z` shape, `[workspace.package].version` in `Cargo.toml` and the `CHANGELOG.md` section and the README badge all name that version, and `git merge-base --is-ancestor HEAD origin/<default-branch>` holds. A newest-tag gate (`latest` output) means only the highest `vX.Y.Z` moves `latest/`, the apt repository and the sites; an older tag still files its GitHub release. The manual path refuses to run off the default branch and refuses an existing tag.

**Guard**: A tag pushed by an account without environment approval stops at the approval gate (a settings-level fact; not testable from the tree). The script half is covered by the existing `check-release-tag.sh` behaviour.
**Where**: `.github/workflows/release.yml`, `tools/scripts/check-release-tag.sh`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1092 — The Cloudflare token reaches a wrangler@3 downloaded at run time 🟡

Four places fetch wrangler on the fly with a major-version range and run it with the Cloudflare credentials in the environment: `release.yml:373` (`npx -y wrangler@3 r2 object put`, with `CLOUDFLARE_API_TOKEN` set at job level for `release-r2`), `web.yml:99` and `:106` (`pnpm dlx wrangler@3 pages deploy`, token at step level), `.gitlab/ci/release.yml:183` and `.gitlab/ci/web.yml:119,121`. `wrangler` is in no `package.json`. A compromised `wrangler@3` publish, or one of its transitive packages, runs with a token that can write the download bucket and the Pages projects. The GitLab release script's own comment names the token scope as "Workers R2 Storage: Edit".

**Guard**: No `wrangler@` range remains in `.github/` and `.gitlab/`; a grep gate (with a rejecting fixture) holds it.
**Where**: `release.yml`, `web.yml`, `package.json`, `pnpm-lock.yaml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1093 — Release artifacts carry unsigned checksums, no provenance, and a missing GPG key only warns 🟡

- Checksums exist on GitHub: `release-github` writes `SHA256SUMS` (`release.yml:333`) and uploads it with the release. It is not signed and sits next to the files it vouches for, so it proves integrity against corruption, not against a tampered release. GitLab publishes no checksum file (no `sha256sum` over the artifacts in `.gitlab/ci/`).
- No provenance or attestation step exists in either pipeline, and the workflows request no `id-token` permission.
- Confirmed: in `package-deb` (`release.yml:170-173`) an unset `GPG_PRIVATE_KEY` or `GPG_KEY_ID` logs a warning and `exit 0`; the unsigned `.deb` then goes to the GitHub release, the bucket and the apt repository, and the release notes say "signed when the project key is set". The `.msi` is stated unsigned.
- GitLab differs: `package.yml` runs under `set -eu` and reads `$GPG_PRIVATE_KEY_B64` first, so an undefined variable looks like a failure rather than a skip (inferred from the script, not run).

**Guard**: A release run with the key unset fails before publishing; `gh attestation verify` passes on a released file.
**Where**: `release.yml`, `.gitlab/ci/`, `package.yml`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1094 — GitLab caches are read-write for merge requests and share keys with the release build 🟢

`.gitlab-ci.yml` defines `.cargo-cache` (key `cargo-workspace`) and `.sccache-cache` (key `sccache-v1`), both `policy: pull-push`, and `.gitlab/ci/build.yml` (the tag build) uses the same two keys, also pull-push. Merge-request jobs (`.rules-mr-or-default-branch`) use them too. A job that runs code from a merge request can therefore write entries the tag build later restores: sccache is content-addressed, but the registry cache and any restored path is trusted as is. The file's own comment states that `target/` is deliberately not cached, which narrows the poisoned surface to the registry and sccache objects.

**Guard**: 
**Where**: `.gitlab-ci.yml`, `.gitlab/ci/build.yml`, `target/`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1095 — Build tools and base images are downloaded without an integrity check 🟢

- `.github/actions/setup-llvm/action.yml`: Linux downloads `https://apt.llvm.org/llvm.sh` and runs it with `sudo`; macOS and Windows download the LLVM 21.1.8 archive from GitHub releases and extract it, with no hash.
- `docker/Dockerfile`: `FROM debian:12-slim` (no digest); `curl ... https://sh.rustup.rs | sh` for the toolchain; the Windows LLVM archive is fetched and unpacked unhashed; the apt.llvm.org signing key is fetched over https and dearmored without a fingerprint check (apt then verifies packages against it).
- Several workflow `rustup toolchain install nightly-2026-01-15` lines trust rustup's own channel signature check, which is fine and not a problem here.
Lines: `action.yml:26-28` and `:65`; `Dockerfile:12` and `:90`.

**Guard**: A watchdog that rejects `curl|sh`, `sudo ./llvm.sh` and an unpinned `FROM`, with a rejecting fixture.
**Where**: `.github/actions/setup-llvm/action.yml`, `llvm.sh`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1096 — The GitLab GPG import error path prints key material to the job log 🟢

`.gitlab/ci/package.yml:143`: when `gpg --import` fails the script runs `head -n 1 "$tmp/key.in" >&2`, together with `cat "$tmp/gpg.err"` and the decoded size. For an armored key the first line is `-----BEGIN PGP PRIVATE KEY BLOCK-----`, which is not secret. If the variable was supplied as base64 of the binary key, the decoded first line is binary key-packet bytes and does reach the log. The same script also prints the byte count of the variable and the hashes of its first and last 24 characters (`:87-90`, hashes only). "First line of the private key" is accurate for the second shape and overstated for the first. Masked variables are redacted by GitLab only when the exact value appears, which a decoded fragment does not.

**Guard**: A grep gate on `head .*key` in `.gitlab/ci/package.yml` with a rejecting fixture.
**Where**: `.gitlab/ci/package.yml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1097 — bench.yml grants contents write to every job and expands the ref name in the shell 🟢

`.github/workflows/bench.yml:39-40` sets `permissions: contents: write` for the whole workflow, so `plan`, `build`, `bench` and `publish` all hold a write token; only the final commit step needs it. At `:228-229` the step runs `git pull --rebase origin "${{ github.ref_name }}"` and `git push origin "HEAD:${{ github.ref_name }}"`: the ref name is substituted into the script text before bash runs. The triggers are `workflow_dispatch` and a weekly `schedule` (default branch), so the input is a branch name chosen by someone who can already dispatch the workflow, i.e. with write access; a ref name may contain shell metacharacters such as `$(...)`. The practical gain is small, hence low.

**Guard**: A watchdog that rejects `${{ github.ref_name }}` inside a `run:` block and a top-level `contents: write`.
**Where**: `.github/workflows/bench.yml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1098 — web/pnpm-lock.yaml carries dependency advisories and CI never audits it 🟢

A `pnpm audit` run reported 48 advisories (1 critical, 20 high). It was not re-run here, so the count is unconfirmed. What the tree shows: `web/apps/{docs,landing}/package.json` ask for `@sveltejs/kit ^2.66.0` and `vite ^8.0.16`; the sites are `adapter-static`, so the exposure is the contributor machine and the CI build, not a runtime server; CI installs with `--frozen-lockfile` but no workflow or GitLab job runs `pnpm audit` (grep over `.github` and `.gitlab` finds only `cargo deny`).

**Guard**: `pnpm audit --prod` exits 0 in CI.
**Where**: `web/apps/{docs,landing}/package.json`, `web.yml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1099 — The bincode exemption in deny.toml describes a dependency the tree does not have 🟢

`deny.toml:23-30` ignores RUSTSEC-2025-0141 with the reason "bincode 1.3.3 ... reaches us only as a transitive dep through tower-lsp ... no migration path". The workspace pins `bincode = { version = "2.0", features = ["serde"] }` (`Cargo.toml:97`), eight crates depend on it directly (`axle_hir`, `axle_sema`, `axle_codegen`, `axle_runtime`, `axle_stdlib`, `axle_cli`, `axle_lsp`), and a local `Cargo.lock` resolves only `bincode 2.0.1`. So the advisory applies to a direct dependency that the project controls, and the exemption's reason is false. The substance of the risk is unchanged (an unmaintained serializer behind `stdlib_meta.bin`), but a reader of `deny.toml` is told it is out of the project's hands.

The migration itself is §22.2.

**Guard**: The exemption's text names the real dependency path; the migration entry closes the exemption.
**Where**: `deny.toml`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1100 — The landing and docs sites ship no CSP or security headers 🟢

Neither `web/apps/landing/static/` nor `web/apps/docs/static/` has a `_headers` file (only `axle-social.png`, plus `install.sh` on the landing); no config sets `Content-Security-Policy`, `X-Content-Type-Options` or `Referrer-Policy`. `{@html}` appears 15 times in the Svelte sources (the exact count depends on what is included), for example `web/apps/docs/src/routes/reference/[slug]/+page.svelte:42,67,105` and `web/apps/landing/src/routes/+page.svelte:60`, on content generated from the repository. No XSS was found today; each site was not traced.

**Guard**: A build check that the `_headers` file exists in each output, and a header check against the deployed site.
**Where**: `web/apps/landing/static/`, `install.sh`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1101 — axle profile writes its dump to a predictable path in the shared temp directory 🟢

`axle profile` names the instrumented run's dump `axle-profile-<pid>.txt` in `env::temp_dir()` (`crates/6-tools/axle_cli/src/commands/profile.rs:84`) and passes it to the profiled program through `AXLE_PROFILE_OUT` (`crates/6-tools/axle_bench/src/profile/instrumented.rs:28`). The runtime opens it with `O_WRONLY | O_CREAT | O_TRUNC` and no `O_EXCL` or `O_NOFOLLOW` (`crates/4-runtime/axle_runtime/src/profile/dump.rs:199-205`). Another local user who guesses the pid can leave a symlink at that name, and the dump then truncates and overwrites whatever it points to with the profile text.

Only the instrumented mode is affected (`!req.sample`, `profile.rs:95`).

**Guard**: A test that plants a symlink at the old predictable name and checks the target is left alone; it fails on the current tree. Not run.
**Where**: `crates/6-tools/axle_cli/src/commands/profile.rs`, `crates/6-tools/axle_bench/src/profile/instrumented.rs`, `crates/4-runtime/axle_runtime/src/profile/dump.rs`, `crates/6-tools/axle_cli/src/commands/run.rs`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1102 — axle toolchain status builds its link probe in a predictable shared temp directory 🟢

`probe_link` (`crates/6-tools/axle_cli/src/commands/toolchain/status.rs:87-101`) uses `env::temp_dir().join("axle_toolchain_probe_<pid>")` and creates it with `create_dir_all`, which succeeds when the directory already exists or is a symlink to a directory. It then writes the probe source into it, builds and links there, and finally runs `remove_dir_all`. Someone who pre-creates the name controls where the probe files land and what the linker reads.

The probe is only linked, never executed: a search of `status.rs` finds no process spawn. The consequence is a file written into a directory the planter chose, or a substituted input to the link, not code execution by itself. That is why this is rated below OUT-5.

**Guard**: A test that pre-creates the old name and expects `probe_link` to use a different, fresh directory. Not run.
**Where**: `crates/6-tools/axle_cli/src/commands/toolchain/status.rs`, `crates/6-tools/axle_cli/src/commands/run.rs`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.
