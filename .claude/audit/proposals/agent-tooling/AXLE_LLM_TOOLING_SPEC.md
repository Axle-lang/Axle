# Axle — LLM-first semantic tooling specification

> Last review: 2026-11-29

> **Status**: design draft. **None of these commands exists** — the `axle` binary today exposes `new`, `build`, `run`, `check`, `ports`, `fmt`, `bench`, `profile`, `toolchain`
> (`crates/6-tools/axle_cli/src/cli_args.rs`).
> **Scope**: commands of the `axle` binary (and `axle <sub>`) meant to analyse, document, generate and evolve user `.axle` code. None of these commands applies to the Rust code of the compiler itself.
> **Primary target**: LLM agents (Claude Code, etc.) working on Axle projects. Secondary target: human developers.
>
> **Overlap to settle before resuming**: the repository already serves agents through an **MCP server** (`crates/7-dev/axle_mcp/`) — families `health`, `sandbox`, `compile`,
> `ir`, plus `axle_facts` / `axle_verify` / `axle_matrix`. The families `search.*` /
> `api.*` / `docs.*` still unbuilt are listed in
> [`AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md).
> One capability is not built twice: each family below must say whether it is a CLI subcommand or an MCP tool.
>
> **What the MCP server already serves from family 2 (§4), for a single source and not for a project**: `axle_own` (§4.1, the life of each binding: alias, moves, release),
> `axle_why` (§4.2 the allocation tier chosen and refused per site, §4.5 the vectorisation decision of a loop and what blocks it), `axle_facts` (§4.3, `throws` and `escapes` per function). Still not served: the per-project and per-signature view (`--summary`, the
> walk `--from main`), `axle async` (§4.4), and families 1, 3, 4 and 5.

---

## Table of contents

1. [Preamble — guiding principles](#1-preamble--guiding-principles)
2. [Cross-cutting conventions](#2-cross-cutting-conventions)
3. [Family 1 — Structural exploration](#3-family-1--structural-exploration)
   - `axle tree`
   - `axle docs`
   - `axle calls`
   - `axle types`
4. [Family 2 — Axle-specific analyses](#4-family-2--axle-specific-analyses)
   - `axle ownership`
   - `axle escape`
   - `axle exceptions`
   - `axle async`
   - `axle simd`
5. [Family 3 — Evolution over time (git × HIR)](#5-family-3--evolution-over-time-git--hir)
   - `axle compare`
   - `axle since`
   - `axle hotzones`
   - `axle whatif`
   - `axle reach`
   - `axle dups`
6. [Family 4 — Mass documentation generation](#6-family-4--mass-documentation-generation)
   - General flow
   - `axle doc-gen plan / pack / apply / review / run / rollback`
   - Guardrails
7. [Family 5 — Semantic scaffolding](#7-family-5--semantic-scaffolding)
   - Overview
   - Grammar of the ASCII tree format
   - `axle scaffold / add / from-interface / round-trip / status`
8. [Combined workflows](#8-combined-workflows)
9. [Annexes](#9-annexes)

---

## 1. Preamble — guiding principles

The Axle tooling is designed so that an LLM can operate an Axle project without ever leaving the semantic ground. Four principles structure everything that follows:

**Principle 1 — Every output is consumable by an LLM.** No ANSI colours in the output channel, no decorative Unicode borders (the tree characters `├ └ │ ─` are OK, they are parsable), deterministic order, single-character prefixes for grep (`+ - ~ = > < ! ?`).

**Principle 2 — The compiler does not talk to LLMs directly.** Any command that involves generative intelligence produces or consumes JSONL. The LLM part is externalised to a wrapper chosen by the user. Consequence: `axle` has no network dependency, no API key, no model configuration.

**Principle 3 — Unix composability.** Stdin/stdout, NDJSON pivot, clean exit codes. `axle tree --flat --pub | grep UserStore | axle docs --stdin` must work.

**Principle 4 — Anything that modifies code is paranoid.** Dry run by default, invariant checking after modification, automatic backups, refusal outside version control. The compiler writes to source files only when the user has explicitly asked.

---

## 2. Cross-cutting conventions

### 2.1 Canonical symbols

Universal format to refer to an Axle entity:

```
<file-path>::<qualified-name>
```

Examples:

```
src/services/user_store.axle::UserStore::find_by_email
src/main.axle::main
src/models/user.axle::User
src/models/user.axle::User::email          # field
stdlib::collections::List::push            # stdlib
```

The path may be omitted when the `qualified-name` is unambiguous in the current scope. All commands accept `--by-id <FunctionId>` for cases where the path is not stable across commits.

### 2.2 Single-character prefixes

Used systematically in the first column of an output line for grep-ability:

| Prefix | Meaning |
|---------|------|
| `+` | addition |
| `-` | removal |
| `~` | modification |
| `=` | unchanged |
| `>` | outgoing call |
| `<` | incoming call |
| `!` | warning / anomaly / non-conformity |
| `?` | unresolved / unknown |
| `✓` | OK (human outputs only) |
| `✗` | KO (human outputs only) |

### 2.3 Global flags

Available on all commands unless stated otherwise:

```
--json                  JSON output (structured, for scripts)
--ndjson                NDJSON output (streaming, for pipelines)
--budget <tokens>       Intelligent truncation that preserves diversity
--filter <regex>        Filter on symbols
--scope <glob>          Restricts to a subtree (e.g. src/services/)
--at <git-ref>          Snapshot of the HIR at a given commit
--no-noop               Hides unchanged entries (useful in a diff)
--quiet / -q            Suppresses headers and statistics
```

### 2.4 Pivot format between commands

NDJSON, one entity per line:

```json
{"id": "src/x.axle::Foo::bar", "kind": "method", "file": "src/x.axle", "line": 42, "sig": "fn bar(self) : void"}
```

Any command that accepts input on stdin can consume this format with `--stdin`.

---

## 3. Family 1 — Structural exploration

### 3.1 `axle tree` — ASCII inventory

Lists **all the entities** of a directory as a tree. It is a pure structural inventory: no call relations, no documentation, no body.

#### Default output (`--sigs`)

```
$ axle tree src/

src/
├── main.axle
│   └── fn main() : void
├── config.axle
│   ├── class Config
│   │   ├── field path : string
│   │   ├── field max_users : i32
│   │   ├── constructor(path : string)
│   │   └── fn load(self) : Config ! IoError, ParseError
│   └── fn default_path() : string
├── models/
│   └── user.axle
│       └── class User
│           ├── field id : i64
│           ├── field email : string
│           └── field name : string
└── services/
    ├── user_store.axle
    │   ├── class UserStore
    │   │   ├── field users : ArrayList<Shared<User>>
    │   │   ├── field db : Shared<Database>
    │   │   ├── constructor(db : Shared<Database>)
    │   │   ├── fn add_user(self, user : own User) : void
    │   │   ├── fn find_by_email(self, email : string) : User | null ! DbError
    │   │   └── fn all_users(self) : ArrayList<Shared<User>>
    │   └── enum UserError { NotFound, DuplicateEmail, DbDown(string) }
    └── auth.axle
        ├── trait AuthProvider
        │   ├── fn authenticate(self, token : string) : User | null
        │   └── fn refresh(self, token : string) : string ! AuthError
        ├── class JwtAuth : AuthProvider
        └── const JWT_SECRET_ENV : string
```

#### `--flat` mode (grep-able)

```
$ axle tree src/ --flat --pub

src/main.axle::main
src/config.axle::Config
src/config.axle::Config::path
src/config.axle::Config::max_users
src/config.axle::Config::load
src/config.axle::default_path
src/services/user_store.axle::UserStore::find_by_email
...
```

#### Flags

```
--sigs                  (default) full signatures
--names                 names only (more compact)
--flat                  one path::symbol per line, no tree
--depth N               limits the directory depth
--kind class,enum,fn    filters by kind of entity
--pub                   only public entities
--mark <ref>            adds +/~/- against a git ref
--counts                aggregates into counters (n files, n classes, ...)
```

---

### 3.2 `axle docs` — documentation extraction

Extracts the axdocs of a scope, formatted for LLM consumption.

#### Default output

```
$ axle docs src/services/

────────────────────────────────────────
src/services/user_store.axle::UserStore
class UserStore
────────────────────────────────────────
A thread-safe in-memory store for users, backed by a shared database
handle. Used as the single source of truth for user lookups across
HTTP handlers.

────────────────────────────────────────
src/services/user_store.axle::UserStore::add_user
fn add_user(self, user : own User) : void
────────────────────────────────────────
Add a new user to the store. Consumes the user (`own`) — the caller
cannot reuse it after this call.

────────────────────────────────────────
src/services/user_store.axle::UserStore::find_by_email
fn find_by_email(self, email : string) : User | null ! DbError
────────────────────────────────────────
Look up a user by email address. Returns null when no user matches —
this is not an error. Throws DbError only on connection failure.

# Example
let user : User | null = store.find_by_email("alice@example.com");

────────────────────────────────────────
src/services/user_store.axle::UserStore::all_users
fn all_users(self) : ArrayList<Shared<User>>
────────────────────────────────────────
(no documentation)
```

#### Occurrence search

```
$ axle docs src/ --grep "thread.?safe"

────────────────────────────────────────
src/services/user_store.axle::UserStore
class UserStore
────────────────────────────────────────
A thread-safe in-memory store for users, backed by a shared database
                                                ^^^^^^^^^^^^
```

The match is highlighted with `^^^^` on the following line (no colour, does not break a copy-paste).

#### Flags

```
--min                   first sentence only (synopsis)
--full                  (default) full documentation
--missing               list only entities WITHOUT documentation
--grep <regex>          filter by documentation content (may be repeated, AND)
--grep-not <regex>      exclusion
--list                  short form: just path::symbol
--pub                   only public entities
--kind class,fn,...     filter by kind
--markdown              clean markdown output (## instead of separators)
--with-source           adds the first 3-5 lines of the body
--no-examples           do not search inside code fences
--recursive             for a class: include its methods
--max-lines N           truncates very long docs
```

#### Derived useful cases

```
$ axle docs src/ --grep "TODO|FIXME|XXX" --list      # documentation debt
$ axle docs src/ --grep "deprecated" --kind fn       # API to remove
$ axle docs src/ --missing --pub                     # to document
```

---

### 3.3 `axle calls` — call graph

Several modes depending on the question asked.

#### `--from` mode (descending call graph)

```
$ axle calls --from main --depth 3 -p ./myapp.axle

main
├─> Console.println                        [stdlib, FFI]
├─> Config.load                            [config.axle:14]
│   ├─> File.read_to_string                [stdlib]
│   └─> Json.parse                         [stdlib, ! ParseError]
├─> UserStore::new                         [user_store.axle:8]   → Shared<UserStore>
└─> run_server (own UserStore)            [server.axle:22]
    ├─> Http.listen                        [stdlib, async]
    └─> handle_request                     [server.axle:45]
        ├─> UserStore::find_by_email       [user_store.axle:31]
        └─> Response.json                  [stdlib]
```

Enriched annotations:
- `[stdlib]` vs `[stdlib, FFI]` vs `[file:line]` — origin
- `→ Shared<UserStore>` — return type with ownership
- `! ParseError` — inferred exception flow
- `async` — async propagation made visible

#### `--to` mode (inverted call graph)

```
$ axle calls --to UserStore::find_by_email

UserStore::find_by_email
├─< handle_request                         [server.axle:51, 1×]
├─< tests::find_existing_user              [tests/test_users.axle:14, 1×]
└─< tests::find_missing_user               [tests/test_users.axle:21, 1×]
```

#### Complementary modes

```
$ axle calls --unused --pub                # public functions never called
$ axle calls --cycles                      # cycles and recursions, grouped into SCCs
$ axle calls --redundant                   # isomorphic subgraphs (refactoring candidates)
$ axle calls --hot --top 10                # the most called functions
$ axle calls --depth-rank                  # the deepest functions
$ axle calls --cross-module                # module × module matrix
```

`--redundant` hashes the subtrees of `HirExprKind`/`HirStmtKind` and reports the isomorphic ones. It detects semantic copy-paste that textual clone detection misses.

---

### 3.4 `axle types <T>` — type-centred exploration

```
$ axle types User

defined: src/models/user.axle:8
kind: class
fields: 3 (id, email, name)
methods: 4 inherent
constructors: 1 (in user.axle), invoked at 12 sites
matched in: 0 functions
referenced as type in: 14 signatures across 6 files

implementors: (n/a, not a trait)
subclasses: (none)

callers of constructor:
  src/services/user_store.axle::UserStore::add_user
  src/models/user.axle::User::from_row
  ...
```

---

## 4. Family 2 — Axle-specific analyses

These commands exploit invariants that a generic parser **cannot** produce. This is the strong differentiator of the Axle tooling.

### 4.1 `axle ownership` — ownership & lifetimes

```
$ axle ownership src/services/user_store.axle

UserStore::add_user(self, user : own User)
  param `user`     own User       consumed at line 14 (stored in self.users)
                                  ✓ no E0501 risk

UserStore::find_by_email(self, email : string)
  param `email`    borrowed       string, read-only, lifetime: call scope
  return           User | null    borrowed from self.users
                                  ⚠ caller cannot mutate self while holding result

UserStore::all_users(self)
  return           ArrayList<Shared<User>>   refcount +1 on each call
                                        hint: prefer .as_slice() for read-only
```

Also flags:
- useless `mut<T>` (E0281)
- potential moves that violate the API (E0501)
- lambda captures that capture by `own` without declaring it

---

### 4.2 `axle escape` — escape analysis exposed

```
$ axle escape src/server.axle

handle_request:
  ✓ Response.json(...)         line 47   →  Stack    (no escape)
  ✓ String concat in log msg   line 49   →  Arena    (request-scoped)
  ✗ User { ... } constructor   line 52   →  Shared   (returned to caller)
                                          hint: returning mut<User> would promote to Stack

run_server:
  ✓ Listener instance          line 24   →  Stack
  ✓ Request batches            line 31   →  Arena
```

Global statistics:

```
$ axle escape src/ --summary

47 allocations analyzed:
  Stack    : 23 (49%)   ← escape-promoted
  Arena    : 18 (38%)
  Shared   :  4 ( 9%)
  Heap     :  2 ( 4%)   ← raw `new` not promoted
```

---

### 4.3 `axle exceptions` — propagation of the `!` clause

```
$ axle exceptions --from main

main can raise: (none — all caught)
├─ Config.load              !  IoError, ParseError
│  └─ caught at main:8       → ConfigError (rethrow as)
├─ run_server               !  IoError
│  ├─ Http.listen           !  IoError
│  └─ handle_request        !  DbError (caught), HttpError (rethrow)
└─ caught at main:14         → log + exit(1)
```

Also available:

```
$ axle exceptions --uncaught               # exceptions that bubble up to an entry point
$ axle exceptions --catch-all              # generic try/catch (anti-pattern)
$ axle exceptions --silent                 # catch that neither rethrows nor logs (suspicious)
```

---

### 4.4 `axle async` — async/await boundaries

```
$ axle async src/server.axle

async fn run_server(store : own UserStore)
  await points: 1
    line 24    Http.listen(...)        → suspends task

async fn handle_request(req : Request)
  await points: 3
    line 47    db.query(...)           → suspends task
    line 52    template.render(...)    → suspends task
    line 58    Response.json(...).send()  → suspends task

  ⚠ holds reference to req across await at line 47
    → req must be Send-safe (currently borrowed, OK)
```

Overview:

```
$ axle async --summary

12 async functions across 5 files.
3 sync→async boundaries (callers from sync code, requires .block_on()).
1 async→sync boundary (sync call from async, OK).
```

---

### 4.5 `axle simd` — auto-vectorisation results

```
$ axle simd src/math/vector.axle

Vector3::normalize
  ✓ inner loop at line 18    vectorized as 4x f32
                             SIMD ops: load → mul → hsum → rsqrt → mul → store

Matrix::multiply
  ✗ inner loop at line 32    NOT vectorized
                             reason: irregular memory access pattern
                             hint: transpose B before the loop

dot_product
  ✓ loop at line 8           vectorized as 8x f32 (AVX2)
```

---

## 5. Family 3 — Evolution over time (git × HIR)

The founding idea: replace the textual diffs with semantic diffs produced from the HIR serialised at each commit. The Axle HIR is fully resolved (types, call targets, storage), so a HIR diff requires no additional compilation — only a serialisation.

### 5.1 `axle compare <ref-a> <ref-b>` — HIR diff

```
$ axle compare HEAD~3 HEAD --scope src/services/

~ src/services/user_store.axle::UserStore::find_by_email
  sig:  return type +null     (was: User, now: User | null)
  body: 12→14 stmts, +1 null-check at line 9
  callers: 2 (1 needs update — handle_request unwraps without null check)

+ src/services/user_store.axle::UserStore::find_by_id
  defined at line 38
  callers: 0 (newly added)

- src/services/user_store.axle::UserStore::find_legacy
  was at line 67 (removed)
  last callers: 0

~ src/services/user_store.axle::UserStore::add_user
  sig:  unchanged
  body: identical
  flag: =noop

summary: 1 added, 1 removed, 2 modified (1 noop), 1 sig-breaking change
```

Flags:

```
--callgraph-impact      extends to the transitive callers
--llvm                  descends to the emitted IR
--invariants            reruns the checks (E0001, E0501, E0005, ...)
--breaking-only         hides compatible changes
```

---

### 5.2 `axle since <ref>` — topological HIR changelog

Ordered **by depth in the call graph** (leaves first, entry points after), not chronologically. An LLM reads in the order from primitives towards usages.

```
$ axle since HEAD~10

# Leaves (primitives, low-level)
~ stdlib::collections::List::push       sig: +param hint : SizeHint
+ src/util/hash.axle::fast_hash

# Mid-tier
~ src/services/user_store.axle::UserStore::find_by_email   return type +null
+ src/services/user_store.axle::UserStore::find_by_id

# Roots (entry points)
~ src/server.axle::handle_request       no direct change (ripple from find_by_email)
~ src/main.axle::main                   no direct change
```

---

### 5.3 `axle hotzones <git-range>` — semantic instability

Git × HIR crossing: functions modified N times recently, an indicator of unstable zones.

```
$ axle hotzones --since 3.weeks

src/services/user_store.axle::UserStore::find_by_email   8 modifications, 4 authors
src/codegen/strings.axle::concat                         5 modifications, 1 author
src/parser/expr.axle::parse_call                         4 modifications, 2 authors
```

---

### 5.4 `axle whatif <symbol> --change <kind>` — impact analysis

```
$ axle whatif src/services/user_store.axle::UserStore::find_by_email --change sig

If you change `find_by_email` signature:
  direct callers:    3
  transitive impact: 17 functions reach it (across 4 files)
  test impact:       8 test samples touch this path
  watchdogs at risk: tests/integration_users.axle::test_user_lookup
```

It is a semantic `git grep`: no textual false positives, it climbs through indirections (`Box<dyn>`, trait dispatch, generic monomorphisation).

---

### 5.5 `axle reach <symbol>` — reachability paths

All the paths from a public entry point to the given symbol. Useful to answer "at what point is this function really reached?".

```
$ axle reach stdlib::arena::axle_arena_allocate

3 distinct entry-paths reach this function:
  main → handle_request → User::from_row → ABI_ARENA_ALLOC       (hot, ∀ request)
  main → Config.load → Json.parse → ABI_ARENA_ALLOC              (cold, startup only)
  test::* → ...                                                  (test-only)
```

---

### 5.6 `axle dups` — structural HIR duplication

Isomorphic hash of the subtrees of `HirExprKind` / `HirStmtKind`, grouped by cluster. Detects semantic copy-paste.

```
$ axle dups --min-size 8

cluster #1 [score 0.97, 4 occurrences, body size 14 stmts]:
  src/handlers/users.axle::list_users          lines 12-30
  src/handlers/products.axle::list_products    lines 14-32
  src/handlers/orders.axle::list_orders        lines 18-36
  src/handlers/invoices.axle::list_invoices    lines 22-40
  shared shape: validate-input → query-db → paginate → render-json
  suggestion: extract generic `list_resource<T>` helper
```

---

## 6. Family 4 — Mass documentation generation

### 6.1 Overview

```
                  ┌───────────────────────────────┐
   tree --missing │ 1. INVENTORY (axle doc-gen plan)
                  └──────────┬────────────────────┘
                             ▼
                  ┌───────────────────────────────┐
   calls / docs   │ 2. CONTEXT PACK (axle doc-gen pack)
   ownership      │ Bundles everything an LLM must know
   escape         │ to write the docs without hallucinating
                  └──────────┬────────────────────┘
                             ▼
                  ┌───────────────────────────────┐
                  │ 3. LLM (external, JSONL in/out)
                  │ Receives context, writes docs
                  └──────────┬────────────────────┘
                             ▼
                  ┌───────────────────────────────┐
   doc-gen apply  │ 4. APPLY (axle doc-gen apply)
                  │ Insert at the right places,
                  │ atomic, verified, reversible
                  └───────────────────────────────┘
```

Four steps, debuggable separately. Each step produces a persistent artefact (`.jsonl`) that the user can inspect.

---

### 6.2 `axle doc-gen plan` — inventory

```
$ axle doc-gen plan src/ --missing --pub > docs.plan.jsonl

planned 23 entities across 7 files (12 fns, 8 methods, 2 classes, 1 enum).
output: docs.plan.jsonl
next:   axle doc-gen pack docs.plan.jsonl > docs.context.jsonl
```

Flags:

```
--missing               (default) entities without documentation
--stale                 signature diverging since the last documentation
--update                force regeneration of what already has documentation
--kind fn,class         filter
--scope <glob>          restriction
--exclude <glob>        exclusion
--max N                 limits the size of the plan
```

---

### 6.3 `axle doc-gen pack` — context bundle

For each entity, produces one JSONL line with **everything an LLM must know** to write a correct documentation:

```json
{
  "id": "src/services/user_store.axle::UserStore::find_by_email",
  "kind": "method",
  "file": "src/services/user_store.axle",
  "insert_at": {"line": 31, "column": 5, "anchor_hash": "a3f9b21c"},
  "signature": "fn find_by_email(self, email : string) : User | null ! DbError",
  "owner": {
    "kind": "class",
    "name": "UserStore",
    "doc": "A thread-safe in-memory store for users..."
  },
  "body_preview": "    let row = self.db.query_one(...);\n    if (row == null) { return null; }\n    return User.from_row(row);",
  "body_lines": 12,
  "ownership": {
    "params": [{"name": "email", "mode": "borrowed", "type": "string"}],
    "return": {"mode": "borrowed", "type": "User | null"}
  },
  "exceptions": ["DbError"],
  "callers": [
    {"id": "src/server.axle::handle_request", "count": 1, "context": "auth check"},
    {"id": "src/tests/test_users.axle::find_existing", "count": 1}
  ],
  "calls_out": [
    {"id": "stdlib::Db::query_one", "raises": ["DbError"]},
    {"id": "src/models/user.axle::User::from_row"}
  ],
  "sibling_docs": [
    "UserStore::add_user — Add a new user to the store...",
    "UserStore::all_users — (no documentation)"
  ],
  "project_style": {
    "tone": "concise-technical",
    "examples": "encouraged",
    "max_lines": 12
  }
}
```

Point-by-point justifications:

- **Full `signature`** — the LLM sees the ownership keywords and the `!` clause, and does not write "throws nothing" on a function that raises.
- **`owner.doc`** — a tone consistent with the parent class.
- **`body_preview`** — 5 to 10 lines: understanding of the algorithm, without a risk of paraphrasing the implementation.
- **`callers` with `context`** — the function used for an "auth check" is documented differently.
- **`calls_out` with its `!` clause** — origin of the propagated exceptions, without invention.
- **`sibling_docs`** — implicit examples of style.
- **`project_style`** — extracted from a `.axle/docstyle.toml` or inferred statistically.
- **`anchor_hash`** — hash of the line preceding the insertion, verified at apply.

---

### 6.4 The LLM produces `docs.generated.jsonl`

Expected return format:

```json
{
  "id": "src/services/user_store.axle::UserStore::find_by_email",
  "anchor_hash": "a3f9b21c",
  "doc": "Look up a user by email address. Returns null when no user matches — this is not an error.\n\nThrows DbError only on connection failure, never on missing rows."
}
```

The `anchor_hash` is repeated: it is the signature that the documentation was indeed generated from the context provided.

---

### 6.5 `axle doc-gen apply` — writing

```
$ axle doc-gen apply docs.generated.jsonl --dry-run

src/services/user_store.axle
  ~ UserStore::find_by_email   line 31    +8 lines doc
  ~ UserStore::all_users       line 47    +4 lines doc

src/services/cache.axle
  ~ Cache::evict               line 22    +3 lines doc
  ! Cache::resize              line 88    SKIPPED (anchor mismatch — file changed since pack)

src/models/user.axle
  ~ User::from_row             line 14    +6 lines doc

20 inserts, 0 conflicts, 3 skipped.
no files modified (--dry-run). re-run without --dry-run to apply.
```

---

### 6.6 Guardrails (in order of importance)

1. **`--dry-run` by default** — `--write` must be passed explicitly to modify files.
2. **Verification of the `anchor_hash`** — if a line changed between `pack` and `apply`, skip with `!`. No silent overwrite.
3. **Verification that the documentation compiles** — re-runs lexer + parser on the file after insertion (in memory). If it fails, the patch is rejected.
4. **Atomicity per file** — all the documentation of a file, or none.
5. **Automatic backup** — `.axle-docs.backup/<timestamp>/` with the originals. `axle doc-gen rollback` restores.
6. **Refusal outside VCS** — refusal to modify a file that is not committed. `--force` overrides.
7. **Size limit** — refusal to insert a documentation longer than N lines (default 30). An LLM that dumps 80 lines onto a 5-line function is probably hallucinating.
8. **Idempotence** — running the same `apply` twice changes nothing the second time.

---

### 6.7 Convenience modes

#### `axle doc-gen run` — pipeline in one command

```
$ axle doc-gen run src/ --missing --llm <command> --write
```

A wrapper that chains the 4 steps, passing `<command>` to the LLM step (which must read JSONL on stdin and write JSONL on stdout). `--dry-run` remains implicit unless `--write` is given.

#### `axle doc-gen review` — interactive review

```
$ axle doc-gen review docs.generated.jsonl

────────────────────────────────────────
src/services/user_store.axle::UserStore::find_by_email
────────────────────────────────────────
Look up a user by email address. Returns null when no user matches —
this is not an error.

Throws DbError only on connection failure, never on missing rows.

[a]ccept  [s]kip  [e]dit  [r]egenerate  [q]uit
> _
```

TUI mode for the workflows where one wants to reread before `apply`.

#### `axle doc-gen rollback` — restoration

```
$ axle doc-gen rollback                    # last backup
$ axle doc-gen rollback --list             # lists the backups
$ axle doc-gen rollback 2026-05-22T14-03   # specific backup
```

---

## 7. Family 5 — Semantic scaffolding

### 7.1 Overview

The inverse of exploration: one supplies a **semantic tree**, the compiler produces the matching `.axle` files, with resolved signatures and stubbed bodies. The generated code **compiles immediately** — each stub `throw UnimplementedError(...)` is syntactically and semantically valid.

### 7.2 Grammar of the ASCII tree format

A single format for the scaffolds. Exact symmetry with the output of `axle tree --sigs`.

#### Branch characters

```
├ └ │ ─    (standard Unicode, recommended)
| + - \    (pure ASCII variants, accepted for compatibility)
```

#### Shape of a line

```
<branch-chars> <kind> <signature-or-name>
```

#### Accepted kinds (mandatory, not inferred)

```
fn            free function or method
field         class/struct field
const         module constant
let           global variable (discouraged)
class         class declaration
struct        struct declaration
enum          enum declaration
trait         trait declaration
exception     exception declaration
import        import (rare in a scaffold, but allowed)
constructor   special case — no name, signature only
```

#### Inheritance and implementation

Inline on the line of the class:

```
class JwtAuth : AuthProvider
class HttpError : Exception
class TimeoutError : HttpError, Retryable
```

#### Enum variants

Inline form (≤ 80 columns):

```
├── enum UserError { NotFound, DuplicateEmail, DbDown(string) }
```

Tree form (complex variants or documentation):

```
├── enum UserError
│   ├── variant NotFound
│   ├── variant DuplicateEmail
│   └── variant DbDown(string)
```

The generator emits the inline form if all the variants fit under 80 characters, otherwise the tree.

#### Complete example

```
src/
├── main.axle
│   └── fn main() : void
├── config.axle
│   ├── class Config
│   │   ├── field path : string
│   │   ├── field max_users : i32
│   │   ├── constructor(path : string)
│   │   └── fn load(self) : Config ! IoError, ParseError
│   └── fn default_path() : string
├── models/
│   └── user.axle
│       └── class User
│           ├── field id : i64
│           ├── field email : string
│           └── field name : string
└── services/
    ├── user_store.axle
    │   ├── class UserStore
    │   │   ├── field users : ArrayList<Shared<User>>
    │   │   ├── field db : Shared<Database>
    │   │   ├── constructor(db : Shared<Database>)
    │   │   ├── fn add_user(self, user : own User) : void
    │   │   ├── fn find_by_email(self, email : string) : User | null ! DbError
    │   │   └── fn all_users(self) : ArrayList<Shared<User>>
    │   └── enum UserError { NotFound, DuplicateEmail, DbDown(string) }
    └── auth.axle
        ├── trait AuthProvider
        │   ├── fn authenticate(self, token : string) : User | null
        │   └── fn refresh(self, token : string) : string ! AuthError
        ├── class JwtAuth : AuthProvider
        └── const JWT_SECRET_ENV : string
```

#### File conventions

```
project.scaffold.tree           project root, full scaffold
src/services/auth.scaffold.tree scaffold targeting a subfolder
```

`axle scaffold` without an argument looks for `*.scaffold.tree` in the current directory.

---

### 7.3 `axle scaffold` — main generation

#### Internal pipeline

```
ASCII tree spec
      ↓
[parse spec]
      ↓
[build skeletal HirProgram]    ← bodies = stubs
      ↓
[validate]                     ← types resolved, traits honoured,
      ↓                          no cycle, imports resolved automatically
[emit .axle files]
```

The validation step is what distinguishes this from a naive generator. Before writing anything, one builds a real `HirProgram` where every type is resolved. Any inconsistency is reported as an error, not as generated text.

#### Output (dry-run)

```
$ axle scaffold --from myapp.scaffold.tree --dry-run

8 files would be created:
  src/main.axle                     1 fn
  src/config.axle                   1 class (Config), 1 fn (default_path)
  src/models/user.axle              1 class (User)
  src/services/user_store.axle      1 class (UserStore), 1 enum (UserError)
  src/services/auth.axle            1 trait, 1 class, 1 const

23 entities (12 fns, 4 classes, 1 trait, 1 enum, 1 const).
all signatures validated.
all type references resolved (User from src/models/user.axle, Database from stdlib).
no cycles, no missing implementations.

re-run with --write to create files.
```

#### Generated file (example)

```axle
// SCAFFOLD: generated 2026-05-22T14:03 by axle scaffold
// Implement the bodies marked `// SCAFFOLD: implement this`.

import { Database } from "stdlib::db";
import { User } from "../models/user.axle";

enum UserError {
    NotFound,
    DuplicateEmail,
    DbDown(string),
}

class UserStore {
    users : ArrayList<Shared<User>>;
    db : Shared<Database>;

    constructor(db : Shared<Database>) {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::constructor");
    }

    fn add_user(self, user : own User) : void {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::add_user");
    }

    fn find_by_email(self, email : string) : User | null ! DbError {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::find_by_email");
    }

    fn all_users(self) : ArrayList<Shared<User>> {
        // SCAFFOLD: implement this
        throw UnimplementedError("UserStore::all_users");
    }
}
```

#### Design points

- **Traceable header** — the first line identifies a scaffolded file, useful for `axle status`.
- **Imports resolved automatically** — the scaffolder performs the type-resolution analysis.
- **No generated documentation** — clean separation; the documentation goes through `axle doc-gen` afterwards.
- **Stable, deterministic order** — classes before enums, fields before methods, alphabetical order within each group. Regenerating the same spec gives the same file.
- **Stubs = compilable `throw`** — choosing `throw UnimplementedError(...)` rather than a syntactic placeholder lets `axle build` succeed immediately.

#### Flags

```
--from <file>           spec (default: ./*.scaffold.tree)
--from-stdin            reads the spec on stdin
--dry-run               (default) shows without writing
--write                 writes the files
--allow-bodies          allows non-stub bodies in the spec (advanced)
--force                 overrides the checks (use sparingly)
--style <toml>          style file (ordering, header, ...)
```

---

### 7.4 `axle scaffold add` — incremental addition

```
$ axle scaffold add "class Cache { get(key : string) : Value | null; set(key : string, v : own Value) : void; }" --in src/services/cache.axle
```

A mini-scaffold that merges with an existing file if present, or creates it. Handy for adding a class in the middle of the work from the command line.

---

### 7.5 `axle scaffold from-interface` — implementing a trait

Generates a stub class that implements a given trait:

```
$ axle scaffold from-interface AuthProvider --as MockAuth --in tests/mocks/

generated tests/mocks/mock_auth.axle:
  class MockAuth : AuthProvider
    fn authenticate(self, token : string) : User | null
    fn refresh(self, token : string) : string ! AuthError
```

The signatures come from the HIR of the trait — guaranteed compatible. Useful to generate test mocks without retyping the signatures.

---

### 7.6 `axle scaffold round-trip` — sanity check

```
$ axle scaffold round-trip src/

reading src/ ...
extracting tree ...
re-generating scaffold ...
diffing ...

✓ structure identical (only bodies differ — expected)
```

Reads a project, extracts its tree, regenerates it, and diffs. Validates that `tree` ↔ `scaffold` is a true bijection on the structure.

---

### 7.7 `axle status` — scaffold progress

Based on the `// SCAFFOLD: implement this` markers.

```
$ axle status

scaffold progress:
  src/main.axle                  ✓ implemented
  src/config.axle                ⋯ 1/2 functions implemented
  src/services/user_store.axle   ⋯ 1/4 methods implemented
  src/services/auth.axle         ✗ all stubs (0/3)

23 stubs remaining across 6 files.
next suggestion: src/services/user_store.axle::find_by_email
  reason: no caller depends on it yet — safe to implement in isolation
```

The "next" suggestion is semantically ranked: `axle calls` determines the leaf stubs (nothing depends on them, easy to test in isolation).

---

## 8. Combined workflows

### 8.1 Bootstrapping a project from zero (LLM-assisted)

```
# 1. Prose description → tree (via external LLM)
$ echo "I want a CLI tool that reads a config, opens HTTP, serves /users" \
  | my-llm "convert to axle scaffold tree" \
  > scaffold.tree

# 2. Human review
$ vim scaffold.tree

# 3. Generate the skeleton
$ axle scaffold --from scaffold.tree --write

# 4. Check that it compiles
$ axle build
ok. 23 stubs throw UnimplementedError as expected.

# 5. Document the signatures
$ axle doc-gen plan src/ --missing > plan.jsonl
$ axle doc-gen pack plan.jsonl | my-llm | axle doc-gen apply --write

# 6. Implement function by function
$ axle status
$ vim src/services/user_store.axle    # implement find_by_email
$ axle build && axle test

# 7. Continuous maintenance
$ axle calls --from main --depth 3    # map of the flows
$ axle docs src/ --missing             # remaining gaps
$ axle compare HEAD~5 HEAD             # see what has moved
```

### 8.2 Modernising an existing project

```
# 1. Overview
$ axle tree src/ --counts
$ axle calls --hot --top 20

# 2. Pattern detection
$ axle dups --min-size 8                       # refactoring candidates
$ axle calls --unused --pub                    # dead API
$ axle exceptions --silent                     # suspicious catches
$ axle escape src/ --summary                   # allocation hotspots

# 3. Documenting the gaps
$ axle docs src/ --missing --pub --list | wc -l   # how many to document
$ axle doc-gen plan src/ --missing --pub > plan.jsonl
$ axle doc-gen pack plan.jsonl | my-llm | axle doc-gen apply --write

# 4. Tracking the hotzones
$ axle hotzones --since 6.months              # unstable zones
```

### 8.3 Semantic PR review

```
$ axle compare main..feature-branch --callgraph-impact --invariants

modified: 4 functions
breaking-changes: 1 (find_by_email return type)
affected callers: 7
new invariant violations: 0

$ axle whatif find_by_email --change sig
$ axle docs --grep find_by_email --list       # who depends on the signature in the docs?
```

---

## 9. Annexes

### 9.1 Command summary

| Command | Family | Main use |
|----------|---------|-----------------|
| `axle tree` | Exploration | ASCII inventory of the entities |
| `axle docs` | Exploration | Documentation extraction + search |
| `axle calls` | Exploration | Call graph (descending, inverted, redundancy, ...) |
| `axle types` | Exploration | Type-centred exploration |
| `axle ownership` | Axle analysis | Ownership / lifetimes |
| `axle escape` | Axle analysis | Exposed escape analysis |
| `axle exceptions` | Axle analysis | Propagation of the `!` clause |
| `axle async` | Axle analysis | async/await boundaries |
| `axle simd` | Axle analysis | Auto-vectorisation |
| `axle compare` | Evolution | HIR diff between commits |
| `axle since` | Evolution | Topological changelog |
| `axle hotzones` | Evolution | Frequently modified zones |
| `axle whatif` | Evolution | Counterfactual impact analysis |
| `axle reach` | Evolution | Reachability paths from the entry points |
| `axle dups` | Evolution | Structural HIR duplication |
| `axle doc-gen plan` | Bulk docs | Inventory to document |
| `axle doc-gen pack` | Bulk docs | LLM context bundle |
| `axle doc-gen apply` | Bulk docs | Insertion into the files |
| `axle doc-gen review` | Bulk docs | Interactive review |
| `axle doc-gen run` | Bulk docs | Full pipeline in one command |
| `axle doc-gen rollback` | Bulk docs | Restoration from backup |
| `axle scaffold` | Scaffold | Generation from ASCII tree |
| `axle scaffold add` | Scaffold | Incremental addition |
| `axle scaffold from-interface` | Scaffold | Stub implementing a trait |
| `axle scaffold round-trip` | Scaffold | Sanity check tree↔scaffold |
| `axle status` | Scaffold | Progress of the stubs |

### 9.2 Differentiators

What **only** an Axle compiler can produce (impossible for a generic tool such as ctags / tree-sitter):

- **`ownership`** — analysis of the 4 keywords (`mut`, `own`, `shared`, borrowed)
- **`escape`** — promotion decisions stack/arena/shared/heap
- **`exceptions`** — typed propagation via E0005
- **`async`** — boundaries and suspension points
- **`simd`** — success/failure of auto-vectorisation
- **`calls`** (much better than generic) — reliable call graph after typecheck, with resolved targets
- **`compare`** — HIR diff with typed invariants re-verified

What remains useful but less differentiating: `tree`, `docs`, `dups`, `hotzones` (a generic tool could approach them).

### 9.3 Design decisions to confirm / settle

A few points left open that deserve an explicit decision before implementation:

**D1 — Axle docstring convention — settled.** Axle documents with `/** … */` blocks (JSDoc / TS-doc), recovered outside the token stream by `axle_lexer::doc_scan` (the lexer skips them like any block comment; only the `///` runs survive as `Token::DocComment`). This is the route that the API reference and the LSP hover already take.
*Checked against the code (2026-11-29): `crates/1-frontend/axle_lexer/src/doc_scan.rs` exists and its module doc says so.*

**D2 — Module-level doc.** There is no equivalent of `//!` in the language. `doc_scan` attaches a block to the declaration that immediately follows it (only whitespace may come between). The `axle_doc` extractor has a convention for the file header: the first `/** … */` block of a file is its module header (`crates/7-dev/axle_doc/src/extract/walker.rs:105`). Whether the LSP reads that header is not verified here.

**D3 — `--allow-bodies` in scaffold.** Off by default (suggested). Keeps the separation "scaffold = architecture, implementation = next phase".

**D4 — Order of the files in the tree-scaffold.** Is the order declared in the ASCII tree respected at writing time, or imposed alphabetically? Recommendation: respect the declared order, since it is intentional when the user writes it.

**D5 — Project manifest — settled.** `axle.toml` exists (`crates/6-tools/axle_project/src/manifest.rs`, with the member crates and their dependencies); `axle build` / `axle check` already accept a project directory. The commands that want a default (`scaffold`, `calls --from`, `doc-gen plan`) can read it instead of requiring `--from <fn>`.
*Checked against the code (2026-11-29): the manifest file exists; its file name is the constant `MANIFEST_FILE` (`crates/6-tools/axle_project/src/manifest.rs:41`).*

**D6 — Persistence of the serialised HIR.** For `compare` / `since` / `hotzones`, a HIR cache per commit is needed. Stored where (`.axle/cache/hir/<sha>.bin`) and managed how (LRU, gc)?

**D7 — Docstyle format.** Does the `project_style` of `pack` come from `.axle/docstyle.toml`, from statistical inference, or from both?

### 9.4 Referenced error codes

The living catalogue is [`.claude/docs/errors/catalogue.md`](../../../docs/errors/catalogue.md).
A copy here would go stale — the one it replaces did: it listed `E0281` as a live code.
*Corrected (2026-11-29) against the code: `E0281` is a live code (`crates/2-sema/axle_sema/src/error/code.rs:68`, "`mut<T>` parameter declared but never mutated"); `E0280` is retired (`error/code.rs:11`, superseded for `own` parameters). The earlier sentence said both were legacy aliases of `E0502` and `E0501`; that is not what the code does, and the alias accessor named in that sentence was not found.*

---

## Final note

This spec was built incrementally from an initial intuition (couple git with an AST/HIR for an LLM) and evolved into a real ecosystem of commands. The structuring principles — LLM-first output, a compiler with no LLM dependency, paranoia about writes, Unix composability — are the backbone and must guide any future extension.

The strategic differentiator of Axle here is not the existence of a queryable AST (Rust, TypeScript, etc. have one), but **the exposure of the language-specific analyses** (ownership, escape, exception flow, async, SIMD). Each command of Family 2 answers a question that **no other language can answer as precisely** with its tooling. That is where the investment pays off and where the argument "ergonomic TypeScript without a GC" becomes operational — not just a slogan.
