# Effects — FFI string ownership

**What.** Decides which `String` locals own a buffer that came from the native
side, so codegen frees it at scope exit. It stamps `HirLocal::owns_ffi_string`,
the caller-side counterpart of the destructor pass.

**Why.** A `#[axle_native]` shim returns a malloc-backed `AxleString`. Without a free at exit the buffer leaks; a free where the program still reads the buffer is a use-after-free. The analysis therefore withdraws the flag from every candidate whose buffer may outlive the release.

**How to read it.** Candidates come from the producers, a callee that may keep the
pointer withdraws the flag, and the last section covers the binding the pass needs.

| Field | Written by | Proves | Read by | If unproven |
|---|---|---|---|---|
| `HirLocal::owns_ffi_string` | `ffi_string_ownership` | this scope owns a fresh buffer nothing keeps | codegen scope exit: `axle_string_free` | the buffer leaks (never a double free) |

```text
 producer (native / returns_owned_string / concat / await)
      ▼
 candidate ──► disqualify: reassigned, returned, stored, retained by a callee ──► leaks
      ▼
 owns_ffi_string = true ──► codegen frees at scope exit
```

Index: [`../effects.md`](../effects.md). Sibling page: [`returns_owned_string`](returns-owned-string.md).

## `hir_analyses/memory/ffi_string_ownership/`

Marks every `AxleString` value returned by a `#[axle_native]` shim (or by a
`returns_owned_string` user function) as owned by the caller. At the binding's
scope exit codegen emits `axle_string_free(ptr)` (ABI `symbol::STRING_FREE`), which
releases the Rust-side `Vec<u8>` without the user typing the call.

Strings borrowed at the FFI surface (constant pointer, no `_owned` suffix on the
shim) are flagged `false` and skip the free.

The flag is **withheld** from any candidate whose buffer may outlive the release:
reassigned, returned, parked in a longer-lived location, or handed to a callee that
retains it.

One exception, scoped to a machine: a local handed to a `throw`'s exception keeps
the flag, because the machine's frame owns the release through its teardown
descriptor (and clears the slot as the throw hands the buffer on). In a plain body
the exit sweep would free a buffer the caught exception still reads.

The analysis is the counterpart of [destructors](../../../memory/runtime/destructors.md):
codegen consumes the decision and re-derives nothing.

### Which value is a buffer of its own

`StringSources::hand_over` asks every value the initialiser may be:

| Initialiser | Freed under its name |
|---|---|
| `made(i)`, `a + b`, `await spawn made(i)` | yes |
| `source.text(i)` through a trait | when every class of the trait hands over a text of its own |
| `c ? made(i) : "none"`, the same `match` | yes: one arm makes a text, and releasing a literal does nothing |
| `c ? made(i) : self.name`, `c ? made(i) : other` | no: that arm belongs to somebody else |
| `c ? "yes" : "no"` | no: nothing was made |

A trait call runs a shared dispatcher, a function sema adds. `shared_trait_call` stamps
`returns_owned_string` on it from the bodies it may run, so the call site and codegen
read one answer.

### Which callee is trusted with a borrowed buffer

The flag survives a call only when the callee is known not to keep the pointer.
`OwnershipFacts::retains_arg_or_frames_it` answers it, for this pass as for every
other one:

| Callee | What answers |
|---|---|
| a builtin | its row of the `BUILTINS` effect table |
| no body (a native shim) | its declared signature: a borrowed `AxleString` is a view it copies out of |
| a body, carried or not | its declaration, joined with what a walk of the body sees it store |
| a machine | always keeps: its frame holds every argument |
| unresolved | always keeps |

`OwnedStringFacts::moves_string_into_callee` adds one refusal: a trait slot keeps
its argument too, because a stdlib build cannot see the classes a user will
declare behind it.

A carried stdlib body is walked like any other. Inferring "not kept" from the
absence of `ContainerMove::Consumes` would be a false proof, because only element
parameters are ever stamped, while a walk sees a `self.s = param` wherever it is
written.

A wrong "not kept" frees a pointer the callee still holds, so every unproven case
leaks instead.

### What counts as escaping

`disqualify.rs` holds the withdrawal half: `mod.rs` proposes a candidate per
owning initialiser, and every rule that takes one back lives there. Which operands
a value keeps is one enumeration, `HirExpr::kept_operands`.

A candidate is also dropped when its pointer reaches a longer-lived location:

- a non-local lvalue;
- an aggregate initialiser;
- **a constructor's argument, when the constructor keeps it**. `StackAlloc` /
  `HeapAlloc` / `SharedAlloc` / `ArenaAlloc` carry the arguments, and
  `OwnershipFacts::allocation_ctor_args` answers for each, read off the constructor
  that site runs. One it cannot name keeps everything. Missing the rule makes
  `throw IllegalArgumentException("check: " + message)` free the concatenation on
  the way out, and the handler reads a released buffer.

### A string a call hands back

`fn second(a : string, b : string) : string { return b; }` mints nothing: its
result *is* the caller's `t` in `second(s, t)`. The result has no owner of its own,
so whatever happens to it happens to `t`. `OwnershipFacts::arguments_whose_text_is_in`
says which arguments a result may be, read off the callee's `ResultAlias` stamp.

