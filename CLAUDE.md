# CLAUDE.md

Guidance for Claude Code (claude.ai/code) when working in this repository.

This file is the **orientation map** — what the project is, where things live,
how to build and test, and how to delegate. The substance lives in three
canonical files; this file points to them rather than restating them:

| Question | Canonical source |
|---|---|
| *How is the compiler structured?* (pipeline, 25 crates, L0–L4 layering, R-01…R-09) | [ARCHITECTURE.md](ARCHITECTURE.md) |
| *How do I write the code?* (CONV-001…036 + generic Rust hygiene, SSOT, error handling) | [.claude/rules/CONVENTIONS.md](.claude/rules/CONVENTIONS.md) |
| *How do I get to a green PR?* (prerequisites, definition of done, workflow) | [CONTRIBUTING.md](CONTRIBUTING.md) |

---

## What Axle is

**Axle** is a statically-typed language that compiles to native code through
LLVM, with compiler-inferred memory management (no GC, no lifetime annotations).
The compiler is written in Rust as a strictly layered Cargo workspace.

This is a **specification-first** repository: designs are written down before
they are coded. The internal specs under `.claude/docs/` are the source of truth
for each area's design — written so the compiler is understood from the `.md`
faster than from the `.rs`.

**The founding contract: sema decides, codegen transcribes.** Every shape
decision (stack or heap? loop unrollable? index non-negative?) is stamped as a
field on the HIR by an `axle_sema` pass; `axle_codegen` only reads the stamped
field (CONV-001…004). Every other rule follows from it or protects it. Full
rationale in [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Where things live

The Rust workspace (`crates/`), the pipeline, and the L0–L4 layering are
documented once in **[ARCHITECTURE.md](ARCHITECTURE.md)** — read it first. The
repository around it:

```
crates/            The 26 workspace crates (+ axle_fuzz, outside the workspace).
                   Each has its own README. Layer + role: ARCHITECTURE.md.
                   `6-tools/` is what the release ships or what a shipped
                   binary links; `7-dev/` is what only a contributor runs —
                   the doc watchdog, the conventions lint, the reference
                   generator, the MCP server. Nothing in `7-dev/` is a
                   dependency of anything in `6-tools/`, which is the line
                   that keeps it a category rather than a preference.
tools/watchdogs/   The CI watchdog suite: one check_*.sh per invariant, their
                   fixtures/, lib/, and test_watchdogs.sh. Authoritative list:
                   CONVENTIONS.md §11.
tools/doccheck.toml  The doc watchdog's allowlist — one entry per silenced
                   finding, each with its justification (axle_doccheck).
tests/samples/     Ground truth for what compiles / fails
                   (compile_pass / compile_fail / pending_features).
tests/programs/    Larger end-to-end demo programs (games, http server).
docs/              User-facing docs source, rendered by the site under web/.
web/               The marketing + docs websites (SvelteKit → Cloudflare Pages).

.claude/docs/      Internal compiler specs, per area (overview, sema, codegen,
                   memory, concurrency, errors, runtime, stdlib, lsp, fmt,
                   simd, gpu) + language.md + north-star.md. The design SSOT.
.claude/rules/     CONVENTIONS.md — the coding constitution.
.claude/agents/    8 specialized agents (routing table below).
.claude/roadmap/   Le ledger, par thème (bugs / features / perf / refactor / tooling /
                   docs / reference) + optimisations.md et lsp-roadmap.md. Carte : README.md.
```

## Read the spec before the code — it is the source of truth

**`.claude/docs/` is read first, not consulted after.** The 200-odd pages under
it are the design SSOT: they are written so the compiler is understood from the
`.md` faster than from the `.rs`, and they are kept true in the same commit as
the behaviour (CONV-035). Opening the relevant page before editing is not
diligence, it is the shortest path — every hour spent reconstructing from source
what a page already states is an hour lost, and the reconstruction is usually
wrong in a way the page would have prevented.

The rule, concretely:

1. **Before touching an area, read `.claude/docs/<area>/README.md`, then the
   targeted sub-page.** Codegen: `pipeline/dispatch.md` to add an HIR variant,
   `optimization/attrs-fn.md` for LLVM attributes. Memory: `tiers/overview.md`
   before any allocation question, `runtime/destructors.md` before any teardown
   one. Sema: `analyses/lowering-stamps.md` for what is already stamped.
2. **Read the whole folder when the question spans it.** These pages are short
   and cross-referenced; reading `tiers/arena.md` alone and missing
   `runtime/allocator-routing.md` is how a mechanism gets rebuilt beside the one
   that exists.
3. **A page that contradicts the code is a bug in one of them — settle which,
   and fix that one.** Never route around a doc silently. If the code is right,
   the page's claim was paid for by something and its removal is part of the
   change.
4. **What the docs say about intent outranks what the code appears to do.** A
   field's name is not its contract; the page is. `DropOwnedObject.class_id`
   read as "the class with a destructor" and was in fact "the class of the
   object" — one meaning frees correctly, the other hands a recycler's block to
   `libc::free`.
5. **And you leave it true.** The page that told you what the code decided is
   updated in the **same commit** that changes that decision (CONV-035) — never
   in a follow-up, which is the commit that never comes. When the change is
   visible to someone *using* the language (syntax, stdlib surface, a CLI flag, a
   diagnostic they read), `docs/` and the CHANGELOG move with it. A release ships
   the three together or it is incomplete.

The asymmetry is the whole argument: a page costs one paragraph to fix in the
commit that invalidated it, and costs every later reader a wrong conclusion held
with confidence. An absent page at least sends them to the source.

`cargo run -p axle_doccheck` is the mechanical half of that duty, and it reads
the Rust comments as well as the two markdown trees — a `//!` citing a path, a
line, an `E0xxx` or a `check_*.sh` is the same claim a page makes. Every link,
`#anchor`, backticked repository path, `file.rs:120` citation and
closed-namespace name in both trees must resolve, and `--full` adds the mesh
and coverage readings. It runs with the workspace tests and in CI; the design
and its two measured false positives are in
[`.claude/docs/overview/doc-integrity.md`](.claude/docs/overview/doc-integrity.md).

Open work lives in `.claude/roadmap/README.md` — fix bugs there rather than
opening ad-hoc scratch docs.

---

## Building and testing

Standard cargo workspace (build / test / clippy / fmt). The project-specific
parts:

```bash
# LLVM 21 is required by inkwell (Windows: see SETUP-WINDOWS.md)
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21          # Linux
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)  # macOS

# The compile-AND-RUN corpus — the anti-double-free tripwire
# (a double-free shows up as a wrong exit code / SIGSEGV).
# The four staticlibs are separate targets: nothing builds them for you.
cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor
cargo test -p axle_cli --test integration

# Inspect any intermediate pipeline stage
cargo run -p axle_cli -- build file.axle --emit={ast,hir,llvm,bitcode,asm,object,binary}

# Benchmarks (crates/6-tools/axle_bench/README.md)
cargo run --release -p axle_bench -- bench tests/debug/intensive.axle

# The SHIPPED staticlibs — a different build from the one above, and a
# different toolchain. `tools/build-libs.sh` carries the dated nightly and the
# `-Zbuild-std` recipe that recompiles `std` without its panic reporter; the
# `cargo build` above produces dev archives, which keep their panic messages.
# A locally built compiler therefore links binaries an order of magnitude
# larger than what ships — the same bounded discrepancy `[profile.release-libs]`
# already documents for LTO. Build with this before quoting a binary size.
tools/build-libs.sh
```

The full **definition of done** (fmt + clippy + test + every watchdog +
`test_watchdogs.sh` + the integration corpus) is in
[CONTRIBUTING.md](CONTRIBUTING.md). CI (`.github/workflows/ci.yml`) runs the same
suite on every push/PR.

**Gotchas** — stale or missing staticlibs are the usual clean-tree failure:
- `RuntimeLibNotFound` → the compiler passes **four** archives on every
  link line (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`) and
  refuses to run without any of them. `cargo test -p axle_cli` does not build a staticlib:
  `cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor` first.
  `check_staticlib_set_is_complete.sh` holds every line that builds **or
  ships** the set to the whole set — a release that copies a subset compiles
  nothing, which is how the fourth archive first went missing.
- Tests green against behaviour you removed → an archive from before a
  toolchain bump. The four are separate targets and cargo calls each fresh for
  the toolchain that built it, so a partial rebuild leaves the others in place
  and a mixed set still links — nothing goes red.
  `check_staticlib_toolchain_is_pinned.sh` reads the version out of the
  archives; the ordinary profiles must carry `rust-toolchain.toml`'s pin, and
  `target/release-libs/` the nightly `tools/build-libs.sh` names.
- `axle_rt_*` link failures → stale runtime staticlib: `cargo build -p axle_runtime` first.
- Phantom "undefined symbol" / "declare-only" after a stdlib edit → the CLI
  embeds the stdlib bitcode at build time: rebuild `-p axle_cli`, not just
  `-p axle_stdlib`.

---

## Releasing — the CHANGELOG is not optional

The release pipeline turns the `version` in the root `Cargo.toml` into a
`v$VERSION` git tag and a published build. **A version bump and a matching
[CHANGELOG.md](CHANGELOG.md) entry land in the same change** — a release without
a changelog entry is incomplete.

The changelog is written **for people who use the language**, not for the commit
log. Each entry records, under Keep a Changelog headings:

- **Added** — new language / stdlib / tooling capabilities.
- **Breaking** — anything that changes how existing sources compile or run
  (call it out explicitly, with the migration).
- **Changed** — behaviour or performance changes worth a user's attention
  (headline speedups with their numbers).
- **Fixed** — correctness fixes that can change a program's behaviour
  (miscompiles, leaks, unsound optimisations).

Leave **out** internal refactors, kernel plumbing, CI/test-infrastructure churn,
benchmark renames, and test counts. The git tag annotation may carry the full
detail; the changelog carries what a user needs to know.

---

## The ledger is a TODO list — fixing something REMOVES an entry

`.claude/roadmap/` is **open work**, not history. The two are opposite
directions and the mistake is always the same one:

| You did this | Then |
|---|---|
| Fixed something the ledger lists | **Delete the entry.** Not "mark it done", not "add a *Corrigé* paragraph" — delete it. |
| Fixed something the ledger never listed | **Touch nothing.** There is no entry to remove, and adding one describes work that no longer needs doing. |
| Found something you are not fixing now | Add an entry. That is the only thing that grows the ledger. |

What a fix produces goes elsewhere: the **CHANGELOG** carries what a *user*
needs to know (above), the **commit message** carries the mechanism and the
guard, and the **area doc** under `.claude/docs/` carries the design as it now
stands (CONV-035). None of those is the ledger.

A resolved fact left in the ledger costs the next reader the whole file: if
"done" and "to do" sit side by side, the only way to know what remains is to
read everything — which is the failure the seven-file split exists to prevent.
`.claude/roadmap/README.md` states the same rule for specs; this is the
general case, stated where an agent reads it rather than one level down.

The `§N.M` ids are **stable and global**: before writing one, check
`.claude/roadmap/README.md`'s table. Reusing a live id silently merges two
unrelated subjects under one number.

---

## Write it clean, or the next reader pays for it

The code is read far more often than it is written, and the three things below
cost nothing at the keyboard and a great deal afterwards. They are not style
preferences; each one is a place where a shortcut hides something.

**Import at the right level; never spell a path out at the call site.** A
`crate::a::b::c::d::Thing(0)` written inline is a name nobody can scan, a line
that moves every time a module does, and a signal that the file does not
actually declare what it depends on. Put it in a `use` at the top — the
*shallowest* one that reaches it: `use super::{CleanupEntry, ScopeSerial,
Walker};` inside a module family, a crate-absolute `use crate::…` across
families, and never a `super::super::` chain climbing out of one. If a type is
used only inside the `#[cfg(test)]` module, import it *there*, not at file
scope where it reads as a production dependency. The call site then says
`ScopeSerial(0)`, which is the whole point: what it does, not where it lives.

**Split by responsibility, into files that say what they hold.** A file is one
responsibility with a `//!` that names it and states its entry/exit invariants
(CONV-018, CONV-030); a folder follows the taxonomy of the *compiled language*,
not of the Rust types (`mem/`, `loops/`, `exceptions/`). When a file grows past
the cap, the fix is a split along that seam, not an allowlist entry — the cap
is a symptom, the mixed responsibilities are the defect. A group of values that
travels together gets a **named struct**, not a tuple: three positional fields
of which two are a name and a type is an inversion the compiler will accept
(CONV-014). An identifier gets a **newtype**, always (CONV-016) — two bare
`u32`s side by side in a signature is a swap nothing reports.

**Leave no shadow.** No dead code kept "in case", no half-applied rename, no
comment describing behaviour the code does not have, no `_ =>` arm that
swallows a variant a reader would want to see enumerated. If a thing is
genuinely unfinished, it is a ledger entry with a repro — not a quiet gap in a
file that reads as complete.

---

## The doctrine: a green check is a claim, not a fact

Each rule below was paid for by a real bug that a green gate, a green test, or a
doc comment actively hid. They are not style advice.

- **A watchdog that has never been shown to fail is not a gate.** Adding or
  editing a `tools/watchdogs/check_*.sh` means adding a fixture under
  `tools/watchdogs/fixtures/<gate>/` it **must reject**, plus one it must accept, wired
  into `tools/watchdogs/test_watchdogs.sh`. Precedent: `check_no_burst_builder.sh`
  reported OK over 68 raw `cg.mcg.builder` calls — it grepped a dotted path on
  one line, and rustfmt splits a long chain across three. Green because blind,
  not because clean. Check a grep gate against the *formatted* shape of what it
  forbids.
- **A test must be shown to fail without the fix.** A guard that passes on broken
  code certifies it. (`fast_float_reduction`'s control half folds to
  `__axle_exit(0)` at `-O3`, so both assertions held on an empty body.)
- **A unit test that hand-builds HIR only proves the code agrees with your model
  of sema.** `ctor_init`'s tests built the body as `stmts` while real sema parks
  the last statement in `body.result`, so a skip-memset optimisation was dead
  program-wide and no test noticed. Pair hand-built-HIR tests with a real
  front-end sample.
- **Derive a fact from the property, never the spelling.** `arg_is_moved` branched
  on `HirCallTarget::Method` and disqualified native shims (spelled as methods,
  bodiless in fact); every http reply body leaked. Ask what the fact *is* (does
  the callee have a body? does the ABI take a handle?), not how the node reads.
- **Say which way "conservative" runs.** `retains_arg`'s `None => true` is
  conservative against a double-free and anti-conservative for leaks. A
  defaulting rule must name the failure it protects against *and* the one it opens.
- **A justification that names a mechanism dies with it.** When you remove a
  mechanism, grep for the comments that justified working around it.
- **A measured number does not belong in a comment (CONV-038).** Byte counts,
  timings, symbol tallies — anything that came from *running* something is true
  for one machine, one toolchain, one commit and one input, and it is stale the
  day after with nothing to say so. A comment states the **mechanism and its
  direction**: what is paid and why, never how much it measured here. Design
  magnitudes — a named threshold, a buffer size, an ABI offset — are not
  measurements and stay. The figure's home is the **ledger** entry, beside the
  method that produced it and re-runnable, and the **commit message**, which is
  dated by construction. Same rot as CONV-031's markers, and worse to read: an
  absent number sends you to measure, a stale one is believed.
- **A "fixed" ledger entry must name the guard that keeps it fixed.** Cite the
  sample or test, and make sure it fails without the fix.
- **A map keyed by `HirNodeId` is a coupling to every pass that rebuilds a
  node.** The producer converges a fact for a node; the consumer looks the id
  up. Anything in between that re-materialises the sub-tree hands the consumer
  an id the map has never seen — and a lookup that misses reads exactly like a
  fact that was never proven. Nothing goes red: the build is green, behaviour
  is unchanged, and what is lost is an optimisation. Only an IR-text test
  notices — which is why a change to how a value is *typed* is run against
  those guards even when it cannot plausibly reach codegen.
- **The guard that came back is not always the guard that left.** Re-typing
  `malloc<T>(n)` from `HeapOwned<T>` to `T[]` put back three
  `umul.with.overflow` a proven ceiling had discharged, and a whole
  investigation went into why the ceiling stopped being read. It never stopped:
  the new guards were the *teardown*'s, which recomputes the buffer's size from
  its header and had never had a ceiling to read. A count that matches and a
  site that matches are two different questions — ask which function emitted
  the instruction before asking why the fact was lost.

### Cross-cutting tripwires (full list: `reference.md` §14)
- Stdlib metadata is load-bearing: `stdlib_metadata()` panics on a bad blob; a
  new serialisable HIR field needs `#[serde(default)]` or `stdlib_meta.bin` breaks.
- `axle_stdlib/build.rs` panics on any FFI-mangling divergence — the `.axle`
  surface and `native/*.rs` stay in lock-step.
- The LSP runs sema with `inline_trivial` off (`for_lsp()` preset) — removing the
  toggle breaks hover on inlined identifiers.

---

## Agent routing

The repository ships **eight specialized agents** under `.claude/agents/`.
Delegate by matching the task to an agent's role; invoke explicitly by name
(`@dev`, `@reviewer`, …) for the reliable path. **One agent per task.** Agents
cannot call each other — an agent's "escalate to @x" note is a hint for *this*
session to pick up next. Every agent loads `CONVENTIONS.md` first and returns a
structured report. Agents load at **startup**: after editing `.claude/agents/`,
restart the session.

_Build lifecycle_
| Agent | Use when the task is… |
|---|---|
| `@planner` | turning a feature idea into a full spec tracing lexer→parser→sema→codegen→runtime→tests |
| `@architect` | designing one feature's mechanics: HIR variant/field, which sema pass stamps it, which codegen lowerer reads it |
| `@dev` | implementing/modifying code under the CONV constitution — compiler Rust, `.axle` stdlib modules, `tests/samples/` (code-first) |

_Guardians (review / QA)_
| Agent | Use when the task is… |
|---|---|
| `@reviewer` | a brutal quality/security review of written code (S1–S4) |
| `@coherence` | checking layer placement, dependency direction, circular deps (R-01…R-09) |
| `@bug-hunter` | a proactive sweep for what crashes/corrupts/miscompiles (surviving `.unwrap()`/panic, sema↔codegen drift, bare `unsafe`) |

_Investigation_
| Agent | Use when the task is… |
|---|---|
| `@debugger` | diagnosing ONE concrete bug — miscompile, wrong/missing diagnostic, segfault of the produced binary, compiler panic, LSP glitch |
| `@perf` | making a program faster — measure first, read the IR, fix the missing fact in sema (never a codegen hack) |

A task in one subsystem — concurrency, SIMD, the stdlib surface, the LSP, a
diagnostic's wording — is not a ninth agent: it is `@architect` for the design
and `@dev` for the code, both of which read the area's page under
`.claude/docs/` first. The area doc is where that expertise lives, and it is
the one copy that stays true (CONV-035).

```
@reviewer on crates/2-sema/axle_sema/
@dev implement the new HirExprKind variant per .claude/docs/sema/…
@dev add a compile_fail sample that triggers E0501
```

---

## FAQ

**The spec is incomplete.** Read the whole `.claude/docs/<area>/` folder
(`README.md` + the sub-page). If still unclear, ask with the exact question.

**Can I swap the error strategy (e.g. `anyhow!`)?** No. Errors are typed,
per-phase `Vec<…Error>` with a `Span` (CONV-020…024).

**Cross-module tests?** Integration tests in `tests/`, not unit tests inside crates.

**A `tests/samples/` sample or a sema invariant went red — can I adjust it?**
Only with explicit justification. `tests/samples/{compile_pass,compile_fail,
pending_features}` and `crates/2-sema/axle_sema/tests/invariants.rs` are the end-to-end
language contract (CONV-034).
