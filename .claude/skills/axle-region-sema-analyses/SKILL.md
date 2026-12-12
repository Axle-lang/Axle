---
name: axle-region-sema-analyses
description: "Home page of the sema analyses region (`hir_analyses`: bounds and value range, relational, effects, layout, dispatch, loops, memory routing, thread locality): the facts stamped for codegen and LLVM. Standing missions: every stamp proved under wrapping arithmetic, aliasing and dynamic types; missing premises found through the decision journal; analyses riding the kernel engines with a declared tier; a unit test, a real sample and an IR guard per fact. Load first when an optimisation fires wrongly or does not fire, or a new fact is designed."
---

# Region: the sema analyses

**Owns** `crates/2-sema/axle_sema_passes/src/hir_analyses/` and the facts they read in `axle_sema_facts`.

**Contract.** An analysis changes nothing: it **promises** something a later reader acts on. The bug is always the promise. State which way the default runs: what the conservative answer protects against and what it opens.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-sema` → `analyses/` (and `analyses/effects/`) | one page per fact family |
| `axle-hunt-sema-analyses` | unsound promises, shared deposits, defaults |
| `axle-perf-sema` | the missing-fact shapes worth probing |
| `axle-guide-optimize` | one benchmark, from the number to the missing fact |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- A declared type is not the object: a value typed by a trait or a base class may be any implementer or subclass, with fields the declared type does not show (`thread_locality::seed::DynamicTypes`).
- Integer arithmetic wraps: a monotone local can reach any value.
- `Borrowed` is not read-only: a borrowed parameter may be written through.
- An `Optimise` pass can be left out with no change to diagnostics or behaviour; anything read by mandatory work is `Lower`.
- A refusal is recorded with its blocker, so the journal says which premise would buy the most.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | Each stamp is proved, not usually true. Unresolved always falls to the safe side, and the safe side is named in the code. |
| **Performance** | Find the refusals with `--emit=decisions` or `axle_why`, group them by blocker, establish the premise that unblocks the most, and ratchet the IR floor in the same change. |
| **Consolidation** | An analysis is a transfer function over a kernel engine, not its own loop. A fact two analyses derive is one fact with one owner. |
| **Proof** | A unit test on hand-built HIR, paired with a real front-end sample, and an IR test with a twin the guard must reject. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `sema · analyses`, `bounds`, `effects`, `layout`, `dispatch`, `thread_locality`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| One slow program | `axle-guide-optimize`, then `axle-perf-sema` |
| A sweep for pessimisations | `axle-guide-perf-hunt`, then `axle-perf-sema` |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_sema_passes --lib <analysis>` for the unit tests, `cargo test -p axle_sema --test pipeline <analysis>` for the source-driven ones (through `guard`)
- `axle build file.axle -O 2 --emit=decisions`; MCP `axle_why`, `axle_matrix`
- `cargo test -p axle_cli --test integration bench_ir_floor`

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
