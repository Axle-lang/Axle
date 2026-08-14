# Dispatch — expr / stmt routing + exhaustiveness

The two dispatchers are codegen's lowering backbone. Each is a pure
`match` router: it emits **no IR** itself, only routes each HIR variant
to a focused lowerer in a sibling module. Each is **exhaustive** by
construction — no wildcard arm, so adding an `HirExprKind` /
`HirStmtKind` variant breaks codegen compilation until it is handled.

```
                  HirProgram (immutable, sema-stamped)
                              │
                  functions::emit_body  (pass 3)
                              │
                  stmt::dispatcher::lower_block
                              │  walks block.stmts in source order
                              ▼
        ┌──────────── stmt::dispatcher::lower ────────────┐
        │  match &stmt.kind { HirStmtKind::… => lower }    │
        └──────────────────────┬──────────────────────────┘
                               │ expression statements / trailing result
                               ▼
        ┌──────────── expr::dispatcher::lower ────────────┐
        │  match &expr.kind { HirExprKind::… => lower }    │
        └──────────────────────┬──────────────────────────┘
                               ▼
              focused lowerers (ops / mem / aggregates / …)
                               ▼
                          LLVM IR
```

## `stmt::dispatcher`

`hir_codegen/stmt/dispatcher.rs` matches on `HirStmtKind`. Two entry
points:

- `lower_block(cg, block)` — walks `block.stmts` in source order,
  dispatching each through `lower`; stops early when the current block
  is terminated (dead code), then evaluates `block.result` (the
  trailing expression, invariant I11) for its value/side effects.
- `lower(cg, stmt)` — the `match HirStmtKind` router itself.

`lower_block` is re-exported as `dispatch_stmt`. Routing:

| `HirStmtKind` | Lowerer |
|---|---|
| `Return(opt)` | `return_stmt::lower_return` |
| `Expression(e)` | `expr::lower` (value discarded) |
| `VariableDecl(v)` | `var_decl::lower_variable_decl` |
| `If(i)` | `if_stmt::lower_if` |
| `While(w)` / `DoWhile(dw)` | `loops::lower_while` / `loops::lower_do_while` |
| `Break` / `Continue` | `break_continue::lower_break` / `lower_continue` |
| `Block(b)` | `lower_block` (recurse) |
| `ForLoop(fl)` | `loops::lower_for_loop` |
| `ForOf(fo)` | `loops::lower_for_of` (matches `HirType` exhaustively; `Range` is the one iterable with a lowering, so a new iterable variant breaks the build) |
| `Throw(t)` | `exceptions::lower_throw` |
| `Free(e)` | `free_stmt::lower_free` |
| `FreeArray { … }` | `array_free::lower_free_array` |
| `StringFree(e)` | `cleanup::lower_string_free` |
| `MutexDestroy(e)` | `cleanup::lower_mutex_destroy` |
| `StackDtor { class, ptr }` | `cleanup::lower_stack_dtor` |
| `DropOwnedObject { … }` | `free_stmt::lower_drop_owned_object` |
| `DropArray { … }` | `free_stmt::lower_drop_array` |
| `DropEnumPayload { … }` | `drop_enum::lower_drop_enum_payload` |
| `ReclaimSlot { place, cleanup }` | `mem::reclaim_slot::lower` |
| `DropClosureEnv { env_local, tier, field_tys, owned_fields }` | `closures::lower_drop_closure_env` |
| `TryCatch(…)` | `exceptions::lower_try_catch` |
| `Synchronized(…)` | `synchronized::lower_synchronized` |
| `Defer(inner)` | pushes onto `state.scopes.defer_stack` (emits no IR) |
| `SuperCall(sc)` | `super_call::lower_super_call` |
| `ArrayFill(af)` / `ArrayCopy(ac)` / `ArrayMove(am)` | `loops::lower_array_fill` / `lower_array_copy` / `lower_array_move` (memset / memcpy / memmove idioms) |
| `NestedItem(Function)` | no-op (body lifted to top level) |
| `TryResources(_)` | `internal_err` (sema rejects with E0703) |
| `NestedItem(Type)` | `internal_err` (sema rejects with E0705) |
| `Error` | `internal_err` |

