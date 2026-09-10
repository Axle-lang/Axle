# `RuntimeCall` builder

`hir_codegen/runtime/call_builder.rs::RuntimeCall` — fluent single
entry point for emitting runtime-function calls.

## The pattern

Emitting a runtime-function call is four steps:

1. `declare` the fn if not yet seen
2. Look up the `FunctionValue`
3. Build the call site
4. Unwrap the `Option<BasicValueEnum>` (or assert it's `None` for void)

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
    pub fn arg(self, value: impl Into<BasicMetadataValueEnum<'ctx>>) -> Self;

    // Terminal builders
    pub fn build(self, label: &str)
        -> Result<Option<BasicValueEnum<'ctx>>, CodegenError>;
    pub fn build_basic(self, label: &str)
        -> Result<BasicValueEnum<'ctx>, CodegenError>;
}
```

Typical call — no shape stated anywhere:

```rust
RuntimeCall::new(cg, symbol::ARENA_ALLOCATE)
    .arg(size_value)
    .build_basic(labels::LL_ARENA_ALLOC)?;

RuntimeCall::new(cg, symbol::PANIC_MSG)
    .arg(msg_ptr)
    .build(label)?;
```

`build` returns `Result<Option<_>, _>` so the caller can pattern-match both
void and value-returning symbols. `build_basic` is the wrapper for a caller
that expects a value — it folds the "value must be present" `ok_or_else` and
embeds the symbol name in the diagnostic, so a `void` row reached that way is
a typed refusal rather than a swallowed `None`.

`ShapedReturn` is `axle_codegen_kernel`'s, and names shapes rather than LLVM
types: `Handle` for a pointer the callee produced, `WordPair` for the register
pair `axle_sdiv_magic` answers in. It has no `Void`, because a `void` return is
one `ReturnTy` can spell and a symbol with one wants a row.

`arg` takes the value and nothing else. The parameter type the declaration
needs is the value's own — every LLVM value carries it — so the builder holds
one list where it used to hold the values beside a restatement of their types,
and there is nothing left for the two to disagree about. One door rather than
one per operand kind: a pointer, an integer and a struct answer the same
question, and three spellings of the same push only made a caller pick.

## Sibling helpers in the same module

| Helper | Purpose |
|---|---|
| `emit_panic_msg(cg, msg, label)` | `axle_panic_msg(c_string); unreachable;` — used by codegen-synthesised guards (array-size, signed-div overflow) where no user exception is in flight |
| `emit_runtime_guard(cg, bad_i1, panic_label, ok_label, abort_label, msg)` | `if bad { axle_panic_msg(msg); unreachable; }` + reposition builder at the OK continuation. |
| `emit_oob_guard(cg, bad_i1, index, len, panic_label, ok_label, call_label)` | `if bad { axle_panic_oob(index, len); unreachable; }` + reposition builder at the OK continuation — the `arr[i]` array-bounds trap, naming the offending index + length. |

The checked narrowing's trap is **not** in this table: `axle_panic_narrow`
is declared and called from `expr/casts.rs`, not from this module. It names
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
narrowing rides (`expr/casts.rs`, through `guard_int_window` — one guard per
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
`FunctionId`. Both attach `apply_runtime_purity_attrs` from
[`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md) at first
declaration, and both refuse a second declaration of one symbol under a
different type (`msg::runtime_signature_conflict`), since dedup is by name and
the second site would otherwise receive the first's `FunctionValue`.

## Host queries

`__axle_llc_bytes() -> i64` is the one runtime symbol that answers a question
about the *machine* rather than about the program: the size of the host's
last-level data-carrying cache, or `i64::MAX` when it could not be established.
It is implemented in `axle_runtime::host::llc` (an override, `cpuid`, the OS's
own report, then the sentinel) and reached from
`hir_codegen/mem/prefetch.rs` through `axle_common::abi::host_symbol::LLC_BYTES`.

It lives in `abi::host_symbol` rather than `abi::symbol` because it is a
different kind of name — not the lowering detail of a language construct, but an
interrogation of the host — and it carries no `fn_name` key, no `RuntimeFnDef`
row and no `InternalRole`, in the same direct manner as `symbol::SIMD_INIT`.

Its `memory(none)` declaration is what lets LICM hoist the gather prefetch's
size test out of the loop it guards; see
[`../lowering/memory.md`](../lowering/memory.md).

## Centralisation invariant

No site calls `cg.mcg.module.add_function("axle_…", …)` directly.
Every runtime declaration funnels through `RuntimeCall::new(...)` (or
the two sibling helpers above). `axle_internal_lint`'s `inline-symbol-literal`
rejects any `"axle_*"` / `"__axle_*"` string literal outside
`axle_common::abi::symbol`, which forces every site to import the
typed constant.

## See also

- [`ffi-resolver.md`](ffi-resolver.md) — resolution of stdlib symbols (non-runtime)
- [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md) — attached attributes
- [`synchronized.md`](synchronized.md) — synchronized blocks lowering via RuntimeCall
