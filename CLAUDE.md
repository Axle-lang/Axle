# CLAUDE.md

Guidance for Claude Code when working in this repository. This file is the
**orientation map**; the substance lives in three canonical files:

| Question | Canonical source |
|---|---|
| How is the compiler structured? (pipeline, 39 crates, L0–L4, R-01…R-09) | [ARCHITECTURE.md](ARCHITECTURE.md) |
| How do I write the code? (CONV-001…044, Rust hygiene G-1…G-7) | [.claude/rules/CONVENTIONS.md](.claude/rules/CONVENTIONS.md) |
| How do I get to a green PR? (prerequisites, definition of done) | [CONTRIBUTING.md](CONTRIBUTING.md) |

**The loop of every task**, in order — each step is developed in the section named:

| # | Step | Where |
|---|---|---|
| 1 | Locate with `findery`, then read the area page before the code | §3 |
| 2 | Load the region's home page (`axle-region-<name>`): its contract, its landmines, its missions | §3 |
| 3 | Decide which side owns the fact (sema stamps, codegen reads) and whether the mechanism is a kernel engine | §1, rules 1 and 12 |
| 4 | Write the test first and see it red | §7 |
| 5 | Write the code, the page and the ledger change together | §1, rules 2 and 9 |
| 6 | One run through `guard`, then the definition of done | §1, rule 11 |
| 7 | Commit by subject: mechanism and guard in the message | `axle-guide-commit` |

---

## 0. What Axle is

**Axle** is a statically-typed language compiled to native code through LLVM,
with compiler-inferred memory management (no GC, no lifetime annotations). The
compiler is Rust, a strictly layered Cargo workspace.

**Specification-first repository**: designs are written before they are coded.
`docs/internal/` is the design SSOT, written so the compiler is understood from
the `.md` faster than from the `.rs`, and kept true in the same commit as the
behaviour.

---

## 1. NON-NEGOTIABLE RULES — keep them fresh

**Before every file edit and before declaring anything done, restate in your
reasoning the rules that bear on *this* change** — the ones it touches, in your
own words, not the whole list. A rule you have not recalled in the last few tool
calls is a rule you are about to break.

1. **Sema decides, codegen transcribes.** Every shape decision (stack or heap?
   loop unrollable? index non-negative? memset needed?) is stamped as a field on
   the HIR by an `axle_sema` pass. `axle_codegen` READS the field. It never
   re-derives it. If you are writing `match &x.kind`, `fn(&HirExpr) -> bool`, a
   `HirVisit` impl, or an `EmitState` map mirroring a `HirLocal` field inside
   codegen: stop, go stamp the fact in sema (CONV-001…004, 028).

2. **Docs first, docs in the same commit.** Before editing under
   `crates/<area>/`, read `docs/internal/<area>/README.md`, then the targeted
   sub-page. Any behaviour change updates that page IN THE SAME COMMIT — never
   in a follow-up. User-visible changes (syntax, stdlib surface, CLI flag,
   diagnostic text) also update `docs/public/` and `CHANGELOG.md` (CONV-035).

3. **Comments say WHY, nothing else — and stop there.**
   - No WHAT (`// increment the counter`).
   - Keep the why, the how and the references — those stay rich. Cut the
     paraphrase: the sentence that says again what the name or the signature
     already says, and the sentence that restates the previous one. A reason
     too long for a comment *is* a page under `docs/internal/` (CONV-029).
   - **Put it where it belongs, and keep it short there.** A rationale goes on
     the item as a doc comment, never wedged into a body: a paragraph inside a
     function is a paragraph the reader must step over to reach the code. More
     than two or three lines of *why* inside a body means the code wants a
     named function to carry them (CONV-029).
   - No temporal or process marker: TODO/FIXME/XXX/WIP, "for now", "no longer",
     "previously", "used to", "in this commit", "a future PR", audit tags,
     sprint ids (CONV-031).
   - No pointer to the process documents: never `§N`, "ledger", "audit",
     `.claude/roadmap/…` or `.claude/audit/…` in a code comment, a test, a
     test message or a sample. Those files move and get deleted as work lands;
     the code outlives them. The invariant goes in the comment in its own
     words, the reference goes in the commit message.
   - No measured figure: no byte counts, timings, symbol/instruction tallies.
     State the mechanism and its direction; the number goes in the ledger and
     the commit message. Design constants (thresholds, ABI offsets) stay (CONV-038).
   - Every module has a `//!` naming its role + entry/exit invariants; every
     `unsafe` has a concrete `// SAFETY:`; every `pub` item is documented (CONV-030).