The result may also be built *around* the argument. `wrap(t)` answering
`Item { text: t }` hands `t` back inside a struct, and an enum, an array or a tuple
does the same: the rule below is one rule for all of them.

```text
return second(s, t);          t leaves with the result: withdrawn

let r = second(s, t);         r stands for t
print(r);                     r stays here: t is still freed at the exit
return r;                     r leaves, so t leaves too: withdrawn
```

The walk records two things, and answers once it is over:

| Record | Holds |
|---|---|
| `leaving` | every local whose value may outlive its scope, a candidate or not |
| `stands_for` | for each local, the locals whose buffer it may be, or hold in a literal that stays in the frame |

What is withdrawn is every candidate reached from `leaving` through `stands_for`.
An argument of `super(…)` the base constructor keeps is in `leaving`: the object under
construction outlives the frame.
The order of the statements does not matter: `r` may leave long after it was
bound, or through a second name. A callee whose result may be any argument, or
one nobody can read, withdraws them all.

| What holds | Guard |
|---|---|
| each way to give back a handed-back string keeps its buffer alive | `compile_pass/strings/argument_handed_back_by_a_call_outlives_its_caller.axle` |
| a text that leaves inside a struct, an enum or an array is still readable | `compile_pass/strings/a_text_wrapped_by_a_call_outlives_its_caller.axle` |
| which bodies withdraw the argument, and which still free it | `ffi_string_ownership/handed_back_tests.rs` |

### The signature-only case, and its two exceptions

For a callee with no body the *result* is classified by signature: an `is_native`
function returning `String` hands back a fresh malloc'd buffer. That is right for a
shim and wrong for a stdlib method whose Axle body (compiled into `stdlib.bc` / `runtime.bc`) returns a field of its receiver
uncopied: freeing the result frees the receiver's field. The build that did see the
body records it:

1. it stamps `HirFunctionExport::returns_borrowed_field`
   (`axle_hir::query::borrowed_return`);
2. `stdlib_class::native_fn` records it in `HirProgram::stdlib_opaque_returns`
   through `HirProgram::declare_stdlib_result`;
3. `ownership::strings::native_string_fns` excludes those ids.

A member of that set is no producer at all, so a method that really allocates its
result leaks it rather than crashing.

The second exception is a function whose result is one of its arguments, whole
(`HirFunctionExport::returned_argument`, filed on
`HirProgram::stdlib_returned_arguments`): its `string` is the caller's own buffer,
so it is excluded the same way.

Every reader asks the two tables through one classifier,
`HirProgram::declared_native_result` (`Minted`, `Argument(i)`, `ReceiverField`):
the string producers, the result sources, the result alias, the launch proofs and
drop_insertion's unminted returns. A reader that composed the tables itself kept
one of them only.

**The producer predicate is written once**: `ownership::strings::OwnedStringProducers`,
used by `ffi_string_ownership` and `hir_passes::memory::string_acquire`. It is two id sets
read together, and a consumer rebuilding them inline gets one wrong:
`m.put(e.getMessage(), v)` then hands the container the exception's own `message`
field, which both free.

Guard: `ownership::strings`' unit pair and
`compile_pass/ownership/map_takes_its_own_copy_of_a_borrowed_getter_result.axle`,
which aborts without the exclusion.

### `hir_passes/memory/materialize_temps.rs` — the binding this pass needs

An owned buffer with no binding has nothing to flag. `materialize_temps` hoists
each nested `string` producer into `let __strtmpN = …`, ahead of the statement for an
operand that always runs. One that may not run gets a block of its own, so the text is
made and freed only on the path that needs it:

```text
 size(made(i))                 ──►   let t = made(i);  size(t)

 c ? size(made(i)) : 0         ──►   c ? { let t = made(i); size(t) } : 0
 ready && check(made(i))       ──►   ready && { let t = made(i); check(t) }
 match k { 0 => size(made(i)), … }   the same block, inside the arm
```

| Point | Detail |
|---|---|
| operands | enumerated by `walk_hir_expr_mut`; a hand-written exhaustive `defers_evaluation` names only the forms whose operands may not run (short-circuit, `??`, ternary, match arms, lambda bodies) |
| not covered | the scrutinee of a `match`, which a pattern may bind and an arm hand out, and a loop's condition, evaluated again each turn |
| why that polarity | a whitelist of eager shapes omitting arithmetic leaves `acc + j.toString().length` unbound and never freed |
| left in place | a statement's root value and an **assignment's right-hand side**, which land in a place of their own; binding the latter would erase the shape `string_array_release` matches on |
| skipped | `carried_body` functions, as `drop_insertion` does: a temp minted there would be freed on top of the carried body's own cleanup |

## See also

- [`returns-owned-string.md`](returns-owned-string.md): the producer classification this analysis reads.
- [`../../../memory/runtime/destructors.md`](../../../memory/runtime/destructors.md): the teardown side this analysis mirrors.
- [`../effects.md`](../effects.md): the index of the effects pages.
