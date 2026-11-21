# Dispatch routing tables — `HirStmtKind` and `HirExprKind`

**What.** The complete map from each HIR statement and expression variant to the
lowerer that emits it, plus the builtin, libm, atomic and trait-dispatch paths
that sit behind a call. Read it when you need to know where a variant ends up.

The two dispatchers are pure `match` routers. Each emits **no IR** itself, only
routes each HIR variant to a focused lowerer in a sibling module.

## `stmt::dispatcher` — statement routing

`stmt/dispatcher.rs` — matches on `HirStmtKind` in `lower(cg, stmt)`.

Two entry points:

- `lower_block(cg, block)` — walks `block.stmts` in source order, dispatching
  each through `lower`; stops early when the current block is terminated (dead
  code), then evaluates `block.result` (the trailing expression, invariant I11)
  for its value/side effects.
- `lower(cg, stmt)` — the `match HirStmtKind` router itself.

The module is re-exported to the rest of `hir_codegen` as `dispatch_stmt`.

| `HirStmtKind` | Lowerer module | Handler |
|---|---|---|
| `Return(opt)` | `return_stmt` | `lower_return` |
| `Expression(e)` | `expr` | `lower` (value discarded) |
| `VariableDecl(v)` | `var_decl` | `lower_variable_decl` |
| `If(i)` | `if_stmt` | `lower_if_stmt` |
| `While(w)` | `loops` | `lower_while` |
| `DoWhile(dw)` | `loops` | `lower_do_while` |
| `Break` | `break_continue` | `lower_break` |
| `Continue` | `break_continue` | `lower_continue` |
| `Block(b)` | `stmt::dispatcher` | `lower_block` (recurse) |
| `ForLoop(fl)` | `loops` | `lower_for_loop` |
| `ForOf(fo)` | `loops` | `lower_for_of` (matches `HirType` exhaustively; only `Range` has a lowering because sema desugars arrays and iteration-protocol classes into a `Range` loop, `hir_builder::stmt::loops`, and refuses the rest with E0517) |
| `Throw(t)` | `exceptions` | `lower_throw` |
| `Free(e)` | `free_stmt` (`alloc/free.rs`) | `lower_free` |
| `FreeArray { … }` | `array_free` (`alloc/array_free.rs`) | `lower_free_array` |
| `StringFree(e)` | `cleanup` | `lower_string_free` |
| `MutexDestroy(e)` | `cleanup` | `lower_mutex_destroy` |
| `CloseStdlibHandle { handle, teardown }` | `cleanup` | `lower_close_stdlib_handle` |
| `CancelFutureHandle { handle }` | `cleanup` | `lower_cancel_future_handle` |
| `StackDtor { class, ptr }` | `cleanup` | `lower_stack_dtor` |
| `DropOwnedObject { … }` | `free_stmt` (`alloc/free.rs`) | `lower_drop_owned_object` |
| `DropArray { … }` | `free_stmt` (`alloc/free.rs`) | `lower_drop_array` |
| `DropTraitObject { … }` | `free_stmt` (`alloc/free.rs`) | `lower_drop_trait_object` (the tag dispatch in `alloc/trait_drop.rs`) |
| `DropEnumPayload { … }` | `drop_enum` | `lower_drop_enum_payload` |
| `ReclaimSlot { place, cleanup }` | `mem` | `reclaim_slot::lower` |
| `DropClosureEnv { … }` | `closures` | `lower_drop_closure_env` |
| `TryCatch(…)` | `exceptions` | `lower_try_catch` |
| `Synchronized(…)` | `synchronized` | `lower_synchronized` |
| `Defer(inner)` | — | `internal_err` (`DEFER_LEAKED_PAST_SEMA`): sema's `drop_insertion` takes the deferred body over before codegen |
| `SuperCall(sc)` | `super_call` | `lower_super_call` |
| `ArrayFill(af)` | `loops` | `lower_array_fill` (memset idiom) |
| `ArrayCopy(ac)` | `loops` | `lower_array_copy` (memcpy idiom) |
| `ArrayMove(am)` | `loops` | `lower_array_move` (memmove idiom) |
| `NestedItem(Function)` | — | no-op (body lifted to top level) |
| `NestedItem(Type)` | — | `internal_err` (sema rejects with E0705) |
| `Error` | — | `internal_err` |