4. **Errors are data, never panics.** No `unwrap()` / `panic!` / `unreachable!` /
   `todo!` / `unimplemented!` in production (tests are fine). No `Span::dummy()`
   outside tests. `.expect("…")` only when the message IS the invariant. Return
   the phase's typed error enum with a real `Span` (CONV-020…024).

5. **Exhaustive matches.** No `_ =>` arm on HIR dispatch or any hand-rolled
   statement walk. Adding a variant must break compilation (CONV-003).

6. **Names carry types, and names speak.** Every id is a newtype (`TypeId`,
   `LocalId`, …), never a bare `u32`; every semantic flag is a two-variant enum,
   never a positional `bool`; a group of values that travels together is a named
   struct, not a tuple (CONV-014…016). A name says what the thing does in the
   language being compiled, not how a dependency spells it, and never an
   abbreviation the reader has to expand — a name that speaks needs no comment
   under it (CONV-039).

7. **Single source of truth.** ABI symbols → `axle_common::abi`; LLVM labels →
   `axle_codegen_lowering::labels`; shared thresholds → `axle_common::limits`; diagnostic
   text → `error::msg::*` / `SemanticError::*`. No inline literal (CONV-005…009).

8. **Files ≤ 450 production lines, one responsibility each**, folders by
   language taxonomy (`mem/`, `loops/`, `exceptions/`), `mod.rs` = wiring only.
   Over the cap → split along the seam, not an allowlist entry (CONV-017…019).

9. **The ledger is a TODO list.** Fixing something `.claude/roadmap/` lists →
   DELETE the entry. Not "mark done", not a *Corrigé* paragraph. Fixing
   something it never listed → touch nothing. (Full rule in §5.)

10. **A test or gate must be seen red without the fix.** Green on broken code
    certifies the breakage. (Full doctrine in §7.)

11. **`cargo test` and `cargo build` run in the `guard` agent, never here.**
    Hand `@guard` the exact command; it returns the exit code and the lines that
    carry information, and nothing else. The suite's scrollback is paid for in
    the context that has to keep the design in mind, and a build log is the same
    trade one order smaller. `--list` and `--help` are reads, not runs, and stay.
    So does everything outside those two commands — `cargo fmt`, `cargo clippy`,
    `cargo run`, a watchdog, a sample. The agent has no `Edit`: a run that comes
    back red comes back to be fixed, not adjusted away.

12. **A mechanism is written once, in a kernel.** A walk, a pairing, a scope
    stack, a fixpoint, a "which entries does this exit run" — anything a second
    site would have to get right again — is an engine in `axle_sema_kernel`, in
    `axle_codegen_kernel` when it names no LLVM value, or in
    `axle_codegen_llvm_kernel`, and sema and codegen only wire it. An engine is
    **total**: every input gets an answer or a refusal that is a value, a
    refusal changes nothing, and a verdict the caller could drop is
    `#[must_use]`. A door that only renames a call and answers the same thing
    is not an engine: a door must refuse something. Raw LLVM plumbing lives
    behind `axle_codegen_llvm_kernel`, never inline in a lowerer.
    ([`docs/internal/overview/kernels.md`](docs/internal/overview/kernels.md))

13. **Search before reading, and search widely.** `findery` first (many varied
    queries in one parallel batch: the identifier, the concept, the page, the
    test, the call sites, the diagnostic, the ledger), then `Read` the located
    lines, then `Grep` only to prove an absence. The index holds Rust, Markdown
    and TOML — not the `.axle` sources, which are found by path. A mechanism
    rebuilt beside the one that exists is what an unsearched tree costs.

`tools/hooks/before_done.sh` runs at the end of every turn that touched a `.rs`
(wired as a `Stop` hook in `.claude/settings.json`) and reports `cargo fmt` and
`axle_internal_lint`. It is advisory and never blocks — a hook a mid-refactor
tree cannot satisfy is a hook somebody removes. It replaces nothing below.

**Definition of done** — all green, or not finished:
```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace              # includes axle_doccheck + axle_internal_lint
for s in tools/watchdogs/check_*.sh; do bash "$s"; done
bash tools/watchdogs/test_watchdogs.sh
cargo test -p axle_cli --test integration       # compile-AND-run corpus
cargo test -p axle_cli --test integration -- --ignored   # the whole-corpus sweeps
```

