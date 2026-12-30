# Doc integrity — what keeps this tree true

**What this page covers.** The three parts of the apparatus that keeps
`docs/internal/` true: the **duty** (CONV-035), the **gate** (`axle_doccheck`,
with the closed set each of its checks decides against) and the **measurement**
(mesh and coverage).

`docs/internal/` is the design source of truth, which is a claim, not a
property. A page is believed the way a compiler's own comments are believed —
harder, in fact, because a reader opens the page instead of the source
precisely when they do not yet know the source. So the tree carries the same
apparatus the code does: a duty, a gate, and a measurement.

The apparatus reaches the comments too. A `//!` block makes the same kind of
citation a page does, and it rots for the same reasons, so `axle_doccheck`
reads every Rust file's comments as one more page — with everything that is
not a comment blanked, so a path spelled in a string literal is data rather
than a claim.

## The duty — CONV-035

Three obligations, one rule:

1. **Read first.** Before touching an area, open its `README.md` then the
   targeted sub-page. A page that contradicts the code is a bug in one of
   them — settle which, and fix that one.
2. **Update with the behaviour**, in the same commit. The page is timeless
   (CONV-031): it states what *is*, never how it got there.
3. **Move `docs/` and the CHANGELOG too** when the change is visible from the
   language — syntax, stdlib surface, a CLI flag, a diagnostic a user reads.

The ledger under `.claude/roadmap/` runs the other way and is not covered:
fixing something it lists **deletes** the entry.

## The gate — `axle_doccheck`

[`crates/7-dev/axle_doccheck/`](/crates/7-dev/axle_doccheck/README.md)
checks, on every `cargo test --workspace`, the markdown of these sources:

- the two documentation trees `docs/internal` and `docs/public`;
- the rules file `.claude/rules`;
- the routers `.claude/skills` and `.claude/agents`;
- the per-crate markdown under `crates/`;
- the four top-level pages `README.md`, `CLAUDE.md`, `ARCHITECTURE.md` and `CONTRIBUTING.md`.

Rust comments join the same corpus.

```text
roots: docs/internal, docs/public, .claude/{rules, skills, agents}, crates, four top-level pages
  │  corpus::load_root          rust_comments (every .rs comment)
  ▼
Scan::load ─── drop pages git does not track (untracked.rs)
  │
  ├──► Universe, ModuleTree, Exceptions (tools/doccheck.toml)
  ▼
checks: link, anchor, section, line-ref, path, symbol, module path, inventory
  │
  ▼
Report: findings not allowed; a stale exception fails the run
```

A run also fails when it proved nothing (no page scanned, no reference checked,
or an unpopulated universe or module tree): a clean report over nothing read is not a clean
tree (`Report::is_clean`).

The roots outside the two documentation trees (the rules file, the routers, the
crate markdown, the top-level pages) are there for a reason those trees do not
need: **nothing has to agree with them.** A page inside `docs/internal` is
cross-referenced by its siblings, so a claim that drifts tends to contradict one
of them.

