# Dispatch contract — exhaustiveness, addressing unpackers, CONV facts

**What.** The rules the two dispatchers and their lowerers are held to: no
wildcard arm, the eight files allowed to match on a HIR kind, and the stamped facts a
lowerer reads instead of deriving them.

## Exhaustiveness invariant (CONV-003)

No wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`. Adding a HIR
variant breaks compilation of **every** consumer until handled.

Variants reaching codegen without a runtime lowering are handled as data, never
`_ => panic!()`:

- **Variants sema rejects upstream** return an `internal_err` — unreachable in
  a sema-clean compile. `AsyncBlock` → E0701 (`expr/stubs.rs::async_block`),
  `Lambda` → E0700, `NestedItem::Type` → E0705. `try (r : T = …) { … }`
  contributes no arm at all: it is desugared while lowering to a `let` plus
  `defer` block, so the HIR holds no statement kind for it and there is nothing
  for the dispatcher to reject.
- **Genuinely-unsupported shapes** that slip through return
  `CodegenError::Unsupported { feature }` at their site (e.g.
  `CastKind::Downcast`, see [Limits](#limits--uncabled)). The
  `axle_internal_lint` rule `unsupported-ratchet` holds the count of these
  sites to a baseline in both directions — each is a feature sema should reject
  upstream with an E0xxx.

## CONV-002 whitelist — `match &x.kind` unpackers

Matching on `HirExprKind` / `HirStmtKind` outside a declared dispatcher is a
shape decision that belongs in sema. The `kind-match-outside-dispatcher` rule of
`axle_internal_lint` (`passes/kind_match_outside_dispatcher.rs`, its `WHITELIST`)
permits the match only in these **8 files**:

| File | Purpose | Pattern |
|---|---|---|
| `expr/dispatcher.rs` | primary expr router | dispatch all variants |
| `stmt/dispatcher.rs` | primary stmt router | dispatch all variants |
| `assignment/addr_of.rs` | address-of operand | resolve the storage a `&operand` names |
| `assignment/inlined_field.rs` | allocation unpacker | construct a folded child in its parent's storage |
| `concurrency/spawn.rs` | spawn-arg shape | unpacking spawn arguments |
| `loops/range/compare.rs` | range-iterable | `unpack_range_pattern` |
| `expr/args.rs` | addressing unpacker | resolve static-array argument backing storage |
| `read/place.rs` | addressing unpacker | recover `(class, field)` pair from stamped layout; `receiver_form`: the place a receiver names |

The fixed-size test an addressing path needs is the predicate
`HirType::is_static_array()` (`crates/0-base/axle_hir_core/src/ty/classify/storage.rs`), so a
caller asks the type rather than re-matching its shape. The Limits table below
records which unpacker reaches it.

**Any other `match &x.kind` fails the lint**: move the decision into a sema
analysis (stamp a HIR field) and read the field here, or extend the whitelist
with a one-line justification.

## CONV-001 facts — what the lowerers read (never re-derive)

The dispatchers and their lowerers never re-derive a fact from HIR shape; sema
stamps it and codegen reads the field:

| Fact | Stamped by | Read by | Why codegen does not re-derive |
|---|---|---|---|
| **Tail position** | sema's call-effect analysis → `HirCallExpr.effect` | `calls::lower_call` | applies LLVM `tail` qualifier per call site |
| **Never returns** | call lowering → `CallEffect::returns` | `calls::lower_call` | seals the block with `unreachable` right after the call, so no store or branch is emitted on the dead path (a value `match` arm or `catch` tail typed by the other arms) |
| **Catch closure** | sema's `hir_analyses::dispatch::subclass_closure` → `HirProgram::catch_closure(expected)` | catch dispatch, through `read/class/hierarchy.rs::catch_accepts` | exception subclass closure for catch-arm id set |
| **Trait implementer set** | sema's `hir_analyses::dispatch::trait_impl_closure` → `HirProgram::trait_impl_closure(trait)` | `expr::rtti::type_check`, through `read/class/hierarchy.rs::trait_implementers` | accept set of `(tag == c1) \|\| …` membership chain |
| **Non-null loads** | sema's `hir_analyses::abi::load_abi_attrs` → `HirLocal::load_nonnull` and `HirFieldExpr.load_attrs.nonnull` | `expr/leaves/locals.rs` (through `read::local::load_is_nonnull`) and field loads | `!nonnull` metadata attachment |
| **Index signedness** | sema's `hir_analyses::arithmetic::index_signedness` → `HirIndexExpr.idx_signedness` | `mem::index` (`widen_index` in `mem/index/gep.rs`) | i32→i64 widening direction (zext vs sext) |
| **Allocation tier** | sema's `alloc_routing` analysis → `HirAllocStrategy` variant | alloc arms | emits matching IR sequence without re-thresholding |
| **Unwind cleanups** | sema's drop-insertion → `CallEffect`'s site `unwind_cleanups` | `exceptions::emit_post_call_unwind_check` | re-lower stamped statements on no-enclosing-try edge |
| **Bounds-check policy** | `hir_builder::bounds::check_index_access`, at lowering → `HirIndexExpr.check: BoundsCheckPolicy` | `mem::index` | elision proof or runtime guard |
| **Length source** | `check_index_access` and `len_source` → `HirLenSource` | bounds guard + element count | where bounds guard reads buffer length |
| **Array fill byte** | sema's `hir_passes::idioms::array_idioms` → `HirArrayFillStmt.fill_byte: FillByte` | `loops::bulk::lower_array_fill` | memset byte (const or runtime) |
| **Array copy mode** | sema's `hir_passes::idioms::array_idioms` → `HirArrayCopyStmt.lower_mode: ArrayBulkMode` | `loops::bulk::lower_array_copy` | inline vs runtime memcpy |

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

The flow is drawn once, in [`../dispatch.md`](../dispatch.md#dispatch-flow): `functions::emit_body` calls `stmt::dispatcher::lower_block`, which routes each statement, and the expression dispatcher routes each expression to its focused lowerer.

## See also

- [`routing.md`](routing.md) — the complete routing tables
- [`../overview.md`](../overview.md) — the 3 codegen passes
- [`../../../sema/analyses/lowering-stamps.md`](../../../sema/analyses/lowering-stamps.md) — sema-side CONV-001 producer
- `.claude/rules/CONVENTIONS.md` — CONV-001, CONV-002, CONV-003 full text

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `CastKind::Downcast` lowering | Refused with `Unsupported`: the RTTI tag check is not implemented (`DOWNCAST_NEEDS_RTTI`) | `expr/casts.rs` (the `Downcast` arm) and the RTTI tag machinery in `expr/rtti.rs` |
| `Unsupported` sites in codegen | Counted against the ratchet baseline; each one is debt | `axle_internal_lint` `unsupported_ratchet.rs` (`BASELINE`) |
| Unwind replay on `HirAwait` and `HirAwaitTimeout` | The carrier payloads hold the cleanup list (read by `node_unwind_cleanups`, `axle_sema_facts/src/cfg/unwind.rs`), and a constructor-invoking allocation consumes it in `alloc/heap.rs::call_ctor`. The codegen consumer of the await and timeout lists was not located. | `exceptions/post_call_check.rs` and the await lowerers in `concurrency/` |
