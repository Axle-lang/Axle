# Perf linker — Symbol visibility & internalisation

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** visibility (`-fvisibility=hidden`, internalisation) — an unneeded export that prevents
IPO / folding

> Sprint-12 consolidation, NEW lens. Read-only. Target: the linkage stamped on the codegen side
> (`hir_codegen/functions/declare.rs:75-78`), the post-link passes (`post_link.rs:31-70`), the CLI
> configuration (`crates/6-tools/axle_cli/src/pipeline/mod.rs:253`), and the exported symbols of the
> runtime `.a` files.
> Partly overlaps `sprint-11/.../PERF_LINKER_RUNTIME_LINKAGE` (runtime internalisation) but from the
> angle **visibility/export in the `.dynsym` of the PIE executable and its effect on ICF/IPO**.
> Real `file:line`; `(to be confirmed)` marked.

---

## Summary

Axle makes the right move, **three times**. (a) At emission, `internal_linkage_default` is enabled by
the CLI (`axle_cli/src/pipeline/mod.rs:253`) and by the MCP (`crates/7-dev/axle_mcp/src/compile/mod.rs:274`) → every
user function is declared `Linkage::Internal`, except the natives, the exported `extern "C"` and the
entry point (`declare.rs:75-78`). (b) After merging the stdlib bitcode, `internalize_post_link`
re-demotes every defined `External` (except `main` and `c_export`) to `Internal` (`post_link.rs:31-70`).
Internal ≈ C `static`: the symbol becomes local, invisible to the `.dynsym`, and **opens IPO / `globaldce`
/ ICF** — it is the functional equivalent of `-fvisibility=hidden`, obtained through linkage rather than
through a visibility attribute. The globals follow (string literals → `Private`,
`expr/leaves/string_literal.rs:112`; hash seed → `Internal`, `builtins/hash.rs:163`; thunks/adapters →
`Internal`, `expr/fn_value.rs:123`, `concurrency/thunk.rs:65`). (c) At link time,
`-Wl,--exclude-libs,ALL` (`LINKER_EXCLUDE_LIBS_ALL`, `binary/linker/flags.rs:76`, emitted `binary/linker/argv.rs:122`)
keeps out of the `.dynsym` every symbol coming from a static archive. **Strong points to preserve.**

The remaining leak is the only symbol that **stays** `External` and does not come from an archive:
`main` keeps the default visibility → exported in the `.dynsym`, whereas only the local crt refers to it.

Count: **1 S3 · 1 S4 · 1 S4 (strong point)**.

---

## Findings

### [S3] `main` stays `External` with default visibility → exported for nothing
- **Problem**: `internalize_post_link` and the emission linkage explicitly **exclude the entry point**
  (`post_link.rs:36-37`, `declare.rs:78` via `is_program_entry`). `main` therefore remains `External` with
  default visibility and is exported in the `.dynsym`. Yet only the local `crt1.o` refers to it (a direct
  link in the same invocation), not a dynamic consumer.
- **Why**: `main` must remain **defined and findable by the crt**, but this does not require a *default*
  visibility nor a `.dynsym` export — a `hidden` visibility is enough (the crt resolves it through a local
  relocation, not through the dynamic table).
- **Fix**: keep `main` `External` (needed by the crt) but give it a `hidden` visibility
  (`GlobalValue::set_visibility(Hidden)` — the inkwell API exists, cf. the use of `set_section` at
  `post_link.rs:109`). A micro-gain on `.dynsym`, consistent with the rest. `--exclude-libs,ALL`
  (`binary/linker/argv.rs:122`) does not cover `main` because it comes from the user object, hence this separate point.
  No `set_visibility` exists today in `crates/3-codegen/`.
- **Ref**: `post_link.rs:36-37`, `declare.rs:75-78`.

### [S4] `internal_linkage_default` gated on the Compiler config — possible divergence outside the CLI
- **Problem**: emission-time internalisation depends on the knob `internal_linkage_default` (`declare.rs:78`),
  `false` by default (`compiler/mod.rs:149`), enabled by the CLI (`axle_cli/src/pipeline/mod.rs:253`) **and**
  by the MCP (`crates/7-dev/axle_mcp/src/compile/mod.rs:274`) — and by nobody else outside tests; the blob-bitcode path
  forces it explicitly to `false` (`compiler/emit.rs:288`, justification `:280`). A future consumer of
  `Compiler` that forgets `.with_internal_linkage_default(true)` would emit user functions `External` — IPO/ICF
  would collapse silently for that path (only `internalize_post_link` would catch it, and **only if** the
  stdlib bitcode is merged, `compiler/pipeline.rs:108-109`).
- **Why**: two internalisation mechanisms (emission + post-link) with different activation conditions → a
  matrix of cases in which one or the other does not apply.
- **Fix**: document that every final binary emission path **must** enable the knob, or make
  `internalize_post_link` the unconditional safety net (it already is, but gated on `stdlib_merged`) —
  decouple the internalisation from the stdlib merge for a final executable. Check that no binary emission
  path escapes both.
- **Ref**: `declare.rs:75-78`, `compiler/mod.rs:149,251`, `compiler/pipeline.rs:90,108-109`,
  `crates/7-dev/axle_mcp/src/compile/mod.rs:274`.

### [S4] Double internalisation (emission + post-link) — sound redundancy to preserve
- **Problem/observation**: emission already stamps `Internal` (`declare.rs:75-78`) **and**
  `internalize_post_link` re-demotes after merging (`post_link.rs:31-70`). Redundant on the CLI path, but
  each covers a case the other cannot see: emission handles the user code before merging, the post-link
  handles the **pre-monomorphised stdlib bodies** merged from the bitcode (which `globaldce` cannot delete as
  long as they are `External`).
- **Why**: this is the key that lets `globaldce` trim the stdlib instantiations never reached (HashMap ×N).
  Removing either layer would break either the IPO of the user code or the size of the binary.
- **Fix**: **none** — preserve both. A strong point of the chain: the minimal visibility is obtained through
  linkage, without ever depending on a `-fvisibility=hidden` on the driver side.
- **Ref**: `declare.rs:75-78`, `post_link.rs:31-70`.

---

## Synthesis

| Severity | Finding | Expected gain |
|---|---|---|
| S3 | `main` exported with default visibility | micro-`.dynsym` (`hidden`) |
| S4 | Internalisation dependent on the knob / stdlib merge | IPO robustness outside the CLI |
| S4 | Double internalisation emission + post-link | — (preserve) |

**Verdict**: symbol visibility is **the strongest link of the chain**: Axle obtains the equivalent of
`-fvisibility=hidden` through double internalisation (`Internal` linkage at emission + `internalize_post_link`),
which opens IPO/`globaldce`/ICF on all Axle code, and `--exclude-libs,ALL` keeps the archive symbols out of
the `.dynsym`. The only remaining leak is `main`, `External` out of necessity (the crt resolves it) but
exported with a *default* visibility that nothing needs — a `hidden` visibility cleans it up at no cost.
Do not remove anything from the two internalisation layers.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `main` keeps default visibility and is exported in `.dynsym` | Not started | `set_visibility(Hidden)` on the entry point in `crates/3-codegen/axle_codegen/src/post_link.rs` / `hir_codegen/functions/declare.rs` | §886 |
| The internalisation knob is off by default: a final-binary path that forgets it loses IPO silently | Not started | `crates/3-codegen/axle_codegen/src/compiler/mod.rs` (`internal_linkage_default`), `compiler/pipeline.rs` (`stdlib_merged` gate) | §889 |
