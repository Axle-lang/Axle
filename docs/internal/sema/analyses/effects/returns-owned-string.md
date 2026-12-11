# Effects — `returns_owned_string`

This analysis marks each user function that hands an owned, freshly built `String` buffer to its caller, stamped as `HirFunction::returns_owned_string`. It is not an effect in the purity sense. It sits in the effects family because it uses the same grow-fixpoint shape and it is the precondition of the FFI string ownership analysis.

**Why.** A caller that does not know a user function returns an owned buffer can neither free it nor flag it. The stamp is what lets the caller's release decision see a buffer it owns.

**How to read it.** The pass runs twice: once early, and again just after `string_acquire`, whose clones are owning producers the first run could not see.

Index: [`../effects.md`](../effects.md). Read next: [FFI string ownership](ffi-string-ownership.md).

## `hir_analyses/memory/returns_owned_string.rs`

Classifies which user functions transfer ownership of a freshly-built
`String` buffer to their caller, stamped as
`HirFunction::returns_owned_string`. Runs as two rows of the pre-check table
(before `materialize_temps` hoists such calls, and again once `string_acquire`
has added its copies) as a
`axle_sema_kernel::dataflow::grow_fixpoint` over the candidate set: a
function joins once every return path hands back an owned buffer — a
native `String` shim, an already-classified function, or a `__string_clone` —
resolved through the shared `axle_sema_facts::ownership::strings` /
`ownership::retention::OwnershipFacts` (so a free function and a static
method are treated identically) — or a never-written `own : string`
parameter, whose buffer the caller transferred in and gets back.
`ffi_string_ownership` reads the same shared predicate, keeping "who
owns this string" in lock-step between the two passes.

The pass runs a **second time just after `string_acquire`**. That transform wraps
a returning view of a message in `__string_clone`, a fresh buffer no other name
owns; the clone is an owning producer, so the re-run marks the function
`returns_owned_string` and the caller's release decision sees a buffer it owns.
The first run is still what `string_acquire` itself consults.

## See also

- [`ffi-string-ownership.md`](ffi-string-ownership.md): reads the same owned-string predicate to stamp `owns_ffi_string`.
- [`../effects.md`](../effects.md): the index of the effects pages.
