# Dispatch contract — exhaustiveness, addressing unpackers, CONV facts

## Exhaustiveness invariant (CONV-003)

No wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR
variant breaks compilation of **every** consumer until handled.

Variants reaching codegen without a runtime lowering are handled as data, never
`_ => panic!()`:

- **Variants sema rejects upstream** (`AsyncBlock` → E0701, `Lambda` → E0700;
  statements `TryResources` → E0703, `NestedItem::Type` → E0705) return an
  `internal_err` — unreachable in a sema-clean compile.
- **Genuinely-unsupported shapes** that slip through return
  `CodegenError::Unsupported { feature }` at their site (e.g.
  `CastKind::Downcast` without RTTI, unsupported match patterns).
  `check_unsupported_in_codegen.sh` caps these sites — each is a feature
  sema should reject upstream with an E0xxx.
- **Trait-dispatch drift** — a shape only a sema/codegen disagreement can
  produce. Each returns a typed `internal_err` carrying a named message
  constant from `error/msg/gate_violations.rs`, so the report names the
  invariant that broke rather than the line that noticed:

| Constant | Raised when |
|---|---|
| `TRAIT_DISPATCH_NO_IMPLEMENTORS` | `HirCallTarget::TraitMethod` arrives with an **empty dispatch table** — sema's `trait_dispatch_rows` and the type checker drifted |
| `TRAIT_DISPATCH_NO_RECEIVER` | the call carries **no receiver argument** — sema must prepend the trait-typed receiver as the first HIR argument |
| `TRAIT_DISPATCH_RECEIVER_NOT_PTR` | the receiver lowered to a **non-pointer** value — a trait-typed receiver must be an object pointer |

The runtime no-match arm is the fourth case and is *not* an internal error: it
prints `msg::TRAIT_DISPATCH_NO_MATCH_PANIC` at label `LL_TRAIT_DISPATCH_ABORT`
and aborts, because a receiver whose concrete type matches no row is only
discoverable once the program runs.

## CONV-002 whitelist — `match &x.kind` unpackers

Matching on `HirExprKind` / `HirStmtKind` outside a declared dispatcher is a
shape decision that belongs in sema. The `check_no_kind_match_outside_dispatcher.sh`
watchdog permits the match only in these **9 files**:

| File | Purpose | Pattern |
|---|---|---|
| `expr/dispatcher.rs` | primary expr router | dispatch all variants |
| `stmt/dispatcher.rs` | primary stmt router | dispatch all variants |
| `assignment/mod.rs` | lvalue routing | resolve write targets |
| `concurrency/spawn.rs` | spawn-arg shape | unpacking spawn arguments |
| `mem/index/gep.rs` | index addressing | resolve GEP shape |
| `mem/index/receiver.rs` | index addressing | resolve receiver storage |
| `loops/range/compare.rs` | range-iterable | `unpack_range_pattern` |
| `expr/args.rs` | addressing unpacker | resolve static-array argument backing storage |
| `read/place.rs` | addressing unpacker | recover `(class, field)` pair from stamped layout |

The **static-array-by-pointer decision** the addressing unpackers make rides the
single `HirType::is_static_array()` predicate rather than an open-coded `match`
on the type shape — one source of truth for "this argument is a fixed `T[N]`
passed by its backing pointer".

**Any other `match &x.kind` fails the watchdog**: move the decision into a sema
analysis (stamp a HIR field) and read the field here, or extend the whitelist
with a one-line justification.

## CONV-001 facts — what the lowerers read (never re-derive)

The dispatchers and their lowerers never re-derive a fact from HIR shape; sema
stamps it and codegen reads the field:

