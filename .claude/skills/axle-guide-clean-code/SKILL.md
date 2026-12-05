---
name: axle-guide-clean-code
description: "How to write clean code in this repository — comments carry the why and never paraphrase the name, a rationale too long for a comment becomes a docs page, imports are grouped and the path stops where the name speaks, a file is one responsibility under 450 production lines, no panic family in production, errors are data with a real span, matches are exhaustive, and names say what the thing does in the reader's vocabulary. Load when a change is written rather than designed, or when reviewing style, comments, module size or naming."
---

# Axle — keeping it clean

The volume comes from the rules that ask for more: a `//!` per module, a doc per
`pub`, a real `Span` per error. This page is about where the volume must **not**
come from.

## Comments: the why, and only the why

- No WHAT. Keep the why, the how, and the references — those stay rich.
- Cut the paraphrase: the sentence that says again what the name or the signature already says, and the sentence that restates the previous one.
- **Put it where it belongs.** A rationale goes on the item — a `///` on the function, a `//!` on the module — never wedged into a body. A paragraph inside a function is a paragraph the reader steps over. More than two or three lines of why inside a body means the block wants a name: extract it, and the paragraph becomes the new function's doc.
- No temporal or process marker: no TODO/FIXME/WIP, no "for now", "no longer", "previously", "in this commit", no audit tag or sprint id.
- No pointer to a process document: no section number, no ledger path, no audit filename. Those files move and are deleted; the code outlives them. The invariant goes in the comment in its own words.
- No measured figure — no byte counts, timings or instruction tallies. State the mechanism and its direction. A magnitude that is part of the design (a threshold, an ABI offset, a documented limit) is not a measurement and stays.
- Everything else: `//!` per module naming its role and entry/exit invariants; a concrete `// SAFETY:` per `unsafe`; a doc comment per `pub` item.

## Names

A name says what the thing does in the language being compiled — not how a
dependency spells it, not an abbreviation the reader has to expand. `Signedness::Signed`
over a variant named for LLVM's token; `entry_slot` over `TgtSpc`. A name that
speaks earns its lines by removing a comment.

Every id is a newtype; every semantic flag is a two-variant enum, never a
positional `bool`; a group that travels together is a named struct, not a tuple.

## Imports and paths

Groups separated by a blank line: `std`; third-party crates; the vocabulary
crates the file reasons in; the kernel it assembles through, where there is one;
then `self` / `super` / `crate`. rustfmt sorts inside a group; the blank lines
are what it will not invent, and they are what the grouping is for.

One `use` per path prefix. And a path stops where the name starts speaking: a
type bare, a variant with its owner, a free function with its module — `mem::take`,
not `mem::take(vec, i)` written as `take`. Two cases override that table, both
the same judgement: a leaf several crates define keeps its separating segment,
and a module whose own name repeats the item's does not earn the qualifier twice.

## Shape of a file

- One responsibility per file, with a `//!` that names it. Folders follow the taxonomy of the compiled language (`mem/`, `loops/`, `exceptions/`), not the Rust type.
- 450 production lines maximum, tests excluded. Over the cap, split along the seam — never add an allowlist entry.
- `mod.rs` is wiring and re-exports only.
- Leave no shadow: no dead code kept in case, no half-applied rename, no comment describing behaviour the code lacks, no wildcard arm swallowing a variant. Genuinely unfinished work is a ledger entry with a repro, not a quiet gap.

## Errors

- Each phase returns its own typed error in a `Vec` with a real `Span`. No god-type, no `Box<dyn Error>` in a public API.
- Zero `unwrap()` in production; `.expect("…")` only when the message **is** the invariant that makes the panic unreachable.
- Zero `panic!` / `unreachable!` / `todo!` / `unimplemented!` in production — an impossible case is a propagated typed internal error.
- Diagnostic text lives in a factory, never inline at the site; a type is rendered through `pretty::pretty_type`, never `{:?}`.
- Exhaustive matches on HIR dispatch: adding a variant must break compilation.

## Routes

- @.claude/rules/CONVENTIONS.md — every rule above with its id, its rationale and its enforcement mechanism, plus the generic Rust hygiene section.
- @docs/internal/overview/doc-integrity.md — the mechanical half: what the doc gate checks, and why only closed namespaces are checked.
- @docs/internal/overview/watchdogs.md — which rule is a lint pass, which is a text gate, and why the split is not tidiness.
- @docs/internal/codegen/pipeline/dispatch.md — the dispatcher contract a new HIR variant must satisfy.
