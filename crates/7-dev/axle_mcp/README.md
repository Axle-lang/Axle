# axle-mcp

**Layer L4** — MCP server driver fronting the Axle compiler as a library.

An **MCP (Model Context Protocol) server** that fronts the Axle compiler
so an AI agent can build and inspect Axle code cheaply — inline snippets,
single files, or whole projects — through **verdict-first, token-thin**
tools instead of shelling out to `axle` and re-reading multi-thousand-line
dumps.

It links the compiler **as a library** (no `--format=json` needed): the
`.ll` and the HIR come back as in-memory strings, diagnostics come back as
typed structs. Every tool returns one small JSON envelope; the heavy data
is returned only when a query asks for it, and is always bounded.

## Why

An agent working on Axle by hand burns tokens: it runs
`axle build --emit=llvm`, gets a file of thousands of lines, re-reads all
of it, and iterates blind. `axle-mcp` replaces that with a question →
answer loop: ask for `axle_llvm { mode: "grep:call" }` and get back only
the matching lines with line numbers.

## Tools

| Tool | What it does |
|------|--------------|
| `axle_check` | Sema only (fast, no codegen) → verdict + structured diagnostics. The cheapest feedback loop. `deep: true` also lowers to LLVM IR (no optimisation, no link) and verifies the module, so a program sema accepts and codegen would refuse fails here too; the verdict and diagnostics keep the same shape. |
| `axle_build` | Full pipeline → `binary` / `object` / `bitcode` artefact + diagnostics. |
| `axle_run` | Compile **and execute**, bounded (hard timeout, drained + capped output) → exit + stdout/stderr. |
| `axle_hir` | Filtered HIR: `summary` (per-function counts — locals split immutable/mutable, plus globals & types) \| `fn:<name>` \| `spy` (every read/write site of a binding — needs `fn`+`name`) \| `full` (bounded). |
| `axle_llvm` | Filtered `.ll`: `summary` \| `fn:<name>` \| `grep:<pattern>` \| `full` (bounded). Never the whole module blindly. |
| `axle_ast` | Filtered AST (lex+parse only): `summary` \| `decl:<name>` \| `full`. Single-source (inline \| file). |
| `axle_fmt` | The canonical layout (`axle fmt`, format-on-save and this tool agree): `check` (verdict only) \| `diff` (+/- line script) \| `full` (the formatted text). Config from the file's owning project; un-parseable source returned untouched with its diagnostics. Single-source (inline \| file). |
| `axle_facts` | The sema facts codegen reads: `may_throw`, `uses_arena`, `inline_hint`, `returns_owned_string`, … and, per class, its `sharing` verdict |
| `axle_own` | Ownership per **binding**: who aliases it, which call / constructor sites it was handed to, and where it is released — or that it never is. `unreleased: true` is the leak list. |
| `axle_verify` | Re-parse the emitted IR and run `module.verify()` — independent validity + round-trip check. |
| `axle_expect_fail` | Assert the input fails with the expected `Exxxx` codes (`compile_fail` fixture authoring). |
| `sandbox_new` / `sandbox_write` / `sandbox_list` / `sandbox_clean` | Disposable workspace under the OS temp dir (`<tmp>/axle-mcp/`). |
| `axle_doctor` | Is the environment sound? Sema + codegen a canary, fold in stdlib freshness. |
| `axle_stdlib_freshness` | Do the stdlib sources on disk still match this binary's embedded bitcode? Content-addressed (via `axle_stdlib_drift::source_drift`), so a touch/checkout alone is not stale. |

### Ownership (`axle_own`)

Where the spy answers *where a binding is touched*, this answers *who owns it
and where it dies*. The two are kept apart on purpose — one fact, one place.

```jsonc
{ "inline": "…", "unreleased": true }
// → { "verdict": "pass", "summary": "1 owning binding(s) with no release and 0 value(s) no name holds, across 1 function(s)",
//     "data": { "functions": [ { "function": "main", "locals": [
//       { "name":"s", "type":"string", "owns_storage":true,
//         "aliases":[], "aliased_by":[], "handed_to":[],
//         "released":false, "released_by":[], "why_not_released":[] } ], "unnamed":[] } ] } }
```

`released_by` names the statement the compiler inserted —
`DropOwnedObject`, `FreeArray`, `DropArray`, `StringFree`, `DropEnumPayload`,
`CloseStdlibHandle`, `StackDtor` — or `Free (written by hand)` for a `drop`
the author wrote. A compiler-decided release and an author's read the same,
which is the point: the question "who frees this" has one answer whoever
decided it.

Not every release is a statement. An FFI-owned `string` carries its release as
the `owns_ffi_string` stamp on its local, and codegen emits `axle_string_free`
at scope exit by reading that field (CONV-004: the fact lives on the local, and
codegen reads it rather than mirroring it). It is reported as
`owns_ffi_string (scope-exit string free)`. Counting it matters: a view that
read only the body called every owned string a leak, and a leak list that cries
wolf is one nobody reads twice.

**An unreleased owning binding is not automatically a bug.** The conservative
default leaks rather than risk a double free: `returns_fresh` classifies
anything it cannot prove as not-owned, so a returned allocation shows as
unreleased in the function that made it — correctly, because its caller owns
it. The list is *where the compiler declined to prove ownership*, which is the
list worth reading.

`why_not_released` on a binding that owns storage and has no release lists the
refusals the decision journal filed about it (`why`, `unblock`, `detail`), and
those filed about the function its value came from: `holder.view()` may
hand back a field, so a name given to its result may not free it. It is empty when none was filed,
as for a value handed to a new holder.