Sibling files under `stmt/`:
- `if_stmt.rs`, `var_decl.rs`, `return_stmt.rs`, `break_continue.rs`
- `cleanup.rs` (StringFree, MutexDestroy, CancelFutureHandle, StackDtor — emitted by sema's `drop_insertion`)
- `drop_enum.rs`

Free/FreeArray/drop statements route into `alloc/{free,array_free}.rs`; loops and
throw/try-catch live in dedicated top-level dirs (`loops/`, `exceptions/`), reached
through the flat re-exports in `stmt/mod.rs`.

Multi-statement peepholes (e.g. `srem` → `abs`) live in sema's `hir_passes::numeric::abs_idiom`:
they emit a single `Call(Builtin(abs), …)` HIR that codegen lowers through the standard
builtin path, so this dispatcher stays a strict one-statement-in / one-shape-out
transcriber.

## `expr::dispatcher` — expression routing

`expr/dispatcher.rs` — matches on `HirExprKind` in `lower(cg, expr)`.

Routing by family:

| Family | Variants | Lowerer module |
|---|---|---|
| Literals | `IntLiteral` `FloatLiteral` `BoolLiteral` `CharLiteral` `NullLiteral` | `leaves::literals` |
| String literal | `StringLiteral(id)` | `leaves::string_literal` |
| Reads | `Local` `Param` | `leaves::locals` — `load_local` / `load_param` |
| Global | `Global(id)` | `leaves::globals` |
| Arithmetic | `ArithBinary` `BitBinary` `Unary` | `ops::{arith,bit,unary}` |
| Comparison | `CmpBinary` | `ops::cmp` |
| Logic | `LogicBinary` | `logic::logic` (short-circuit) |
| Call | `Call(c)` | `calls::lower_call` |
| Assignment | `Assign` `Compound` `IncDec` `AddrOf` `Deref` | `assignment::*` |
| 2-way diamond | `Ternary` | `control::lower_diamond` |
| Block-expr | `Block(b)` | `control::block_expr` |
| Null-coalesce | `NullCoalesce` | `control::null_coalesce` |
| Cast | `Cast(c)` | `casts::lower` |
| Tuples | `TupleInit` `TupleAccess` | `aggregates::{tuple_init,tuple_access}` |
| Arrays | `ArrayInit` `ArrayRepeat` `ArrayConcat` | `aggregates::{array_init,array_repeat,array_concat}` |
| Array length | `ArrayLen(inner)` | `mem::array_len` |
| Heap array init | `HeapArrayInit { elements, strategy }` | `aggregates::heap_array_init` |
| First-class fns | `FnValue(fid)` | `fn_value::lower` |
| Closures | `Closure(c)` `EnvCapture(i)` | `closures::{lower_closure,lower_env_capture}` |
| Class self | `SelfExpr` | `aggregates::self_expr` |
| Enum | `ScopedPath` `EnumCtor` | `aggregates::{scoped_path,enum_ctor}` |
| Field | `Field` `SafeField` | `mem::{field,safe_field}` |
| Index | `Index(i)` | `payload_lowerers::index` → `mem::index` |
| Struct init | `StructInit(s)` | `mem::struct_init` |
| Allocation | `HeapAlloc` `StackAlloc` `ArenaAlloc` `SharedAlloc` | `allocation::{heap_alloc,stack_alloc,arena_alloc,shared_alloc}` (`alloc/heap.rs`, re-exported as `allocation`; `ArenaAlloc` unpacks through `payload_lowerers::arena_alloc`) |
| Array alloc | `NewArray(m)` | `payload_lowerers::new_array` → `mem::new_array` |
| Refcount | `RefcountInc` `RefcountDec` | `refcount::{refcount_inc,refcount_dec}` (`alloc/refcount/`) |
| Ownership transitions | `ShareOwned` `TryUnwrapShared` `Downgrade` `UpgradeWeak` `WeakDec` | `transitions::emit_*` |
| Range value | `RangeBinary(r)` | `range_value::range_binary` |
| String concat | `StringConcat` | `strings::string_concat` |
| Concurrency | `Spawn` `Await` `AwaitTimeout` `CoroCreate` `JoinCreate` `HandleIsDone` `HandleIsAlive` | `concurrency::*` |
| Async block | `AsyncBlock` | `stubs::async_block` (`internal_err`, E0701) |
| RTTI | `TypeCheck(t)` | `rtti::type_check`; the tag address comes from `rtti_tag::tag_slot_ptr` for a class receiver and `rtti_tag::header_tag_ptr` for a trait receiver |
| Match | `Match(m)` | `match_expr::match_expr` |
| Match-type | `MatchType(_)` | `internal_err` (sema-resolved, residual unreachable) |
| Lambda | `Lambda(_)` | `stubs::lambda`, an `internal_err` (E0700 is refused by sema first) |
| Layout query | `LayoutQuery(q)` | `layout_query::lower` |
| Prefetch | `Prefetch(place)` | `mem::prefetch::lower` |
| Error | `Error` | `internal_err` |

Sibling files under `expr/`:
- `leaves/` (literals, locals, globals, string_literal)
- `control.rs` (ternary + the reusable diamond / phi-merge helpers, if-expr, ??)
- `match_expr.rs` + `match_enum.rs` + `match_pattern.rs` (match expressions, and the one function per `HirPattern` family that decides an arm)
- `calls.rs`, `casts.rs`, `narrow_guard.rs` (the `narrowChecked<T>` trap shape), `logic.rs`, `numeric.rs` (coercion + promote-pair)
- `fn_value.rs`, `layout_query.rs`, `range_value.rs`, `rtti.rs`, `trait_dispatch.rs`, `strings.rs`, `super_call.rs`
- `args.rs` (argument lowering — used by calls and allocators)
- `stubs.rs` (unimplemented features)

Arithmetic / bitwise / comparison / unary ops live one level up under
`hir_codegen/ops/{arith,cmp,mod}.rs` because they're called from multiple expr families.

`ops::bit` distinguishes the two right shifts by what they mean: `BitOp::Shr`
(`>>`) takes its instruction from the sema-stamped signedness of the operands
(`ashr` on a signed value, `lshr` on an unsigned one), while `BitOp::Ushr`
(`>>>`) is always `lshr`. The choice is read, never re-derived from the type.

Allocation arms route into `alloc/` and ownership transitions into
`alloc/transitions.rs`.

### `Call(Builtin(id))` — the builtin lowerings

`calls::lower_call` routes `HirCallTarget::Builtin(id)` to
`builtins::lower_builtin_call`, which builds a generic
`axle_codegen_kernel::dispatch::BuiltinDispatcher` (the L0 kernel router) and registers
one entry per builtin from the `axle_hir::builtins::BUILTINS` SSOT table —
each entry pairing the table's `Arity` with a per-area lowering fn, resolved
by name so a `BUILTINS` reorder never silently misroutes.

Before the registry is consulted, a word access (`builtins::word_intrinsic`) is
lowered by one function over the access its row names. Every other builtin
goes through the registry: `lower_builtin_call` checks the argument count
against the registered arity (`check_arity`), and an unregistered id surfaces
as a typed `internal_err`.

`codegen_builtins` carries **24 rows**, one per wired builtin, and its `; N`
length is compiler-checked — a new row that forgets to bump it reddens here.
A row whose reserved name, or whose id's arity, is absent from the `BUILTINS`
table is name/spec drift: dispatcher construction refuses it with a typed
`internal_err` rather than dropping it, so a builtin can never vanish from the
router in silence.
Adding a builtin is one row plus its lowering fn, plus the L1 `BUILTINS` spec
sema reads for name / arity / return type.

#### The print family

Four rows are the bare prelude vocabulary — `print`, `println`, `eprint`,
`eprintln`. All four funnel into one variadic lowering, `print::lower_print`
in `builtins/print/lower.rs`, which takes a `LineEnding` and a `PrintStream`. The four
dispatcher entries in `builtins/mod.rs` are thin free fns that fix those two
values, so the dispatcher's `fn(&mut C, &[A])` shape is satisfied without a
runtime branch on the stream.

`PrintStream::Stdout` selects the `axle_printf_*` family and
`PrintStream::Stderr` the `axle_eprintf_*` one — two parallel spec tables in
`axle_common::abi::printf_spec`, mirrored entry for entry. The destination is
known at the call site, so the second family costs a dispatch row rather than a
branch on every print.

Each argument is normalised to the wrapper's ABI shape before the call
(`coerce_print_arg`): signed sub-`i32` integers `sext` to `i32`, the unsigned
narrow widths `zext` to `i64` (so `u32(4000000000)` prints positive), `bool`
(an `i1`) `zext`s to the `i32` the `%b` directive reads, and `f32` `fpext`s to
`f64`.

The directive, not only the wrapper, decides how a slot renders: `%c` and `%b`
share `axle_printf_d` with `%d` — a `char` is an `i32` code point and a `bool` an
`i32` too at the ABI, so the value alone cannot say which rendering the program
asked for. Sema refuses an argument whose type has none — `HirType::print_rendering`
returns `None` — and codegen matches only the `PrintRendering` that method returns,
so a `struct` value is E0775 at the call rather than an internal error here. Full
surface:
[`../../../runtime/console.md`](../../../runtime/console.md).

#### Bit intrinsic lowerings

The bit intrinsics each lower to one LLVM intrinsic the stdlib's `std/core/bits`
wrappers call through:

| Builtin | Intrinsic | Native instr | stdlib wrapper |
|---|---|---|---|
| `cttz_iN` / `ctlz_iN` / `popcnt_iN` | `@llvm.cttz` / `.ctlz` / `.ctpop` | `tzcnt` / `lzcnt` / `popcnt` | `trailingZeros*` / `leadingZeros*` / `popcount*` |
| `bitreverse_i64` | `@llvm.bitreverse.i64` | `rbit` (ARM) / lowered tree | `bitReverse64` |
| `bswap_i64` / `bswap_i32` | `@llvm.bswap.i64` / `@llvm.bswap.i32` | `bswap` | `byteSwap64` / `byteSwap32` |
| `rotl_i64` / `rotr_i64` | `@llvm.fshl.i64` / `@llvm.fshr.i64` | `rol` / `ror` / `rorx` | `rotateLeft64` / `rotateRight64` |

**One lowering, parameterised by the row.** The eleven builtins above do not each
own a function: the dispatcher rows name `lower_bit_intrinsic::<FAMILY, BITS>`
(`bits::lower_bit_intrinsic`) at that pair, and `BitIntrinsicRow::of` resolves
that pair into the LLVM symbol, the integer type the signature is built at, and
the operand shape — *one* decision, so the symbol cannot name one width while
the signature is built at another.

The symbol itself is a **stem plus a width**, joined by the kernel's
`module::int_intrinsic_symbol`: `labels` names `llvm.cttz` once (CONV-006) and
LLVM's overload-mangling rule appends `.i32`. `BitIntrinsicRow::family_of` is
then the single place a family constant is named at all — the row lookup reads
it, and so does the refusal below, which is why the two cannot come to disagree
about what `FSHR` is.

Const generics rather than data because a dispatcher row is a plain `fn`
pointer with nowhere to carry a value: `lower_bit_intrinsic::<CTTZ, 32>` is one,
a closure over `(CTTZ, 32)` is not. The cost is a `u8` where an enum belongs
(`adt_const_params` is unstable), and `family`'s named constants are what a row
spells instead of a number.

**Both matches are total.** An unnamed width and an unnamed family leave with no
row rather than falling into a default — the bug that shape invites, and the one
the two `_ => None` arms exist for: a `_ => i64_type()` width default mints
`llvm.cttz.i16` against a 64-bit signature, an intrinsic LLVM reports only at
`module.verify()`, far from the row that asked for it. The refusal names the
family by its LLVM stem (`llvm.cttz`) when the constant is one the table
declares, and reports the constant itself when it is not — those are the two
different faults.

The rotates lower through the funnel-shift intrinsics with the value repeated
on both operands (`rotl(x, n) = fshl(x, x, n)`); the `i32` rotate count is
zero-extended to the `i64` value width, and the intrinsic's mod-width reduction
reproduces the wrappers' `n & 63` semantics (including `n = 0` / `n = 64`).
Routing through the builtin reclaims the one-instruction lowering the pure-Axle
bodies lose at `-O0` / `-O1` (and that the bit-reverse loop loses even at `-O3`,
where LLVM auto-vectorises it into an AVX-512 `or`-reduction tree).

### Faithful-libm intrinsic redirect

Before the normal `HirCallTarget::Function(id)` path, `calls::lower_call` reads
the callee's `intrinsic` field through `read::function::intrinsic`, a
bounds-checked lookup: an id the program does not hold answers `None` and falls
through to the normal call path.

The `intrinsic` field is stamped by sema's `intrinsic_lowering`. When
`Some(kind)`, it routes to `ops::float_intrinsic`, which emits `@llvm.<stem>.f<width>`
(`sqrt` / `fabs` / `floor` / `ceil` / `trunc` on `f64`, `floor` / `ceil` on
`f32`) on the single float argument instead of a `call @<sym>` into libm — one native `sqrtsd` / `vroundsd` in the
hot loop. Codegen reads the stamped fact, never the symbol name (CONV-001).

### Atomic-cell redirect

`AtomicI32`, `AtomicI64` and `AtomicBoolean` keep their value in a boxed cell
whose address is the handle the object carries, so each method is one hardware
atomic on that address. Sema's `atomic_lowering` stamps
`HirFunction::atomic_lowering` on the method's `extern "C"` stub, and the call
lowerer reads it **in both arms that can reach a callee**: `Function`, and
`Method`, which is the arm a class method arrives through — a read in `Function`
alone would never fire for a stdlib class.

`ops::atomic` emits the instruction in place of the call, behind a null guard
because the shim answers `0` / `false` (and a store does nothing) for a
default-constructed object. Each access carries the ordering sema stamped on
the callee: sequentially consistent unless the method's name states a weaker
one. A counter step answers the new value derived from the old with a plain
wrapping add or sub, and a flag cell is one byte, widened on the way in and
narrowed on the way out because LLVM has no atomic `i1`. The stamp is a sibling of `intrinsic`, not a
variant of it: the pure-call whitelist is derived from the intrinsic table, which
an operation on shared memory must not join.

### A primitive method is an ordinary `Function` call

`x.sqrt()`, `n.abs()`, `s.toI32()` and the rest of the primitive-receiver
surface resolve **entirely in sema**. The
`axle_hir::primitive_methods` tables name a top-level stdlib free function and
a return type; sema mints a plain `HirCallTarget::Function(fid)` with the
receiver as argument 0.

Codegen has nothing to add, and that is the invariant rather than an accident:
`primitive_methods` appears nowhere in `axle_codegen`, and a call minted this
way is indistinguishable from `__i32ToString(x)` written out by hand. A
member-dispatch decision that reached codegen would be a shape decision taken
here (CONV-001/002); the primitive path stops at sema so there is none to take.

### `Call(TraitMethod { trait_id, method_index })` — RTTI trait dispatch

`calls::lower_call` routes a `HirCallTarget::TraitMethod` to `trait_dispatch::lower`.
Sema typed the receiver as the trait and resolved the call to the `method_index`-th
slot of the trait contract; the concrete body is selected here at runtime by the
receiver's `__type_id`.

**One switch per `(trait, method)`, not per site.** Sema's blocking-phase
`shared_trait_call` rewrites every non-applied call to a call of a synthesized
`__axle_trait_call$<Trait>$<method>` function whose body is the one
`TraitMethod` node this lowerer expands (`@inline(never)`, so the arms are not
copied back into the sites). The node therefore reaches codegen from that body,
and the switch below is emitted once. Two shapes keep the inline switch because
their dispatcher would be instantiation specific: a **trait application**
(`Source<i32>`) and a **generic trait used bare**. The stdlib build skips the
rewrite, so a carried body re-instantiated without a table keeps the inline
shape too. The dispatcher declares the contract's `!` set, so the exception
coverage check charges every call by the same set the site carried before the
rewrite.

The receiver is a plain object pointer (no fat pointer, zero ABI change): sema's
E0609 gate forbids an exception from implementing a trait, so every implementer
is a normal (header) class whose tag is the **leading** word at offset 0 (a
throwable would prepend its exception header and shift the tag). That claim is
`rtti_tag::header_tag_ptr`'s, stated there once instead of at each site that
would otherwise spell the width beside a raw load.

`trait_dispatch::lower` loads that tag and emits a `switch` with one case block
per implementing class, keyed by the class's **runtime tag**. The case *order*
is `read::class::trait_dispatch_rows`', sorted by `TypeId` for a
bit-reproducible build — an ordering, not the key. The *key* is
`abi::rtti::tag_for_name` of the class's
qualified name, minted in one place (`rtti_tag::rtti_tag_const`) for both the
allocation that stamps it and the `switch` that tests it — as a constant of the
declared width, so the label and the stamped word cannot differ in the number or
in the bytes it occupies. A `TypeId` cannot key
it: the object may have been built by another compilation — `openRead` allocates
inside `std/io`'s blob while the `switch` is emitted where the call is written —
and a `TypeId` is a dense index minted in registration order *within* one
compilation, so the two units would hold different numbers for one class and
every case would miss. See [`../../types/rtti-tag.md`](../../types/rtti-tag.md)
for the slot and the value it holds. Each case calls the concrete `FunctionId` read from
`program.trait_dispatch_rows[(trait, class)][method_index]` (filled by sema's
`trait_dispatch_rows` analysis); a non-Unit result funnels through a stack slot
the cases store into and the merge reads back.

After the merge, `exceptions::emit_post_call_unwind_check` polls once for an
exception a case body may have stashed. The poll is emitted only when some case
callee carries a `may_throw` stamp.

```
receiver.m(args)
        │
   load i32 __type_id  (offset 0 — never shifted; E0609 bars a throwable
        │                implementer)
   switch tag {
        case tag_for_name(Class_1): call program.trait_dispatch_rows[(trait,C1)][idx]  ─┐
        case tag_for_name(Class_2): call program.trait_dispatch_rows[(trait,C2)][idx]  ─┤ store into
        …                                                                              ─┤ result slot
        case tag_for_name(Class_N): call program.trait_dispatch_rows[(trait,CN)][idx]  ─┘
        default: axle_panic_msg(TRAIT_DISPATCH_NO_MATCH_PANIC) + unreachable  ← unreachable
   }                                                                             in a
        │                                                                       conformant
   merge: load result slot                                                      build
        │
   emit_post_call_unwind_check   (one poll, after the merge — not per case)
```

Case order follows `TypeId` (reproducibility only); the `switch` key is the
FNV-1a name tag as `rtti_tag::rtti_tag_const` mints it — the constant form of
the number `rtti_tag_value` resolves — so the allocation site and this
`switch` carry the same number — never the `TypeId` itself, since the
implementer may have been compiled into a different bitcode blob than the
call site. `hir_checks::traits::trait_conformance` makes the implementor set
exhaustive — a class that implements the trait without a body, own or
grafted, for every contract method is a compile error (E0026), never a pair
silently absent from `trait_dispatch_rows` — so the `default` arm is
reachable only on a `trait_dispatch_rows` ↔ live-class-set drift, not on
ordinary input.

#### Trait-object arrays (`dyn Trait[]`)

A `dyn Trait[]` is `HirType::Array { elem: User(trait_id), .. }`; `User(trait_id)`
maps to an opaque pointer, so the array is `[N x ptr]` — one object pointer per
slot. Sema boxes any struct / enum / primitive element on coercion, so every
stored value is already a tagged object pointer; the `aggregates::array_init`
store and `mem::index` load need no special case.

An `arr[i].m(…)` call reaches `trait_dispatch::lower` unchanged — the receiver is
the loaded slot pointer, its `__type_id` selecting the row exactly as for any
trait receiver.

**Cleanup:** the literal is a heap buffer whose per-slot walk releases each
class element through its `__type_id` when sema proved the binding their sole
owner; a boxed value element is
conservatively leaked, the same escaping-box residual the docs record.

#### Drift safeguard

Conformance (`hir_checks::traits::trait_conformance`) makes the implementor set exhaustive:
a concrete implementer with no body for a contract method, own or grafted from a
trait default, is refused at compile time, so no live tag reaches the `switch`
default arm. (A generic class instance is judged by its template and is the one
shape the guarantee does not yet cover.) Should `trait_dispatch_rows` ever
drift from the live class set, the default arm aborts through
`call_builder::emit_panic_msg` (message `msg::TRAIT_DISPATCH_NO_MATCH_PANIC`,
label `LL_TRAIT_DISPATCH_ABORT`) rather than a bare `build_unreachable` (silent
UB). Two internal-error guards precede the `switch`: an empty implementor table
and a receiver that did not lower to a pointer.

## See also

- [`contract.md`](contract.md) — CONV-002 whitelist, exhaustiveness, CONV-001 facts
- [`../overview.md`](../overview.md) — the 3 codegen passes
- [`../../types/labels.md`](../../types/labels.md) — LLVM labels the lowerers use
- [`../../../sema/analyses/lowering-stamps.md`](../../../sema/analyses/lowering-stamps.md) — the stamps every row above reads, and the sema pass that wrote each

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `HirCallTarget::Import` | Refused with `Unsupported` at the call site: an import is resolved at link time and has no body here | `expr/calls.rs` (`lower_call`, the `Import` arm) |
| `HirExprKind::Lambda` and `AsyncBlock` | Internal-error stubs; sema refuses both with E0700 and E0701 | the sema check `unsupported_features.rs`, which would have to lower them |
| `CastKind::Downcast` | Refused with `Unsupported` (no RTTI tag check) | `expr/casts.rs` and `expr/rtti.rs` |
| `HirStmtKind::Defer` and `NestedItem::Type` | Internal-error stubs; sema's `drop_insertion` and the E0705 check own them | `stmt/dispatcher.rs` arms |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `lower_block` stops early on a terminator, "then evaluates `block.result`" | A terminated block returns `Ok` at once; `block.result` is lowered only when no statement terminated the block | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/dispatcher.rs`, `lower_block` |
| Trait dispatch polls once after the merge with `exceptions::emit_post_call_unwind_check` (prose and diagram) | The merge calls `exceptions::emit_polled_unwind_check` with `effect.unwind_replay()`, the runtime-slot variant, which then delegates to `emit_post_call_unwind_check` | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs`, `lower`; `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs`, `emit_polled_unwind_check` |
| `expr::dispatcher` is one `match` router that emits no IR | `lower` wraps the router `lower_kind` and, when an attribution recorder is live, observes each node with `mark` and `note`; the page never names the split | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/dispatcher.rs`, `lower`, `lower_kind` |
| The call sections describe only the Builtin, libm, atomic, primitive-method and TraitMethod paths | `lower_call` also routes `Constructor` (heap allocation), `Indirect` (`lower_indirect_call`), `VectorBuiltin`, the `offered_vector_math` branch of `Function`, and seals the block with `unreachable` when `effect.never_returns()` | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs`, `lower_call` |
| `stmt/cleanup.rs` holds StringFree, MutexDestroy, CancelFutureHandle, StackDtor | It also holds `lower_close_stdlib_handle`, the handler of the `CloseStdlibHandle` row in the table above | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/cleanup.rs`, `lower_close_stdlib_handle` |
| Bit intrinsics are `cttz_iN` / `ctlz_iN` / `popcnt_iN`, width open | `BitIntrinsicRow::of` accepts only widths 32 and 64; the registered rows are `bitreverse`, `rotl` and `rotr` at 64 only, `bswap` at 32 and 64 | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/bits.rs`, `BitIntrinsicRow::of` |