| Fact | Stamped by | Read by | Why codegen does not re-derive |
|---|---|---|---|
| **Tail position** | sema's call-effect analysis → `HirCallExpr.effect` | `calls::lower_call` | applies LLVM `tail` qualifier per call site |
| **Catch closure** | sema's `subclass_closure` analysis → `HirProgram::catch_closure(expected)` | `exceptions/dispatch.rs` | exception subclass closure for catch-arm id set |
| **Trait implementer set** | sema's `trait_impl_closure` analysis → `HirProgram::trait_impl_closure(trait)` | `expr::rtti::type_check` | accept set of `(tag == c1) \|\| …` membership chain |
| **Non-null loads** | sema's `load_abi_attrs` analysis → `HirLocal::load_nonnull` and `HirFieldExpr.load_attrs.nonnull` | `leaves/locals.rs` and field loads | `!nonnull` metadata attachment |
| **Index signedness** | sema's `index_signedness` analysis → `HirIndexExpr.idx_signedness` | `mem::index` | i32→i64 widening direction (zext vs sext) |
| **Allocation tier** | sema's `alloc_routing` analysis → `HirAllocStrategy` variant | alloc arms | emits matching IR sequence without re-thresholding |
| **Unwind cleanups** | sema's drop-insertion → `HirProgram::call_site_unwind_cleanups` | `exceptions::emit_post_call_unwind_check` | re-lower stamped statements on no-enclosing-try edge |
| **Bounds-check policy** | sema's `bounds::check_index_access` → `HirIndexExpr.check: BoundsCheckPolicy` | `mem::index` | elision proof or runtime guard |
| **Length source** | sema's lowering + `len_source` → `HirLenSource` | bounds guard + element count | where bounds guard reads buffer length |
| **Array fill byte** | sema's synthesis → `HirArrayFillStmt.fill_byte: FillByte` | `loops::lower_array_fill` | memset byte (const or runtime) |
| **Array copy mode** | sema's synthesis → `HirArrayCopyStmt.lower_mode: ArrayBulkMode` | `loops::lower_array_copy` | inline vs runtime memcpy |

See [`../../../sema/analyses/lowering-stamps.md`](../../../sema/analyses/lowering-stamps.md)
for the producer side of every stamp.

## Add pattern — extending the dispatchers

When adding a new `HirExprKind::Foo`:

1. The `match` in `expr/dispatcher.rs` breaks compilation
2. Add an arm: `HirExprKind::Foo(...) => emit_foo(cg, ...)`
3. Create `emit_foo` in the right sibling module (`expr/<area>.rs` or a
   top-level construct dir)
4. Add a fixture in `tests/samples/compile_pass/` or `compile_fail/`

**Each new variant must be:**
- **Exhaustively handled** by the dispatcher (no `_` arm)
- **Routed to one focused lowerer**, not scattered across multiple matches
- **Backed by test coverage** — a sample that exercises the new lowering
- **Stamped with facts sema decided** (CONV-001) — the lowerer reads, not derives

## Diagram — the dispatch flow

```
HirProgram (immutable, sema-stamped)
        │
        ├─ functions::emit_body (pass 3)
        │       │
        │       ├─ stmt::dispatcher::lower_block
        │       │       │  walks block.stmts in source order
        │       │       ▼
        │   ┌──────────── stmt::dispatcher::lower ────────────┐
        │   │ match &stmt.kind { HirStmtKind::… => lower }     │
        │   └──────────────────────┬──────────────────────────┘
        │                          │ routing to focused lowerer
        │                          ▼
        │           stmt-specific lowering (if_stmt, loops, …)
        │                          │
        │           expression statements / trailing result
        │                          ▼
        │   ┌──────────── expr::dispatcher::lower ────────────┐
        │   │ match &expr.kind { HirExprKind::… => lower }     │
        │   └──────────────────────┬──────────────────────────┘
        │                          ▼
        │       expr-specific lowering (ops / mem / aggregates / …)
        │                          ▼
        │                     LLVM value
        ▼
  lld-link output
```

All facts the lowerers need are stamped on the HIR nodes; no re-derivation
happens at the lowering sites.

## See also

- [`routing.md`](routing.md) — the complete routing tables
- [`../overview.md`](../overview.md) — the 3 codegen passes
- [`../../../sema/analyses/lowering-stamps.md`](../../../sema/analyses/lowering-stamps.md) — sema-side CONV-001 producer
- `.claude/rules/CONVENTIONS.md` — CONV-001, CONV-002, CONV-003 full text