`unnamed` lists what the function computes, owns and never releases because no
name holds it (`c ? read(make()) : 0`). It belongs to no binding, so a `local`
filter leaves it out.

The opposite failure is not reported because it cannot occur: `axle_sema_kernel`'s
`ReleaseLedger` files one release per backing and refuses a second, so this
view can show a missing release and never a duplicated one.

**`sharing`** on each binding of a class type says whether the class may have
several holders: `"sole"`, `"counted"`, or `"unrepresentable"` (it needs a count
and cannot carry one). `null` for a binding that points at no class. The ledger
above bounds the releases of one backing; this is the question it cannot see,
a slot of an array field receiving an object another place already holds.
`axle_facts` lists the same verdict per class under `classes`, with the sites
that decided it (`because`), and `axle_why { target: "not:sharing" }` names each
site and what would unblock it.

### Binding spy (`axle_hir { mode: "spy" }`)

Track how one variable flows without eyeballing a whole HIR dump. Keyed on the
resolved binding id (not text), so it never confuses `x` with `xs` / `max`:

```jsonc
{ "inline": "…", "mode": "spy", "fn": "compute", "name": "total" }
// → { "verdict": "pass", "summary": "`total`: 2 read(s), 1 write(s)",
//     "data": { "binding": { "name":"total", "kind":"local", "ty":"i32", "mutable":true },
//               "reads": 2, "writes": 1,
//               "accesses": [ { "node_id":…, "role":"write", "line":4, "col":5 }, … ] } }
```

`name` resolves to a local, then a param (scoped to `fn`), else a program-wide
global. A global has no writable lvalue, so its spy reports read sites only.
The spy compiles without `const_fold`, which replaces every read of an integer
binding with its value: the sites it reports are the ones the source wrote.
The summary's `locals_immutable` count and a binding's `mutable:false` both mean
*sema-proven never reassigned* (`slot_class`), not the source spelling — which
is checked (E0004) then dropped at lowering; read it from `axle_ast`
(`mutability: "let"|"let mut"`) when the source form is what you need.

### Input model

Every compile tool takes exactly one of:

```jsonc
{ "inline": "fn main() : void { Console::println(\"hi\"); }" }
{ "file": "path/to/prog.axle" }
{ "project": "path/to/dir" }   // directory holding axle.toml
```

Every compile tool also takes the target the way `axle build` does, and an absent key is
the portable baseline:

| Key | Meaning |
|---|---|
| `target_cpu` | an LLVM CPU name (`x86-64-v3`, `znver4`, …) or `native` |
| `target_features` | LLVM's feature list, e.g. `+avx2,+fma` |

Sema plans the lane widths and the fusing licence for that target and codegen
emits for it, so a request never measures a program no build produces. A value
that is not a string is refused rather than read as the baseline. `axle_matrix`
takes the same two keys per configuration, which makes the target an axis of
the comparison, and accepts a `project` source beside `inline` and `file`.

### Response envelope

```jsonc
{
  "verdict": "pass",            // pass|fail|stale|fresh|broken|degraded|empty|created|deleted|blocked
  "summary": "1 define(s), 23 line(s) IR",
  "data": { /* only when a mode/query asked for it, always bounded */ },
  "diagnostics": [ /* { code, span:{line,col,...}, hint } */ ],
  "truncated": false,           // true → payload was cut to budget
  "error": { "class": "TOOLCHAIN|DOMAIN|TOOL", "blame": "...", "actionable": "..." }
}
```

The three error classes are the anti-scam core: an agent never debugs
correct Axle code when the real fault is a broken toolchain (`TOOLCHAIN`)
or a bad call (`TOOL`); only `DOMAIN` means "fix the code".

### Token controls

Every response is verdict-first, `data` is filled only on request, and
output is bounded. Two knobs trade tokens for completeness explicitly:
`budget` (bytes for a `full` HIR/LLVM/AST dump, default 14000) and `max`
(grep hits per page, default 200). Diagnostics are capped per response
(25) with `truncated: true` when there are more.

## Build

Requires LLVM 21 (as the rest of the workspace — `llvm-config` on `PATH`
or `LLVM_SYS_211_PREFIX` set).

```bash
cargo build -p axle_mcp --release   # produces target/release/axle-mcp
```

The release binary is the one a client launches, and the compiler is linked into
it: after a change to a compiler crate, rebuild with this same command
(`cargo build --release -p axle_mcp`, the one `axle_restart` and
`axle_stdlib_freshness` print) and then call `axle_restart`. A debug build
refreshes a binary nobody runs, and the restarted server keeps answering from
the old compiler.

## Register with an MCP client

The server speaks JSON-RPC 2.0 over stdio. Point any MCP client at the
binary.

Claude Code:

```bash
claude mcp add axle -- /absolute/path/to/axle-mcp
```

Generic `mcpServers` config:

```jsonc
{
  "mcpServers": {
    "axle": { "command": "/absolute/path/to/axle-mcp", "args": [] }
  }
}
```

Run it from within the source checkout so `axle_stdlib_freshness` can find
the stdlib sources (`axle_stdlib::STDLIB_SOURCE_DIR`); outside a checkout it
reports `unknown` rather than a false stale. The disposable sandbox lives
under the OS temp directory, never in the working tree.

## Safety

- All execution is bounded: hard timeout + a 256 KiB output cap, output
  drained on threads so a chatty program can't dead-lock.
- Sandbox writes are confined to `<os-temp>/axle-mcp/` — a session or
  file name with a separator or `..` is rejected.
- No network is used by the server itself.
