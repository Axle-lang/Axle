# `axle_doccheck` — the watchdog for every written reference

A written reference is a claim that rots: a page cites a file and a line, the
file is split, and the citation now points past its end with nothing going red.
This is the gate that reads every such claim and asks whether it still lands.

**The roots and the code.** The markdown under `docs/internal/`, `docs/`,
`.claude/rules/`, `.claude/skills/`, `.claude/agents/` and `crates/` — the
per-crate READMEs — plus the four top-level pages, and the **comments** of
every Rust file under `crates/`. A
`//!` block cites the same things a page does: a repository path, a
`file.rs:120` line, an `E0xxx`, a script name. Retiring a gate or splitting a
file leaves those citations behind just as surely.

The roots outside the documentation trees are there for a reason those trees
do not need. A page inside `docs/internal/` is cross-referenced by its
siblings, so a drifting claim tends to contradict one of them; nothing has to
agree with `CONVENTIONS.md`, with a skill or an agent file, with a crate
README, or with the pages a reader consults before anything else.

Only the comments are read: everything outside one is blanked before the checks
run, so a gate name written as *test data* in a string literal is not a claim.
A rustdoc intra-doc link is left alone too, because `cargo doc` already
resolves it and warns on a broken one.

```bash
cargo run -p axle_doccheck             # the checks, non-zero exit if broken
cargo run -p axle_doccheck -- --full   # + mesh + coverage
cargo run -p axle_doccheck -- --json   # for CI
cargo run -p axle_doccheck -- --write  # regenerate the tree.md inventory blocks
```

## What it checks

| Check | Question | Closed domain that makes it decidable |
|---|---|---|
| `dead-link` | does the link land? | the file system |
| `climbing-link` | does a link that leaves its tree start at the repository root? | the first path component of the page and of the target |
| `dead-anchor` | does `page.md#heading` exist? | the headings of the target page |
| `dead-section` | does `§"Title"` name a section? | the headings and bold lead-ins of the linked pages, and of the page itself |
| `dead-line-ref` | does `file.rs:120` have 120 lines? | the file's length |
| `dead-path` | does this backticked path exist? | the roots `crates/ tools/ tests/ docs/ web/ .claude/ .github/` |
| `unknown-symbol` | does this name exist? | `E0xxx`, `CONV-XXX`, a `.sh` under `tools/` or `crates/`, `Hir*Kind::Variant` |
| `unknown-module-path` | does this Rust path lead somewhere? | every crate's module tree and the names each module defines |
| `stale-inventory` | does this `tree.md` describe the tree it counts? | the files under the `src/` directories the page's registry declares |

`stale-inventory` is the one check that also **writes**: `--write` regenerates
every registered page's `src/` blocks from the tree, which is how a page is
created and how a drifted one is repaired. The registry — which page
inventories which directories — is declared in
`src/checks/inventory.rs`, not read from a data file.

Plus two health readings, which **measure** without failing the run:

- `--mesh` — pages unreachable from the index, orphans, dead ends, depth, and
  the hubs (where an error propagates furthest).
- `--coverage` — how much of the compiler's enumerable entities (error codes,
  passes, HIR variants, crates, scripts, stdlib modules) is named somewhere
  in `docs/internal/`.

## The two design decisions

**Code is not prose.** The link scanner runs over the page *blanked* of its
code blocks and code spans. Over the raw text it reports the Axle expressions
`i32[100](42)` and `i8[N](v)` — two real lines of `docs/internal` — as links to
`42` and `v`. Those ten phantoms were the entire "broken links" population of a
tree that has none. Blanking rather than deleting preserves the offsets, so
line numbers stay exact in both views.

**Only closed domains are checked.** A name is verified only when the set of
names of its form is enumerable from the sources: the `E0xxx` codes come from
the catalogue, the watchdogs from the directory, the HIR variants from their
`enum`. A crate name is enumerable too, and yet it is not checked: its spelling
is not — the runtime's ABI family shares it, and the memory pages write
`axle_shared_free` for the exported symbol `__axle_shared_free`. A crate is
verified through the paths that name it (`crates/2-sema/axle_sema/`), which is
the stronger claim anyway. A backticked Rust function, on the other hand,
belongs to an open set — and 87% of the repository's backticked spans are
ordinary English prose. A scanner that checked those would produce noise enough
that the gate would end up suffixed with `|| true`. This tool's silence means
something because it refuses to guess.

**A path into the module tree is closed.** `hir_builder::annotation::read` is
checkable where `read` alone is not: the modules of every workspace crate and
the names each defines are enumerable (`src/modules.rs`, read with `syn`). A
backticked path whose head is a workspace crate or module is walked to its
first item (`unknown-module-path`); a head that belongs to std, a dependency,
the Axle source language or a relative path is left alone, and so is a module
whose names come from a macro. See `docs/internal/overview/doc-integrity.md`.

## The exceptions

`tools/doccheck.toml`. One entry per silenced finding, each with its `why` —
and an entry that no longer silences anything is reported **stale** and fails
the run. Without that last point, the exception file becomes within six months
the list nobody dares touch, which is how a guardian dies.

## The guards

`tests/fixtures.rs` runs each check over a tree it **must reject** and one it
**must accept**. A gate never seen to fail is not a gate: this repository's
raw-builder gate reported OK over every violation, because rustfmt had split
the chains it grepped for. The fixtures are what distinguishes "this check found nothing" from "this check
looks for nothing".
