# Skills — routers into `.claude/docs/`

A skill here holds **no design content**: it names the pages that answer a
question and says, in a line each, what they cover. The substance stays in
`.claude/docs/` and is never duplicated — there is nothing to keep in sync, and a
reorganisation of the docs tree is one edit per affected skill, not a copy job.

Two families, distinguished by name prefix:

- **`axle-docs-*`** — one per area of the design tree. "What does the memory model
  say?" → load `axle-docs-memory`, and every page of that area is one hop away.
- **`axle-guide-*`** — one per *task*. "I am adding a feature / going faster /
  debugging a free / writing the code" → load the guide, which routes to the
  doctrine pages, the relevant area routers, and the ledger.

## The discovery constraint — why the grouping is a name prefix

A skill is discovered **only** at `.claude/skills/<name>/SKILL.md`, one level
deep. A nested directory (`.claude/skills/memory/tiers/SKILL.md`) is never
loaded, and a skill file at any other depth is invisible. Grouping therefore
lives in the **name**, not in the folder tree: `axle-docs-…` and `axle-guide-…`
are the two folders, spelled. A skill added mid-session is picked up on the
next turn — no restart.

## `axle-docs-*` — the area routers

| Skill | Routes into |
|---|---|
| `axle-docs-overview` | `overview/`, `north-star.md`, the doc index — pipeline, crate layout, L0 kernels, doc integrity, watchdogs |
| `axle-docs-language` | `language.md` + `language/` — the user-facing surface |
| `axle-docs-memory` | `memory/` — tiers, ownership, allocators, destructors |
| `axle-docs-sema` | `sema/` — pipeline, lowering, stamps, analyses, transforms, checks, typing |
| `axle-docs-codegen` | `codegen/` — lowering, LLVM annotations, types, runtime interface, binary emission |
| `axle-docs-concurrency` | `concurrency/` — threads, async, handle space, IO reactor, join-all |
| `axle-docs-errors` | `errors/` — diagnostic rules and the E0xxx catalogue |
| `axle-docs-stdlib` | `stdlib/` — per-module `std/*` specs and the surface convention |
| `axle-docs-runtime` | `runtime/` — the preloaded `.axle` modules and `libaxle_runtime.a` |
| `axle-docs-simd` | `simd/` — vector types, builtins, vectorisation, CPU dispatch |
| `axle-docs-gpu` | `gpu/` — SPEC ONLY design pages |
| `axle-docs-lsp` | `lsp/` — capabilities, tokens, completion, hover, project model |
| `axle-docs-fmt` | `fmt/` — the formatter |
| `axle-docs-conventions` | `CONVENTIONS.md`, `watchdogs.md`, the ledger — how to write code here |

## `axle-guide-*` — the task routers

| Skill | Load when |
|---|---|
| `axle-guide-feature` | adding a language construct, an HIR variant, a pass, a diagnostic or a runtime builtin — the twelve-step order and the spec to write first |
| `axle-guide-optimize` | making a program faster — measure, read the IR, find the missing fact in sema |
| `axle-guide-memory` | a leak, a double-free, a wrong tier, or a new construct that needs one decided |
| `axle-guide-code` | starting any implementation task — the working laws, the mutation discipline, what "done" means |
| `axle-guide-clean-code` | writing or reviewing the code itself — comments, naming, imports, file shape, errors |
| `axle-guide-layers` | a new crate, a dependency edge, or a `use` that looks like it climbs |
| `axle-guide-build` | a build, link, test or release step fails; or before quoting what ships |
| `axle-guide-debug` | something is wrong and no stage is named — bisect the pipeline with the `--emit` dumps, then ask the compiler why |
| `axle-guide-tests` | proving a change — which suite holds which contract, a sample versus a gate, and the definition of done |
| `axle-guide-diagnostic` | adding, changing or retiring an E0xxx — the factory, the span, the sample and the catalogue row |
| `axle-guide-stdlib` | changing what a *user* can call — the `.axle` surface, its native half, the prelude and the metadata |
| `axle-guide-ecosystem` | the tool rather than the language — the CLI, `axle.toml`, projects, ports, fmt, the editor server |
| `axle-guide-docs` | the documentation duty of a change, a `doccheck` finding, or a ledger entry to add or close |
| `axle-guide-doc-writer` | the reflex itself — the page read before its area is touched, the page written in the same commit, what a page must be to survive, and how to write one |
| `axle-guide-commit` | turning a branch into readable history — the commit plan, the split, the branch order, verifying each commit alone |

Rule of thumb: when a task lands in an area, load that area's router first — it
is the cheapest way to reach the pages that answer *why* a mechanism is the way
it is, which is the half the Rust source cannot give back. When the task is a
*job* rather than a *subject*, load the guide.
