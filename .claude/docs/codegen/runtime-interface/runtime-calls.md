# `RuntimeCall` builder

**What.** `RuntimeCall` in `crates/3-codegen/axle_codegen/src/hir_codegen/runtime/call_builder.rs`, the single fluent entry point for emitting a call into the runtime.

**Why.** Every runtime call needs the same four steps (declare, look up, build the call, unwrap the result). One builder means the declaration, the signature check and the void/value handling are written once.

**How.** Name the symbol, pass the arguments, then finish with `build` (value or void) or `build_basic` (value required).

The path from the ABI table to the emitted `call`, with the file that owns each step:

```
 abi::runtime_fn row  (axle_common, one per symbol: signature + attributes)
      │  declare_runtime(symbol)            hir_codegen/ctx/runtime_decl.rs
      ▼
 LLVM declaration  (signature from the row; runtime_attrs::apply attaches the catalogue attributes)
      │  RuntimeCall::new(cg, symbol).arg(..)   hir_codegen/runtime/call_builder.rs
      │    checks argument count and widths against the row
      ▼
 build / build_basic:  flush arena cursor ─► call ─► reload chunk slots
      │                 (skipped when the row writes nothing)
      ▼
 returned::of_call / narrow  ──► Option<Value>  or a typed refusal
```

## The pattern

Emitting a runtime-function call is four steps:

