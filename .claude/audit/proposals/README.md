# `proposals/` — what is proposed and not built

> Last review: 2026-11-29

A plan here is **precise enough to be executed** without reopening the design. An idea that is not yet
there lives in the ledger (`.claude/roadmap/`). A plan that has been decided not to be done, or to be
done in a way that will not be reopened, lives in [`../decisions/`](../decisions/README.md).

**The status is at the top of each plan, and it is the first line to read.** None of these is built in
full, and several have seen part of their object closed by another route — a plan that ignores this has
the existing thing rebuilt.

Each subject has its folder, and each folder its `README.md`: what it contains, in which order to read
it, and the question that must be settled before taking it up again.

## By subject

| Folder | Subject | Plans | Closest to being executed |
|---|---|---|---|
| [`resource-audit/`](resource-audit/README.md) | **audit the memory and CPU of a program**, by analysis and by execution, readable by an agent | a campaign of six sheets | P0: the measurement defects (§492–§494 in the ledger; §489–§491 and §495 are no longer listed) |
| [`agent-tooling/`](agent-tooling/README.md) | what gives an agent a queryable compiler: MCP server, analysis subcommands, project intelligence | three overlapping specs | the deterministic fingerprint (A2) |
| [`editor-lsp/`](editor-lsp/README.md) | the editor: memory-tier hover, inlay hints | one prepared plan | **the whole plan** — the closest to execution in the tree |
| [`build-and-testing/`](build-and-testing/README.md) | build faster, test harder: fine incremental build, structured fuzzing | two plans | the typed generators of the fuzzing |
| [`codegen/`](codegen/README.md) | `axle_codegen`: consolidation leftovers, trait dispatch | four plans | the two local fixes of `coverage-gap-hardening` |
| [`memory/`](memory/README.md) | collections of owned elements | three plans | — |
| [`concurrency/`](concurrency/README.md) | tasks, `Thread`, `Chan<T>`, cancellation | two plans | the abandon door of `Thread` |
| [`language/`](language/README.md) | the surface the user writes: syntax proposals, inline IR block | three plans | — |
| [`types-and-contracts/`](types-and-contracts/README.md) | bounds in types, `@requires` / `@ensures` contracts, multidimensional iteration | two plans that overlap | — |
| [`annotations/`](annotations/README.md) | the unified annotation engine (`axle_attr`) | a campaign of six reports | — |
| [`sema-analyses/`](sema-analyses/README.md) | the deciders of the sema analyses: who writes the caller's memory, the serialised HIR format | one plan | **the whole plan**, in progress |

## By question

| I want to… | Read |
|---|---|
| know where a program's RAM / CPU goes | [`resource-audit/`](resource-audit/README.md) |
| expose an analysis capability to an agent (and not build it twice) | [`agent-tooling/`](agent-tooling/README.md), then its README for the arbitration |
| show the tier of an allocation in the editor | [`editor-lsp/LSP_MEMORY_HOVER_prepared.md`](editor-lsp/LSP_MEMORY_HOVER_prepared.md) |
| understand why `ArrayList<Foo>` refuses a `Foo` by value | [`memory/owned-collections.md`](memory/owned-collections.md) |
| add `@requires` / a bounded type | [`types-and-contracts/`](types-and-contracts/README.md) |
| touch trait dispatch or the unwind chain | [`codegen/`](codegen/README.md) |
| add a language annotation | [`annotations/`](annotations/README.md) (the kernel engine `axle_sema_kernel::annotation` exists; the `axle_attr` crate of the plan does not) |
| speed up compilation after an edit | [`build-and-testing/INCREMENTAL_BUILD_18_05_2026.md`](build-and-testing/INCREMENTAL_BUILD_18_05_2026.md) |

## The two arbitrations that precede whole subjects

**`agent-tooling/`.** Three documents describe the same ambition (an agent that queries the compiler) and
**nobody has decided** which capability is a subcommand of `axle` and which is an MCP tool. The repository
already serves agents through an MCP server, and the CLI spec proposes the same capabilities as
subcommands. One capability is not built twice. It is a product decision, not a design one; it belongs in
[`../decisions/`](../decisions/README.md) the day it is taken. The detail and the map of overlaps are in
[`agent-tooling/README.md`](agent-tooling/README.md).

**`annotations/`.** What justifies the engine is what it unblocks (reflection, ORM), and that is a language
decision. Without it, one builds an engine for a single passenger: the current annotations work, badly,
but they work.

## How to file a new plan

1. **Does a subject exist?** The plan enters its folder; its README gains a line.
2. **No subject fits?** A new folder, named in English for what it *proposes* (`resource-audit`, not
   `profiling-stuff`), with a `README.md` that gives the thesis, the status and the reading order. A folder
   of a single plan is legitimate as long as it has a README.
3. **The plan becomes code**: its sheet disappears when the last of its findings is delivered or moved to
   the ledger. A residue that would live only in a deleted sheet would be a lost residue.
4. **A file name** says the question it treats, not its date. The dated plans in their name
   (`…_18_05_2026`) predate this rule and keep their name as long as links cite them.
