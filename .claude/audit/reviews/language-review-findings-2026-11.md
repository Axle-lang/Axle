# RFC-AXLE-2026-11 language review — verified findings and issues raised during handling

> Last review: 2026-11-29

Snapshot of 9 November 2026, branch `languageReviewFixes`. It records what the verification of the report established against the code, what the three fixes left open, and the issues met on the way. A finding still open belongs to the ledger (`.claude/roadmap/`): the existing entries are cited, the others are to be entered there with their repro (see the Limits table).

Method: each assertion was replayed on a compiler built at that moment (`axle run` / `axle check`), never deduced from the doc. A line "unverified" says so.

## 1. Outcome of the report's findings

| Finding | Verdict against the code | Follow-up |
|---|---|---|
| I-02 `==` widens its operands | confirmed (`i64 == i32` is `true`, `u32 == i32` is refused) | **intended**: widen without a cast, as in Java |
| I-24 `std::math` | confirmed | **intended**: `std::math` is the canonical form |
| I-07 `throw new E()` refused | confirmed | **intended**: exception and class are kept apart (`.claude/audit/decisions/surface-refusals-2026-11.md`) |
| I-05 `self` explicit | — | settled (`.claude/audit/decisions/`) |
| I-14 recursive enum and struct, tuple, fixed-array payloads | confirmed (E0001) | **open**, §78 (section 3) |
| I-01 `==` with five meanings | confirmed (struct: E0761) | **superseded by §582**; its open part (tuples, `T[N]`, mixed numerics) stays (section 4) |
| I-04, I-06, I-10 to I-13, I-15 to I-18, I-23, I-25, I-26 | all reproduced | set aside by instruction (cosmetic or comfort), they remain in the ledger |

## 2. What the three fixes leave open

- **Flow "does not return" (I-19).** A user function that wraps `panicMsg` (`fn die(m) { panicMsg(m); }`) is not recognised: its body is unknown when its callers are lowered. An explicit mark would be needed (an annotation or a return type). Not done: the author limited the work to the runtime's symbols.
- **Identity of the callee.** Only a symbol of the `NEVER_RETURNS` catalogue counts; a user `fn exit` is refused (E0003, reserved prelude name).
- **Constants (I-09).** `HirGlobal` carries no mutability: a mutable global imported from a dependency is not refused as a constant (mutable globals of the same file are). The prerequisite "read the value of a dependency's `pub const` at pass 1" holds by construction (a single program table) but has no multi-crate sample.
- **IEEE division (I-03).** Under `@float(fast)`, a division that produces ±Inf or NaN is undefined (`nnan` / `ninf`): written in the pages, not guarded by a test.

## 3. I-14 — recursive enum: two distinct problems

1. **Direct recursion**: `enum Expr { Num(f64), Add(Expr, Expr) }` is E0001, because the enum is an inline union sized by its largest variant. The workaround exists and was verified: `Add(Shared<Expr>, Shared<Expr>)` compiles and runs.
2. **Struct, tuple, `T[N]`, vector refused as payload** (E0001): it is not the size but the release at scope exit (`DropEnumPayload`, indexed by the tag), which can only release scalars, `string`, objects, `Shared` / `Weak` and `T[]`.

Neither is handled. The three routes of §78 (automatic indirection, a dedicated diagnostic naming `Shared<Inner>`, a bounded recursive union) touch the promise "inline union, never heap" and await an architectural choice.

## 4. Equality (I-01): proposal superseded by §582

The proposal of 9 November (`==` compares identity, `===` compares content through `equals()`, `s == "lit"` refused as E0794) is rejected. §582 decided the opposite: `==` compares content, `===` and `!==` compare identity and are refused on a value (E0772). E0794 now names a struct copied or handed over without `copy` or `own` (`.claude/docs/errors/codes/ownership-and-bounds.md`). The open part of §582 is equality on tuples, `T[N]` and mixed exact numerics (E0761, E0001). The findings below are the rationale of the rejected alternative:

- `===` passes the identity check of `hir_builder/expr/binary/cmp.rs` (`identity`), which refuses a value operand, and then lowers through the same `CmpOp::Eq` path as `==`; the content of a string is chosen in codegen from the type, not from a stamped fact.
- `hashmap.axle` and `hashset.axle` compare their keys with `==` (6 and 3 sites): they depend on the meaning of `==` on strings.
- About 46 samples compare a string literal with `==` / `!=` (91 occurrences).
- A non-literal string comparison written `==` would change meaning **silently**.

## 5. The struct and array model: recorded inconsistencies

Verified facts (rc in parentheses):

| Test | Result |
|---|---|
| `let mut b = a; b.x = 99; return a.x;` on a struct | copy (rc=1) |
| same thing on an `i32[]` | alias, same buffer (rc=9) |
| same thing on an `i32[4]` | copy (rc=1) |
| `h.n = a;` then `a.x`, field `Node \| null` | `a` stays readable (rc=7) |
| `h.n = a;` then `a.x`, field `Node` | **E0501** |
| `xs.add(a);` then `a.x` (`ArrayList<Node>`) | **E0501** |
| `let s : Shared<Point> = share a;` (struct) | **E0789** |
| `let s : Shared<Node> = share a;` (class) | compiles, read by reference |

