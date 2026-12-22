# Skills — how Claude Code is taught to work on Axle

The harness loads these skills on its own: each one's `description` is shown in the
available-skills list, and the body is read when the task matches. So a skill is written
for two readers — the **matcher** (a description that says *what it covers* and *when to
load it*) and the **worker** (a body that says *where to look, in what order, and how to
proceed*).

A skill here holds **no design content**: it names the pages that answer a question, says
what each holds, and gives the procedure (the order, the commands, the traps). The
substance stays in `docs/internal/` and is never duplicated — there is nothing to keep in
sync, and a reorganisation of the docs tree is one edit per affected skill, not a copy job.

## The discovery constraint — why the grouping is a name prefix

A skill is discovered **only** at `.claude/skills/<name>/SKILL.md`, one level deep. A
nested directory (`.claude/skills/<group>/<name>/SKILL.md`) is never loaded, and a skill
file at any other depth is invisible. Grouping therefore lives in the **name**, not in the
folder tree. A skill added mid-session is picked up on the next turn — no restart.

## Families

| Prefix | Answers |
|---|---|
| `axle-docs-*` | *What does this area say?* — one router per area of the design tree (and one for the public docs) |
| `axle-guide-*` | *How do I do this job?* — one per task |
| `axle-region-*` | *What does this region own, and what is it working towards?* — one home page per code region: its contract, where its knowledge is, its standing missions, its open work |
| `axle-hunt-*` | *Where do bugs live in this region?* — one map per code region, for audits and hardening |
| `axle-perf-*` | *Where does time go in this region?* — one map per layer, for pessimisation sweeps |

Rule of thumb: when the task lands in an **area**, load that area's `docs` router first —
it is the cheapest way to reach the pages that answer *why*, the half the Rust source cannot
give back. When the task is a **job**, load the guide. When the work lands in a **region** of
the code (a bug, a slowdown, a clean-up in one crate family), load the region's home page: it
names the docs router, the hunt map and the perf map that go with it. When the job is a
**sweep**, load the sweep guide and then one region page per reader.

## `axle-docs-*` — the area routers

| Skill | Routes into |
|---|---|
| `axle-docs-overview` | `overview/`, `north-star.md`, the doc index — pipeline, crate layout, kernels, doc integrity, watchdogs, ports, profiler, introspection, commits |
| `axle-docs-language` | `language.md` + `language/` — the user-facing surface as specified |
| `axle-docs-public` | `docs/public/` — the user-facing documentation tree, its sections and pages, conventions, what is generated, when a new page is justified |
| `axle-docs-memory` | `memory/` — tiers, ownership, allocators, destructors |
| `axle-docs-sema` | `sema/` — pipeline, lowering, stamps, analyses, transforms, checks, typing |
| `axle-docs-codegen` | `codegen/` — lowering, LLVM annotations, types, runtime interface, binary emission |
| `axle-docs-concurrency` | `concurrency/` — threads, async, handle space, IO reactor, join-all |
| `axle-docs-errors` | `errors/` — diagnostic rules, the E0xxx catalogue, failure transport |
| `axle-docs-stdlib` | `stdlib/` — per-module `std/*` specs and the surface convention |
| `axle-docs-runtime` | `runtime/` — the preloaded `.axle` modules and `libaxle_runtime.a` |
| `axle-docs-simd` | `simd/` — vector types, builtins, vectorisation, CPU dispatch |
| `axle-docs-gpu` | `gpu/` — SPEC ONLY design pages |
| `axle-docs-lsp` | `lsp/` — capabilities, tokens, completion, hover, project model |
| `axle-docs-fmt` | `fmt/` — the formatter: contract, layout rules, trivia, drivers |
| `axle-docs-conventions` | `CONVENTIONS.md`, `watchdogs.md`, the ledger — how to write code here |

Each area folder also carries a generated `tree.md` (file inventory with line counts, kept
true by `cargo run -p axle_doccheck -- --write`): use it to find a file inside an area.

## `axle-guide-*` — the task routers

| Skill | Load when |
|---|---|
| `axle-guide-findery` | **locating anything**: code, a doc page, a ledger entry, a test, an error text — and running a large research as many varied parallel queries |
| `axle-guide-mcp` | driving the compiler through its MCP tools — check, HIR, IR, `axle_why`, `axle_own`, `axle_matrix`, fixtures — and knowing when it answers from a stale binary |
| `axle-guide-feature` | adding a language construct, an HIR variant, a pass, a diagnostic or a runtime builtin — the twelve-step order and the spec to write first |
| `axle-guide-frontend` | a syntax change, a parse error with a bad span, a new AST field or its formatter/LSP arms |
| `axle-guide-optimize` | making one program faster — measure, read the IR, find the missing fact in sema |
| `axle-guide-perf-hunt` | a **sweep** for pessimisations — the `-O0`/`-O2` comparison method and the seven-section OPT report |
| `axle-guide-memory` | a leak, a double-free, a wrong tier, or a new construct that needs one decided |
| `axle-guide-code` | starting any implementation task — the working laws, the mutation discipline, what "done" means |
| `axle-guide-clean-code` | writing or reviewing the code itself — comments, naming, imports, file shape, errors |
| `axle-guide-layers` | a new crate, a dependency edge, or a `use` that looks like it climbs |
| `axle-guide-kernel` | a **consolidation** pass — move mechanism into the kernels, make the HIR rich, draw the architecture |
| `axle-guide-bug-hunt` | a **sweep** for crashes, memory corruption and miscompiles — mindset, checklist, fix discipline, reports, parallel agents |
| `axle-guide-build` | a build, link, test or release step fails; or before quoting what ships |
| `axle-guide-debug` | something is wrong and no stage is named — bisect the pipeline with the `--emit` dumps, then ask the compiler why |
| `axle-guide-tests` | proving a change — which suite holds which contract, a sample versus a gate, and the definition of done |
| `axle-guide-diagnostic` | adding, changing or retiring an E0xxx — the factory, the span, the sample and the catalogue row |
| `axle-guide-stdlib` | changing what a *user* can call — the `.axle` surface, its native half, the prelude and the metadata |
| `axle-guide-ecosystem` | the tool rather than the language — the CLI, `axle.toml`, projects, ports, fmt, profile, the editor server |
| `axle-guide-docs` | the documentation duty of a change, a `doccheck` finding, or a ledger entry to add or close |
| `axle-guide-doc-writer` | the reflex itself — the page read before its area is touched, written in the same commit, and how to write one |
| `axle-guide-roadmap` | choosing work from the ledger, recording a finding not fixed now, closing an entry by deleting it |
| `axle-guide-commit` | turning a branch into readable history — the commit plan, the split, the branch order, verifying each commit alone |

