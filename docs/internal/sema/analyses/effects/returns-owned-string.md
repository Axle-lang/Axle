# Effects — `returns_owned_string`

**What.** Marks each user function that hands an owned, freshly built `String`
buffer to its caller, stamped as `HirFunction::returns_owned_string`. It is not an
effect in the purity sense: it sits here because it is a fixpoint over the call graph and because
FFI string ownership needs it.

**Why.** A caller that does not know a user function returns an owned buffer can neither free it nor flag it. The stamp is what lets the caller's release decision see a buffer it owns.

**How to read it.** The pass runs twice: once early, and again just after `string_acquire`, whose clones are owning producers the first run could not see.

Index: [`../effects.md`](../effects.md). Read next: [FFI string ownership](ffi-string-ownership.md).

## `hir_analyses/memory/returns_owned_string.rs`

| File (under `returns_owned_string/`) | Holds |
|---|---|
| `callees.rs` | what the program says of each callee, and what one round of the fixpoint still believes |
| `owning_values.rs` | which values of one body are its own to hand over |

| Question | Answer |
|---|---|
| Where is it scheduled? | two rows of the pre-check table (`hir_passes/transforms_schedule/pre_check.rs`): `returns_owned_string` (before `materialize_temps` hoists such calls), then `returns_owned_string_after_acquire` |
| What engine? | `axle_sema_kernel::dataflow::shrink_fixpoint`: every function that returns a text is a candidate, and leaves when one of its `return`s contradicts it |
| Who shares the predicate? | `ffi_string_ownership`, so "who owns this string" cannot differ between the two |

A function stays when **every return path** hands back an owned buffer, and every value a
returned choice may be (`return c ? made(1) : made(2);`):

- a native `String` shim;
- a function still in the set, itself included (resolved through `axle_sema_facts::ownership::strings`
  and `ownership::retention::OwnershipFacts`, so a free function and a static method
  are treated alike), or a trait call whose every body is one;
- a `__string_clone`;
- a never-written `own : string` parameter, whose buffer the caller transferred in
  and gets back;
- the `await` of a task that runs one of these calls, or, for a function declared
  `Future<string>`, the task itself.

**A recursive function is judged by its other paths.** `return pad(n - 1);` inside `pad`
hands over what `pad` hands over, so only the path that ends the recursion decides. The
argument is the one of [fresh call results](../../../memory/ownership/fresh-call-results.md#the-fixpoint).

**The pass runs a second time, just after `string_acquire`.** That transform wraps a
returning view of a message in `__string_clone`, a fresh buffer no other name owns.
The re-run marks the function, so the caller's release decision sees a buffer it
owns. The first run is what `string_acquire` itself consults.

## See also

- [`ffi-string-ownership.md`](ffi-string-ownership.md): reads the same owned-string predicate to stamp `owns_ffi_string`.
- [`../effects.md`](../effects.md): the index of the effects pages.