1. `declare` the fn if it has not been declared
2. Look up the `Function`
3. Build the call site
4. Unwrap the `Option<Value>` (or assert it's `None` for void)

`RuntimeCall` consolidates all four behind a fluent API so no site
open-codes them.

## API

```rust
impl<'cg, 'ctx, 'hir> RuntimeCall<'cg, 'ctx, 'hir> {
    // A catalogued symbol: the row supplies the whole signature.
    pub fn new(cg: &'cg mut ProgramCodegen<'ctx, 'hir>, symbol: &'cg str) -> Self;

    // A symbol no row describes: the caller names what comes back.
    pub fn shaped(
        cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
        symbol: &'cg str,
        ret: ShapedReturn,
    ) -> Self;

    // One argument, whatever its shape
    pub fn arg(self, value: impl Into<Value<'ctx>>) -> Self;

    // Terminal builders
    pub fn build(self, label: &str)
        -> Result<Option<Value<'ctx>>, CodegenError>;
    pub fn build_basic(self, label: &str)
        -> Result<Value<'ctx>, CodegenError>;
}
```

Typical call — no shape stated anywhere:

```rust
RuntimeCall::new(cg, symbol::SHARED_ALLOC)
    .arg(size_i64)
    .build_basic(labels::LL_SHARED_ALLOC)?;

RuntimeCall::new(cg, symbol::PANIC_MSG)
    .arg(msg_ptr)
    .build(label)?;
```

`build` returns `Result<Option<_>, _>` so the caller can pattern-match both
void and value-returning symbols. `build_basic` is the wrapper for a caller
that expects a value — it folds the "value must be present" `ok_or_else` and
embeds the symbol name in the diagnostic, so a `void` row reached that way is
a typed refusal rather than a swallowed `None`.

`build` brackets the call with the arena and the load cache. Unless the row
writes nothing (`runtime_attrs::writes_nothing`), it flushes the bump cursor
before the call and reloads the chunk slots after it, because a callee may mark
the arena or swap its chunk. It then drops the local load cache, because the
callee may write through a pointer it was handed. The exception poll is the row
that writes nothing, so it takes neither step.

`ShapedReturn` is `axle_codegen_kernel`'s, and names shapes rather than LLVM
types: `Handle` for a pointer the callee produced, `WordPair` for the register
pair `axle_sdiv_magic` answers in. It has no `Void`, because a `void` return is
one `ReturnTy` can spell and a symbol with one wants a row.

`arg` takes the value and nothing else. The parameter type the declaration
needs is the value's own — every LLVM value carries it — so the builder holds
one list, the kernel's `CallArgs`, and no restatement of the types beside it
for the two to disagree about. A pointer, an integer and a struct go through
the same door.

## Reading the value at a kind — `crates/3-codegen/axle_codegen/src/hir_codegen/runtime/returned.rs`

A site that reads a runtime call's value as an integer or a pointer goes
through `returned::of_call::<K>(site, symbol)` (a call it emitted itself) or
`returned::narrow::<K>(value, symbol)` (a value `build_basic` handed back),
`K` being `Int` or `Pointer`. Both take the symbol name the call was made with,
normally an `axle_common::abi` constant, and the two refusals — a call that
returned nothing (`msg::runtime_basic_call_returned_void`), one that returned
another kind (`msg::runtime_return_wrong_kind`) — are worded once and name it. A
per-site invariant string spelling the symbol by hand is what this replaces: it
drifts on a rename, and nothing goes red when it does.

The exception poll is one helper too, `exceptions::post_call_check::poll_raised`:
the post-call check, the spawn thunk and the discard path ask the same question
of `axle_has_exception`, under the one label `LL_HAS_EXCEPTION_CALL`.

## Sibling helpers in `call_builder.rs`

| Helper | Purpose |
|---|---|
| `emit_panic_msg(cg, msg, label)` | `axle_panic_msg(c_string); unreachable;` — used by codegen-synthesised guards (array-size, signed-div overflow) where no user exception is in flight |
| `emit_runtime_guard(cg, bad: Cond, GuardLabels { panic, ok, abort }, panic_msg)` | `if bad { axle_panic_msg(msg); unreachable; }` + reposition builder at the OK continuation. |

The array-bounds trap is not in this table either: every guard that aborts
through `axle_panic_oob(index, len)` — an element access, a word's span, a
bulk copy's range, a hoisted precheck, a checked `realloc` copy — goes through
`mem::emit_bounds_trap` (defined in `mem/index/length.rs`), which takes an
`IndexGuard` (an index against a length, or a fault condition the caller
computed) and names its compare, blocks and call with
`labels::IDX_BOUNDS_GUARD`.

The checked narrowing's trap is **not** in this table: `axle_panic_narrow`
is declared and called from `expr/narrow_guard.rs`, not from this module. It names
the value it refused and the window it missed, and takes a fourth word saying
how to read the other three (bit 0 the value, bit 1 the window) — a `u64`
bound does not fit an `i64`, and printing one signed reports `0..=-1`. The
readings are built from `axle_common::abi::narrow_trap`, which the runtime
takes apart with the same constants.

The two guard helpers above share the `emit_guard_with` skeleton, and that
skeleton is itself the kernel's: `FnBuilder::guard_split` owns the two blocks,
the branch, and the fold of a compare that cannot be true. `emit_guard_with`
is `guard_split` plus a caller-filled abort body; `FnBuilder::guard_condition`
is `guard_split` plus a call-and-`unreachable`, which is what the checked
narrowing rides (`expr/narrow_guard.rs`, through `guard_int_window` — one guard per
bound the source can miss). Each site attaches its own `RuntimeErrorGuard`
branch-weight profile, so LLVM keeps the panic block off the hot path; the
kernel hands the branch back rather than deciding it, because how cold an
abort path is is a judgement about the program.

**No `@llvm.assume(!bad)` is emitted.** The abort arm ends in `unreachable`,
so the branch already states that `bad` is false in every block the ok arm
dominates, and an `assume` would restate it as an instruction the optimiser
then has to carry.

## Declaration: the site names the symbol, not its shape

`ProgramCodegen::declare_runtime(symbol)` takes **no signature**. It reads the
row `abi::runtime_fn` holds for the symbol — the same table the runtime's own
`extern "C"` is written against — and builds the `FunctionType` from it. A
symbol with no row is refused, because the door has nowhere to read a shape
from.

That shape is the point. A site that states a callee's signature can state one
the callee does not have: the linker resolves the symbol either way, nothing
faults at the boundary, and the callee reads a frame the caller never built. It
is not a guard that catches this, it is the absence of an argument to get wrong.

`declare_shaped_fn(symbol, fn_ty)` is the other door, for what no table can
hold: an LLVM intrinsic whose signature *is* its instantiation, a per-lane SIMD
kernel, a stdlib name mangled at the site. There the caller builds the type
because nobody else can, and the door's name says which situation the reader is
looking at.

**The two doors refuse each other's symbols.** `declare_runtime` rejects a
symbol with no row, and `declare_shaped_fn` rejects one that has a row
(`msg::runtime_symbol_is_catalogued`). Which door a symbol belongs at is
therefore the table's answer, not the caller's, and a catalogued symbol cannot
be declared by hand beside the row that describes it — a shape stated twice and
checked never is how the two drift apart. It also means the catalogue's coverage
is held by the compiler rather than by a reviewer: a symbol added to a row is
immediately refused at every hand-declaring site, and one left out is refused at
`declare_runtime`.

`RuntimeCall` carries the same split. `RuntimeCall::new(cg, symbol)` reads the
row: the caller passes values, and the count and widths are checked against
what the callee declares — the comparison the builder could not make while it
assembled the signature *from* those arguments, where any set of them agreed
with itself. `RuntimeCall::shaped(cg, symbol, ret)` is the door for a symbol
resolved by a name mangled at the site, or one answering a shape `ReturnTy`
cannot spell: `axle_sdiv_magic` returns a `{ i64, i64 }` pair, built by the
kernel's `CallArgs::shaped_fn_type`, which reads the parameters off the
arguments, so no back-end site assembles an LLVM type to say it.

Both declaration doors are idempotent and bypass `ModuleCg::declare_function`
(and its freeze assert) by design — runtime externs are addressed by symbol name, never by
`FunctionId`. Both run through `declare_named`, which attaches the catalogue row
(`runtime_attrs::apply`, see
[`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md)) at first
declaration, and both refuse a second declaration of one symbol under a
different type (`msg::runtime_signature_conflict`), since dedup is by name and
the second site would otherwise receive the first's `Function`.

## Host queries

`__axle_llc_bytes() -> i64` is the one runtime symbol that answers a question
about the *machine* rather than about the program: the size of the host's
last-level data-carrying cache, or `i64::MAX` when it could not be established.
It is implemented in `axle_runtime::host::llc` (an override, `cpuid`, the OS's
own report, then the sentinel) and reached from
`mem/prefetch.rs` through `axle_common::abi::host_symbol::LLC_BYTES`.

It lives in `abi::host_symbol` rather than `abi::symbol` because it is a
different kind of name — not the lowering detail of a language construct, but an
interrogation of the host — and it carries no `fn_name` key, no `RuntimeFnDef`
row and no `InternalRole`, in the same direct manner as `symbol::SIMD_INIT`.

Its catalogue row is `memory(inaccessiblemem: rw)`, not `memory(none)`: the body
reads a module-private atomic on every call and writes it on the first. Placement
does not rest on that row. Codegen emits the call once, in the entry block, and
re-uses the value at each prefetch site, so no loop carries it. See
[`../lowering/memory.md`](../lowering/memory.md) for the memory model the
prefetch sits in.

## Centralisation invariant

No site calls `cg.mcg.module.declare_function("axle_…", …)` directly. A
runtime symbol is declared through `declare_runtime` (catalogued) or
`declare_shaped_fn` (shaped at the site) — usually by way of `RuntimeCall`, and
directly where a site builds its own call (`alloc/arena_alloc.rs`'s slow path,
the SIMD trampolines). An LLVM intrinsic (`llvm.*`) is neither: it is declared
through the kernel's `module::get_or_declare_fn`, since no runtime row can
describe it and no runtime attribute set applies. `axle_internal_lint`'s
`inline-symbol-literal` rejects any `"axle_*"` / `"__axle_*"` string literal
outside `axle_common::abi::symbol`, which forces every site to import the typed
constant.

## A native `@link(symbol = …)` import is the same door

A source program can bind a runtime-catalogued symbol directly — the stdlib's
`libc_malloc` is `@link(symbol = "malloc") extern "C" fn libc_malloc(n: i64): ptr`.
That binding is an ordinary `HirFunction`, declared like any other in pass 2
(`functions::declare`), and its linked name is `"malloc"` whether or not the
program ever calls `libc_malloc` — the same symbol codegen's own allocation
lowering reaches through `declare_runtime(symbol::MALLOC)`.

`functions::declare` reads the linked name against `abi::runtime_fn::def_for_symbol`
before declaring anything: a row found means the ABI, not the FFI binding,
owns the declaration, and the native is declared through `declare_runtime`
exactly as a codegen-emitted call site would be. Declaring it by hand instead —
building the `FunctionType` from the native's own HIR signature, as any other
`extern "C"` fn is — would mint a *second* `add_function` under one name: LLVM
does not merge the two into a single, more-conservative declaration, it
renames the second (`@malloc.1`), a distinct symbol the linker cannot resolve
against libc's real `malloc`. Routing the catalogued native through
`declare_runtime` instead of past this is what keeps the module carrying
exactly one `@malloc`, with the row's `noalias` / `allocsize` / `alloc-family`
attached to it. A signature disagreement between the native's own binding and
the row is `msg::runtime_signature_conflict` — a real ABI mismatch, refused
rather than silently accepted under the row's shape.

Such a native also carries no parameter claim of its own: the facts it would
earn (`nonnull`, `dereferenceable`, …) describe only this one binding's Axle
types, and the declaration is shared with every `declare_runtime` call site in
the program. A `release(own p : Foo)` binding of `free` must not stamp
`nonnull` on the one `@free` every allocator teardown calls with a
possibly-null pointer. The decision is sema's — see below.

## Two native imports of one uncatalogued external symbol

A symbol with no row in `abi::runtime_fn` is still one C symbol whichever
Axle name imports it — the stdlib binds libc's `strlen` twice, once as
`string`-typed (`cstr::strlen`) and once as `ptr`-typed (`mem::libc_strlen`).
Sema keeps them two functions, each call typed against its own signature: a
stdlib import is deduplicated by **binding** — its module and Axle name
(`stdlib_class::free_function::binding_key`) — never by the symbol it links.
Merging the symbol is this page's job.

`functions::declare` (`native_declaration`) hands a second binding the
existing declaration when its LLVM type matches, rather than minting an
unresolvable `@strlen.1`. A binding whose marshalled type differs gets a
declaration of its own, which the module names with a suffix: that is how two
overloads of one stdlib method, sharing a mangled stem, stay apart, in the
order the stdlib's own build declared them. A program's own second binding of
one uncatalogued C symbol is refused by sema before codegen with E0778
(`hir_builder::passes::native_symbol_collision`); the stdlib build is exempt,
because its overloads share a mangled stem by construction.

Which of those bindings may put a parameter claim on the declaration is
decided in sema, before any of them is declared: `hir_analyses::abi::param_abi_attrs`
stamps a native's parameters only when it is the sole native linking an
uncatalogued symbol (`HirFunction::linked_symbol`), and stamps them with no
claim otherwise. `cstr::strlen(string)` would earn a `noundef` its `ptr` twin
never promised, and a claim on a shared declaration is a promise about every
call to it. `functions::declare` then attaches what it reads for every
declaration alike, in whatever order the bindings arrive.

## See also

- [`ffi-resolver.md`](ffi-resolver.md) — resolution of stdlib symbols (non-runtime)
- [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md) — attached attributes
- [`synchronized.md`](synchronized.md) — synchronized blocks lowering via RuntimeCall

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `RuntimeCall::shaped` takes no row, so its arguments are not checked against a declared parameter list | Unchecked | A parameter list passed to `shaped`, compared through `CallArgs::mismatch_against` the way `check_args_against` does for a row |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `__axle_llc_bytes` carries no `RuntimeFnDef` row, "in the same direct manner as `symbol::SIMD_INIT`" | `SIMD_INIT` does have a `RuntimeFnDef` row (no `axle_name`, void, no parameters) and `emit_simd_init` goes through `RuntimeCall::new`; only `LLC_BYTES` is row-less, declared by `declare_shaped_fn` in `mem/prefetch.rs` | wrong | `crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs` (`symbol::SIMD_INIT`) |