Every `cargo test` and `cargo build` above runs in the **`guard`** agent — rule
11. Nothing enforces that but this sentence, so the routing is the session's to
hold, and an agent nothing routes to is an agent that does not exist.

---

## 2. Where things live

Workspace, pipeline and L0–L4 layering: **[ARCHITECTURE.md](ARCHITECTURE.md)**.
Around it:

```
crates/            39 workspace crates. Each has a README.
                   6-tools/ = shipped or linked by a shipped binary.
                   7-dev/   = contributor-only (doccheck, internal lint, doc
                   generator, MCP server, and the two nightly-only fuzz crates
                   `axle_fuzz` / `axle_fuzz_kernel`, which the workspace
                   excludes). Nothing in 7-dev/ is a dependency of anything in
                   6-tools/ — that line makes it a category.
tools/watchdogs/   CI watchdogs: one check_*.sh per invariant, fixtures/, lib/,
                   test_watchdogs.sh. What each holds:
                   docs/internal/overview/watchdogs.md.
tools/doccheck.toml  Doc-watchdog allowlist — one entry per silenced finding,
                   each justified; an entry that silences nothing fails the run.
tests/samples/     Ground truth for what compiles / fails
                   (compile_pass / compile_fail / pending_features).
examples/          Larger end-to-end demo programs (terminal games, a 3D torus).
docs/public/       User-facing docs source, rendered by the site under web/.
docs/internal/     Internal specs per area (overview, frontend, sema, codegen,
                   memory, concurrency, errors, runtime, stdlib, lsp, fmt, simd,
                   gpu) + language.md + north-star.md. The design SSOT; what a
                   user reads is `docs/public/`, never this.
web/               Marketing + docs sites (SvelteKit → Cloudflare Pages).
.claude/rules/     CONVENTIONS.md — the coding constitution.
.claude/skills/    How Claude Code is taught to work here: routers into
                   `docs/internal/` that carry no design content — they name
                   the pages that answer a question, say what each holds, and
                   give the procedure. Five families, by name prefix —
                   `axle-docs-*` one per area (and one for the public
                   `docs/public/`), `axle-guide-*` one per task (searching with
                   findery, driving the compiler through MCP, bug and
                   performance sweeps, kernel consolidation, the ledger),
                   `axle-region-*` one home page per code region (what it
                   owns, its knowledge, its standing missions for
                   correctness, performance, consolidation and proof),
                   `axle-hunt-*` one bug-hunt map per code region,
                   `axle-perf-*` one performance map per layer. Discovery is
                   one level deep, so the grouping lives in the name, and the
                   index is that folder's README. The docs stay the SSOT:
                   nothing to sync.
.claude/agents/    23 agents — 11 domain + 5 craft + 6 generalist, one file
                   each, in craft/ domain/ generalist/, plus the legacy
                   bug-hunter (routing in §8).
.claude/roadmap/   The ledger, by theme (bugs / features / perf / refactor /
                   tooling / docs / reference) + optimisations.md +
                   lsp-roadmap.md. Map: README.md.
.claude/audit/     Dated campaign snapshots, filed by theme, not history to
                   work from: an open finding belongs in the ledger, and a
                   finding that lives only in a fiche is a lost one. Holds the
                   argument a ledger entry cannot carry — why it is a risk,
                   which test closes it, what was tried and dropped. `reviews/`
                   → `decisions/` | `proposals/` | ledger is the path. Map:
                   README.md.
```

---

## 3. Docs first — how, concretely

Entry points by area:
- **Codegen**: `pipeline/dispatch.md` to add an HIR variant;
  `optimization/attrs-fn.md` for LLVM attributes.
- **Memory**: `tiers/overview.md` before any allocation question;
  `runtime/destructors.md` before any teardown question.
- **Sema**: `analyses/lowering-stamps.md` for what is already stamped.

The skills index the whole tree, and each family answers one question:

| The work is… | Load | It gives |
|---|---|---|
| in a **region** of the code (a bug, a slowdown, a clean-up) | `axle-region-<name>` | what the region owns, its contract, the pages and maps to read, what is true there, its standing missions, its ledger zones |
| a question about an **area**'s design | `axle-docs-<area>` | every page of the area and what it covers |
| a **job** (a feature, a diagnostic, a leak, a commit) | `axle-guide-<task>` | the procedure, the doctrine pages, the traps |
| a **sweep** | `axle-guide-bug-hunt` or `axle-guide-perf-hunt`, then one `axle-hunt-*` / `axle-perf-*` map per region | the method, the report format, the agent brief |

