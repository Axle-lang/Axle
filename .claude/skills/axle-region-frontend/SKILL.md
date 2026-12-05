---
name: axle-region-frontend
description: "Home page of the front-end region (`axle_lexer`, `axle_parser`, `axle_ast`): what it owns, the pages and maps that hold its knowledge, and its standing missions for correctness (no panic or hang on any input, exact spans, recovery that progresses), compile-time cost, consolidation (signposted errors, exhaustive AST visitor, formatter and LSP arms) and proof (a `compile_fail` sample per parse error, fuzzing). Load first when a bug, a slowdown or a clean-up lands in the lexer, the parser or the AST."
---

# Region: the front end

**Owns** `crates/1-frontend/` (`axle_lexer`, `axle_parser`) and `axle_ast`.

**Contract.** The parser decides **shape only**. Whatever the input, the exit is a `Program` plus every `ParseError`: never a panic, never a hang. Sema judges meaning.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-language` | the surface the parser must accept, page by page |
| `docs/internal/frontend/README.md`, `parse-errors.md` | recovery, speculation, bounded depth, signposted errors |
| `axle-hunt-frontend` | how a bug is born here, the census greps, the tests to grow |
| `axle-guide-frontend` | the procedure for a syntax change |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- Depth is bounded in every recursive production; a new one takes the same door.
- Speculation restores the cursor **and** discards the errors it recorded.
- A recovery loop consumes at least one token per turn.
- A word is contextual unless it has to be reserved; the keyword table is one list.
- A new AST node needs its visitor arm, its formatter arm and its LSP arm in the same change.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | No input panics or hangs the lexer or the parser. Every span covers exactly its construct, in bytes, with the UTF-16 conversion left to the diagnostics crate. Every refusal consumes what it refused. |
| **Performance** | Compile time only: no per-token allocation that a slice would avoid, no re-lexing on speculation, no quadratic recovery. |
| **Consolidation** | One message table for parse errors; a signposted error names the wrong word and the right one; the AST visitor stays exhaustive so a new node breaks every walker. |
| **Proof** | A `compile_fail` sample per parse error, the fuzz target over lex and parse, the formatter round-trip on the whole corpus. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `frontend`, `lexer`, `parser`, `ast`, `fmt`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| A cost question | `axle-guide-perf-hunt` for the method; this region's cost is compile time |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_lexer -p axle_parser` (through `guard`)
- `axle check file.axle`, `axle build file.axle --emit=ast`
- `axle fmt --check` on the samples a syntax change touches

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
