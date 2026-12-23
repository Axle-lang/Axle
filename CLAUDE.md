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

| Path | Holds |
|---|---|
| `crates/` | 39 workspace crates, each with a README. `6-tools/` ships; `7-dev/` is contributor-only, and nothing in `6-tools/` depends on it |
| `docs/internal/` | the design SSOT, one folder per area; each folder has a `README.md` and a generated `tree.md` |
| `docs/public/` | what a user reads, rendered by the site under `web/` |
| `tests/samples/` | the language contract: `compile_pass` / `compile_fail` / `pending_features` |
| `tools/watchdogs/` | one `check_*.sh` per invariant ([`watchdogs.md`](docs/internal/overview/watchdogs.md)) |
| `tools/doccheck.toml` | the doc gate's exceptions; one that silences nothing fails the run |
| `.claude/skills/` | routers into the docs; they hold no design content ([index](.claude/skills/README.md)) |
| `.claude/agents/` | the agents, in `craft/`, `domain/`, `generalist/` (§8) |
| `.claude/roadmap/` | the ledger: open work, by theme (§5) |
| `.claude/audit/` | dated snapshots; an open finding belongs in the ledger, never only here |

---

## 3. Docs first — how, concretely

**No `.rs` is opened before the page that explains it.** The path is always the
same, and it starts with a search (rule 13):

```text
 findery ─► where does this live?   (the code, the page, the test, the ledger)
   │
   ▼  then load ONE skill, by what the request is
   ├─ a crate family to work in ──► axle-region-<name>   contract, landmines, the maps to read
   ├─ a question about a design ──► axle-docs-<area>     "Start from the question" ─► the page
   ├─ a job (feature, leak…) ─────► axle-guide-<task>    the procedure and its traps
   └─ a sweep ────────────────────► axle-guide-bug-hunt / -perf-hunt, then one map per region
   │
   ▼
 the page ─► its See also ─► only then the .rs
```

To ask the *compiler* what it decided on a program (its HIR, its IR, why a pass
refused), use the MCP tools (`axle-guide-mcp`), not a dump. That server runs the
**release** binary: a debug build leaves it answering with the old compiler.

Three entry points worth knowing by heart:

| Before… | Read |
|---|---|
| adding an HIR variant | [`dispatch/contract.md`](docs/internal/codegen/pipeline/dispatch/contract.md) |
| any allocation or release question | [`tiers/overview.md`](docs/internal/memory/tiers/overview.md), [`destructors.md`](docs/internal/memory/runtime/destructors.md) |
| adding a stamped fact | [`lowering-stamps.md`](docs/internal/sema/analyses/lowering-stamps.md) |

Rules of reading:

1. **Read the neighbours too.** A page read alone is how a mechanism gets
   rebuilt beside the one that exists.
2. **A page that contradicts the code is a bug in one of them.** Settle which,
   fix that one, never route around it silently. If the code is right, find what
   paid for the page's claim before removing it.
3. **The page's intent outranks what the code appears to do.** A field's name is
   not its contract: `DropOwnedObject.class_id`, read as "the class with a
   destructor", was "the class of the object", and the wrong reading corrupts
   the heap.
4. **Leave it true**, in the same commit, and **leave it linked**: a new page
   gets its line in the area's router and in a neighbour's *See also*.
5. **Leave it readable**: rule first, three sentences a paragraph, tables, box
   diagrams ([`writing-docs.md`](docs/internal/overview/writing-docs.md)).

`cargo run -p axle_doccheck` resolves every link, anchor, path and closed name,
Rust comments included; `--write` regenerates the `tree.md` files
([`doc-integrity.md`](docs/internal/overview/doc-integrity.md)).

---

## 4. Building and testing

LLVM 21 is required (`LLVM_SYS_211_PREFIX`;
[Windows](docs/public/getting-started/build-windows.md)). Commands, stale
artefacts and shipped archives: `axle-guide-build`. Which layer proves what:
[`test-suite.md`](docs/internal/overview/test-suite.md).

**What to rebuild after an edit.** `cargo test` builds no staticlib, and a stale
one links and lies:

| You edited | Rebuild |
|---|---|
| only the compiler (sema, codegen) | `-p axle_cli` |
| the runtime, the reactor, the stdlib (`.axle` or native) | the four staticlibs, then `-p axle_cli`, which embeds the bitcode |
| the serialised shape of the HIR | bump `CURRENT_SCHEMA_VERSION`, then the same two |

```bash
cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor   # the four staticlibs
AXLE_SAMPLE_FILTER=<substring> cargo test -p axle_cli --test integration # one sample
axle build f.axle --emit={ast,hir,llvm,llvm-raw,asm}                     # any stage
axle build f.axle -O 0 --alloc-stats -o p.exe                            # does it release what it allocates?
AXLE_OWNERSHIP_AUDIT=1 axle check f.axle                                 # which body never decided a release?
```

**A double free shows as a wrong exit code or a crash**, not as a failed
assertion: a sample that exits with an odd code is a memory bug until proven
otherwise.

Every `compile_pass` sample that runs is held to its allocation balance. A known
leak says so, `// ALLOC_UNBALANCED: <reason>`, under a ceiling that only goes
down: a fix removes the marker **and** lowers the ceiling.

**How a run stays believable:**

- **One cargo job at a time.** Two overlap on memory and on the target lock.
- **Sources are frozen while a run is going.** An edit made meanwhile is picked
  up halfway, and the verdict is about no tree at all.
- **Measure the failing sample first**, and run a whole suite once, at the end.
  A loaded machine makes a suite's verdict unreliable.
- **`--no-fail-fast` before counting failures**: `cargo test` stops at the first
  failing crate.

---

## 5. The ledger and the CHANGELOG

**Ledger** (`.claude/roadmap/`) = open work, not history.

| You did this | Then |
|---|---|
| Fixed something the ledger lists | **Delete the entry.** |
| Fixed something the ledger never listed | **Touch nothing.** |
| Found something you are not fixing now | Add an entry: a repro, and the guard that would keep it fixed. |

Open work never goes in a scratch document. `§N.M` ids are **stable and
global**: check the table of `.claude/roadmap/README.md` before writing one.

What a fix produces goes elsewhere: **CHANGELOG** = what a *user* needs to know,
**commit message** = mechanism + guard, **area page** = the design as it stands.

**CHANGELOG** headings are **Added**, **Breaking** (with the migration),
**Changed** (a speedup with its number), **Fixed**. Refactors, kernel plumbing,
CI and test churn stay out. A version bump lands with its named entry **and** the
README badge, in one change: [`releases.md`](docs/internal/overview/releases.md).

---

## 6. Write it clean

The rules are in [CONVENTIONS.md](.claude/rules/CONVENTIONS.md). The ones broken
most often:

| Instead of | Write | Rule |
|---|---|---|
| a free `helper(&x)` invented at the call site | a method on the type that owns the answer; a lowerer `fn lower(cg, node)` stays free | CONV-011, 041 |
| `T::new(a, b, c)` that only fills fields | a literal with its field names | CONV-042 |
| `self.0`, a `(lo, hi)` pair, a positional `bool` | a named field, a struct, an enum | CONV-014, 015, 043 |
| a bare `40` | a `const` that says what it measures | CONV-044 |
| an `else if` chain, a flag test, an `if`/`else` on a `bool` | a `match`, with no `_` arm on HIR | CONV-003 for the arm |
| `crate::a::b::Thing(0)` at a call site | one `use` per module at the top, grouped | G-6, G-7 |
| a bare imported `take(x)` | its module kept: `mem::take(x)` | G-7 |
| a folder of a dozen loose files | sub-folders named for a subject of the language | CONV-018 |

And five that no rule number carries:

- **Readable at a glance.** A rewrite longer or more abstract than what it
  replaces is not a clean-up: keep the plain version.
- **Let it breathe.** A body holding a closure, a nested `match` and a loop at
  once wants a named function for each step.
- **Lower as far down as it goes.** Work belongs in the lowerer that owns the
  construct, or the kernel engine under it, not in a caller that prepares its
  answer.
- **Bounds are checked where the value enters**, and the refusal is a typed value.
- **Leave no shadow.** No dead code "in case", no half-applied rename, no comment
  about behaviour the code lacks. Unfinished work is a ledger entry.