Issues:

- **`T[]` by reference, `T[N]` by copy**: the behaviour depends on the spelling. A large `T[N]` copied at assignment weighs on the stack; only assignment and field store copy (a `T[N]` passed as a parameter is passed by pointer). An excess of memory is **not** shown to come from there: not measured.
- **A class store does not move everywhere**: into a nullable field it leaves `a` readable; into a non-null field or a collection it moves it (E0501). Inconsistency.
- **Misleading E0501 message**: "consumed by an `own` argument" when there is no `own` argument (it is a store).
- **A struct does not have a single copy contract** (§507): copy for scalars, buffer sharing for a `T[]`, co-ownership for a `string`. Not verified: that a buffer shared between two copies does not lead to a double release.
- **`Shared<Struct>` is refused (E0789)**, although `share a` is announced as the intended door for sharing a struct (§515). The described implementation (shared block with refcount, write through the handle) does not exist. Workaround: a `class`.
- **An ordinary struct parameter is passed by value** (aggregate), for lack of an inferred address-passing for a parameter that is read but never written nor stored. For a big struct, the only written ways out today are `mut` (which allows writes) or a `class`.
- **No non-owning reference** (`&T`, `ref T` refused, see `surface-refusals-2026-11.md`): a stored, returned or captured reference would give back a dangling pointer with no lifetime. A second-class reference (parameters and locals only) would be safe; not built, not decided.
- **Learning**: a newcomer meets "objects are references, records are values" as in C#, Swift or Go. Copying a struct that holds an array or a string is the point where the rule stops being readable.

Decision of 9 November 2026: **a `struct` stays a value copied at assignment, a `class` a reference.** The "struct by reference" plan was specified then abandoned before any code. A rule that would forbid copying a struct owning a resource was set aside because it forbids: the route kept is a uniform copy rule (inline fields copied, shared handles), to be tested against double release.

## 6. Verification and tooling debt

- Six `control_flow/` samples have no `EXPECTED_EXIT` header (`defer_println`, `defer_with_throw`, `synchronized_body`, `synchronized_early_return`, `try_catch_basic`, `try_catch_polymorphic_runtime`): their exit code is not held.
- `cargo check --workspace --all-targets` emits 44 warnings (6 `unused` among them), identical on the four code commits: not reviewed line by line.
- `axle_fmt::bin_sym` is a second table of operator symbols, a duplicate of `BinaryOp::symbol`.
- Implementation agents reported changes they had not made (`drop_insertion` files announced, absent from the diff): an agent's report is checked against `git diff`, never on its word.
- Without a compiler, three passes of agents wrote Rust blind; each produced at least one regression that only the full run saw (schema pin, lint `hir-fact-call-in-codegen`, a constants sample more permissive than the language).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Recursive enum and struct / tuple / fixed-array payloads (I-14) | Not started | enum layout and `DropEnumPayload` (release at scope exit) | §78 |
| Equality on tuples, `T[N]` and mixed exact numerics (open part of I-01) | Not started | `crates/2-sema/axle_sema/src/hir_checks/types/aggregate_equality.rs` (E0761), `crates/2-sema/axle_sema/src/hir_builder/expr/binary/cmp.rs` | §582 |
| Struct copy contract and `Shared<Struct>` (E0789) | Not started | the struct value model | §507, §515 |
| Parameter `mut` semantics (scalars, structs, classes) | Not started | parameter lowering | §524, §526, §527 (§474 and §525 are not headings in the ledger) |
| A store into a nullable field does not move, a non-null field does (item 1) | Not started | `crates/2-sema/axle_sema/src/hir_checks/ownership/` | §982 |
| E0501 wording for a store (item 2) | Not started | `crates/2-sema/axle_sema/src/error/msg/` (E0501) | §983 |
| `T[]` alias versus `T[N]` copy (item 3) | Not started | a decision, then the assignment lowering | §984 |
| Read-only struct parameter passed by value (item 4) | Not started | `crates/2-sema/axle_sema/src/hir_analyses/abi/` | §985 |
| Mutable global imported from a dependency (item 5) | Not started | `HirGlobal` and the constant check | §986 |
| User wrapper of `panicMsg` not known never to return (item 6) | Not started | flow checks, `NEVER_RETURNS` (`crates/0-base/axle_common/src/abi/runtime_fn/mod.rs`) | §987 |
| Six `control_flow/` samples without `EXPECTED_EXIT` (item 7, part b) | Not started | `tests/samples/compile_pass/control_flow/` and the watchdogs | §989 |
| `axle_fmt::bin_sym` duplicates `BinaryOp::symbol` (item 7, part c) | Not started | `crates/6-tools/axle_fmt/src/lower/exprs/atoms.rs` | §990 |