The large routers (`axle-docs-sema`, `-codegen`, `-memory`, `-runtime`) open on a
**Start from the question** table: find the row that reads like the task, open
its page, and follow that page's *See also* before opening a `.rs`.

To *locate* anything, start with `axle-guide-findery` (rule 13). To *ask the
compiler* — one function's HIR or IR, why a pass refused, what a body leaves
unreleased — use the MCP tools (`axle-guide-mcp`) instead of rereading a dump;
the server runs the **release** binary, so a debug build leaves it answering
with the old compiler.

Rules of reading:
1. Read the whole folder when the question spans it. Pages are short and
   cross-referenced; reading `tiers/arena.md` without `runtime/allocator-routing.md`
   is how a mechanism gets rebuilt beside the one that exists.
2. A page that contradicts the code is a bug in one of them. Settle which, fix
   that one. Never route around a doc silently. If the code is right, the page's
   claim was paid for by something — its removal is part of the change.
3. Intent in the docs outranks what the code appears to do. A field's name is
   not its contract; the page is. (`DropOwnedObject.class_id` read as "the class
   with a destructor" was in fact "the class of the object" — one meaning frees
   correctly, the other hands a recycler's block to `libc::free`.)
4. Leave it true. Same commit. A release ships code + `docs/internal/` + `docs/`
   + CHANGELOG together or it is incomplete.
5. Leave it readable. No wall of text: a paragraph is one idea and three
   sentences at most, with a blank line before the next. The rule comes first.
   Cases are a table, steps a numbered list, a flow a diagram in box characters
   (`┌─┐ │ ├──► ▼`, never `+--+` or `-->`), the guard on its own line. The
   full rules: [`docs/internal/overview/writing-docs.md`](docs/internal/overview/writing-docs.md),
   *It reads without effort*; the checklist: `axle-guide-doc-writer`.

The asymmetry is the whole argument: a page costs one paragraph to fix in the
commit that invalidated it, and costs every later reader a wrong conclusion held
with confidence. An absent page at least sends them to the source.

`cargo run -p axle_doccheck` is the mechanical half: every link, `#anchor`,
backticked repo path, `file.rs:120` citation and closed-namespace name
(`E0xxx`, `CONV-XXX`, a script name, a module path like `hir_builder::annotation::read`)
must resolve — in `docs/internal/`, `docs/public/`,
`CONVENTIONS.md`, the skills and the agents, the four top-level pages, the
per-crate READMEs **and every Rust comment**. A brace list is expanded:
`src/{a, b}` is two paths, each held. `--full` adds mesh + coverage. Runs with workspace tests and CI.
Design: [`docs/internal/overview/doc-integrity.md`](docs/internal/overview/doc-integrity.md).

Open work goes in `.claude/roadmap/README.md`, never in ad-hoc scratch docs.

---

## 4. Building and testing

Standard cargo workspace. Project-specific parts:

```bash
# LLVM 21 is required by inkwell (Windows: see docs/public/getting-started/build-windows.md)
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21          # Linux
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)  # macOS

# The four staticlibs are separate targets: nothing builds them for you.
cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor

# Compile-AND-RUN corpus — the anti-double-free tripwire
# (a double-free shows as a wrong exit code / SIGSEGV)
cargo test -p axle_cli --test integration
AXLE_SAMPLE_FILTER=<substring> cargo test -p axle_cli --test integration   # narrowed
# Three sweeps rebuild the whole corpus at several settings (codegen units,
# optimisation levels, the allocation counter). They are `#[ignore]`d so the
# corpus above stays quick; CI and the definition of done run them explicitly.
cargo test -p axle_cli --test integration -- --ignored

# Inspect any pipeline stage
cargo run -p axle_cli -- build file.axle \
  --emit={ast,hir,llvm,llvm-raw,bitcode,asm,object,header,binary}

# Benchmarks (crates/6-tools/axle_bench/README.md)
cargo run --release -p axle_cli -- bench tests/bench/collections/arraylist_intensive/arraylist_intensive.axle

# SHIPPED staticlibs — different build, different toolchain. tools/scripts/build-libs.sh
# carries the dated nightly + the -Zbuild-std recipe that recompiles std without
# its panic reporter. Plain `cargo build` produces dev archives that keep panic
# messages, so a locally built compiler links binaries an order of magnitude
# larger than what ships. Build with this before quoting a binary size.
tools/scripts/build-libs.sh
```

CI (`.github/workflows/ci.yml`) runs the definition-of-done suite (§1) on every
push/PR.

**Proving memory behaviour** — cheapest first:

| Question | Tool |
|---|---|
| Does this program release what it allocates? | `axle build file.axle -O 0 --alloc-stats -o p.exe`, then run it |
| Which body acquired storage and never decided its release? | `AXLE_OWNERSHIP_AUDIT=1 axle check file.axle` — the pass refuses such a body as an internal error |
| Does the whole corpus balance? | the `alloc_balanced` sweep (`-- --ignored`) |

Allocation balance is the **default**: every sample carrying `// EXPECTED_EXIT`
is built with the counter and held to as many releases as allocations. A sample
known to leak says so — `// ALLOC_UNBALANCED: <reason>`, one reason per family,
each family a ledger entry — under a ceiling that only goes down. A fix removes
the markers it made false and lowers the ceiling by as many; a marked sample
that balances fails the sweep.

**Gotchas** — stale or missing staticlibs are the usual clean-tree failure:
- `RuntimeLibNotFound` → the compiler passes **four** archives on every link line
  (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`) and refuses to run
  without any of them. `cargo test -p axle_cli` builds none of them: run the
  `cargo build -p …` line above first. `check_staticlib_set_is_complete.sh` holds
  every line that builds **or ships** the set to the whole set — a release that
  copies a subset compiles nothing.
- Tests green against behaviour you removed → an archive from before a toolchain
  bump. The four are separate targets; cargo calls each fresh for the toolchain
  that built it, so a partial rebuild leaves the others in place and a mixed set
  still links. `check_staticlib_toolchain_is_pinned.sh` reads the version out of
  the archives: ordinary profiles carry `rust-toolchain.toml`'s pin,
  `target/release-libs/` the nightly `tools/scripts/build-libs.sh` names.
- `axle_rt_*` link failures → stale runtime staticlib: `cargo build -p axle_runtime`.
- Phantom "undefined symbol" / "declare-only" after a stdlib edit → the CLI embeds
  the stdlib bitcode at build time: rebuild `-p axle_cli`, not just `-p axle_stdlib`.
- "Only one failure" → `cargo test` stops at the first failing crate and the
  later ones never ran: `--no-fail-fast` before trusting the count.
- The full suites are long and their verdict is unreliable on a loaded machine:
  measure the failing sample directly, and run a whole suite once, at the end.

---

## 5. The ledger and the CHANGELOG

**Ledger** (`.claude/roadmap/`) = open work, not history.

| You did this | Then |
|---|---|
| Fixed something the ledger lists | **Delete the entry.** |
| Fixed something the ledger never listed | **Touch nothing.** |
| Found something you are not fixing now | Add an entry, with a repro. The only way the ledger grows. |

A "fixed" entry left in place costs the next reader the whole file. What a fix
produces goes elsewhere: **CHANGELOG** = what a *user* needs to know;
**commit message** = mechanism + guard; **area doc** = design as it now stands.
An entry you add for a bug you are not fixing names the guard that would keep
it fixed (sample or test).

`§N.M` ids are **stable and global**: check `.claude/roadmap/README.md`'s table
before writing one. Reusing a live id silently merges two subjects.

**CHANGELOG** — a version bump in root `Cargo.toml` (drives the `v$VERSION` tag
and the release pipeline) lands with a matching `CHANGELOG.md` entry **and the
version badge in `README.md`** in the same change. Nothing derives that badge from the
manifest, so it is true only because the bump carries it. Written for people who *use* the language, Keep a Changelog headings:
- **Added** — new language / stdlib / tooling capabilities.
- **Breaking** — anything changing how existing sources compile or run, with the migration.
- **Changed** — behaviour or performance worth a user's attention (speedups with numbers).
- **Fixed** — correctness fixes that can change a program's behaviour.

Leave **out**: internal refactors, kernel plumbing, CI/test churn, benchmark
renames, test counts. They belong in no release text: the tag message is read by
users on GitHub too.

**Every release has a name**, written once in the changelog heading and derived
elsewhere. A minor (`0.N.0`) names its headline changes, a patch names the one
change that stands out or says `Minor fixes`. The name says what changed, in the
words a user would use; it weighs the breaking and the added, never a trivial
fix. [`releases.md`](docs/internal/overview/releases.md) holds the rule and the
message template; `tools/scripts/check-release-tag.sh` refuses a heading without
a name.

| Where | Form | Written by |
|---|---|---|
| `CHANGELOG.md` | `## [0.25.0] - 2026-12-14 — A new license, a JetBrains plugin and a round of security fixes` | the release author |
| The tag message, first line | `v0.25.0 — A new license, a JetBrains plugin and a round of security fixes` | the release author |
| The GitHub release title | `Axle v0.25.0 — A new license, a JetBrains plugin and a round of security fixes` | `.github/workflows/release.yml`, from the heading |
| The GitHub release text | the tag message after its first line, then the file list | `.github/workflows/release.yml`, from the tag |

The tag itself stays a bare `vX.Y.Z`, annotated: a tool parses it. The tag
message is plain language for a reader (what is new, breaking changes with their
migration, fixes by theme), not a commit log.

---

## 6. Write it clean

- **Import at the right level.** Never spell `crate::a::b::c::Thing(0)` at a call
  site. `use` at the top, the *shallowest* one that reaches it: `use super::{…}`
  inside a module family, crate-absolute `use crate::…` across families, never a
  `super::super::` chain. A type used only in `#[cfg(test)]` is imported *there*.
  Groups, blank-line separated: `std`, third-party crates (`inkwell`, …), the
  vocabulary crates a file reasons in (L0 `axle_common`, `axle_hir_core`, … then L1
  `axle_ast`, `axle_hir`, …), the sema
  crates (`axle_sema*`), the back-end crates (`axle_codegen*`, `axle_link`), then
  local — one `use` per module, one module per `use` (G-6).
  A path stops where the name starts speaking: a type bare, a variant with its
  owner, a free function with its module (`mem::take`) — G-7.
- **A function has a receiver.** Behaviour is a method on the type that owns the
  answer — `decl.generic_param_names()`, `exit_retention.locals_kept_by(result)` —
  not a free `fn helper(&value)` made up at the call site. The lowerers and
  dispatchers `fn lower(cg, node)` stay free: the node is their subject and `cg`
  is threaded context. So do stateless helpers with no subject value
  (CONV-011, CONV-012, CONV-041).
- **Build with named fields.** A struct is built as a literal —
  `AsyncFrameDrop { field: index, kind: AsyncDropKind::String }` — not through a
  positional `T::new(a, b, c)` that only fills fields. A constructor earns its
  place by enforcing an invariant or computing a field (CONV-042).
- **A field has a name.** No tuple struct read through `.0` (`self.0.iter()`): a
  wrapper's field says what it holds. Only id newtypes (`TypeId(u32)`) keep a
  positional field (CONV-043).
- **No magic number.** A literal other than `0`, `1` or a plain index is a named
  `const` whose doc says what it measures — a byte offset, a width, a tag, a
  count — and it lives beside the thing it describes (an ABI offset next to the
  struct, a label in `labels/`, a shared threshold in `axle_common::limits`). Assembly
  takes its offsets as `const` operands computed with `offset_of!`, never as
  digits in the string (CONV-044).
- **Let the code breathe, and let a `match` say it.** An exclusive choice is a
  `match`, not a chain of `else if`; a long expression is broken over lines with
  its steps named, not packed into one. Dense code hides the branch that was
  forgotten.
- **Bounds are checked where the value enters.** An index, a count, a depth or a
  size coming from the program being compiled is checked or saturated at the
  door that receives it, with the refusal a typed value (rule 4).
- **Split by responsibility** (rule 8). A file is one responsibility with a `//!`
  that names it. The cap is a symptom; mixed responsibilities are the defect.
- **Leave no shadow.** No dead code kept "in case", no half-applied rename, no
  comment describing behaviour the code lacks, no `_ =>` swallowing a variant.
  Genuinely unfinished → a ledger entry with a repro, not a quiet gap.
- **Readable at a glance.** The reader understands a function from one look,
  without guessing. A rewrite that is longer, more abstract or more generic than
  the code it replaces is not a clean-up: keep the plain version.
- **Lower as far down as it goes.** Work belongs in the lowerer (or the kernel
  engine under it) that owns the construct, not in a caller that prepares the
  lowerer's answer.
- **An exclusive choice is a `match`**, never an `if` chain, a nested `if let`
  or a flag test that hides the cases.
- **No flat folder.** Files sit in sub-folders named for a subject of the
  language (CONV-018); a folder that grows a dozen loose siblings is split.
- **Nothing too inline.** A body that carries a closure, a nested `match` and a
  loop at once gets a named function or method for each step; a call site stays
  a line or two (CONV-029, CONV-041).
- **A type, not a number.** A count, a range, a tier, a width or a mode is a
  struct or an enum with named fields and variants, never a bare integer, a
  `(lo, hi)` pair or a magic interval (CONV-014…016, CONV-044).

---

## 7. Doctrine: a green check is a claim, not a fact

Each rule was paid for by a real bug that a green gate, test or comment hid.

- **A gate never shown to fail is decoration.** Adding/editing
  `tools/watchdogs/check_*.sh` = adding a fixture it **must reject** and one it
  must accept under `tools/watchdogs/fixtures/<gate>/`, wired into
  `test_watchdogs.sh`. Write a grep gate against the *rustfmt-formatted* shape of
  what it forbids (the raw-builder gate passed over 68 violations because rustfmt
  split the chain across lines — that rule is now a lint pass).
- **A test must fail without the fix.** Break the code, watch it go red.
  (`fast_float_reduction`'s control half folded to `__axle_exit(0)` at `-O3`; both
  assertions held on an empty body.)
- **Hand-built HIR only proves agreement with your model of sema.** Pair it with a
  real front-end sample. (`ctor_init` tests built `stmts` while sema parks the
  last statement in `body.result`; a skip-memset optimisation was dead program-wide.)
- **Derive a fact from the property, never the spelling.** Ask "does the callee
  have a body? does the ABI take a handle?", not "how does the node read".
  (`arg_is_moved` branched on `HirCallTarget::Method` and leaked every http body.)
- **Say which way "conservative" runs.** A defaulting rule names the failure it
  protects against *and* the one it opens (`retains_arg`'s `None => true`: safe
  against double-free, anti-conservative for leaks).
- **A cache hit must leave the same trace as a miss.** When a memoised
  fact is program-wide and its projection is per scope (an instance cached for
  the merged program, its name bound per crate), registering the projection
  belongs to the lookup door, not to the code that produced the fact. A
  registration done only on a miss is silent until a second scope reads the hit.
  (A dependency's `Model<i32>` could not be named nested by its dependents.)
- **A justification that names a mechanism dies with it.** Removing a mechanism →
  grep for the comments that justified working around it.
- **A map keyed by `HirNodeId` couples you to every pass that rebuilds a node.** A
  re-materialised sub-tree hands the consumer an id the map never saw; a missed
  lookup reads exactly like a fact never proven; only an IR-text test notices.
  Run type-level changes against those guards even when they cannot plausibly
  reach codegen.
- **The guard that came back is not always the guard that left.** Count matches
  + site matches are two questions: ask *which function emitted the instruction*
  before asking why a fact was lost. (Re-typing `malloc<T>(n)` put back three
  `umul.with.overflow` — the teardown's, which had never had a ceiling to read.)

- **A declared type is not the object.** A value typed by a trait or a base
  class may be any declarer or subclass, with fields the declared type does
  not show. An analysis that reasons from the declared type alone misses what
  hides behind it. (A `Shared<T>` held by a class launched behind a trait was
  counted without atomics, and two threads freed it under each other.)
- **Two doors for one boundary diverge.** When a value meets a declared type at
  several places — a `let`, a store, a `return`, an argument — a rule added to
  one door and not the others is a miscompile in waiting. (A struct method's
  `self` passed back to its own method reached LLVM as an address where a value
  was declared: the slot door read through it, the argument door did not.)
- **A verdict nobody has to read is a verdict somebody drops.** A refusal
  returned as a value is only as good as the caller's obligation to look at it:
  mark it `#[must_use]`, or make the door consume it.
- **A claim nobody has to make is a claim nobody checks.** A property proved
  only for the samples that opt in is proved for the samples whose author
  thought of it. Invert the default: every case is held to the property, and
  the exception is the one that has to be written down, with a reason.
- **"Not found" by a tool that cannot see the thing is not absence.** A search
  index, a grep with the wrong glob, an agent's "does not exist": check the
  exact path before removing a citation. (Five valid sample citations were
  deleted from a page because the index does not hold `.axle` files.)

### Cross-cutting tripwires (full list: `reference.md` §14)
- `stdlib_metadata()` panics on a bad blob; a new serialisable HIR field needs a
  `CURRENT_SCHEMA_VERSION` bump (and its `METADATA_VERSIONS.md` entry), because the blob
  is positional bincode that `#[serde(default)]` cannot save.
- `axle_stdlib/build.rs` panics on any FFI-mangling divergence — the `.axle`
  surface and `native/*.rs` stay in lock-step.
- The LSP runs sema with `inline_trivial` off (`for_lsp()` preset); removing the
  toggle breaks hover on inlined identifiers.

---

## 8. Agent routing

23 agents under `.claude/agents/`, in three families plus one legacy. Invoke by
name (`@sema`, `@dev`, …). The `name:` field **is** the identity — the folder is
organisation, not addressing — and it must be unique across the whole tree: a
duplicate makes one of the two load silently, by read order. **One agent per
task.** Agents cannot call each other — an "escalate to @x" note is a hint for
*this* session. Every agent loads `CONVENTIONS.md` first and returns the same
eight-field report. Agents load at **startup**: after editing
`.claude/agents/`, restart the session.

**11 domain agents** (Sonnet) — the first question is *which area*, and the agent
that owns it reads that area's whole perimeter: `@front` (lexer, parser, fmt, LSP)
· `@sema` (HIR, `hir_passes`, `hir_checks`, the stamps) · `@memory` (tiers,
ownership, escape) · `@codegen` (dispatchers, lowerers, LLVM) · `@optim` (pass
tiers, what a missing stamp costs) · `@simd` · `@gpu` · `@concurrency` ·
`@exceptions` · `@runtime` (the four archives) · `@stdlib` (the `.axle` surface
and its native half).

**5 craft agents** — one reading surface each, none of which another agent opens:
`@arch` (the fact table: carrier, single writer, window, freeze, readers) ·
`@inquiry` (one symptom to its root cause, by reproduction) · `@counter-review`
(adversarial re-read of a *finished* change, in fresh context) · `@guard` (runs
one named command, reports it, adjusts nothing — every `cargo test` and `cargo
build` reaches the tree through it, rule 11) · `@doc` (the three doc surfaces
and the ledger). `arch`, `inquiry`, `counter-review` are Opus; `guard` and `doc`
Haiku.

**6 generalists** — the request arrived with no domain attached: `@dev`
(implement a plan) · `@debugger` (it crashes) · `@perf` (it's slow) · `@reviewer`
(re-read this diff) · `@planner` (spec it end to end) · `@coherence` (the layer
law). All Opus except `dev`, which is Sonnet because executing a handed plan is
what a smaller model does just as well. `@bug-hunter` is the legacy hand-launch
sweep, kept outside the families.

The protocol a session runs: scope → domain reconnaissance, in parallel → frozen
checklist → architecture sketch → plan → write on disjoint files → tests that
fail without the fix → **one** `cargo test` (a red loops back into the *same*
agent) → diff review against the checklist, counter-read in a fresh context.
Bash is withheld unless an agent's doctrine is to observe a run — `guard`,
`inquiry`, `debugger`, `perf`, `doc`, `coherence`; the rest conclude from reading
a diff or a page.

**Spawning is a cost, not a reflex.** No agent is launched that the user did not
ask for, beyond `guard`; a fan-out is requested, sized by the user, and kept
small. When one is requested:

- **Narrow lots.** One sub-folder, or two to five files or pages, per agent; the
  next lot is launched when the first returns. A small model given a whole
  region runs out of context and reports confidently on what it skimmed.
- **The brief carries the search protocol** (rule 13): a minimum of varied
  `findery` queries per file or page, in parallel batches, and a query log in
  the hand-back. An agent that is not told greps.
- **Writers do not run cargo and do not touch git.** No build, no test, no
  commit, no stash, no clean: the main loop runs one `guard` at the end and is
  the only git door.
- **An agent's report is a claim.** The main loop rereads every returned diff,
  restores what was wrongly removed, and runs `axle_doccheck` before committing.
  No citation is removed on an agent's word (§7).

```
@sema  does the new HIR field survive inline_trivial?
@memory how is an owned local released when its ctor throws?
@arch  design the fact: which pass stamps it, who freezes it, who reads it
@guard run cargo test -p axle_cli --test integration -- try_catch_basic
```

---

## 9. FAQ

**The spec is incomplete.** Read the whole `docs/internal/<area>/` folder. Still
unclear → ask with the exact question.

**Can I swap the error strategy (e.g. `anyhow!`)?** No. Typed, per-phase
`Vec<…Error>` with a `Span` (CONV-020…024).

**Cross-module tests?** Integration tests in `tests/`, not unit tests inside crates.

**A `tests/samples/` sample or a sema invariant went red — can I adjust it?**
Only with explicit justification. `tests/samples/{compile_pass,compile_fail,
pending_features}` and `crates/2-sema/axle_sema/tests/invariants.rs` are the
end-to-end language contract (CONV-034).