---

## 7. Doctrine: a green check is a claim, not a fact

Each line was paid for by a bug that something green hid. The cases are in
[`doctrine.md`](docs/internal/overview/doctrine.md): read it before writing a
test, a gate or an analysis.

| Writing… | Remember |
|---|---|
| a test | It is seen red without the fix. Hand-built HIR only proves agreement with your model of sema: pair it with a real program. A test that crosses modules lives in `tests/` |
| a gate | It ships with a fixture it must reject and one it must accept |
| an analysis | Derive from the property, never the spelling. A declared type is not the object behind it. Say which way "conservative" runs |
| a map or a cache | A hit leaves the same trace as a miss. A map keyed by `HirNodeId` breaks when a pass rebuilds the node |
| a rule at a boundary | It goes through every door the value can take, or the doors diverge |
| a refusal | It is `#[must_use]`, or somebody drops it |
| a property of the corpus | It holds by default; the exception is what gets written down |
| a removal | Grep for the comments that justified the mechanism |
| "it does not exist" | Not on the word of a tool that cannot see it: findery does not index `.axle` |

Three tripwires that crash far from their cause:

- A new serialisable HIR field needs a `CURRENT_SCHEMA_VERSION` bump and its
  `METADATA_VERSIONS.md` entry: the blob is positional, `#[serde(default)]`
  cannot save it.
- The `.axle` surface and `native/*.rs` move together: `axle_stdlib/build.rs`
  panics on any mangling divergence.
- The LSP runs sema with `inline_trivial` off (`for_lsp()`): turning it on breaks
  hover.

The full list is in [`reference.md`](.claude/roadmap/reference.md) §14.

---

## 8. Agent routing

**No agent is launched that the user did not ask for, except `guard`.** The main
loop reads, writes and reviews; `guard` runs every `cargo test` and `cargo build`
(rule 11).

```
@guard run cargo test -p axle_cli --test integration -- try_catch_basic
```

Its brief is the exact command, plus: edit nothing, do not touch git, return the
numeric exit code. A red comes back here to be fixed.

When the user does ask for agents, the domain agent of the area is the first
choice, then a craft agent, then a generalist. Each file under `.claude/agents/`
says what it owns; they load at startup, so an edit there needs a new session.

- **One agent per task**; agents cannot call each other.
- **Narrow lots**: one sub-folder, or two to five files, per agent, and never
  more than eight at once.
- **The brief carries the search protocol** (rule 13): a number of `findery`
  queries, and the query log in the hand-back. The `doc` agent has no `findery`.
- **Writers run no cargo and touch no git**: no commit, no stash, no clean.
- **A report is a claim.** Reread every returned diff, restore what was wrongly
  removed, run `axle_doccheck` before committing.

---

## 9. Working in this tree

**Git**

- **Commit on the working branch, never on `main`. Push only when asked.**
- **Stage by explicit path, never `git add -A`.** The tree also holds the user's
  untracked programs and notes, and another session may be editing the ledger:
  neither goes into your commit.
- **Reread `git log` before and after a reset or a rebase**: another session may
  have moved the branch.
- **No tool attribution** in any commit: no `Co-Authored-By` trailer.
- One subject per commit, docs with the behaviour
  ([`commits.md`](docs/internal/overview/commits.md)).

**Decisions that belong to the user**

- **New syntax**: no keyword, annotation or operator without approval, not even
  in the stdlib. Never propose a `&T` field or parameter: sharing is
  `Shared<T>` or `Weak<T>`.
- **A sample or an invariant that went red**: `tests/samples/` and
  `crates/2-sema/axle_sema/tests/invariants.rs` are the language contract. They
  change with an explicit justification, never to turn a run green (CONV-034).
- **The error strategy**: typed errors per phase with a `Span` (CONV-020…024).

**Words**

- Everything in the repository is in English.
- Axle is described on its own terms, never by comparison with another language.
- A review reads: it does not build, run or edit unless asked.

**The spec does not say?** Read the whole `docs/internal/<area>/` folder; if it is
still unclear, ask the exact question.
