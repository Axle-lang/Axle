# Axle MCP Server — the rest of the specification

> **Status checked on 14 September 2026.** The server exists (`crates/7-dev/axle_mcp`, catalogue published by `tools::list_json`) and covers the core; A3 (toolchain honesty, `blame`) and A4 (output ceiling, timeout, sandbox) are **built**. A2 — the deterministic fingerprint — is not, and nothing that depends on it is either. §4 was rewritten: its CLI half holds, its conclusion about re-parsing human text was wrong.

> **Original spec**: 19 June 2026. **Pruning**: 9 August 2026 — what is built has been removed; the contract of what runs is the code (`crates/7-dev/axle_mcp/`) plus the tool descriptions the server publishes, not this spec.

> Last review: 2026-11-29

The server exists and covers the core of the plan: the families `health`, `sandbox`, `compile` and `ir` run, under flat names (`axle_hir` rather than `ir.hir`). This file keeps only what is not built, and the axioms that have no mechanism yet.

---

## What governs, and what guards it today

Not all the axioms of the spec have become code. Two have:

- **A3 — toolchain honesty.** This is the part that matters most, and it is delivered: `error_model.rs` classifies each failure as `TOOLCHAIN` / `DOMAIN` / `TOOL`, with the `blame` that goes with it. A broken `cargo` or a stale stdlib can no longer be presented to the agent as "your Axle code is wrong" — which spares it twenty turns debugging correct code.
- **A4 — hard bounds.** `exec.rs` caps the output (256 KiB) and imposes a default timeout; the sandbox lives under the OS temporary directory and no write leaves it.

Two have not, and that is where the rest of the work lies.

## 1. A2 — the deterministic fingerprint, and everything that depends on it

The envelope publishes `verdict`, `summary` and `truncated`; it does **not** publish a `fingerprint`. Without a stable fingerprint of `(normalised input + compiler version)`, three announced things remain impossible:

- **The anti-loop guard** (`flow.guard`): detecting that an agent re-emits the same call unchanged presupposes being able to say that it is the same call.
- **The content-addressed cache**: the key is the fingerprint. Its invalidation rule is the real value — `compiler_version = hash(binary + stdlib metadata)`, so that a rebuild of the compiler makes the cache stale. Without it, a cache would serve old IR after a change of pass, which is worse than no cache.
- **The conditional write** (`expect_fingerprint`) on the mutating tools.

Note: the repository has since a neighbouring, proven mechanism on the stdlib side — the content stamp `STDLIB_SOURCE_FINGERPRINT`, checked at CLI startup. The building block exists; it is not wired into the MCP envelope.

## 2. The common read parameters

`budget` exists on a few tools. `format` (`summary` / `full`), `select` (field projection), `cursor` (deterministic pagination) and `depth` (resolution of references) are not implemented. This is the direct lever of axiom A1 — answer a verdict first, the data only if it is asked for — and without `select`, an introspection tool returns either too much or too little.

## 3. The families not built

None of these tools exists. They are kept for the intent, not for the API detail — the detail will be decided again when they are built, against the tree of that time.

`roadmap.*` / `changelog.*` has left the table: its premise is dead, not to be reviewed. The ledger and the CHANGELOG are argued prose by construction (CLAUDE.md §5); a tool that edited them mechanically would produce entries without the *why*, which is what gives them their value. A line kept to say "do not build that" is a decision, and decisions are listed in [`../../decisions/README.md`](../../decisions/README.md).

| Family | Intent | Remark of 2026-08 |
|---|---|---|
| `search.*` | distilled search (text, definition, references, "where is this handled", error codes) | the targeted gain is real: replacing blind grep. `search.def` / `refs` must proxy `axle_lsp`, not reimplement it |
| `api.*` | discovery of the stdlib surface (search, signature, doc) | `axle_doc` already generates the stdlib reference from the `.axle` files — it is the source to query |
| `docs.*` | reading the `.claude/docs` specs with reference depth | reading (`read(depth)`, `link_graph`) is the useful part; `write` / `delete` are to be decided again |
| `flow.*` | anti-loop, session memory, checkpoints | depends on A2 (§1). `flow.guard` is the only one whose absence costs something today |
| `test.*` | run tests / watchdogs / the O0-vs-O3 differential | `test.differential` overlaps the fuzz harness `fuzz_roundtrip_source` recorded in the ledger — to be done once, not twice |

## 4. The prerequisite never laid

The spec opened on `axle --format=json` (diagnostics and `--emit` in JSON) as the condition of reliability of everything else. On the **CLI** side it still does not exist: `axle check` takes `input`, `--target`, `--features` and `--deep`, with no JSON output, and `--format json` lives only on `axle bench`.

But the consequence that this section announced is wrong, and must be withdrawn: the server **re-parses no text meant for a human**. It links the compiler in-process and reads typed errors — `compile/diag.rs` says it: "the compiler hands every phase its errors as data … so the agent never scrapes the ariadne stderr frame". The only `Command` of the crate runs the *produced* binary, never the CLI.

What survives is narrower: `axle_hir mode=fn:<name>` cuts the **text** dump of `pretty_hir` by list index (`introspect/hir.rs`), and `axle_llvm` greps the `.ll` (`introspect/llvm.rs`). This is re-cutting of text, but of compiler output, not of a human report — and it is corrected **in the crate**, with no JSON flag on the CLI. The beneficiary of an `axle --format=json` is therefore scripting and editor / CI integration, not the MCP families.

## 5. What must still not be done

- Do not make the MCP match on internal `axle_hir` types — go through a stable output of the compiler.
- Do not reimplement goto / refs — proxy `axle_lsp`.
- Do not expose an unbounded tool.
- Do not confuse `ok` (the tool ran) and `verdict` (the business result).