## `axle-region-*` — one home page per region

A region page is the entry point for any work in that part of the code. It states what the
region **owns** and its **contract**, the pages and maps that hold its knowledge and the order
to load them in, the facts that are true there and cost a bug when forgotten, and four standing
**missions** (correctness, performance, consolidation, proof). It never copies the ledger: it
names the zones whose rows in the ledger's index tables belong to the region.

| Skill | Region | Hunt map | Perf map |
|---|---|---|---|
| `axle-region-frontend` | lexer, parser, AST | `axle-hunt-frontend` | compile time only |
| `axle-region-hir` | the HIR, shared vocabulary, shared facts | `axle-hunt-hir` | `axle-perf-sema` |
| `axle-region-kernels` | the kernels and their engines | `axle-hunt-kernels` | compile time only |
| `axle-region-sema-lowering` | AST to HIR, checks, diagnostics | `axle-hunt-sema-lowering` | `axle-perf-sema` |
| `axle-region-sema-analyses` | the facts stamped for codegen | `axle-hunt-sema-analyses` | `axle-perf-sema` |
| `axle-region-sema-passes` | the rewrites, memory management included | `axle-hunt-sema-passes` | `axle-perf-sema` |
| `axle-region-codegen` | HIR to LLVM, emission, link | `axle-hunt-codegen` | `axle-perf-codegen` |
| `axle-region-runtime` | the runtime archives | `axle-hunt-runtime` | `axle-perf-runtime` |
| `axle-region-stdlib` | the `.axle` surface and its native half | `axle-hunt-stdlib` | `axle-perf-runtime` |
| `axle-region-tools` | CLI, project, fmt, LSP, bench, gates | `axle-hunt-tools` | compile time only |

## `axle-hunt-*` — bug-hunt maps, one per region

Load `axle-guide-bug-hunt` first (the mindset, the checklist, the report format), then the
region's map. Each map gives the region's folders, the docs to read, the **relations
discovered between parts**, how a bug is born there, census greps, tests to grow and the
audit-report names.

| Skill | Region |
|---|---|
| `axle-hunt-frontend` | `axle_lexer`, `axle_parser` |
| `axle-hunt-hir` | `axle_hir_core`, `axle_hir`, `axle_ast`, `axle_common`, `axle_diagnostics`, `axle_sema_facts` |
| `axle-hunt-kernels` | `axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`, `axle_codegen_llvm_kernel` |
| `axle-hunt-sema-lowering` | `hir_builder`, `hir_checks`, `error/`, `assignability/` |
| `axle-hunt-sema-analyses` | `hir_analyses/` |
| `axle-hunt-sema-passes` | `hir_passes/` |
| `axle-hunt-codegen` | `axle_codegen` |
| `axle-hunt-runtime` | `axle_runtime`, `axle_reactor`, `axle_tls` |
| `axle-hunt-stdlib` | `axle_stdlib`, its macros and drift check |
| `axle-hunt-tools` | the CLI, project, fmt, LSP, MCP, bench and dev crates |

## `axle-perf-*` — performance maps, one per layer

Load `axle-guide-perf-hunt` first, then the layer's map.

| Skill | Layer |
|---|---|
| `axle-perf-sema` | missing facts and HIR passes |
| `axle-perf-codegen` | what LLVM is told, and the shapes it cannot optimise |
| `axle-perf-runtime` | runtime and stdlib hot paths |

## Writing or changing a skill

- **Description**: one paragraph, *what it covers* then *"Use when …"*. It is what the matcher sees on every turn: name the nouns a request would contain (the tool, the crate, the error, the symptom).
- **Body**: where to look first (`@path` links the doccheck-style gate resolves), the relations that are not obvious from the code, the procedure, the traps, the tests that prove the work, and what to do next. No design content copied from a page.
- **A router that names more than a screen of pages opens on a question table** (*Start from the question*): one row per question or symptom, in the words of someone who does not know the page exists yet, then the one or two pages that answer it.
- **Every page of an area is named by its router.** A page added under `docs/internal/` gets its line in the same commit: a page no skill names is a page nobody opens.
- Every `@path` must exist. Check with a link pass before committing; a skill that points at a deleted page is a wrong claim held with confidence.
- No dates, counts that rot, or measured figures; no process-document pointers into code.