Sibling files under `stmt/`: `if_stmt.rs`, `var_decl.rs`,
`return_stmt.rs`, `break_continue.rs`, `cleanup.rs` (the cleanup
statement kinds — `StringFree`, `MutexDestroy`, `StackDtor` — emitted by
sema's `drop_insertion`), `drop_enum.rs`. `free`/`free_array`/drop
statements route into `alloc/{free,array_free}.rs`; loops and
throw/try-catch live in dedicated top-level dirs (`loops/`,
`exceptions/`), reached through the flat re-exports in `stmt/mod.rs`.

Multi-statement peepholes (e.g. `srem` → `abs`) live in sema's
`hir_passes::abs_idiom`: they emit a single `Call(Builtin(abs), …)` HIR
that codegen lowers through the standard builtin path, so this
dispatcher stays a strict one-statement-in / one-shape-out transcriber.

## `expr::dispatcher`

`hir_codegen/expr/dispatcher.rs` matches on `HirExprKind` in
`lower(cg, expr)`. Routing by family:

| Family | Variants | Lowerer |
|---|---|---|
| Literals | `IntLiteral` `FloatLiteral` `BoolLiteral` `CharLiteral` `NullLiteral` | `leaves::literals::lower_*` |
| String literal | `StringLiteral(id)` | `leaves::string_literal::lower` |
| Reads | `Local` `Param` | `leaves::locals::load_local` / `load_param` |
| Global | `Global(id)` | `leaves::globals::load_global` (inline constant) |
| Arithmetic | `ArithBinary` `BitBinary` `Unary` | `ops::arith` / `ops::bit` / `ops::unary` |
| Comparison | `CmpBinary` | `ops::cmp` (reads `unified_ty`) |
| Logic | `LogicBinary` | `logic::logic` (short-circuit) |
| Call | `Call(c)` | `calls::lower_call` (reads `c.effect`) |
| Assignment | `Assign` `Compound` `IncDec` `AddrOf` `Deref` | `assignment::*` |
| 2-way diamond | `Ternary` `If` | `control::lower_diamond` |
| Block-expr | `Block(b)` | `control::block_expr` |
| Null-coalesce | `NullCoalesce` | `control::null_coalesce` |
| Cast | `Cast(c)` | `casts::lower` (reads `c.kind`) |
| Tuples | `TupleInit` `TupleAccess` | `aggregates::tuple_init` / `tuple_access` |
| Arrays | `ArrayInit` `ArrayRepeat` `ArrayConcat` | `aggregates::array_init` (one LLVM constant array when every element folds to a constant, else alloca + slot-by-slot store) / `array_repeat` / `array_concat` (read `strategy`) |
| Array length | `ArrayLen(inner)` | `mem::array_len` (dynamic-array length-header load) |
| Heap array init | `HeapArrayInit { elements, strategy }` | `aggregates::heap_array_init` (reads `strategy`) |
| First-class fns / closures | `FnValue(fid)` `Closure(c)` `EnvCapture(i)` | `fn_value::lower` / `closures::lower_closure` / `closures::lower_env_capture` |
| Class self | `SelfExpr` | `aggregates::self_expr` |
| Enum | `ScopedPath` `EnumCtor` | `aggregates::scoped_path` / `enum_ctor` (reads stamped `variant_index` for O(1) union-layout select) |
| Field | `Field` `SafeField` | `mem::field` / `mem::safe_field` (read `load_attrs`) |
| Index | `Index(i)` | `mem::index` (reads `idx_signedness`, `check`) |
| Struct init | `StructInit(s)` | `mem::struct_init` |
| Allocation | `HeapAlloc` `StackAlloc` `ArenaAlloc` `SharedAlloc` | `allocation::{heap,stack,arena,shared}_alloc` |
| Array alloc | `MallocArray(m)` | `mem::malloc_array` (reads `strategy`, `runtime_check`) |
| Refcount | `RefcountInc` `RefcountDec` | `refcount::refcount_inc` / `refcount_dec` |
| Ownership transitions | `ShareOwned` `TryUnwrapShared` `Downgrade` `UpgradeWeak` `WeakDec` | `transitions::emit_*` |
| Range value | `RangeBinary(r)` | `range_value::range_binary` (passed `expr.ty`; peels `range_elem()` itself so the dispatcher stays a pure router) |
| String concat | `StringConcat` | `strings::string_concat` |
| Concurrency | `Spawn` `Await` `AwaitTimeout` `CoroCreate` `JoinCreate` `TaskIsAlive` `FutureIsDone` | `concurrency::*` |
| Async block | `AsyncBlock` | `stubs::async_block` (`internal_err`, E0701) |
| RTTI | `TypeCheck(t)` | `rtti::type_check` (positive `is`; `!is` is the `LogicalNot` of this node; a trait target tests membership in the sema-stamped implementer set) |
| Match | `Match(m)` | `match_expr::match_expr` |
| Match-type | `MatchType(_)` | `internal_err` — the compile-time type switch is resolved entirely by sema; a residual `MatchType` means resolution was skipped (never user-facing) |
| Lambda | `Lambda(_)` | `stubs::lambda` (`internal_err`, E0700) |
| Error | `Error` | `internal_err` |

Sibling files under `expr/`: `leaves/` (`literals.rs`, `locals.rs`,
`globals.rs`, `string_literal.rs`), `control.rs` (ternary / `if`-expr /
`??`), `diamond.rs` (reusable phi-merge helpers shared by 2-way diamond
sites), `match_expr.rs` + `match_enum.rs` (match expressions; enum-arm
specialisation), `calls.rs`, `casts.rs`, `logic.rs`, `numeric.rs`
(numeric coercion + promote-pair helpers), `range_value.rs`, `rtti.rs`
(positive `is` only — `!is` lowers as `LogicalNot(TypeCheck)`;
`CastKind::Downcast` is rejected as `Unsupported` in
`casts.rs`), `trait_dispatch.rs` (trait-method dispatch over the
implementor closure), `strings.rs`, `super_call.rs`, `args.rs`
(argument lowering — used by `calls.rs` and the allocators), `stubs.rs`.

Arithmetic / bitwise / comparison / unary ops live one level up under
`hir_codegen/ops/{arith,cmp,mod}.rs` because they're called from
multiple expr families. `ops::bit` distinguishes the two right shifts:
`BitOp::Shr` (`>>`) emits `ashr` (arithmetic, sign-replicating) while
`BitOp::Ushr` (`>>>`) emits `lshr` (logical, zero-fill) — the field
sema stamped, read off the variant, never re-derived. Allocation arms
route into `alloc/` and ownership transitions into
`alloc/transitions.rs`.

### `Call(Builtin(id))` — the builtin lowerings

`calls::lower_call` routes `HirCallTarget::Builtin(id)` to
`builtins::lower_builtin_call`, which builds a generic
`axle_codegen_kernel::BuiltinDispatcher` (the L0 kernel router) and
registers one entry per builtin from the `axle_hir::builtins::BUILTINS`
SSOT table — each entry pairing the table's `Arity` with a per-area
lowering fn, resolved by name so a `BUILTINS` reorder never silently
misroutes. The kernel validates the argument count against the
registered arity before handing off to the lowering; a mismatch or an
unregistered id surfaces as a typed `internal_err`. The bit intrinsics
(`builtins::bits`) each lower to one LLVM intrinsic the stdlib's
`std/core/bits` wrappers call through:

| Builtin | Intrinsic | Native instr | stdlib wrapper |
|---|---|---|---|
| `cttz_iN` / `ctlz_iN` / `popcnt_iN` | `@llvm.cttz` / `.ctlz` / `.ctpop` | `tzcnt` / `lzcnt` / `popcnt` | `trailingZeros*` / `leadingZeros*` / `popcount*` |
| `bitreverse_i64` | `@llvm.bitreverse.i64` | `rbit` (ARM) / lowered tree | `bitReverse64` |
| `bswap_i64` | `@llvm.bswap.i64` | `bswap` | `byteSwap64` |
| `rotl_i64` / `rotr_i64` | `@llvm.fshl.i64` / `@llvm.fshr.i64` | `rol` / `ror` / `rorx` | `rotateLeft64` / `rotateRight64` |

The rotates lower through the funnel-shift intrinsics with the value
repeated on both operands (`rotl(x, n) = fshl(x, x, n)`); the `i32`
rotate count is zero-extended to the `i64` value width, and the
intrinsic's mod-width reduction reproduces the wrappers' `n & 63`
semantics (including `n = 0` / `n = 64`). Routing through the builtin
reclaims the one-instruction lowering the pure-Axle bodies lose at
`-O0` / `-O1` (and that the bit-reverse loop loses even at `-O3`, where
LLVM auto-vectorises it into an AVX-512 `or`-reduction tree).

### Faithful-libm intrinsic redirect

Before the normal `HirCallTarget::Function(id)` path, `calls::lower_call`
reads the callee's `intrinsic` field via the fallible
`cg.hir.try_function(id)` lookup (never raw `id.0` indexing, which would
panic on an out-of-range id — a drift surfaces as `None` and falls
through to the normal path). The `intrinsic` field is stamped by sema's
`intrinsic_lowering` (see
[`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md)).
When `Some(kind)`, it routes to `ops::float_intrinsic`, which emits
`@llvm.<op>.f64` (`sqrt` / `fabs` / `floor` / `ceil` / `trunc`) on the
single `f64` argument instead of a `call @<sym>` into libm — one native
`sqrtsd` / `vroundsd` in the hot loop. Codegen reads the stamped fact,
never the symbol name (CONV-001).

### `Call(TraitMethod { trait_id, method_index })` — RTTI trait dispatch

`calls::lower_call` routes a `HirCallTarget::TraitMethod` to
`trait_dispatch::lower`. Sema typed the receiver as the trait and
resolved the call to the `method_index`-th slot of the trait contract;
the concrete body is selected here at runtime by the receiver's
`__type_id`. The receiver is a plain object pointer (no fat pointer,
zero ABI change): sema's E0609 gate forbids an exception from
implementing a trait, so every implementer is a normal (header) class
whose tag is the **leading** `i32` at offset 0 (a throwable would
prepend its exception header and shift the tag — see
[`../lowering/exceptions.md`](../lowering/exceptions.md) and `rtti_tag`).

`trait_dispatch::lower` loads that tag and emits a `switch` with one
case block per implementing class, keyed by `TypeId.0` and sorted for a
bit-reproducible build. Each case calls the concrete `FunctionId` read
from `program.trait_dispatch_rows[(trait, class)][method_index]` (filled by
sema's `trait_dispatch_rows` analysis); a non-Unit result funnels through a
stack slot the cases store into and the merge reads back, sidestepping a
phi. After the merge, `exceptions::emit_post_call_unwind_check` polls
once for an exception any case body may have stashed.

**`dyn Trait[]` — trait-object arrays.** A `dyn Trait[]` is
`HirType::Array { elem: User(trait_id), .. }`; `User(trait_id)` maps to an
opaque pointer (`types.rs`), so the array is `[N x ptr]` — one object
pointer per slot. Sema boxes any struct / enum / primitive element on
coercion, so every stored value is already a tagged object pointer; the
`aggregates::array_init` store and `mem::index` load need no
special case (a ptr element passes through `array_storage::widen_to_storage`
unchanged; a `ptr` element is not among the kinds the constant fold covers,
so such a literal takes the slot-by-slot path). A `arr[i].m(…)` call reaches `trait_dispatch::lower` unchanged —
the receiver is the loaded slot pointer, its `__type_id` selecting the row
exactly as for any trait receiver. **Cleanup:** the literal is a stack
`[N x ptr]` value owning nothing (class elements are dropped via their own
locals, leak-free); a boxed value element is conservatively leaked
(memory-safe), the same escaping-box residual §5.11.5 documents — no
`FreeArray` / per-element drop is emitted for it.

**The drift trap.** Conformance (`hir_checks::trait_conformance`) makes
the implementor set exhaustive, so no live tag reaches the `switch`
default arm. Should `trait_dispatch_rows` ever drift from the live class set,
the default arm aborts through the canonical `call_builder::emit_panic_msg`
(message `msg::TRAIT_DISPATCH_NO_MATCH_PANIC`, label
`LL_TRAIT_DISPATCH_ABORT`) — which prints the diagnostic and aborts via
`axle_panic_msg` then terminates the block with `unreachable` — rather
than a bare `build_unreachable` (silent UB: `ud2` at `-O0`,
`undef`-poisoned control flow at `-O1+`). Two internal-error guards
precede the `switch`: an empty implementor table
(`TRAIT_DISPATCH_NO_IMPLEMENTORS`) and a receiver that did not lower to a
pointer (`TRAIT_DISPATCH_NO_RECEIVER` / `_RECEIVER_NOT_PTR`) each return
an `internal_err` — a sema↔codegen drift, unreachable in a clean compile.

## CONV-002 — `match &x.kind` whitelist

Matching on `HirExprKind` / `HirStmtKind` outside a declared dispatcher
is a shape decision that belongs in sema. The
`check_no_kind_match_outside_dispatcher.sh` watchdog permits the match
only in these files:

- `expr/dispatcher.rs`, `stmt/dispatcher.rs` — the two routers
- `assignment/mod.rs` — lvalue routing
- `concurrency/spawn.rs` — spawn-arg shape
- `mem/index/gep.rs`, `mem/index/receiver.rs` — index addressing unpackers
- `loops/range/compare.rs` — range-iterable unpacker (`unpack_range_pattern`)
- `expr/args.rs` — addressing unpacker (resolves the backing-storage
  pointer of a static-array argument)

The static-array-by-pointer decision the addressing unpackers make
(`args.rs`, `mem/index/{gep,receiver}.rs`) rides the single
`HirType::is_static_array()` predicate rather than an open-coded
`match` on the type shape — one source of truth for "this argument is a
fixed `T[N]` passed by its backing pointer".

Any other `match &x.kind` fails the watchdog: move the decision into a
sema analysis (stamp a HIR field) and read the field here, or extend the
whitelist with a one-line justification.

## Exhaustiveness — invariant

No wildcard arm on `HirExprKind` / `HirStmtKind` / `HirCallTarget`.
Adding a HIR variant breaks compilation of **every** consumer until
handled. Variants reaching codegen without a runtime lowering are
handled as data, never `_ => panic!()`:

- Variants sema rejects upstream (`AsyncBlock` → E0701, `Lambda` →
  E0700; statements `TryResources` → E0703, `NestedItem::Type` → E0705)
  return an `internal_err` — unreachable in a sema-clean compile.
- Genuinely-unsupported shapes that slip through return
  `CodegenError::Unsupported { feature }` at their site (e.g.
  `CastKind::Downcast` without RTTI, `HirCallTarget::Import`,
  unsupported match patterns). `check_unsupported_in_codegen.sh` caps
  these sites — each is a feature sema should reject upstream with an
  E0xxx.

## Facts the lowerers read off the HIR (CONV-001)

The dispatchers and their lowerers never re-derive a fact from HIR
shape; sema stamps it and codegen reads the field:

- **Tail position** — `calls::lower_call` reads `HirCallExpr.effect`
  (`CallEffect`, stamped by sema's call-effect analysis) and applies
  the LLVM `tail` qualifier per call site.
- **Catch closure** — exception dispatch (`exceptions/dispatch.rs`)
  reads `HirProgram::catch_closure(expected) -> Vec<TypeId>` (backed by
  sema's `hir_analyses::subclass_closure` stamp on
  `HirProgram::subclass_closure`) for the catch-arm id set, instead of
  recomputing the exception subclass closure.
- **Trait implementer set** — `x is Trait` (`expr::rtti::type_check`)
  reads `HirProgram::trait_impl_closure(trait) -> Vec<TypeId>` (stamped by
  sema's `hir_analyses::trait_impl_closure` from the finalised
  `trait_dispatch_rows` keys) for the accept set of the `(tag == c1) || …`
  membership chain, instead of re-deriving the implementer set from
  `trait_dispatch_rows`. The trait-side mirror of the catch closure. A
  trait-typed receiver reads its `__type_id` as the leading i32 at offset
  0 (every implementer is a header class); a class receiver routes
  through `tag_slot_ptr`.
- **Non-null loads** — `leaves/locals.rs` reads `HirLocal::load_nonnull`
  (field loads read `HirFieldExpr.load_attrs`) to attach `!nonnull`,
  never testing the HIR type itself.
- **Index signedness** — `mem::index` reads `HirIndexExpr.idx_signedness`
  (stamped by `hir_analyses::index_signedness`) instead of recomputing
  non-negativity.
- **Allocation tier** — the four alloc arms dispatch on the
  sema-stamped strategy; codegen emits the matching sequence and never
  re-derives the tier from size/threshold.
- **Unwind cleanups** — the alloc arms thread `expr.id` into
  `heap_alloc` / `stack_alloc` / `arena_alloc` / `shared_alloc`;
  `exceptions::emit_post_call_unwind_check` reads
  `HirProgram::call_site_unwind_cleanups` (stamped by sema's
  drop-insertion for throwing calls and ctor-invoking allocs) and
  re-lowers the stamped statements on the no-enclosing-try unwind edge.

See [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md)
for the producer side of every stamp.

## Add pattern

When adding a new `HirExprKind::Foo`:

1. The `match` in `expr/dispatcher.rs` breaks compilation.
2. Add an arm `HirExprKind::Foo(...) => emit_foo(cg, ...)`.
3. Create `emit_foo` in the right sibling module (`expr/<area>.rs` or a
   top-level construct dir).
4. Add a fixture in `tests/samples/compile_pass/` or `compile_fail/`.

## See also

- [`overview.md`](overview.md) — the 3 passes
- [`state-carriers.md`](state-carriers.md) — `EmitState` the dispatchers mutate
- [`../types/labels.md`](../types/labels.md) — LLVM labels the lowerers use
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md) — how lowerers reach runtime symbols
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — the sema side of CONV-001