[`CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md) is contradicted by nobody; a
skill or an agent file names the folders a region owns and is read instead of
the tree; a crate README is the only page about its crate; and the top-level
pages are what a reader consults *before* anything else, so a wrong path there
is followed rather than checked.

Each is a place where a name that names nothing survives indefinitely, and a
reader who trusts it goes looking for a script that was never written.

| Check | The claim it decides | The closed set that decides it |
|---|---|---|
| `dead-link` | the link lands | the files a checkout has |
| `climbing-link` | a link leaving its page's top-level tree is written from the repository root (`/crates/…`), not through a `..` chain | the first path component of the page and of the target |
| `dead-anchor` | `page.md#heading` exists | the target page's headings |
| `dead-section` | `§"Title"` names a section | the headings and bold lead-ins of the linked pages and of the page itself |
| `dead-line-ref` | `file.rs:120` has 120 lines | the file's length |
| `dead-path` | a backticked path exists; a brace list `src/{a, b}` names each | the roots `crates/ tools/ tests/ docs/ web/ .claude/ .github/` |
| `unknown-symbol` | a name exists | `E0xxx` (`crates/2-sema/axle_sema_core/src/error/code.rs`), `CONV-XXX`, a `.sh` under `tools/` or `crates/`, `HirExprKind::` / `HirStmtKind::` variants |
| `unknown-module-path` | a Rust path into the workspace leads somewhere | every crate's module tree and the names each module defines |
| `stale-inventory` | a `tree.md` describes the tree it counts | the files under the directories the page's registry declares |

**A generated inventory is a claim too.**

An area's `tree.md` lists every file of the directories it inventories with its
line count — production lines for a Rust tree, raw lines for the `.axle` surface
— which is a reference that rots exactly as a link does — a file added, a body
grown, and the row is wrong while reading as fresh.

`stale-inventory` walks the tree and fails on a block too many, one too few, a
diverging row or a wrong row count. It is the one check that also writes:
`cargo run -p axle_doccheck -- --write` regenerates the blocks from the tree,
which is how a page is created and how a drifted one is repaired.

The registry of pages and directories lives in
`crates/7-dev/axle_doccheck/src/checks/inventory.rs`.

**A `§"…"` reference is a link nobody follows.** The corpus cross-references a
*section* in running prose —
`[destructors.md](../memory/runtime/destructors.md) §"Arena objects"` — where a
markdown link would name the same page but not the passage.

Nothing renders the section name and no reader clicks it, so it rots exactly as
a link does and stays broken longer.

The page it points at is read from the paragraph holding it: every page that
paragraph links to, plus the page the reference sits on, since a page indexing
its own sections writes the reference with no link beside it.

What counts as a section is a heading or a bold lead-in opening a paragraph
([`crates/7-dev/axle_doccheck/src/corpus.rs`](/crates/7-dev/axle_doccheck/src/corpus.rs)),
and a reference resolves when a candidate's section *starts with* it: the corpus
quotes the head of a title and drops the tail.

**"Exists" means in a checkout, not on this disk.** A path git does not track
counts as absent even when the file is there, and a page in an untracked file is
not scanned (`crates/7-dev/axle_doccheck/src/untracked.rs`).

Generated output — `axle_doc`'s reference JSON under `web/`, a build's `target/`
— is present after a local build and missing from a CI checkout; so are a
contributor's own untracked programs under `examples/`, and the files of a
submodule CI does not initialise.

A reference to any of them resolved here and failed there, and the run a
contributor saw green was a statement about their machine. Asking git makes the
two runs the same run. A new file resolves once it is in the index: `git add` it
before the run, as the commit will.

A run where `git` cannot be started is not clean: it would have fallen back to
this disk without saying so, and the report says `GIT NOT RUN` and fails
`Report::is_clean`.

A reference to generated output is not allowlisted either — the page names what
is in the repository (the generator, the ignore rule) and describes the output
rather than citing it as a path.


**Every check decides against a closed set, and nothing else is checked.** A
backticked Rust function name belongs to an open set, and most of the tree's
backticked spans are ordinary English prose; a scanner that verified them
would drown the real findings, and a gate that cries wolf gets a `|| true`
appended within the month. The silence of this one means something because it
refuses to guess.

**A path into the module tree is closed too.** A bare function name is an open
set; `hir_builder::annotation::read` is not.

The modules of every workspace crate, and the names each defines, are enumerable
from the sources (`crates/7-dev/axle_doccheck/src/modules.rs`, read with `syn`
the way rustc reads them: `mod x;`, `#[path]`, inline modules, the items, the
`impl` members, what a `pub use` re-exports).

So a backticked path whose head is a workspace crate, or a module that exists
somewhere in the tree, is walked: every leading segment must be a module nested
in the previous one, and the first that is not must be a name that module
defines. Past that name the path leaves the closed set and is not judged.

A segment ending in `_` names a family (`labels::LL_VEC_`) and stands on the
prefix. A build script has no path of its own, so its modules are named by their
directory, as pages write them: `axle_stdlib::build_modules::metadata`.

Its silences are chosen the same way, towards saying nothing false.

A head that belongs to another namespace spelled like a module here is no claim:
Rust's `std` modules (`mem::take`), a crate the workspace depends on, an Axle
stdlib module or the `target::` namespace a program reads (`text::parseI32`,
`target::os`), and the relative heads `self::`, `super::`, `crate::` — the last
because an Axle example in a comment writes `crate::config` too.

A module whose names cannot all be read — one that expands an item macro, or
re-exports a glob — is opaque, and a name ending the path is taken to exist in
it (a segment in the middle of a path is still a module the tree knows). A
placeholder is written `<class>::<method>`, which no head matches.

Two false-positive shapes shaped the implementation, and both are pinned by
fixtures:

- **Code is not prose.** Over raw page text, Axle's own array syntax reads as
  markdown: `i32[100](42)` and `i8[N](v)` become links to `42` and `v`. Such
  phantoms were the whole broken-link population of a tree with no real broken
  link. Fenced blocks and inline code spans are therefore blanked to spaces —
  blanked, not deleted, so byte offsets stay aligned and line numbers stay
  exact in both views.
- **A fragment is not a claim.** `__axle_shared_free` opens with two underscores
  and then spells a crate name exactly; `v.shuffle(i)` opens with four
  characters that spell a shell script exactly. Matching mid-word produced a
  flood of findings over a tree with no mistake in it.

  A token counts only when nothing word-like touches either edge — and this very
  paragraph is why the rule is worded that way rather than carved out per
  family: written as its own code span, a fragment *is* a claim, and the gate is
  right to say so.

  A hyphen is word-like for the same reason a letter is:
  `tools/scripts/build-libs.sh` ends in a tail that spells a watchdog exactly,
  and that tail names nothing. A `/` before such a tail means a path the page is
  citing, which `dead-path` verifies; a `-` means the token is half of a word,
  and half of a word claims nothing.

Exceptions live in [`tools/doccheck.toml`](/tools/doccheck.toml), one
entry per silenced finding, each carrying its `why`. **An entry that silences
nothing is reported as stale and fails the run** — without that, the file
becomes in six months the list nobody dares touch, which is how a guardian
dies quietly.

## The measurement — mesh and coverage

`cargo run -p axle_doccheck -- --full` adds two readings that do not fail the
run, because neither has a correct value that a machine can name. They are
review material.

**Mesh.** Pages unreachable from the index, orphans (nothing links to them),
dead ends (they link nowhere), depth, and the hubs. A tree with no broken link
can still be a bad tree: a page nobody can reach is invisible, and a page eight
hops out is unreachable in practice. The hubs matter for the opposite reason —
a wrong claim on the most-cited page propagates furthest, so that is where
review time buys the most.

**Coverage.** Which enumerable compiler entities — error codes, sema analyses
and transforms, HIR variants, crates, `tools/` scripts, stdlib modules — are named
nowhere in this tree. The bar is deliberately weak: *named somewhere*, not
*documented well*, because the strong reading is not mechanically decidable
and a number nobody trusts is worse than no number. A zero is unambiguous, and
is the only state worth acting on.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Mesh and coverage readings | Measured by `--full`, never gated; a zero is not enforced | A gate in `tools/watchdogs/` on `coverage` reaching zero missing |
| Backticked open-set names (plain function names) | Deliberately unchecked | None: only closed namespaces are decided |
| Opaque modules (item macros, glob re-exports) | A name ending the path is taken to exist | Expanding the reader in `modules.rs` |
| Generated output (the site's build directory, `target/`) | Absent from a CI checkout, so never cited | A generator that commits its output, if one is ever wanted |

Guard: `crates/7-dev/axle_doccheck/tests/fixtures.rs`, a rejected and an accepted shape for each check.

## See also

- [`watchdogs.md`](watchdogs.md) — the `tools/watchdogs/check_*.sh` suite, the
  same apparatus applied to the code.
- [`../../rules/CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md) — CONV-035 and
  CONV-036 in full.
- [`writing-docs.md`](writing-docs.md) — how a page is written; this page covers how it is kept true.
